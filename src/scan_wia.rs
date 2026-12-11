//! The scanner backend of Windows: WIA 2.0 (`IWiaDevMgr2`, #17). The one place of the program that
//! talks to the scanner.
//!
//! COM rules kept here: every call joins a single-threaded apartment on the calling thread (a
//! thread of its own, never the UI thread or the PDF worker) and leaves it again; no interface
//! leaves a call – it is created, used and dropped inside it. `PROPVARIANT` clears itself on drop.
//! What the real device does (Canon MG6150 over WSD) is in `docs/issues/16-scanner-acquisition.md`:
//! only the listed resolutions are accepted, a rejected value is an error, and the picture comes as
//! a complete bitmap file.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use windows::Win32::Devices::ImageAcquisition::*;
use windows::Win32::System::Com::StructuredStorage::*;
use windows::Win32::System::Com::*;
use windows::core::{BSTR, HRESULT, Interface, implement};

use crate::scan::{
    ScanCaps, ScanControl, ScanDevice, ScanError, ScanImage, ScanSettings, Scanner, area_pixels,
    crop_top_left, decode_bmp, dpis_of_range,
};

pub struct WiaScanner;

/// `VT_VECTOR | VT_I4`: how a list or a range of numbers comes.
const VT_VECTOR_I4: u16 = 0x1003;
/// `VT_CLSID`.
const VT_CLSID: u16 = 72;
/// `WIA_IPA_DATATYPE`: 24-bit colour.
const DATATYPE_COLOUR: i32 = 3;

/// The thread is in a single-threaded apartment while this lives.
struct Apartment(bool);

impl Apartment {
    fn join() -> Self {
        // SAFETY: plain initialisation of COM on the calling thread. S_OK and S_FALSE (already
        // initialised the same way) both need a matching `CoUninitialize`; a thread that is in
        // another mode (an error) keeps its apartment and must not be uninitialised.
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        Apartment(hr.is_ok())
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: balances the successful `CoInitializeEx` of `join` on this thread; every
            // interface of the call was dropped before the guard (it is declared first).
            unsafe { CoUninitialize() };
        }
    }
}

fn message(e: windows::core::Error) -> String {
    format!("{} (0x{:08X})", e.message().trim(), e.code().0)
}

fn spec(id: u32) -> PROPSPEC {
    PROPSPEC {
        ulKind: PRSPEC_PROPID,
        Anonymous: PROPSPEC_0 { propid: id },
    }
}

fn read(ps: &IWiaPropertyStorage, id: u32) -> Option<PROPVARIANT> {
    let mut value = PROPVARIANT::default();
    // SAFETY: one property spec and one variant, both alive for the call.
    unsafe { ps.ReadMultiple(1, &spec(id), &mut value).ok()? };
    Some(value)
}

fn read_text(ps: &IWiaPropertyStorage, id: u32) -> Option<String> {
    BSTR::try_from(&read(ps, id)?).ok().map(|b| b.to_string())
}

fn read_i32(ps: &IWiaPropertyStorage, id: u32) -> Option<i32> {
    i32::try_from(&read(ps, id)?).ok()
}

fn write_i32(ps: &IWiaPropertyStorage, id: u32, value: i32) -> windows::core::Result<()> {
    let value = PROPVARIANT::from(value);
    // SAFETY: one spec and one variant, alive for the call.
    unsafe { ps.WriteMultiple(1, &spec(id), &value, WIA_IPA_FIRST) }
}

/// The numbers of a `VT_VECTOR | VT_I4` variant (empty when it is anything else).
fn numbers(value: &PROPVARIANT) -> Vec<i32> {
    // SAFETY: the union member is read only when `vt` says it is the vector of 32-bit numbers;
    // the array belongs to the variant, which outlives the copy made here.
    unsafe {
        let inner = &value.Anonymous.Anonymous;
        if inner.vt.0 != VT_VECTOR_I4 {
            return Vec::new();
        }
        let cal = inner.Anonymous.cal;
        if cal.pElems.is_null() {
            return Vec::new();
        }
        std::slice::from_raw_parts(cal.pElems, cal.cElems as usize).to_vec()
    }
}

