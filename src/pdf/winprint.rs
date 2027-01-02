//! Windows printing: the printer list, the driver's property box and the print session (a GDI
//! device context of the printer plus the spooler job). The Win32 functions are declared directly.
//!
//! PDFium draws a page straight into the printer's device context (`FPDF_RenderPage` with
//! `FPDF_PRINTING`): vector graphics and text stay vector, images are sent at their own resolution,
//! so no huge bitmaps are rendered (a 600 dpi A4 page would be ~140 MB). Everything that touches a
//! [`PrintSession`] runs on the PDF worker thread; the UI only calls [`list_printers`] and
//! [`default_printer`], and [`printer_properties_for`] on a thread of its own. [`printer_support`] runs
//! in a helper process (`remote::printer_support`).

use std::ffi::c_void;
use std::path::Path;

use crate::print::devmode::{self, Sides};
use crate::print::layout::{self, Layout, Rect, Side};
use crate::print::{Paper, PrintSettings, place_page};

use super::{PdfError, PrinterSupport};

type Handle = *mut c_void;

/// `FPDF_RenderPage(HDC, FPDF_PAGE, start_x, start_y, size_x, size_y, rotate, flags)`.
pub type RenderPageFn = unsafe extern "C" fn(Handle, Handle, i32, i32, i32, i32, i32, i32);

const FPDF_ANNOT: i32 = 0x01;
const FPDF_GRAYSCALE: i32 = 0x08;
const FPDF_PRINTING: i32 = 0x800;

#[repr(C)]
struct DocInfoW {
    size: i32,
    doc_name: *const u16,
    output: *const u16,
    datatype: *const u16,
    kind: u32,
}

#[repr(C)]
struct PrinterInfo4 {
    name: *mut u16,
    server: *mut u16,
    attributes: u32,
}

#[link(name = "gdi32")]
unsafe extern "system" {
    fn CreateDCW(
        driver: *const u16,
        device: *const u16,
        port: *const u16,
        mode: *const u8,
    ) -> Handle;
    fn DeleteDC(hdc: Handle) -> i32;
    fn StartDocW(hdc: Handle, info: *const DocInfoW) -> i32;
    fn EndDoc(hdc: Handle) -> i32;
    fn AbortDoc(hdc: Handle) -> i32;
    fn StartPage(hdc: Handle) -> i32;
    fn EndPage(hdc: Handle) -> i32;
    fn GetDeviceCaps(hdc: Handle, index: i32) -> i32;
    fn SelectClipRgn(hdc: Handle, region: Handle) -> i32;
    fn IntersectClipRect(hdc: Handle, left: i32, top: i32, right: i32, bottom: i32) -> i32;
    fn GetStockObject(object: i32) -> Handle;
    fn SetViewportOrgEx(hdc: Handle, x: i32, y: i32, previous: *mut c_void) -> i32;
}

#[link(name = "winspool")]
unsafe extern "system" {
    fn EnumPrintersW(
        flags: u32,
        name: *const u16,
        level: u32,
        buffer: *mut u8,
        size: u32,
        needed: *mut u32,
        returned: *mut u32,
    ) -> i32;
    fn GetDefaultPrinterW(buffer: *mut u16, size: *mut u32) -> i32;
    fn OpenPrinterW(name: *const u16, printer: *mut Handle, defaults: *const c_void) -> i32;
    fn ClosePrinter(printer: Handle) -> i32;
    fn DocumentPropertiesW(
        hwnd: Handle,
        printer: Handle,
        device: *const u16,
        output: *mut u8,
        input: *const u8,
        mode: u32,
    ) -> i32;
    fn DeviceCapabilitiesW(
        device: *const u16,
        port: *const u16,
        capability: u16,
        output: *mut u16,
        mode: *const u8,
    ) -> i32;
}

const DC_DUPLEX: u16 = 7;
const DC_COLORDEVICE: u16 = 32;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetLastError() -> u32;
}

/// `GetLastError` after `StartDocW` when the user closed the driver's file dialog.
const ERROR_CANCELLED: u32 = 1223;

#[link(name = "user32")]
unsafe extern "system" {
    fn GetActiveWindow() -> Handle;
    fn FillRect(hdc: Handle, rect: *const GdiRect, brush: Handle) -> i32;
}

/// `RECT`.
#[repr(C)]
struct GdiRect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

/// `GetStockObject(BLACK_BRUSH)`.
const BLACK_BRUSH: i32 = 4;
/// The width of the border around a page of a grid (points).
const BORDER: f32 = 0.5;

