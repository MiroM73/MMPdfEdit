# Architecture

How the program works inside. One `##` section per feature; update the section with every
change of the feature. Never read this file whole – grep the heading (see `CLAUDE.md`).

[← Back to README](../README.md)

## UI basics

`main.rs` loads the settings, sets the language and starts eframe. `app::App::ui` is the frame
loop: menu panel, status panel, central panel, then the windows (About), then a delayed write of
changed settings. The program repaints only on input or when a timer is pending
(`request_repaint_after`), so an idle window costs no CPU.

## Renderer and refresh frames

OpenGL (glow) is the default; when it cannot start (also a panic before the app exists) the
program starts again with wgpu, restricted to DX12 on Windows when a hardware DX12 adapter exists
(less memory). `MMPDFEDIT_RENDERER=wgpu` forces wgpu.
Why: with wgpu the AMD driver kept one CPU core busy while idle (RusTrace issue #6).

## Localization and settings

`i18n.rs`: language files `key = value`, built-in (embedded) + external (`lang\` next to the exe,
`%APPDATA%\MMPdfEdit\lang`) overriding key by key; fallback to English, then to the key.
`config.rs`: `Config` with `#[serde(default)]`, written through a temporary file (atomic rename).
The app marks `cfg_dirty` and `save_config` writes at most every 2 s and on exit.

## Tests

`cargo test`: `i18n` (file format, completeness of the built-in languages, language resolution),
`config` (defaults of a partial file), `icon` (pixels and `.ico` layout).

## PDF engine spike (issue #1)

Sources: `docs/spike/`. PDFium binaries: bblanchon/pdfium-binaries (`pdfium.dll`, x64), `pdfium-render` 0.9.7.

1. **Big file:** 126 MB, 467 pages: open 3.6 ms (lazy), first page at 1200 px wide 123 ms.
2. **Slovak diacritics in FreeText:** the appearance stream PDFium generates is wrong for ť ľ ň ĺ ŕ ď.
   Fix proven: build the `/AP` stream ourselves with `lopdf` and embed the chosen TrueType font as
   Type0 / CIDFontType2 (Identity-H, `CIDToGIDMap` Identity, `W` widths, `ToUnicode`; glyph ids and
   widths via `ttf-parser`). Checked by the owner in PDF-XChange Editor: correct text, still
   editable. Any installed font can be used (the user picks it, it is remembered). Real code: subset
   the font, honour the `fsType` embedding flag.
3. **Incremental save:** `pdfium-render` hard-codes save flags 0 and `handle()` is `pub(crate)`.
   Working route: a vendored patch exposing `handle()` / `bindings` and a raw
   `FPDF_SaveAsCopy(doc, writer, FPDF_INCREMENTAL)` with a `FPDF_FILEWRITE` callback – the original
   bytes stay as a prefix, annotations survive. Saving over the open file: temp file, replace, reload.
4. **Pages:** delete (`PdfPage::delete`) and import (`copy_pages_from_document`) work.
5. **Printing:** `FPDF_RenderPage` (HDC) is not compiled in `pdfium-render` (`cfg(doc)` only). Call it
   straight from `pdfium.dll` (`GetProcAddress`), flags `FPDF_PRINTING | FPDF_ANNOT`: works into a GDI
   DC (tested with a memory DC, no physical printer). With `FPDF_PRINTING` only annotations with the
   **Print flag (`/F 4`)** are drawn – set it when creating annotations.
6. **Encryption:** `lopdf` 0.48 writes AES-256 (`EncryptionVersion::V5`); PDFium opens the result
   with the user and the owner password and returns `PasswordError` without / with a wrong one.
   PDFium's own save keeps `/Encrypt` (no `FPDF_REMOVE_SECURITY` in `pdfium-render`), so set / change /
   remove password go through `lopdf` (`decrypt`, `encrypt`, `save`). The file key needs OS random bytes.
7. **Threading:** `pdfium-render` has the `thread_safe` feature on by default; all calls still go
   through the single backend worker.

Consequence: keep a small vendored / patched `pdfium-render` (or an own FFI layer for save flags,
HDC printing and page handles).

## Architecture skeleton (issue #2)

- **PDF engine** (`src/pdf/`): `PdfBackend` is a blocking trait (`open`, `render`, `close`; text, outline,
  annotations, save and page operations are added by their issues). `PdfiumBackend` implements it with
  `pdfium-render` 0.9 (`default-features = false`, features `pdfium_latest` + `thread_safe`; no `image` crate,
  pixels leave as raw RGBA). `pdfium.dll` is loaded at run time from next to the exe, then the current
  directory, in debug builds also `target/spike`. The `Pdfium` handle is leaked once so documents are
  `'static`. A missing library is not fatal: the status bar says so and every job fails with the error.
- **Threading** (`pdf/service.rs`): `PdfService::start(make, wake)` spawns the `pdf-worker` thread, which
  creates the backend itself (it need not be `Send`) and owns all documents. The UI sends `Request`s
  (`open`, `render`, `close`) and polls `Response`s once per frame (`App::poll_pdf`); `wake` repaints the
  UI after answers were queued. The worker collects the queue, runs the most urgent job (`Priority`
  High / Normal / Low, FIFO inside one level) and skips render jobs whose `CancelToken` was cancelled.
  A panic inside the engine becomes an error answer for that job instead of killing the thread.
  Tests use `pdf/mock.rs` (no DLL); `pdfium.rs` has one real-engine test that skips itself without the DLL.
- **Commands** (`src/commands.rs`): `COMMANDS` is the single list (id, label key, icon, ribbon tab + group,
  menu, shortcut, enabled predicate, `Action`). The File and Help menus and the keyboard shortcuts are
  generated from it (`app/engine.rs`); the ribbon and the shortcuts window will be generated from it in #5.
  Handlers are not stored in the table: `App::run_action` executes the `Action`. Tests: unique ids and
  shortcuts, every key exists in the built-in languages.
- **Tools** (`src/tools.rs`): `Tool` receives `PointerEvent`s in page coordinates (points, origin top left)
  and may paint an overlay; Hand and Select Text are stubs. **Panes** (`src/panes.rs`): `SidePane` with a
  `PaneContext`; Bookmarks, Thumbnails and Comments are placeholders. Both are used from #3 / #6 on.
- **Undo / redo** (`src/undo.rs`): documents live on the worker, so the stack (UI side) holds plain data, not
  closures; each undo / redo is a job. Small edits store the inverse operation, edits that cannot be
  inverted (page delete / insert / reorder) store a snapshot of the saved document. The stack has a
  **byte budget** (`Config::undo_budget_mb`, default 256 MB): the oldest entries are dropped first, the
  newest is always kept. The entry enum arrives with the first edits (#12).
- Not yet: region / tile rendering (`render` returns a whole page of an exact size, #3), the ribbon and the
  shortcuts window generated from the registry (#5), `pdfium-render` patch (incremental save, HDC printing – #14, #10), see the spike section.

## Document view (issue #3)

- **Opening:** File → Open (Ctrl+O, `rfd` dialog on the UI thread), drop a `.pdf` on the window, or
  `mmpdfedit file.pdf`. `App::open_file` sends `Request::Open`; the document appears when
  `Response::Opened` arrives (`app/document.rs`). Errors go to the status bar (password needed – #9, not a
  PDF, other). One document at a time until the tabs (#4): `App::doc: Option<DocView>`.
- **Tiles:** the engine renders `RenderSpec { doc, page, width, height, tile }` = a tile (512 x 512 physical
  px) of the page as it looks at that size. `pdfium.rs` makes a bitmap the size of the tile and positions
  the page with `set_origin(-x, -y)` – PDFium clips the rest, so a huge page costs only its visible
  tiles (a unit test compares a tile with the same region of the whole page).
- **Layout** (`src/view.rs`, pure + tested): 100 % = 96 dpi; `ZoomMode` Fit Page / Fit Width / percent
  (10-800 %); fit modes use the largest page in continuous mode so the zoom does not jump; `Layout` puts
  the pages (continuous: all, centred, 10 px gap; single: only the current one) in content coordinates and
  answers "which pages / tiles are visible"; page sizes are rounded to whole physical pixels so tiles
  meet exactly.
- **Viewer** (`app/viewer.rs`): an `egui::ScrollArea::show_viewport`; per frame it asks for the tiles that
  touch the viewport (High) and half a viewport around it (Normal), draws the cached ones, and **cancels**
  the pending requests that are no longer wanted. Zoom changes keep the middle of the view; tiles of
  another zoom are dropped. Ctrl + mouse wheel / pinch zoom the document (`zoom_delta`), View menu has
  Zoom In / Out, Actual Size (Ctrl+1), Fit Page (Ctrl+2), Fit Width (Ctrl+3), Single / Continuous, page
  navigation (PageUp / PageDown, Ctrl+Home / Ctrl+End). The settings (`view_continuous`, `zoom_mode`,
  `zoom_percent`) are remembered in the config; the status bar shows the page and the zoom.
- **Memory:** rendered tiles are textures in a `TileCache` (`src/tilecache.rs`, LRU, byte budget
  `Config::tile_cache_mb`, default 128 MB). Measured on a 126 MB / 467-page scan (release build): opens in
  well under a second; paging through 300 pages ends at ~420 MB working set / ~690 MB private bytes (an
  empty window is ~240 / ~290 MB). PDFium itself caches per document: alone it grows ~0.5 MB per page
  touched and **plateaus at ~265 MB** for this file (all pages touched), and is freed when the document is
  closed (measured without the UI). So the memory is bounded by the tile cache plus the document size.
- **Current page:** continuous mode uses the topmost page of which at least half of `min(page height, view
  height)` is visible (`Layout::most_visible`); after a jump to a page that page stays current until the
  user scrolls away from the offset the jump ended at (`DocView::sticky`), so PageUp / PageDown / First /
  Last behave even for pages shorter than the view and at the end of the document. Pages and tiles start
  on whole physical pixels (sharp text, no seams).
- **Not yet:** placeholders while a tile renders (#24), keyboard scrolling (#25), the PDFium cache (#26),
  facing / split / rotated views.