/// The resolutions of a property that is a list (`[count, nominal, values…]`) or a range
/// (`[min, nominal, max, step]`).
fn dpis_of(ps: &IWiaPropertyStorage, id: u32) -> Vec<u32> {
    let mut flags = 0u32;
    let mut value = PROPVARIANT::default();
    // SAFETY: one spec, one flags word and one variant, alive for the call.
    if unsafe { ps.GetPropertyAttributes(1, &spec(id), &mut flags, &mut value) }.is_err() {
        return Vec::new();
    }
    let n = numbers(&value);
    let mut out: Vec<u32> = if flags & WIA_PROP_LIST != 0 {
        n.iter()
            .skip(2)
            .filter_map(|&v| u32::try_from(v).ok())
            .collect()
    } else if flags & WIA_PROP_RANGE != 0 && n.len() >= 4 {
        let u = |i: usize| u32::try_from(n[i]).unwrap_or(0);
        dpis_of_range(
            u(WIA_RANGE_MIN as usize),
            u(WIA_RANGE_MAX as usize),
            u(WIA_RANGE_STEP as usize),
        )
    } else {
        Vec::new()
    };
    out.sort_unstable();
    out.dedup();
    out.retain(|&d| d > 0);
    out
}

fn manager() -> Result<IWiaDevMgr2, String> {
    // SAFETY: creates the system's device manager; the class and the interface match.
    unsafe { CoCreateInstance(&WiaDevMgr2, None, CLSCTX_LOCAL_SERVER) }.map_err(message)
}

/// The flatbed item of a scanner (`None` when it has none).
fn flatbed(device: &str) -> Result<IWiaItem2, String> {
    let manager = manager()?;
    // SAFETY: the calls below only pass values that live for the call; the enumerator hands out
    // one interface per `Next`, which are dropped with the loop.
    unsafe {
        let root = manager
            .CreateDevice(0, &BSTR::from(device))
            .map_err(message)?;
        let children = root.EnumChildItems(None).map_err(message)?;
        loop {
            let mut one = [None];
            let mut got = 0;
            let _ = children.Next(1, one.as_mut_ptr(), &mut got);
            let Some(item) = one[0].take().filter(|_| got == 1) else {
                return Err("the scanner has no flatbed".to_owned());
            };
            let Ok(ps) = item.cast::<IWiaPropertyStorage>() else {
                continue;
            };
            let Some(kind) = read(&ps, WIA_IPA_ITEM_CATEGORY) else {
                continue;
            };
            let inner = &kind.Anonymous.Anonymous;
            if inner.vt.0 == VT_CLSID
                && !inner.Anonymous.puuid.is_null()
                && *inner.Anonymous.puuid == WIA_CATEGORY_FLATBED
            {
                return Ok(item);
            }
        }
    }
}

/// What the transfer callback does: gives a stream for the picture, reports the percent, and stops
/// the scan when the window asks.
#[implement(IWiaTransferCallback)]
struct Callback {
    /// Used on the thread of the apartment only: the callback runs inside `Download` on the scan
    /// thread and the object is released there (checked with the real scanner, three scans).
    stream: Rc<RefCell<Option<IStream>>>,
    control: Arc<ScanControl>,
}

impl IWiaTransferCallback_Impl for Callback_Impl {
    fn TransferCallback(
        &self,
        _flags: i32,
        params: *const WiaTransferParams,
    ) -> windows::core::Result<()> {
        // SAFETY: WIA passes a valid structure for the duration of the call.
        let Some(params) = (unsafe { params.as_ref() }) else {
            return Ok(());
        };
        if params.lMessage == WIA_TRANSFER_MSG_STATUS as i32 {
            self.control.percent.store(
                params.lPercentComplete.clamp(0, 100) as u32,
                Ordering::Relaxed,
            );
        }
        if self.control.cancel.load(Ordering::Relaxed) {
            // S_FALSE: the scan stops, `Download` still returns Ok (the caller remembers).
            return Err(windows::core::Error::from_hresult(HRESULT(1)));
        }
        Ok(())
    }

    fn GetNextStream(
        &self,
        _flags: i32,
        _name: &BSTR,
        _full_name: &BSTR,
    ) -> windows::core::Result<IStream> {
        // SAFETY: a stream of its own on movable global memory, freed when the last reference goes.
        let stream = unsafe { CreateStreamOnHGlobal(Default::default(), true)? };
        *self.stream.borrow_mut() = Some(stream.clone());
        Ok(stream)
    }
}

/// Everything the stream holds, from its start.
fn stream_bytes(stream: &IStream) -> Result<Vec<u8>, String> {
    // SAFETY: the buffer outlives every `Read`; the stream is read only up to what it reports.
    unsafe {
        stream.Seek(0, STREAM_SEEK_SET, None).map_err(message)?;
        let mut data = Vec::new();
        let mut chunk = vec![0u8; 1 << 20];
        loop {
            let mut n = 0u32;
            let _ = stream.Read(chunk.as_mut_ptr().cast(), chunk.len() as u32, Some(&mut n));
            if n == 0 {
                break;
            }
            data.extend_from_slice(&chunk[..n as usize]);
        }
        Ok(data)
    }
}