/// Where a page of a side with several pages goes.
#[derive(Clone, Copy, Debug)]
pub struct Cell {
    /// In the reading frame of the layout (points).
    rect: Rect,
    /// The frame is turned on the sheet.
    turned: bool,
    /// The side is turned by 180 degrees: the back of a booklet printed over the long edge.
    flip: bool,
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn wide_path(p: &Path) -> Vec<u16> {
    wide(&p.to_string_lossy())
}

/// A copy of `bytes` in 8-byte aligned storage (a `DEVMODEW` must be aligned; a `Vec<u8>` is not
/// guaranteed to be). Never shorter than the structure says it is: the driver reads that much.
fn aligned(bytes: &[u8]) -> Vec<u64> {
    let len = bytes.len().max(devmode::declared_len(bytes));
    let mut v = vec![0u64; len.div_ceil(8)];
    // SAFETY: `v` has at least `bytes.len()` bytes and does not overlap `bytes`.
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), v.as_mut_ptr().cast::<u8>(), bytes.len())
    };
    v
}

/// The names of the installed printers (local ones and connections to network printers).
pub fn list_printers() -> Vec<String> {
    const LOCAL_AND_CONNECTIONS: u32 = 0x02 | 0x04;
    let mut needed = 0u32;
    let mut returned = 0u32;
    // SAFETY: the first call only asks for the size (null buffer, size 0).
    unsafe {
        EnumPrintersW(
            LOCAL_AND_CONNECTIONS,
            std::ptr::null(),
            4,
            std::ptr::null_mut(),
            0,
            &mut needed,
            &mut returned,
        );
    }
    if needed == 0 {
        return Vec::new();
    }
    let mut buffer = vec![0u64; (needed as usize).div_ceil(8)];
    let size = (buffer.len() * 8) as u32;
    // SAFETY: `buffer` is `size` bytes, 8-byte aligned, which is what the PRINTER_INFO_4W array needs.
    let ok = unsafe {
        EnumPrintersW(
            LOCAL_AND_CONNECTIONS,
            std::ptr::null(),
            4,
            buffer.as_mut_ptr().cast(),
            size,
            &mut needed,
            &mut returned,
        )
    };
    if ok == 0 {
        return Vec::new();
    }
    let infos = buffer.as_ptr().cast::<PrinterInfo4>();
    let mut names = Vec::new();
    for i in 0..returned as usize {
        // SAFETY: the call filled `returned` entries; their name pointers point into `buffer`
        // (NUL-terminated UTF-16).
        let name = unsafe {
            let p = (*infos.add(i)).name;
            if p.is_null() {
                continue;
            }
            let mut len = 0;
            while *p.add(len) != 0 {
                len += 1;
            }
            String::from_utf16_lossy(std::slice::from_raw_parts(p, len))
        };
        names.push(name);
    }
    names.sort_by_key(|n| n.to_lowercase());
    names
}

/// The name of the default printer, if there is one.
pub fn default_printer() -> Option<String> {
    let mut len = 0u32;
    // SAFETY: the first call only asks for the length (null buffer).
    unsafe { GetDefaultPrinterW(std::ptr::null_mut(), &mut len) };
    if len == 0 {
        return None;
    }
    let mut buffer = vec![0u16; len as usize];
    // SAFETY: `buffer` holds `len` UTF-16 units as announced.
    if unsafe { GetDefaultPrinterW(buffer.as_mut_ptr(), &mut len) } == 0 {
        return None;
    }
    let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    Some(String::from_utf16_lossy(&buffer[..end]))
}

/// Shows the property box of the printer driver (paper, orientation, quality …), starting from
/// `current` (a `DEVMODE` of an earlier call, may be empty). Returns the new `DEVMODE`, or `None`
/// when the user cancelled or the driver has none. Blocks until the box is closed. Without
/// `prompt` no box is shown: the driver just validates and returns `current` (or its defaults when
/// that is empty; `None` when it is too short for this driver).
#[cfg(test)]
pub fn printer_properties(printer: &str, current: &[u8], prompt: bool) -> Option<Vec<u8>> {
    printer_properties_for(printer, current, prompt, active_window())
}

/// The window of this thread that has the focus, as a number a thread of its own can be given.
pub fn active_window() -> usize {
    // SAFETY: only reads the active window of the calling thread.
    unsafe { GetActiveWindow() as usize }
}

