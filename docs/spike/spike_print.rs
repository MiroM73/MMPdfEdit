//! Spike #1, point 5: vector rendering of a PDF page to a GDI device context (printer path).
//! A memory DC stands in for the printer DC. Run: `cargo run --release --example spike_print`
use pdfium_render::prelude::*;
use std::ffi::c_void;

#[link(name = "gdi32")]
unsafe extern "system" {
    fn CreateCompatibleDC(hdc: *mut c_void) -> *mut c_void;
    fn CreateCompatibleBitmap(hdc: *mut c_void, w: i32, h: i32) -> *mut c_void;
    fn SelectObject(hdc: *mut c_void, o: *mut c_void) -> *mut c_void;
    fn GetStockObject(i: i32) -> *mut c_void;
    fn Rectangle(hdc: *mut c_void, l: i32, t: i32, r: i32, b: i32) -> i32;
    fn GetPixel(hdc: *mut c_void, x: i32, y: i32) -> u32;
    fn DeleteDC(hdc: *mut c_void) -> i32;
}
#[link(name = "user32")]
unsafe extern "system" {
    fn GetDC(hwnd: *mut c_void) -> *mut c_void;
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleW(name: *const u16) -> *mut c_void;
    fn GetProcAddress(m: *mut c_void, name: *const u8) -> *mut c_void;
}

type RenderPage = unsafe extern "C" fn(*mut c_void, *mut c_void, i32, i32, i32, i32, i32, i32);

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let pdfium = Pdfium::new(Pdfium::bind_to_library("target/spike/pdfium.dll")?);
    let doc = pdfium.load_pdf_from_file("target/spike/font_out.pdf", None)?;
    let page = doc.pages().get(0)?;
    let (w, h) = (1240, 1754); // A4 at 150 dpi
    // SAFETY: plain GDI calls on handles created here; pdfium.dll is loaded by `Pdfium::new`.
    unsafe {
        let screen = GetDC(std::ptr::null_mut());
        let dc = CreateCompatibleDC(screen);
        let bmp = CreateCompatibleBitmap(screen, w, h);
        SelectObject(dc, bmp);
        SelectObject(dc, GetStockObject(0 /* WHITE_BRUSH */));
        Rectangle(dc, -1, -1, w + 1, h + 1);
        SelectObject(dc, GetStockObject(4 /* BLACK_BRUSH */));
        Rectangle(dc, 10, 10, 30, 30);
        println!("sanity pixel: {:08X}", GetPixel(dc, 20, 20));
        SelectObject(dc, GetStockObject(0));
        Rectangle(dc, -1, -1, w + 1, h + 1);
        let name: Vec<u16> = "pdfium.dll\0".encode_utf16().collect();
        let module = GetModuleHandleW(name.as_ptr());
        let f = GetProcAddress(module, c"FPDF_RenderPage".as_ptr() as *const u8);
        println!("FPDF_RenderPage exported: {}", !f.is_null());
        let render: RenderPage = std::mem::transmute(f);
        for flags in [0, 1, 0x800, 0x801] {
            SelectObject(dc, GetStockObject(0));
            Rectangle(dc, -1, -1, w + 1, h + 1);
            render(dc, page.page_handle() as *mut c_void, 0, 0, w, h, 0, flags);
            let mut dark = 0;
            for y in (0..h).step_by(2) {
                for x in (0..w).step_by(2) {
                    if GetPixel(dc, x, y) != 0x00FF_FFFF {
                        dark += 1;
                    }
                }
            }
            println!("flags {flags:#x}: non-white sampled pixels: {dark}");
        }
        DeleteDC(dc);
    }
    Ok(())
}