impl Scanner for WiaScanner {
    fn devices(&self) -> Result<Vec<ScanDevice>, String> {
        let _apartment = Apartment::join();
        let manager = manager()?;
        let mut out = Vec::new();
        // SAFETY: the enumerator hands out one property storage per `Next`; nothing outlives the call.
        unsafe {
            let devices = manager
                .EnumDeviceInfo(WIA_DEVINFO_ENUM_LOCAL as i32)
                .map_err(message)?;
            loop {
                let mut one = [None];
                let mut got = 0;
                let _ = devices.Next(1, one.as_mut_ptr(), &mut got);
                let Some(ps) = one[0].take().filter(|_| got == 1) else {
                    break;
                };
                if let Some(id) = read_text(&ps, WIA_DIP_DEV_ID) {
                    let name = read_text(&ps, WIA_DIP_DEV_NAME).unwrap_or_else(|| id.clone());
                    out.push(ScanDevice { id, name });
                }
            }
        }
        Ok(out)
    }

    fn caps(&self, device: &str) -> Result<ScanCaps, String> {
        let _apartment = Apartment::join();
        let item = flatbed(device)?;
        let ps = item.cast::<IWiaPropertyStorage>().map_err(message)?;
        Ok(ScanCaps {
            dpis: dpis_of(&ps, WIA_IPS_XRES),
        })
    }

    fn scan(
        &self,
        device: &str,
        settings: ScanSettings,
        control: &Arc<ScanControl>,
    ) -> Result<ScanImage, ScanError> {
        let failed = |e: String| ScanError::Failed(e);
        let _apartment = Apartment::join();
        let item = flatbed(device).map_err(failed)?;
        let ps = item
            .cast::<IWiaPropertyStorage>()
            .map_err(|e| failed(message(e)))?;
        let dpi = i32::try_from(settings.dpi).unwrap_or(150);
        // The device refuses what it does not list: an error here says which setting.
        write_i32(&ps, WIA_IPS_XRES, dpi)
            .map_err(|e| failed(format!("resolution: {}", message(e))))?;
        write_i32(&ps, WIA_IPS_YRES, dpi)
            .map_err(|e| failed(format!("resolution: {}", message(e))))?;
        // The area (#83): the device is asked for it, and what it ignores is cut off below. The
        // position is written first and the glass is never exceeded.
        let wanted = settings.area.map(|area| {
            let glass = (
                read_i32(&ps, WIA_IPS_MAX_HORIZONTAL_SIZE),
                read_i32(&ps, WIA_IPS_MAX_VERTICAL_SIZE),
            );
            let area = match glass {
                (Some(w), Some(h)) if w > 0 && h > 0 => {
                    (area.0.min(w as u32), area.1.min(h as u32))
                }
                _ => area,
            };
            area_pixels(area, settings.dpi)
        });
        if let Some((w, h)) = wanted {
            let _ = write_i32(&ps, WIA_IPS_XPOS, 0);
            let _ = write_i32(&ps, WIA_IPS_YPOS, 0);
            let _ = write_i32(&ps, WIA_IPS_XEXTENT, i32::try_from(w).unwrap_or(i32::MAX));
            let _ = write_i32(&ps, WIA_IPS_YEXTENT, i32::try_from(h).unwrap_or(i32::MAX));
        }
        // Colour is what the device always has; a device that does not say so is left as it is.
        let _ = write_i32(&ps, WIA_IPA_DATATYPE, DATATYPE_COLOUR);
        let transfer = item
            .cast::<IWiaTransfer>()
            .map_err(|e| failed(message(e)))?;

        control.percent.store(0, Ordering::Relaxed);
        let shared = Rc::new(RefCell::new(None));
        let callback: IWiaTransferCallback = Callback {
            stream: shared.clone(),
            control: control.clone(),
        }
        .into();
        // SAFETY: `Download` runs the transfer on this thread and returns when it is over; the
        // callback object is reference counted and lives at least that long.
        let result = unsafe { transfer.Download(0, &callback) };
        // A cancelled scan ends with Ok: the wish is what tells.
        if control.cancel.load(Ordering::Relaxed) {
            return Err(ScanError::Cancelled);
        }
        result.map_err(|e| failed(message(e)))?;
        let stream = shared
            .borrow_mut()
            .take()
            .ok_or_else(|| failed("the scanner sent no picture".to_owned()))?;
        let data = stream_bytes(&stream).map_err(failed)?;
        drop(stream);
        control.percent.store(100, Ordering::Relaxed);
        let image = decode_bmp(&data, settings.dpi as f32).map_err(failed)?;
        Ok(match wanted {
            Some((w, h)) => crop_top_left(image, w, h),
            None => image,
        })
    }
}