/// [`printer_properties`] with the window the box belongs to: a box of a thread of its own is
/// shown over `owner` (taken on the UI thread with [`active_window`]; 0 = none).
pub fn printer_properties_for(
    printer: &str,
    current: &[u8],
    prompt: bool,
    owner: usize,
) -> Option<Vec<u8>> {
    const DM_OUT_BUFFER: u32 = 2;
    const DM_IN_BUFFER: u32 = 8;
    const DM_IN_PROMPT: u32 = 4;
    const IDOK: i32 = 1;
    let name = wide(printer);
    let mut handle: Handle = std::ptr::null_mut();
    // SAFETY: `name` is NUL-terminated and `handle` receives the printer handle.
    if unsafe { OpenPrinterW(name.as_ptr(), &mut handle, std::ptr::null()) } == 0 {
        return None;
    }
    let result = (|| {
        // SAFETY: mode 0 only returns the size of the DEVMODE.
        let size = unsafe {
            DocumentPropertiesW(
                std::ptr::null_mut(),
                handle,
                name.as_ptr(),
                std::ptr::null_mut(),
                std::ptr::null(),
                0,
            )
        };
        if size <= 0 {
            return None;
        }
        let size = size as usize;
        let mut out = vec![0u64; size.div_ceil(8)];
        let input = aligned(current);
        let (in_ptr, mut mode) = if current.len() >= size {
            (input.as_ptr().cast::<u8>(), DM_IN_BUFFER)
        } else if prompt || current.is_empty() {
            (std::ptr::null(), 0)
        } else {
            return None;
        };
        mode |= DM_OUT_BUFFER | if prompt { DM_IN_PROMPT } else { 0 };
        // SAFETY: `out` has `size` bytes as the driver asked, `input` (when used) holds at least
        // that many bytes of a DEVMODE of the same printer; the window handle may be null.
        let answer = unsafe {
            DocumentPropertiesW(
                owner as Handle,
                handle,
                name.as_ptr(),
                out.as_mut_ptr().cast(),
                in_ptr,
                mode,
            )
        };
        if answer != IDOK {
            return None;
        }
        // SAFETY: `out` is a plain buffer of `size` bytes.
        let bytes = unsafe { std::slice::from_raw_parts(out.as_ptr().cast::<u8>(), size) };
        Some(bytes.to_vec())
    })();
    // SAFETY: closes the handle opened above.
    unsafe { ClosePrinter(handle) };
    result
}

/// Asks the driver a yes / no capability; `None` = it does not say. May block for long.
fn capability(printer: &str, which: u16) -> Option<bool> {
    let name = wide(printer);
    // SAFETY: `name` is NUL-terminated and outlives the call. These capabilities write no output;
    // without a DEVMODE the driver answers for its defaults, and the port is optional.
    let answer = unsafe {
        DeviceCapabilitiesW(
            name.as_ptr(),
            std::ptr::null(),
            which,
            std::ptr::null_mut(),
            std::ptr::null(),
        )
    };
    (answer >= 0).then_some(answer > 0)
}

/// What the printer can do, and its default settings (#253). A printer on the network or switched
/// off may take long to answer, and a driver may crash: only in a helper process.
pub fn printer_support(printer: &str) -> PrinterSupport {
    PrinterSupport {
        duplex: capability(printer, DC_DUPLEX),
        color: capability(printer, DC_COLORDEVICE),
        defaults: printer_properties_for(printer, &[], false, 0).unwrap_or_default(),
    }
}

/// The sides a job with this `DEVMODE` is printed on (empty = the defaults of the printer, asked
/// for only with `ask`).
fn job_sides(printer: &str, mode: &[u8], ask: bool) -> Sides {
    let duplex = || capability(printer, DC_DUPLEX);
    if mode.is_empty() && ask {
        let defaults = printer_properties_for(printer, &[], false, 0).unwrap_or_default();
        devmode::printed_sides(&defaults, duplex)
    } else {
        devmode::printed_sides(mode, duplex)
    }
}

/// One print job: the device context of the printer with an open document in the spooler.
pub struct PrintSession {
    hdc: Handle,
    render: RenderPageFn,
    paper: Paper,
    settings: PrintSettings,
    sides: Sides,
    /// The document is open (`StartDoc` done, `EndDoc` / `AbortDoc` not yet).
    open: bool,
    /// The document the pages come from (checked by the backend).
    pub doc: super::DocId,
}

