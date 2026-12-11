# Scan into a PDF (WIA)

Convert > Scan: choose scanner, resolution, colour mode, scan one or several pages into a new document
or append to the open one. Win32 WIA behind a `Scanner` trait. Open question: which scanners the owner
uses (WIA / TWAIN).

Review additions: WIA is COM – use the `windows` crate (exception recorded in `CLAUDE.md`).

## Spike result (real hardware, 2026-12-11: Canon MG6150 over WSD, WIA 2.0)

Answers the open question: **WIA only** (the scanner is a WSD device, listed by `IWiaDevMgr2`); no TWAIN.
`examples/wia_spike.rs` (throwaway, not kept in the repository) proved the whole chain: STA thread, `CoCreateInstance(WiaDevMgr2)`,
`EnumDeviceInfo` (`WIA_DIP_DEV_ID` / `WIA_DIP_DEV_NAME`), `CreateDevice`, `EnumChildItems(None)`, a custom
`IWiaTransferCallback` (`windows_core::implement`; needs `windows-core = "0.62"` in `Cargo.toml` because the macro names the
crate), `IWiaTransfer::Download`, stream from `CreateStreamOnHGlobal`.

What the device really does (the design must follow it, not the WIA documentation):
- Children of the root: a **flatbed** item (`WIA_CATEGORY_FLATBED`) and a second item of another category (ignore it).
  `WIA_DPS_DOCUMENT_HANDLING_CAPABILITIES = 0x8002` = flatbed only, **no feeder**. Look the feeder up generically,
  but build the "next page?" loop first.
- `GetPropertyAttributes` gives `WIA_IPS_XRES` = list `[count=3, nominal=150, 150, 300, 600]` and `WIA_IPA_DATATYPE` =
  list `[1, 3, 3]`: **only 150 / 300 / 600 dpi and only colour (3)**. Writing 100 dpi (or datatype 2 / 0) fails with
  `0x80070057`. So the dialog offers the dpi list the device reports, and **grey / black-and-white are made by the
  program** from the colour scan – always (one path, whatever the device lists).
- The default transfer format is a complete BMP **file** (`BM`, 54-byte header, 24-bit BGR, rows padded to 4 bytes,
  positive `biHeight` = bottom-up, `biXPelsPerMeter` 5906 = 150 dpi, `biSizeImage` 0, 1275 x 1752 px for A4 at 150 dpi).
  The pixels only come out right when the bottom-up order is honoured (checked by viewing the result; the test sheet
  lies on the glass rotated by 180 degrees, that is the sheet, not the driver).
- Children: `WIA_CATEGORY_FLATBED` and `WIA_CATEGORY_AUTO` (ignored); caps `0x8002` = `AUTO_SOURCE` (0x8000) + `FLAT` (2),
  no `FEED` (1). Pick the item by category: flatbed first, then feeder.
- **Cancel:** returning `Error::from_hresult(HRESULT(1))` (`S_FALSE`) from `TransferCallback` stops the scan (3.8 s of
  a 10 s scan) and `Download` returns **`Ok`** – the caller must remember that it asked to cancel and discard the data.
  The next `Download` on the same item in the same process worked at once (three scans in a row, no wait).
- `windows::core::PROPVARIANT` has a `Drop` (`PropVariantClear`): no manual clearing; check `vt` before reading a union field.
- Progress arrives as `WIA_TRANSFER_MSG_STATUS` (percent), then `END_OF_STREAM`, `END_OF_TRANSFER`.

## Implementation plan

1. **Pure** `scan.rs`: `ScanDevice { id, name }`, `ScanCaps { dpis: Vec<u32>, colour_only: bool, feeder: bool }`,
   `ColorMode { Colour, Grey, BlackWhite }`, `ScanSettings { dpi, mode }`, `trait Scanner { devices(), caps(id),
   scan(id, settings, &mut dyn FnMut(u32 /*percent*/) -> bool /*continue*/) -> Result<ScanImage, String> }`,
   `ScanImage { width, height, dpi_x, dpi_y, rgb: Vec<u8> }`. `bmp::decode(&[u8]) -> ScanImage` (24-bit, 8-bit palette,
   1-bit, bottom-up and top-down, with / without the file header, row padding, dpi from the header, refuses
   nonsense sizes) – unit-tested with built-in byte arrays. `to_grey`, `to_black_white` (Otsu threshold) – tested.
2. **`scan_wia.rs`** (`cfg(windows)`): the one place with COM. A thread of its own that joins an STA, `devices()`,
   `caps()`, `scan()` (sets dpi + datatype only when the device lists them, reads the dpi **back**, cancels by returning
   `S_FALSE` from the callback). Other platforms: no backend, the command is disabled (CI runs clippy on Linux).
3. **Image to page** `pdf/edit/imagepage.rs`: `ImportSet::from_scan(&ScanImage, mode)` – page `w/dpi*72` x `h/dpi*72`
   points, image XObject: colour / grey as `DCTDecode` (`jpeg-encoder`, quality setting), black-and-white as 1-bit
   `FlateDecode` (`flate2`, `/ImageMask`-free `DeviceGray`, 1 bpc). Tested through the insert path and rendered with PDFium.
4. **Where it goes**: *append to the open document* = the existing insert path (`EditSession::insert_set`, undo and
   save for free); *new document* = documents are always file-backed (`DocView::new(path)`), so build the PDF with `lopdf`,
   ask *Save as* (default `Scan <date> <time>.pdf`, folder of the last scan), write atomically, open it as a tab.
5. **Window** `app/dialogs/scan.rs` (`ToolWindow`, state in `Config`): scanner list (refresh), dpi, colour mode, JPEG
   quality, target (new / append at the end / after the current page), **Scan** → progress + cancel → thumbnail of the
   page in a list → **Scan next page** / **Done** / remove last. Only the result of *Done* touches the document.
   `Config`: last scanner id, dpi, mode, quality, target (`#[serde(default)]`). `t!` keys in `en` + `sk`.
   Command `convert.scan` (Convert tab, group `group.scan`, enabled when a backend exists), no keyboard shortcut.
6. **Checks**: unit tests of 1, 3 and docs; run the real scanner in the window (colour, grey, black-and-white, two
   pages, append, cancel half-way); Linux clippy; history line, architecture section "Scanning (issue #17)",
   `Closes #17`.

## As built (2026-12-11)

Done as planned, with these differences: no `feeder` in `ScanCaps` and no ADF (the device has none; follow-up issue);
`scan()` takes an `Arc<ScanControl>` (percent + cancel flag) instead of a progress closure; the page builder is
`pdf/edit/scanpage.rs` (`ImportSet::from_scans` / `into_pdf`, not `imagepage.rs`); a new document is built and written
on a thread of its own and opened as a tab, the pages stay in the window when the file dialog is cancelled or the
write fails. The spike (`examples/wia_spike.rs`) was not kept.