// SAFETY: a device context may be used by any one thread at a time (it has no thread affinity).
// A session is opened on a thread of its own (the driver may show a box) and then handed to the
// worker, which is the only one that uses it from then on.
unsafe impl Send for PrintSession {}

impl PrintSession {
    /// Opens the printer and starts the document. `render` is `FPDF_RenderPage` of the loaded
    /// library.
    pub fn start(
        settings: &PrintSettings,
        doc: super::DocId,
        render: RenderPageFn,
    ) -> Result<Self, PdfError> {
        let printer = wide(&settings.printer);
        // The window may have changed fields: the driver has to merge them into its private part.
        let mode = if settings.devmode.is_empty() {
            Vec::new()
        } else {
            printer_properties_for(&settings.printer, &settings.devmode, false, 0).ok_or_else(
                || {
                    PdfError::Failed(format!(
                        "the printer {} did not accept the settings",
                        settings.printer
                    ))
                },
            )?
        };
        let sides = job_sides(&settings.printer, &mode, settings.ask_sides);
        let devmode = aligned(&mode);
        let devmode_ptr = if mode.is_empty() {
            std::ptr::null()
        } else {
            devmode.as_ptr().cast::<u8>()
        };
        let driver = wide("WINSPOOL");
        // SAFETY: all strings are NUL-terminated and outlive the call; the DEVMODE is aligned and
        // came from `DocumentPropertiesW` of this printer (or is null).
        let hdc = unsafe {
            CreateDCW(
                driver.as_ptr(),
                printer.as_ptr(),
                std::ptr::null(),
                devmode_ptr,
            )
        };
        if hdc.is_null() {
            return Err(PdfError::Failed(format!(
                "cannot open the printer {}",
                settings.printer
            )));
        }
        let name = wide(&settings.job_name);
        let output = settings.output.as_deref().map(wide_path);
        let info = DocInfoW {
            size: size_of::<DocInfoW>() as i32,
            doc_name: name.as_ptr(),
            output: output.as_ref().map_or(std::ptr::null(), |o| o.as_ptr()),
            datatype: std::ptr::null(),
            kind: 0,
        };
        // SAFETY: `hdc` is valid; `info` and the strings it points to live until after the call.
        if unsafe { StartDocW(hdc, &info) } <= 0 {
            // SAFETY: reads the error code of this thread; `hdc` was created above and is not
            // used again.
            let cancelled = unsafe {
                let code = GetLastError();
                DeleteDC(hdc);
                code == ERROR_CANCELLED
            };
            if cancelled {
                return Err(PdfError::Cancelled);
            }
            return Err(PdfError::Failed(format!(
                "the printer {} did not accept the document",
                settings.printer
            )));
        }
        // SAFETY: `hdc` is a valid printer device context.
        let caps = |index| unsafe { GetDeviceCaps(hdc, index) };
        let paper = Paper {
            printable_w: caps(8),
            printable_h: caps(10),
            dpi_x: caps(88),
            dpi_y: caps(90),
            physical_w: caps(110),
            physical_h: caps(111),
            offset_x: caps(112),
            offset_y: caps(113),
        };
        let session = Self {
            hdc,
            render,
            paper,
            settings: settings.clone(),
            sides,
            open: true,
            doc,
        };
        if paper.printable_w <= 0 || paper.printable_h <= 0 || paper.dpi_x <= 0 || paper.dpi_y <= 0
        {
            // Dropping the session aborts the document.
            return Err(PdfError::Failed("the printer reports no paper size".into()));
        }
        Ok(session)
    }

    pub fn sides(&self) -> Sides {
        self.sides
    }

    /// Leaves one side of a sheet empty.
    pub fn blank_side(&mut self) -> Result<(), PdfError> {
        self.start_page()?;
        self.end_page()
    }

    fn start_page(&mut self) -> Result<(), PdfError> {
        // SAFETY: `hdc` is valid and has an open document.
        if unsafe { StartPage(self.hdc) } <= 0 {
            return Err(PdfError::Failed("the printer refused a new page".into()));
        }
        Ok(())
    }

    fn end_page(&mut self) -> Result<(), PdfError> {
        // SAFETY: `hdc` is valid; the page was started by `start_page`.
        if unsafe { EndPage(self.hdc) } <= 0 {
            return Err(PdfError::Failed("the page could not be sent".into()));
        }
        Ok(())
    }

    /// The places of the pages of `side`, in their order; `None` for the one page of
    /// [`Layout::Single`], which is placed by the page scaling.
    pub fn cells(&self, side: &Side) -> Result<Vec<Option<Cell>>, PdfError> {
        let setup = self.settings.sheet;
        let cells = if setup.layout == Layout::Single {
            vec![None]
        } else {
            let sheet = layout::Sheet::of_paper(&self.paper);
            let frame = layout::frame(&sheet, setup.layout, setup.reference);
            let flip = layout::flipped(setup.layout, side, self.sides);
            let cell = |rect| {
                Some(Cell {
                    rect,
                    turned: frame.turned,
                    flip,
                })
            };
            frame.cells.iter().copied().map(cell).collect()
        };
        if side.pages.len() > cells.len() {
            return Err(PdfError::Failed(
                "more pages than the side has places".into(),
            ));
        }
        Ok(cells)
    }

    /// Starts a side of a sheet.
    pub fn begin_side(&mut self) -> Result<(), PdfError> {
        self.start_page()
    }

    /// Ends the side that was started: it goes to the spooler.
    pub fn end_side(&mut self) -> Result<(), PdfError> {
        self.end_page()
    }

    fn flags(&self) -> i32 {
        let on = |set: bool, flag| if set { flag } else { 0 };
        FPDF_PRINTING
            | on(self.settings.annotations, FPDF_ANNOT)
            | on(self.settings.grey, FPDF_GRAYSCALE)
    }

    /// Draws one page of the started side. `handle` is the `FPDF_PAGE`, `width` / `height` its
    /// size in points, `cell` one of [`Self::cells`].
    ///
    /// # Safety
    /// `handle` must be a valid `FPDF_PAGE` of the library `render` belongs to, on its worker.
    pub unsafe fn draw_page(
        &mut self,
        handle: *mut c_void,
        width: f32,
        height: f32,
        cell: Option<Cell>,
    ) -> Result<(), PdfError> {
        // SAFETY: the caller's promise.
        unsafe {
            match cell {
                None => self.draw_alone(handle, width, height),
                Some(cell) => self.draw_in_cell(handle, width, height, cell),
            }
        }
    }

    /// The one page of a side, placed on the paper.
    ///
    /// # Safety
    /// As [`Self::draw_page`].
    unsafe fn draw_alone(
        &mut self,
        handle: *mut c_void,
        width: f32,
        height: f32,
    ) -> Result<(), PdfError> {
        let place = place_page(
            width,
            height,
            &self.paper,
            self.settings.scaling,
            self.settings.auto_rotate,
        );
        let flags = self.flags();
        // The origin is moved to the corner of the page and PDFium draws at 0, 0: a page with an
        // image mask goes through a bitmap as large as the page, and with a start position PDFium
        // draws that far inside the bitmap, so the right and the bottom part were cut off (#257).
        self.set_origin(place.x, place.y)?;
        // SAFETY: `hdc` is valid and a page is started; `handle` is valid (the caller's promise).
        unsafe {
            (self.render)(
                self.hdc,
                handle,
                0,
                0,
                place.w,
                place.h,
                i32::from(place.rotated),
                flags,
            );
        }
        self.set_origin(0, 0)
    }

    /// A page fitted into its cell and clipped to it, with the border of a grid around it.
    ///
    /// # Safety
    /// As [`Self::draw_page`].
    unsafe fn draw_in_cell(
        &mut self,
        handle: *mut c_void,
        width: f32,
        height: f32,
        cell: Cell,
    ) -> Result<(), PdfError> {
        let sheet = layout::Sheet::of_paper(&self.paper);
        let (read, page_turned) =
            layout::place((width, height), cell.rect, self.settings.auto_rotate);
        let (dpi_x, dpi_y) = (self.paper.dpi_x as f32, self.paper.dpi_y as f32);
        let pixels = |rect: Rect| {
            let to = layout::to_device(rect, &sheet, cell.turned, cell.flip);
            let x = |v: f32| (v * dpi_x / 72.0).round() as i32;
            let y = |v: f32| (v * dpi_y / 72.0).round() as i32;
            GdiRect {
                left: x(to.x),
                top: y(to.y),
                right: x(to.x + to.w).max(x(to.x) + 1),
                bottom: y(to.y + to.h).max(y(to.y) + 1),
            }
        };
        let (place, clip) = (pixels(read), pixels(cell.rect));
        let rotate = layout::rotation(cell.turned, page_turned, cell.flip);
        let flags = self.flags();
        // As in `draw_alone`: the origin at the corner of the page (#257).
        self.set_origin(place.left, place.top)?;
        // No `SaveDC` / `RestoreDC` around the page: `FPDF_RenderPage` restores one state more
        // than it saves, which would take ours away. Clip and origin are reset by hand instead.
        // SAFETY: `hdc` is valid and a page is started. The clip is given relative to the origin.
        let clipped = unsafe {
            IntersectClipRect(
                self.hdc,
                clip.left - place.left,
                clip.top - place.top,
                clip.right - place.left,
                clip.bottom - place.top,
            )
        };
        if clipped != 0 {
            // SAFETY: `hdc` is valid; `handle` is valid (the caller's promise).
            unsafe {
                (self.render)(
                    self.hdc,
                    handle,
                    0,
                    0,
                    place.right - place.left,
                    place.bottom - place.top,
                    rotate,
                    flags,
                );
            }
        }
        // SAFETY: `hdc` is valid; a null region takes the clipping away.
        let unclipped = unsafe { SelectClipRgn(self.hdc, std::ptr::null_mut()) };
        self.set_origin(0, 0)?;
        if clipped == 0 || unclipped == 0 {
            return Err(PdfError::Failed("the page could not be clipped".into()));
        }
        if matches!(
            self.settings.sheet.layout,
            Layout::Grid { border: true, .. }
        ) {
            self.border(&place)?;
        }
        Ok(())
    }

    /// A thin black line along the inside of `rect` (device pixels). Filled rectangles with a
    /// stock brush: nothing is selected into the device context.
    fn border(&mut self, rect: &GdiRect) -> Result<(), PdfError> {
        let wide = |dpi: i32| ((BORDER * dpi as f32 / 72.0).round() as i32).max(1);
        let (x, y) = (wide(self.paper.dpi_x), wide(self.paper.dpi_y));
        let GdiRect {
            left,
            top,
            right,
            bottom,
        } = *rect;
        let lines = [
            (left, top, right, top + y),
            (left, bottom - y, right, bottom),
            (left, top, left + x, bottom),
            (right - x, top, right, bottom),
        ];
        for (left, top, right, bottom) in lines {
            let line = GdiRect {
                left,
                top,
                right,
                bottom,
            };
            // SAFETY: `hdc` is valid, `line` lives for the call, a stock brush is never deleted.
            if unsafe { FillRect(self.hdc, &line, GetStockObject(BLACK_BRUSH)) } == 0 {
                return Err(PdfError::Failed("the border could not be drawn".into()));
            }
        }
        Ok(())
    }

    /// Moves the origin of the device context (device pixels from the corner of the printable area).
    fn set_origin(&mut self, x: i32, y: i32) -> Result<(), PdfError> {
        // SAFETY: `hdc` is valid; the previous origin is not asked for (null).
        if unsafe { SetViewportOrgEx(self.hdc, x, y, std::ptr::null_mut()) } == 0 {
            return Err(PdfError::Failed("the page could not be placed".into()));
        }
        Ok(())
    }

    /// Ends the document normally: the spooler prints it.
    pub fn finish(mut self) -> Result<(), PdfError> {
        self.open = false;
        // SAFETY: `hdc` is valid and has an open document.
        if unsafe { EndDoc(self.hdc) } <= 0 {
            return Err(PdfError::Failed(
                "the print job could not be completed".into(),
            ));
        }
        Ok(())
    }
}

impl Drop for PrintSession {
    /// A session that was not finished is cancelled: nothing stays in the print queue.
    fn drop(&mut self) {
        // SAFETY: `hdc` is valid and owned by this session; it is not used afterwards.
        unsafe {
            if self.open {
                AbortDoc(self.hdc);
            }
            DeleteDC(self.hdc);
        }
    }
}

/// Resolves `FPDF_RenderPage` in the loaded `pdfium.dll`.
pub fn render_page_fn() -> Option<RenderPageFn> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetModuleHandleW(name: *const u16) -> Handle;
        fn GetProcAddress(module: Handle, name: *const u8) -> *mut c_void;
    }
    let dll = wide("pdfium.dll");
    // SAFETY: the library is loaded by `PdfiumBackend::load` before any job runs; the exported
    // function has the signature of `RenderPageFn`.
    unsafe {
        let module = GetModuleHandleW(dll.as_ptr());
        if module.is_null() {
            return None;
        }
        let f = GetProcAddress(module, c"FPDF_RenderPage".as_ptr().cast());
        if f.is_null() {
            return None;
        }
        Some(std::mem::transmute::<*mut c_void, RenderPageFn>(f))
    }
}
