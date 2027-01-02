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

## System dialogs (issue #151)

The file and message dialogs of `rfd` run their own message loop on the UI thread, so they are called while
winit is inside the program's event handler. winit 0.30.13 cannot serve a `WM_PAINT` that arrives then
(`platform_impl/windows/event_loop.rs`, `WM_PAINT`: while `should_buffer()` it sends no `RedrawRequested` and
calls `RedrawWindow(RDW_INTERNALPAINT)` again), so the next `WM_PAINT` follows at once and one core stays busy
until the dialog closes. It starts when the window is restored or resized while a dialog is open (the dialogs
have no parent window, so the main window stays usable).

Every dialog is shown through `src/modal.rs` (`pick_file`, `pick_files`, `pick_folder`, `save_file`,
`message`; `clippy.toml` refuses the direct calls of `rfd`). On Windows it subclasses the visible windows of
the UI thread (main window and native tool windows) for the time of the dialog: `WM_PAINT` is validated and
answered there, everything else is passed on; afterwards the windows are invalidated and painted again. The
dialog stays synchronous, so the code around it did not change. Measured with an *Open* dialog and with the OCR
save dialog after minimize + restore: about 4.9 s of CPU in 5 s before, 0 ms after. Check again when winit is
updated. Another kind of modal loop started inside a frame needs the same wrapper.

## Localization and settings

`i18n.rs`: language files `key = value`, built-in (embedded) + external (`lang\` next to the exe,
`lang` in the settings folder, `%APPDATA%\MMPdfEdit\lang` or that of a portable copy) overriding key by key; fallback to English, then to the key.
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
3. **Incremental save:** a raw `FPDF_SaveAsCopy(doc, writer, FPDF_INCREMENTAL)` through a patched
   `pdfium-render` works, but is **not the chosen route** (2026-12-07, planning of #12): PDFium cannot put
   our font into a FreeText appearance (`FPDFAnnot_AppendObject` takes ink and stamp only, `FPDFAnnot_SetAP`
   a bare content string). Instead lopdf's `IncrementalDocument` writes the update on the original bytes
   and PDFium reads *original + update* through a reader (`docs/spike/spike_incremental.rs`; details and
   measurements in `docs/issues/11-typewriter.md`).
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
- **Since #27** PDFium runs in helper processes and every document has a worker of its own, see *PDFium in helper
  processes*; what follows describes one worker.
- **Threading** (`pdf/service.rs`): `PdfService::start(make, wake)` spawns the `pdf-worker` thread, which
  creates the backend itself (it need not be `Send`) and owns all documents. The UI sends `Request`s
  (`open`, `render`, `close`) and polls `Response`s once per frame (`App::poll_pdf`); `wake` repaints the
  UI after answers were queued. The worker collects the queue, runs the most urgent job (`Priority`
  High / Normal / Low / Background, FIFO inside one level) and skips jobs whose `CancelToken` was cancelled.
  A panic inside the engine becomes an error answer for that job instead of killing the thread.
- **File check before an open** (#58): opening a file on a server that does not answer takes ~20 s, and the
  single worker would serve no other document meanwhile. App turns on `PdfService::check_before_open(
  Path::try_exists)`: `open` reserves the `DocId` at once (the tab's `opening` keeps its meaning), a
  `pdf-open-check` thread runs the check and then queues the `Open` job – or, for `Ok(false)` (missing, or the
  drive / share does not answer; Windows cannot tell them apart), a `Request::Unreachable`, which the worker
  answers with `Opened { Err(PdfError::Unreachable) }` without asking the engine. The worker stays the only
  sender of answers, so `PdfService::recv` (the `--print` loop) still ends when the worker is gone. An `Err` of the check (e.g. no access) still goes to the
  engine, which tells the reason. Ordering: the ids still being checked are in `PdfService::checking`
  (`Arc<Mutex<HashSet>>`); the check thread sends only when it can remove its id, `close` of such an id just
  removes it and sends nothing, and both send while holding the lock – so a `Close` (High, like `Open`) never
  reaches the worker before the `Open` / `Unreachable` of its document (Find in a folder closes the current file when it is
  stopped). Tests and
  `--print` do not turn the check on. Left open: a share that goes down between the check and the open.
  Tests use `pdf/mock.rs` (no DLL); `pdfium.rs` has one real-engine test that skips itself without the DLL.
- **Commands** (`src/commands/`): `COMMANDS` is the single list, joined from the files of the folder (its order is behaviour, a test keeps it) (id, label key, icon, ribbon tab + group,
  shortcut, enabled predicate, `Action`). The ribbon (`app/ribbon.rs`, #5) and the keyboard
  shortcuts (`app/engine.rs`) are generated from it (the menu bar was removed); the shortcuts window
  will be generated from it later.
  Handlers are not stored in the table: `App::run_action` executes the `Action`. Tests: unique ids and
  shortcuts, every key exists in the built-in languages. Each command has a `scope` (#43): `Global` shortcuts
  always work, `Viewer` ones (keys a text field uses itself: PageUp / PageDown, Ctrl+Home / End; set with
  `.viewer()` on the table row) are skipped without being consumed while `ctx.text_edit_focused()`. The test
  `text_field_shortcuts_are_viewer_scoped` (`text_field_uses`) fails when a new command takes such a key as `Global`.
- **Tools** (`src/tools.rs` the trait, `src/tools/` each tool, routed since #32): the active `Tool` (`Config::tool`, kept in `App::tools`, an
  unknown id = Hand) says whether a drag scrolls the pages (`drag_scrolls`: the canvas then only senses hover
  and the tool gets no events), its cursor, whether it works with the text (`uses_text`: page text is fetched
  and Ctrl+C copies the selection), its right-click menu (`menu_at` / `menu`) and an overlay. `app/canvas.rs`
  turns the egui pointer into `PointerEvent`s in page coordinates (points, origin top left): `Press`, then one
  of `DoubleClick` / `Click` / `Drag`, each with the Shift state; a drag is measured on the page in view nearest
  to the pointer (also in the gap between pages), and a drag at the edge of the view scrolls the pages
  (`scroll_at_edge`). A right click that hits nothing of the tool opens the **page menu** (#88, `PAGE_MENU` in
  `canvas.rs`): tools, Copy, Select All / Page, First / Previous / Next / Last Page, Print, Find – every entry is a
  command of the registry (label, shortcut, enabled / checked state), returned as `ToolAction::Command`. A click on a
  comment that is not known yet opens the page menu first (the list is asked for), the comment menu the next time.
  A menu entry the application has to carry out is returned as a `ToolAction`. The
  tool changes the document through `ToolContext` (page texts, `Selection`, caret). The selection belongs to the
  `DocView` and is painted by `search::text_layer` whatever the tool. A new tool is a `Tool` in
  `tools::all` plus a command; the viewer does not change. **Panes** (`src/panes/`): `SidePane` with a
  `PaneContext`; Thumbnails and Bookmarks are real since #6 (see "Side panes"), Comments is a placeholder (#13).
- **Undo / redo** (`src/undo.rs`): documents live on the worker, so the stack (UI side) holds plain data, not
  closures; each undo / redo is a job. Small edits store the inverse operation, edits that cannot be
  inverted (page delete / insert / reorder) store a snapshot of the saved document. The stack has a
  **byte budget** (`Config::undo_budget_mb`, default 256 MB): the oldest entries are dropped first, the
  newest is always kept. The entry enum arrives with the first edits (#12).
- Not yet: the shortcuts window generated from the registry; editing and saving (#12, #14, see point 3 of
  the spike section). (Tile rendering came with #3, the ribbon with #5.)

## PDFium in helper processes (issue #27)

- **Why:** a crash of native code cannot be caught in its process and a hang cannot be ended. PDFium runs in
  `mmpdfedit --pdf-engine` (hidden option, first thing in `main`; no settings, no log, no window), **one process per open
  document**. One costs about 3 MB of private memory; what PDFium caches belongs to the document in any case and goes
  when the tab is closed.
- **Layers:** `PdfBackend` (what a worker calls) <- `backend.rs` `Backend<E>` (files, passwords, **edit sessions**, plain Rust,
  in the program) <- `engine.rs` `RawEngine` (what only PDFium can do, plain data) <- `pdfium.rs` `LocalEngine` (calls
  PDFium in this process) or `remote/` `RemoteEngine` (asks a helper, which runs a `LocalEngine`). The tests of the engine
  use `PdfiumBackend` = `Backend<LocalEngine>`. **Unsaved changes survive a crash** because the session is above the
  boundary: the next job starts a process and loads the document again from its `Origin` (file, or base + update).
- **A change** is loaded next to the document on screen (`load`), compared with the session (`page_facts`), then
  `show`n or `discard`ed.
- **Protocol** (`remote/wire.rs`): one call, one answer over stdin / stdout, 4 bytes of length + `postcard`. Pixels go the
  same way: measured about 1 ms per MB (a tile is 1 MB), so there is no shared memory with a process that reads hostile
  files. The base of a session goes once: in pieces, or for a file read from the disk (#64) as a duplicated handle.
  The helper says its version first: after an update in place the exe on disk is another one.
- **Workers** (`router.rs`): a *lane* = worker thread + engine + process per document; jobs, priorities and page layouts work
  inside a lane as before. The next lane is started ahead (`spare`), its process is one more in the Task Manager. A lane
  ends when its document is closed or did not open. `Release` after `Close` is answered when the process is gone, so the
  file is free. A job for a document without a lane is answered with `NoSuchTarget`.
- **Crash:** the job fails with `PdfError::Crashed`, the log gets the exit code. The same work on the same page is not tried
  again (`deadly`), after `MAX_CRASHES` processes the document gets no new one until it is opened again. The view writes the
  reason on the page (`DocView::failed_pages`) and does not ask for it again until the page changes.
- **Hang:** `Watch` knows the running call and its process. After `SLOW` (10 s) `PdfService` wakes the window and the tab
  asks (`viewer.rs::slow_engine_bar`); *Stop* ends the process, the job fails with `PdfError::Stopped`. Nothing is ended
  without the user, a complex page may just take long. The command line cannot ask: `cli::ENGINE_LIMIT` (5 minutes per
  job, also for opening a printer). Closing a tab ends a running call at once, only a page on its way to the printer
  gets 10 s so that the job can be cancelled in the spooler. A thread that waits for a file in memory gives up when it is
  cancelled.
- **Printing** has a process per job: a device context cannot move between processes, and a printer driver that
  crashes takes nothing along. The box of a driver appears in the helper (`AllowSetForegroundWindow`).
- **No orphans:** the helper has a thread that only reads calls; when the pipe closes (the program ended in any way)
  it ends the process, also while PDFium hangs.
- **Trying it:** in debug builds `MMPDFEDIT_ENGINE_FAULT=crash@2` / `hang@2` / `panic@2` fails when page 2 is drawn,
  `hang-open@name` never answers the opening of a file with `name` in its name, `hang-text@2` the text of page 2 (#206);
  `MMPDFEDIT_ENGINE=inprocess` (any build) runs PDFium in the program with one worker, as before #27.
- **Tests** (`remote/tests.rs`): real processes; the helper is the test program running the ignored test `helper`. Every wait goes through
  `wait_for`, `answer` or `start_call` / `result_of`, which fail with the name of the wait after 30 s (#228).

## Document view (issue #3)

- **Opening:** File → Open (Ctrl+O, `rfd` dialog on the UI thread), drop a `.pdf` on the window, or
  `mmpdfedit file.pdf`. `App::open_file` sends `Request::Open`; the document appears when
  `Response::Opened` arrives (`app/document.rs`). Errors go to the status bar (not a
  PDF, other). A file that needs a password (`PdfError::Password`, #9) is no error: `DocTab::password` holds a
  `PasswordPrompt` and the tab shows a password form (`viewer.rs::password_form`, hidden characters, Enter or
  *Open* sends it with `start_opening_with`); a failure while a prompt is already there is a wrong password and
  the form says so. The password only travels in `Request::Open`: never stored (settings, session), the typed
  text is taken out of the form when sent. Background tabs just wait with their form. Every document lives in a tab (#4, see below).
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
  the pending requests that are no longer wanted; a tile that still arrives after its request was
  cancelled (already running, or the tab was left) is not cached (#31). Zoom changes keep the middle of the view
  (#180): `view::keep_middle` finds it again by an `Anchor` (page and part of its height) of the last frame, with the
  old and the new size of the view told apart, because a window that changes its size changes a fit zoom. `jump_to` turns
  the rubber band of egui off in the frame of a jump: egui compares the offset with the bounds of the last frame and
  would pull it back when the content has just grown. Tiles of
  another zoom stay in the cache (the LRU evicts them) and **stand in as a placeholder** (#24): while a visible tile
  of the page is missing, `view::placeholders` lists the cached tiles of that page / document / dark mode at other
  zooms of the same shape (furthest zoom first), each is drawn scaled into the same fractions of the page
  (`view::tile_fractions`, texture filter LINEAR) under the new tiles, so a zoom step shows the old picture scaled
  instead of a blank page; the stand-ins are touched while used, so the arriving tiles do not evict them. A page
  that was never rendered has no old tiles; under them lies its **page preview** (#44, `previews.rs`): the whole
  page within 128 x 192 px, same dark mode, or the Thumbnails pane's thumbnail of it when dark pages are off.
  A preview of a page in view would arrive after its tiles, so they are prepared ahead: up to 10 pages on each
  side of the view (nearest first, then the pages in view, at most 48), one request at a time and only while no
  tile is waiting - a tile is held back by one preview at most. They use the thumbnail job (low priority, a
  failure only marks the page), their own pending slot and an 8 MiB cache per document (`DocView::previews`,
  freed with the tiles). A jump further than the prepared pages still shows blank paper until the tiles. Budget: a tile is 512 x 512 x 4 = 1 MiB, so the default 128 MB holds 128 tiles; a view
  needs about 6-20 per zoom at 100 % scaling (more on high-DPI screens, then the old zoom is partly evicted and only
  part of the placeholder survives). Ctrl + mouse wheel / pinch zoom the document (`zoom_delta`), the View tab of the ribbon has
  Zoom In / Out, Actual Size (Ctrl+1), Fit Page (Ctrl+2), Fit Width (Ctrl+3), Single / Continuous, page
  navigation (PageUp / PageDown, Ctrl+Home / Ctrl+End). The settings (`view_continuous`, `zoom_mode`,
  `zoom_percent`) are remembered in the config; the status bar shows the page and the zoom.
- **Memory:** rendered tiles are textures in a `TileCache` (`src/tilecache.rs`, LRU, byte budget
  `Config::tile_cache_mb`, default 128 MB). Measured on a 126 MB / 467-page scan (release build): opens in
  well under a second; paging through 300 pages ends at ~420 MB working set / ~690 MB private bytes (an
  empty window is ~240 / ~290 MB). PDFium itself caches per document: alone it grows ~0.5 MB per page
  touched and **plateaus at ~265 MB** for this file (all pages touched), and is freed when the document is
  closed (measured without the UI). So the memory is bounded by the tile cache plus the document size.
- **PDFium cache trimming (issue #26):** `LocalEngine::trim_caches` (called after every `render` and
  `page_text`, so also during Find) reopens a document when the process private bytes grew by 256 MB
  (`CACHE_LIMIT`) since the document was (re)opened **and** the document touched at least 64 distinct
  pages since then (the counter is process-wide, so a small file must not be blamed for the tile cache).
  Reopening is lazy and takes well under 1 ms. It is skipped while a print job uses the document, and it
  keeps the old document (resetting the baseline, so it does not retry on every page) when the file
  changed on disk (page count / length / mtime differ) or fails to open. **Documents with unsaved changes
  must be skipped** (editing issues #12-#15 have to add that check). Measured with the `#[ignore]`d probe
  `probe_cache_growth` (400-page synthetic scan; `PROBE_LIMIT_MB`): without trimming private bytes grow
  steadily (3 -> 34 MB); with an 8 MB limit they drop back at every reopen (stay at 10-16 MB), the renders
  stay correct. The real 126 MB scan was not at hand; the synthetic file caches only ~0.08 MB per page, so
  the real effect is bigger.
- **Current page:** continuous mode uses the topmost page of which at least half of `min(page height, view
  height)` is visible (`Layout::most_visible`); after a jump to a page that page stays current until the
  user scrolls away from the offset the jump ended at (`DocView::sticky`), so PageUp / PageDown / First /
  Last behave even for pages shorter than the view and at the end of the document. Pages and tiles start
  on whole physical pixels (sharp text, no seams).
- **Not yet:** facing / split / rotated views.

## Document tabs, session, single instance (issue #4)

- **Tabs** (`app/document.rs`, `app/tabs/`): `App::tabs: Vec<DocTab>`; the active one is `WindowState::active` (*Several windows*). A `DocTab` holds the path,
  the zoom of that document, the page to go to, and `doc: Option<DocView>`; without a `doc` the tab is being
  opened (`opening`), waits for its first activation (restored session) or has an `error` (the viewer then
  shows the message and an *Open again* button). The strip: click selects, middle click / x closes, drag
  reorders; the button at the start of the strip (Show Sorted Tabs) lists all tabs alphabetically, with a text box that narrows the list (case-insensitive, Enter picks the first match); with many tabs the strip scrolls (solid scroll bar in its own row) and the active tab is scrolled into view when it is opened, switched or moved. Ctrl+W closes, Ctrl+Tab / Ctrl+Shift+Tab switch (registry commands). Opening a file that is
  already open shows its tab. **No file system call on the UI thread before the worker has read the file** (#57: a
  path on a server that does not answer costs ~20 s): `open_file_at`, the deduplication of Recent Files,
  `restore_session` and the pending hit of Find in a folder compare `DocTab::lexical` (`lexical_key`: `\\?\`
  prefix removed (`\\?\UNC\` → `\\`, `strip_verbatim`, #30), made absolute as text, case-insensitive on Windows)
  via `DocTab::matches`. Only when the worker answers `Opened` with `Ok` or *password needed* – the drive or
  share has just answered – `document_opened` computes `DocTab::canonical` (`path_key`: `canonicalize`, of the
  folder when the file is gone). When another tab already has that key (another name of one file: 8.3 short
  name, mapped drive and its share, link), the new tab is merged into it (`merge_into`: closed, the other one
  activated and moved to the asked page, a pending folder hit retargeted).
  File → Open takes several files; `mmpdfedit a.pdf b.pdf` and dropping several files open all of them.
- **A bad file does not take the others down:** an open error, or an engine error / caught panic while
  rendering (`Rendered { Err }`; cancelled jobs send no answer, so an error is always real) only marks that tab
  (`fail_tab`: its document is closed in the worker, the tab shows the reason). The other tabs go on. A real
  crash or hang of PDFium (native code) ends only the helper process of the document: see *PDFium in helper
  processes*.
- **Memory with many tabs:** a tab that is left frees its textures (`DocTab::release_tiles`); a restored
  session opens **only the active tab**, the others are opened on their first activation.
- **Per-document zoom:** `DocTab::zoom`; `Config::zoom_*` is only the zoom a new document starts with.
- **Recent files:** `Config::recent_files` (newest first, `push_recent`; at most `Config::max_recent_files`, default 15, 0 = none, clamped to 100, #29 - set in Preferences → Documents → Recent files, `trim_recent` cuts the list at once; the field has a serde default of 15, not the `usize` default 0, which would wipe an old list), File → Recent Files. The list (`App::recent_list`, #28) has a filter field like the sorted tab list
  (`text_matches`, shared with `filter_tabs`: case-insensitive, matches the whole path): focused when the list opens,
  Enter opens the first match, the height comes from the whole list so it does not shrink, `recent_filter` is cleared
  when the popup closes. The popup uses `PopupCloseBehavior::CloseOnClickOutside` so a click into the field keeps it open.
  Two options (#45, `recent.rs`, Preferences → Documents → Recent files, both off by default):
  `recent_full_path` shows the path instead of the file name (`recent::label`; the tooltip shows the other
  form; a path over 80 characters keeps its beginning and the whole file name, then the tooltip has the
  whole path), `recent_hide_missing` leaves out files that are gone. They are asked about on background
  threads when the list opens (`recent::ExistCheck`, one thread per drive / share so a dead share holds back
  only its own entries, none started while one still runs; the last answers are kept). Windows reports a file on
  an unreachable server or a missing drive as "not found", so the drive / share itself is asked first
  (`find_gone`): when it does not answer, its entries stay. Only a definite `try_exists() == Ok(false)` hides
  an entry, until then it is shown, and nothing is removed from `Config::recent_files`.
- **Settings folder** (#127): `Config::dir()` is the only place that decides it – `data` next to the exe for a portable copy
  (`src/portable.rs`: `portable.txt`, or `data\config.json`, decided once per process), else `%APPDATA%\MMPdfEdit`; a test forbids
  `config_dir` anywhere else. There is no fallback when the folder cannot be written, only a message. **Export / import** of the
  settings (`src/settings_file.rs`, `app/dialogs/settings_io.rs`): a new `Config` field travels by itself unless it is a window
  (`*_window`, a test checks the name), is listed in `NEVER` (this machine) or in `PATHS` (only with the recent files) – **put a new
  path or device setting into these lists**, and a number used without a check into `sanitize`. The import merges field by field.
- **Session** (`src/session.rs`): `session.json` in the settings folder = tabs (path, page, zoom), the active
  tab and `running`. Written at once when tabs are opened / closed / moved and at most every 2 s for page
  and zoom changes (`App::sync_session`), so a crash loses nothing. Not part of `config.json` (changes with
  every page turn; only the owning instance writes it). `restore_session` does not check the files (#57):
  it starts a `recent::ExistCheck` over the tab paths (`App::session_check`), and
  `close_missing_session_tabs` (every frame while it exists) closes the tabs whose file is definitely gone and
  have no document; a tab still being opened waits for its error first. Tabs on a drive or share that does
  not answer stay (they show the open error when activated).
- **Crash handling:** `running` is set while the program runs and cleared at a normal exit. When it is still
  set at start, the last run ended abnormally: the tabs are restored, but the **active tab is not opened
  automatically** (it shows "ended unexpectedly" and *Open again*), so a document that crashes PDFium cannot
  cause a crash loop.
- **Single instance** (`src/instance.rs`): the first process takes an exclusive lock on `instance.lock`
  (`File::try_lock`, held until the process ends, released by the system also after a crash) and becomes the
  owner; processes started at the same moment (Explorer starts one per selected file) do not get the lock
  and retry handing over for up to 5 s, then run standalone (no listener, no session). The owner listens on `127.0.0.1:<random port>` and writes
  `instance.json` (port, random token, pid) next to the settings. A new process reads it, calls
  `AllowSetForegroundWindow(pid)`, sends the token and the absolute paths and **waits for "ok"**; without
  the answer (no file, stale file, other program on the port, 3 s timeout) it starts its own window, so a
  file is never lost. The running window opens the paths as tabs, un-minimizes and focuses. This runs in
  `App::logic`, not in `App::ui`: eframe calls no `ui` while the window is hidden (minimized), so the files
  would wait until the user restores it (#147). TCP on loopback works between a normal and an elevated
  process (a named pipe would need its own security descriptor) and builds everywhere; the token in the user's own folder keeps other users out. The siblings have no such
  mechanism (the issue text assumed a mutex + pipe), so this is new code. `single_instance` (default on)
  and `restore_session` (default on) are in `Config`; known limitation: if Windows ends the session while
  the window is open and the program does not get a normal exit, the next start shows the "ended unexpectedly"
  notice for the active tab; with `single_instance` off the session is neither
  read nor written (two windows would overwrite each other's file).

## Ribbon and status bar (issue #5)

- **Ribbon** (`app/ribbon.rs`): a top panel under the menu bar and the document tabs. Tab row = all 12
  `commands::Tab`s; the body shows the groups of the selected tab, built from `COMMANDS` (commands with that
  `tab`, grouped by `group` in registry order, large buttons = icon above the label). Disabled commands are
  greyed, state commands (`checked`) are highlighted, the tooltip shows the label and the shortcut. A label takes
  at most two lines (`LABEL_ROWS`, `TextWrapping::max_rows`); `fit_label_width` first widens the button in 4 px steps
  up to 1.5× (`MAX_GROW`) so the label fits, and a label that still does not fit ends in `…` with the full label in
  the tooltip (#142). Every command has an icon (test `every_command_has_an_icon`, #139). A tab
  without commands shows a note (its commands come with their features). Double click on a tab or the arrow
  at the right minimises the ribbon to the tab row (#117, below). `Config::ribbon_tab` / `ribbon_collapsed` are remembered.
  A new feature only adds a row to the registry (with an icon id) and appears in the menu and the ribbon.
  Groups in `commands::SMALL_GROUPS` (View → Zoom, Go To; Comment → Mark Text, Shapes; #137) show 32 × 32 icon buttons
  in two rows, column by column, exactly as high as a large button; the label is only in the tooltip. `button_look`
  is shared by both kinds; `button_info` tells screen readers the label, and *toggle button* only for `checked` commands.
- **Why a command is disabled** (#160): `commands::disabled_reason(command, state)` gives a translation key, shown on a line
  of its own in the tooltip of the ribbon and the quick access toolbar. `commands::copy_file_why` is the one rule for Copy
  File (ribbon, toolbar, tab menu): off with unsaved changes.
- **Icons** (`src/icons.rs`, `assets/icons/`): the Tabler outline set (MIT, `assets/icons/LICENSE.txt`),
  embedded with `include_str!`, rendered by `egui_extras` (resvg, feature `svg`; no raster image decoders).
  The SVGs use `stroke="currentColor"`: it is replaced by white at start and the image is tinted with the
  theme colour, so one set serves the light and the dark theme. `Command::icon` is the id in the table
  `ICONS`; a test checks that every command icon is embedded.
- **Status bar** (`app/statusbar.rs`): messages and warnings on the left; on the right first / previous /
  page number box (type a number + Enter) / "of N" / next / last, then zoom out, a logarithmic slider
  (10-800 %), zoom in and the percentage. Only shown for an open document.
  The controls are laid out first (right to left) and the messages get the width that is left, in a clipped
  child `Ui`, so they can never run under the controls (#59). Texts are `Label::truncate` (egui shows the
  whole text in a tooltip when it was cut). When an info message and the elevation warning do not fit side by
  side, the warning becomes a warning sign in front of the message, with the text in its tooltip. The Cancel
  button of a print job comes before the progress text, so a narrow window cuts the text and not the button.

### Shortcuts, quick access toolbar, minimised ribbon (issue #117)

- **Effective shortcuts** (`src/shortcuts.rs`, pure + tested): `COMMANDS` keeps the built-in shortcut;
  `Config::shortcuts: BTreeMap<command id, Option<String>>` holds the user's changes (`Some("Ctrl+Shift+K")` = changed,
  `None` = removed; `format` / `parse` are the text form). `Effective::build` merges both (unknown ids, unparsable or
  colliding entries are ignored) and `install` puts it into a process-wide `RwLock<Arc<Effective>>`; it is rebuilt only
  at start and when the overrides change. `current()` / `of(cmd)` are read by the key dispatch (`App::handle_shortcuts`),
  the ribbon and quick access tooltips and the page menu. The scope of a custom shortcut follows `text_field_uses`
  (a key a text field needs works only as `Viewer`). `check` / `assign` refuse a taken shortcut (`Refused::Taken`
  names the other command) and reserved keys (Esc, a lone Ctrl / Shift / Alt / Windows key – egui 0.37 reports those
  as key presses of their own, `is_modifier_key`).
- **Main-row `+` / `-` without Shift** (#162, `src/keylayout.rs`): egui reports the character of the shifted key or, when
  it has no egui key, the US position, so on a Slovak layout Ctrl+Shift+`+` arrives as `Num1` and Ctrl+Shift+`-` as
  `Slash`. `rewrite` turns such events into `Plus` / `Minus` before the shortcuts are matched (and in the capture of the
  shortcuts window). Which physical key types `+` / `-` without Shift is asked from Windows (`VkKeyScanExW`,
  `MapVirtualKeyExW`) only when a Ctrl+Shift key press is there. A command that has exactly the pressed combination
  wins. Ctrl+Shift+digit stays a way to Ctrl+digit: digits need Shift on that layout. Limit: Ctrl+Shift + keypad `/`
  cannot be told from the Slovak `-` key.
- **Keyboard Shortcuts window** (`app/dialogs/shortcuts.rs`, Help → *Keyboard Shortcuts…*, a `ToolWindow`,
  `Config::shortcuts_window`): search box (`matches` on tab, command, shortcut), the table from `shortcuts::rows`
  (every command once, test), *Change…* captures the next key press with its modifiers (modifier keys alone are
  skipped, Esc cancels, the captured key is removed from the frame's events and `handle_shortcuts` does nothing while
  capturing), *Remove*, *Reset*, *Reset All*, *Copy* (tab-separated). Printing the table is not implemented.
- **Quick access toolbar** (`app/quickaccess.rs`): a row of small icon buttons above the tab names from
  `Config::quick_access` (command ids, default open / save / undo / print), enabled like their ribbon buttons; the
  context menu of every ribbon button adds / removes it, the one of a toolbar button removes it.
- **Split buttons** (#256, `app/splitbutton.rs`): `menu_of(command id)` gives the commands in the menu of a button (only Save
  has one); `menu_arrow` draws the arrow next to a large ribbon button or a toolbar button, a widget of its own with its own
  popup id, because the context menu of a button has the default one. `command_entry` draws a registry command as a menu
  entry, also for the page menu (`canvas.rs`).
- **Quick Launch** (#209, `app/quicklaunch.rs`, search in `quicksearch.rs`): the box after those buttons, also when there are
  none. `QuickLaunch` needs only its own state and the `CommandState`; the chosen command goes back like a click on a
  toolbar button. `keys` runs in the frame **before** everything else that reads keys and takes Esc, Enter and the arrows
  while the box has the focus. The texts are folded once (`Folded`: lower case without diacritics, with the original byte
  range of every folded byte for the highlight) and again only when the language (`i18n::generation`) or the shortcuts
  change. Order: a name that starts with all that was typed, then the places of all words together, then the order of the
  ribbon. Descriptions are the keys `desc.<command id>`; tests ask for one per command in both languages and for no key left over.
  The list is an `egui::Area`, as high as its rows or as the whole rows that fit.
- **Shown shortcuts:** `shortcuts::shown` (not `ctx.format_shortcut`) writes `Ctrl+.`; `shortcuts::format` is the form in the settings.
- **Minimised ribbon**: `Config::ribbon_collapsed` (double click on a tab, the arrow at the right, View → *Minimise the
  Ribbon*, Ctrl+F1). A click on a tab of a minimised ribbon sets `App::ribbon_popup`: `ribbon_content` of that tab is
  drawn in an `egui::Area` (`Order::Middle`) over the document; Esc, a click outside it (not on the tab row or a menu
  opened from it) and a run command close it.

## No menu bar, Preferences, tool windows

- **The menu bar is gone:** the ribbon (Home / View / ... / Help) holds every command, so a second copy of
  the same list in a menu was removed (`commands::Menu`, `Command::menu`, `app/menu.rs`). Home: Open, Recent
  Files (a drop-down list, `Action::RecentFiles`, `recent_list`), Close | Settings, Exit; View: zoom, page
  display, navigation, tabs; Help: About. Theme, language and the other settings live in Preferences.
- **Preferences** (`app/dialogs/preferences.rs`, Home -> Settings, Ctrl+K): categories on the left with a search
  box (matches the category and the labels of its settings), titled sections on the right, every change is
  applied and saved at once. Categories now: General (language, theme, open windows separately), Documents
  (restore the last session, single instance), Recent files (number of remembered files, clear the list), Page Display (page layout, memory for
  rendered pages). New settings are added as a row in a category (`PrefCategory`, `keywords` for the search).
  The categories are free functions over `&mut Config` (`category_content`); what needs the whole `App` comes back as
  a `PrefEvent`. Rows are `horizontal_wrapped`, because one row that does not wrap widens the group and cuts its hints
  off (#181); a test lays out every category at the default and the minimum width in both languages.
- **Tool windows** (`app/native_window.rs`, from MM PortLens; the zoom: *Zoom of the parts*): About and Preferences
  are OS windows (egui immediate viewports) that can leave the main window; with
  `Config::separate_windows` off (Preferences -> General) or without native windows they are `egui::Window`s
  inside the main window. Position and size are kept in `Config::*_window` (`ToolWindowState`). Esc closes a separate
  window, and the embedded one that has the **focus** (#168): `EmbeddedFocus` in the egui context data names the window
  opened or pressed last; a press on the page, a pane or a bar clears it, a press on a menu or drop-down changes nothing,
  and a closed window passes it to nobody. `claim_embedded_esc` runs at the start of the frame (from
  `presentation_keys`), because the handlers of the page consume Esc long before the windows are shown: it takes the key
  for that window, which closes when it is shown later in the frame. Not claimed while a menu is open, a shortcut is
  captured, or the keyboard is in a text field outside the window (asked from the previous frame: egui takes the focus
  off a text field on Esc before our code runs). Over a presentation the window on top closes, whoever has the focus
  (`set_esc_closes_windows`, #164). The Find bar and the bookmark rename consume the Esc they act on.
- **Tool windows for screen readers** (#144, `app/window_access.rs`, Windows): eframe sets AccessKit up for the main window
  only and egui-winit drops the tree of a window without an adapter. A separate window gets a `SubclassingAdapter`
  (`accesskit_windows`) of its own, kept in its `ToolWindow`. It must exist before the window is shown, so the first frame
  makes the window hidden; it is found as the new hidden window of the thread with the right title, then shown by a
  viewport command. The egui plugin `Exchange` takes the tree out of the output and puts requests into the input of that
  window; the tree goes to the adapter after the frame, when no egui lock is held. Without a client asking, no tree is made.
- The ribbon group names are centred under their own buttons (an earlier version stretched the first group
  across the whole ribbon, so only one group was shown).
- **Tab strip under the ribbon** (like PDF-XChange): panel order is ribbon, tab strip, document.
- **Single page scrolling:** the wheel and the arrow keys (Up / Down / Left / Right, Space / Shift+Space by
  a screen) scroll inside the page; pushing on past the end (`TURN_PUSH` points) turns to the next /
  previous page, and going back shows the end of the previous page (`DocView::to_bottom`,
  `overscroll`). Home / End (no modifier) go to the start / the very end of the document (page 1 / the bottom of
  the last page, via `goto` + `to_bottom`); Ctrl+Home / Ctrl+End are the registry commands for the first / last
  page. The plain Home / End live in the viewer key block, not in the registry. All of them
  are ignored while a text field has focus (#25); since #43 the registry skips its `Viewer`-scoped shortcuts
  (Ctrl+Home / End, PageUp / PageDown) the same way.

## Zoom of the parts (issue #176)

- `app/uizoom.rs` has nothing specific to this program, so other MM programs can take it over; `app/zoomparts.rs` is its
  use in `App`. `Context::set_zoom_factor` stays 1.0 (it would zoom the pages and all windows together) and egui's
  own zoom keys are off.
- The zooms of the interface, the left pane and the windows live in the egui context data, so a native window can change
  them from its own viewport. `with_zoom(ui, part, ..)` scales the style of the `ui` **and** of the context while the part
  is drawn and puts both back: menus, lists and tooltips start from the context style. Setting it asks for no repaint.
  **Hard-coded sizes need `uizoom::px`** (or `factor`) – also in new code.
- **One event, one target:** `route_zoom` runs after `handle_shortcuts` (a user's shortcut wins) and `decide` picks the
  part from the layer under the pointer and the rectangles the parts noted in the previous frame; a menu belongs to
  nobody. The keys are removed from the events. egui's `zoom_delta` cannot be taken away, so whoever reads it has to ask
  `document_is_target` first. A native window calls `take_input` with its own input.
- `Config::zoom_interface / zoom_pane / zoom_windows` are only start values (`apply_zoom_settings`). The pane width in the
  settings is unzoomed; the panel id holds the zoom, so a new zoom gives a new width at once.
- Windows above 100 % lay their content out in at least `min_size` x zoom in a scroll area (`scrolling`); the geometry
  saved does not depend on the zoom.

## Side panes: Thumbnails and Bookmarks (issue #6)

- **Shell** (`app/sidepane.rs`): `App::side_panes` runs before the central panel and shows two
  `egui::Panel::left`s - a narrow strip of buttons (one per pane) and
  the resizable pane. Only with an open document. A click on the button of the shown pane hides the pane (the strip
  stays, a click on any button brings the pane back); `Config::side_pane_visible` is the pane (command
  `view.side_pane`, **F4**, View -> Panes). `Config`: `side_pane_visible`, `side_pane_active` (`SidePane::id`, also the icon id),
  `side_pane_width` (written only when it changed by more than 0.5 pt - a value "changed" every frame would
  keep the repaint timer running), `thumb_cache_mb` (32).
- **The panes are stateless** (`panes/mod.rs`): `App::panes` holds one object per pane for all tabs; what they
  remember is **per document** in `DocView::pane: PaneState` (thumbnail cache, pending requests, failed pages,
  outline, expanded bookmarks, filter text). A pane gets a `PaneContext` (doc id, page sizes, current page,
  `&mut PaneState`) and returns `Option<PaneAction::GoToPage>`; it never touches the PDF service. Thumbnails
  it shows are listed in `PaneContext::thumbs_wanted`; the shell requests the missing ones (at most 16 waiting,
  `Priority::Low`, so the view is never held up) and cancels the requests that are not listed any more. When
  no pane draws (hidden, another pane, no document) the list is empty and everything pending is cancelled.
- **Thumbnails are not tiles.** The view's clean-up (`doc.pending.retain(wanted)`), the zoom purge of
  `doc.tiles` and `fail_tab` on any render error would all have destroyed them, so a thumbnail has its own
  protocol: `Request::Thumbnail` -> `Response::Thumbnail` (same `render` call on the worker) and its own
  `thumb_pending` / `thumbs` / `thumb_failed` in `PaneState`. `App::thumb_rendered` asks
  `PaneState::accept_thumb`: an answer is kept only when its request is still pending (the rule of #31 - a stale
  error cannot mark a page as failed on an inactive tab); an error marks the page (placeholder text) and never
  fails the tab. `PaneState::release_thumbs` (tab left in `release_tiles`, closed, failed) cancels the tokens
  **before** the state is dropped - dropping a token does not cancel it.
- **Thumbnails pane** (`panes/thumbnails.rs`): `layout(pages, width)` (pure) gives the row of each page (the pages
  differ in shape); `ThumbLayout::visible` finds the rows in view by binary search; a `show_viewport` scroll
  area paints only those, and rows one step outside the view are *asked for* (so they are there when scrolled
  to) but not drawn. Width is a multiple of 16 pt (`thumb_width`), so dragging the pane edge does not render
  everything again for every pixel; another width frees the old thumbnails (`keep_one_size`). The pane follows
  the view: when the current page changes it scrolls to it unless it is already fully visible. The cells use
  `Sense::CLICK` (not focusable), so the viewer's arrow keys still work after a click. Only the visible rows
  are rendered - rendering every page would touch every page in PDFium (~0.5 MB each, #26).
- **Outline** (`pdf/`): `PdfBackend::outline(doc) -> Vec<OutlineItem { title, page: Option<usize>, children }>`,
  `Request::Outline` / `Response::Outline`, asked for right after `Response::Opened`
  (`DocView::pane.outline`: `Loading` / `Loaded` / `Failed`; a failure shows only in the pane). PDFium side
  (`pdfium.rs`): explicit `first_child` / `next_sibling` loops with one shared budget (`MAX_OUTLINE_DEPTH` 64,
  `MAX_OUTLINE_ITEMS` 10 000), so a cycle in a damaged file ends; the page comes from the bookmark's
  destination or the destination of its go-to action and is checked against the page count (else `None`).
- **Bookmarks pane** (`panes/bookmarks.rs`): `visible_rows(items, open, filter)` (pure) flattens the tree - ids are
  pre-order numbers of the whole outline, so they stay stable while collapsing / filtering; the filter
  (case-insensitive) keeps the matches and their parents and ignores `open` without changing it; the rows are
  drawn with `show_rows`. Expand all = `branch_ids`, Collapse all = clear. A bookmark without a page is greyed
  out (it opens / closes its branch instead).
- **The Bookmarks pane follows the page in view** (#37): `current_bookmark(items, page)` (pure) is the last
  bookmark in document order (the same pre-order numbering) whose page is <= the page in view - bookmarks without
  a page are skipped, document order (not page order) decides, of two on one page the later wins. `BookmarkFollow`
  (in `PaneState::follow`, per document) calls it only when the page in view changes; when the current bookmark
  changes it opens its `ancestors` in `open` and asks for one scroll: the row is put in the middle through
  `ScrollArea::vertical_scroll_offset` on that one frame (rows have a fixed height and are numbered after the
  ancestors were opened, so its place is known at once - no waiting for an animation). Between two changes the
  user's own collapsing is left alone. The row is highlighted with the selection colour. A click on a bookmark
  sets the highlight itself (`clicked`) and holds the follow while the view is still on the page it showed at the
  click; the first other page ends the hold (the target or not, so a clamped target cannot freeze the pane). The
  highlight may land on a child that shares the page (it comes later in the walk), so `clicked` also opens its
  ancestors. That
  way the highlight does not jump back and the list does not scroll under the pointer. The pane works only while it is visible; when it is
  shown again it catches up.
- Tests: `PaneState` (accept / drop / cancel), `visible_rows`, `branch_ids`, `layout`, `thumb_width`, the
  service round trips with the mock, and the real-PDFium outline (tree, go-to action, none, cycle).

## Text: select, copy, find (issue #7)

- **Page text** (`pdf/text.rs`): `PageText` = `TextChar { ch, rect }` in reading order, rectangles in the viewer's
  space (points, top left of the **rotated** page, y down). `LocalEngine::page_text` takes PDFium's loose
  character boxes (user space) and converts them with `FPDF_PageToDevice` at 1/64 pt precision, so rotation and a
  MediaBox not starting at 0,0 are handled in this one place (real-PDFium test with both). Capped at 200 000
  chars per page. Pure helpers (unit-tested): `Matcher::find` (case option; whitespace / line breaks count as one space;
  hits do not overlap), `char_at`, `text_between`, `line_rects` (one bar per line for a hit / selection).
- **Worker protocol:** `Request::PageText` (Normal) and `Request::Find` (Low, **one job per page** with the
  search id in request and answer). The UI chains the jobs: the answer for a page sends the job for the next
  (`App::found_received`), starting at the current page and wrapping, so no job blocks tiles for more than one
  page and a new search only changes the id (answers of an older id are dropped; the queued job is cancelled).
  Matching runs on the worker over `page_text`, not with PDFium's own search (one coordinate path).
- **UI** (`app/search.rs`): `DocView` keeps `text` (pages near the current one, `KEEP_TEXT_PAGES`), `selection`
  (see "Selection and copy" below), `find` (`FindState`: hits by page, current hit) and `reveal`. The viewer
  asks for the text of shown pages that have hits or when the active tool uses text, draws hits (the current
  one stronger) and the selection over the tiles (`text_layer`), and scrolls to a hit (`DocView::take_reveal`, waits
  for the page text, puts the hit in the upper third). The mouse tool (see "Tools"
  above) decides the drag: Hand scrolls the page, Select Text selects (`ScrollSource::drag` Never, content
  with `Sense::click_and_drag`). Find: Ctrl+F (bar under the tabs, focus in the box), Enter / Shift+Enter, F3 / Shift+F3, Esc closes
  (and clears the hits), "n of m" count (`m+` while running), match-case option (`Config::find_match_case`).
- **Selection and copy (#33, `tools/select_text.rs`, `app/selection.rs`):** `Selection { anchor, head }` of `TextPos { page,
  index }`, both ends included, in either order; `range_on(page)` is the one place that says which characters of
  a page are selected (painting, menu, copy). `PAGE_END` (`usize::MAX`) stands for the last character, so
  *Select All* (Ctrl+A) and *Select Page* (Ctrl+Shift+A, listed first in the registry because a shortcut without
  Shift also matches with it) need no page text; both switch to the Select Text tool. Double click selects a
  word; Shift+click selects from the start of the selection, or from the last click (`DocView::caret`).
  Ctrl+C (`Event::Copy`, not while a text box has the focus) and the menu call `App::start_copy`: when the text
  of every selected page is cached it is copied at once, else a `CopyJob` sends one `Request::CopyText` per page
  (`COPY_WINDOW` = 64 at a time, `Priority::Background` like the search, so tiles and thumbnails overtake them; the
  answers go through the UI, so the window is also the pages per frame, #52), shows the
  progress in the status bar and fills the clipboard with the last answer. Pages are joined with `\r\n`
  (`text::join_pages`), as the lines inside a page are. A new copy replaces the running one, closing the tab
  drops it, an unreadable page is reported, an empty result leaves the clipboard alone. Measured: 1500 pages in
  about 1.5 s.
- **Context menu** (`SelectTextTool::menu`): right click on the selected text opens a menu (now: Copy; more actions
  for the selection are added there).
- **Find in all open documents (#38, `app/findall.rs`):** `Config::find_scope` (`FindScope`: Document / AllOpen / Folder, combo in the find bar). The
  search runs over the open tabs **one document after another**, the shown tab first (`FindAll`: queue, `current`,
  `done` / `total` for "document n of m"). Every document keeps its own `FindState` (per-page jobs as above), so its hits
  are highlighted when its tab is shown; only the shown document jumps to its first hit (`found_received`), a background
  tab never moves its view. `found_received` calls `find_all_finished` when a document is done (starts the next one);
  `close_tab` calls `find_all_closed` so a closed document does not stall the queue. Any change of the query / options /
  scope or closing the bar cancels every document (`stop_find_everywhere`). Tabs whose document is not open (restored
  session, failed, password) are not searched and are listed as such. F3 / Shift+F3 and the "n of m" step through the
  hits of the shown document; the bar shows "N hits in M documents (document n of m)".
- **Find in a folder (#39, `app/folderfind.rs`, `folderscan.rs`):** scope *PDF files of a folder* adds a second bar line
  (folder, *Browse…*, *Include subfolders*; `Config::find_folder` / `find_subfolders`). It starts on Enter / *Search*
  (not on every key: it would reopen every file). `folderscan::scan` walks the folder on a thread (sorted names, files
  before subfolders; a directory is entered once by its **canonical path**, so symlinks / junctions back to a parent
  cannot loop; capped at 5000 files / 50 000 directories, `truncated` is reported) and sends the list back over a
  channel (the thread wakes the UI with `request_repaint`; `poll_folder_find` runs every frame). The files are then
  searched **one at a time**: `PdfService::open` without a password, the per-page jobs of `FindState`
  (`new` / `fill_window` / `answer`, shared with the tab search) and `close` right away, so only one file of the search
  is open. Routing: `poll_pdf` offers `Response::Opened` / `Found` to `folder_opened` / `folder_found` first (by the
  `DocId` of the current file), everything else goes to the tabs. A file that cannot be opened (not a PDF, damaged,
  password) becomes a "not searched: reason" row and never stops the search. `Response::Found` carries the characters of
  the page, so a file without any text (a scan; OCR is #20) is counted ("n without text"). Stop ends the search and
  keeps the results; a new search, a scope change or closing the bar resets them (`stop_find_everywhere`).
  A click on a hit (`open_folder_hit`) opens the file in a tab (`open_file_at`) or shows its tab, then
  `apply_pending_hit` runs a normal search of that document and `FindState::want` makes `found_received` reveal exactly
  the clicked hit (no other first-hit jump meanwhile). The folder search needs no open document: Ctrl+F is always
  enabled and the bar is shown without a document. The skip reasons are translated when they are recorded
  (`skip_reason`).
  **A file the engine hangs on** (#206): after `SLOW` (10 s) `folder_slow_line` shows its name, the seconds and *Skip this
  file* in the results window and in the find bar. The file by file part lives in `FolderFind` and takes the `PdfService`, so
  the tests run it. A skip does not wait for an answer: it cancels the page jobs and closes the document, which ends the
  call (`Watch::close`; `stop` would do nothing when the engine has just gone on to another job); late answers belong to no
  file. Hits of a skipped file are dropped. The line asks for its own frames with `request_repaint_after`.
- **The results list** has lines of exactly one height (`show_rows` requires it and adds the spacing itself): hit rows
  are `Button::selectable` with a minimum size, every other row is a label in a fixed-height cell (`fixed`). With
  thousands of hits the list scrolls to the very end without drift (checked with 7200 hits). Counts are written
  without plural forms ("hits: 3") because the translation files have no plural support.
- **Snippets and the results window:** the worker answers `Response::Found` with `Vec<Found { hit, snippet }>`
  (`text::Matcher::find_with_snippets`: 40 chars on each side, whitespace collapsed, cuts marked with `…`, so the UI does not
  need the page text). `FindState::snippets` mirrors `hits`. `dialogs/find_results.rs` is a `ToolWindow` (`Config::
  find_results_window`, button *Results* in the bar) with one flat list (`Row`: document header, hit, not searched)
  drawn with `ScrollArea::show_rows`; a click calls `show_result` (activate the tab, `show_hit`). It lists the hits
  of the "This document" scope too.
- **Options:** `SearchOptions { match_case, whole_words, regex }`, always built by `App::find_options` from the settings (a
  place that builds its own would silently drop an option; `FindState::is_for` compares them). *Whole words* (#34) is
  part of `text::Matcher::find`: a match with a letter or a digit (Unicode) right before or after it is not a hit; punctuation,
  `_`, whitespace and the ends of the page are boundaries. A word divided at a line end counts as one word (see the next point).
- **Words divided at a line end** (#48): for a hyphen that ends a line after a letter PDFium reports one `U+0002`
  (`text::LINE_HYPHEN`, with the box of the hyphen) and drops the line break; it does the same for `concate-` / `nate`
  and for a real hyphen (`well-` / `known`), which therefore cannot be told apart. The search takes the marker as a
  hyphen that may be there or not: `concatenate`, `well-known` and also `wellknown` match, the hit is highlighted on
  both lines, the halves are not whole words and a snippet shows a `-`. After a digit or a space PDFium keeps the `-`
  and the line break, and those are not joined (`10-` / `20` is found as `10- 20`).
  A **copy** gives what the page shows (#53): `PageText::text_between` writes the marker as `-` plus `\r\n`
  (no break when the range ends at the marker or one already follows). It is the only way page text leaves the
  application (cached copy and `Request::CopyText`); a future text export must go through it too.
- **Regular expressions** (#49, `regex` crate, linear-time matching): a search is a `text::Matcher`, built once from
  the query and the options and sent to the worker with every page job as an `Arc` (`FindState`, `FindAll` and
  `FolderFind` keep it). `App::find_matcher` caches the last one, so the bar can show an invalid pattern ("Invalid
  regular expression", the message of the crate on hover) without compiling every frame; such a pattern starts no
  search. The pattern is taken as typed (`App::find_query` does not trim it, nothing is folded; *Match case* off is the
  case-insensitive flag) and runs on the same collapsed page text as a plain query, so a line break is **one space**
  (`\n` never matches, `^` / `$` are the ends of the page). Byte offsets are mapped back to page characters. Matches of
  nothing or of spaces only are not hits. *Whole words* uses the rule of the plain search, not `\b` (which counts `_`
  as a letter). A hit is the leftmost match, by the
  priority of the pattern, among the **allowed** ones: not of spaces only and, with *Whole words*, no `in_word` character
  right before or after it (`_` is none, unlike `\w`). `regex_scan::Scanner` (#55) takes the match of the `regex` engine when it is allowed;
  otherwise a small PikeVM over the NFA of `regex-automata`, with these rules inside the matching, finds the next hit in one
  pass, so `cat|category` finds `category`. A page with a `LINE_HYPHEN` is searched
  twice, with the halves joined and with a `-` between them (only matches over the hyphen are taken from the second).
- **Limits of a search** (#54). *Time:* rejected matches cost one pass since #55 (`[a-z].*m` as whole words on 200 000
  characters: 66 s before, 8 ms now). Still quadratic, as in every engine that finds all matches: patterns whose every hit is
  decided only at the end of the page because a preferred alternative stays open (`[a-z].*Q|x` without a `Q`). For them the search
  stops at `REGEX_PAGE_TIME` (200 ms per page, both passes of a hyphenated page together; checked between matches and in the
  VM). The hits found so far are kept and the page is counted in `FindState::cut_pages`. *Hits:* a search keeps at most `MAX_HITS` (10 000)
  over everything it covers (the document, all open documents, the files of the folder), plain queries too.
  `FindState::new` gets the hits the search already has elsewhere; its jobs share an `AtomicUsize`, so the worker
  builds snippets for one hit over the limit at most (`.` on one such page would be 170 000 snippets, 38 MB).
  That one extra hit makes `FindState::keep` set `limited`: the jobs are cancelled, late answers ignored and the
  remaining documents / files are not searched. A document search starts at the current page, so the kept hits are
  the first ones from there; a click on a folder result starts at its page so the limit cannot lose it. Both limits
  are written after the count (`limit_notes`) in the find bar and the results window.
- **Speed** (#50): a search keeps 64 page jobs with the worker (`FIND_WINDOW`). The UI asks for the next ones when it
  handles the answers, once per frame, so this is also the most pages per frame (3 840 pages/s at 60 Hz). The jobs have
  the lowest priority (`Priority::Background`), so tiles, text, thumbnails and previews overtake them, and cancelled
  ones are dropped from the queue. Measured at 60 Hz: 1500 pages of one line took 6.2 s with a window of 4 and 0.39 s
  with 64; an 801-page book took 3.4 s and 2.2 s, which is as fast as the worker reads it.
- The text of pages in view is never evicted from the cache.

## Dark pages (issue #8)
- **Where:** a post-process of the rendered tile **on the worker thread**: `RenderSpec::dark` (`pdf::dark::Dark`: Off /
  Invert / KeepImages) is part of the tile key, so a toggle needs no special invalidation (`DocTab::release_tiles`
  just drops the old ones at once). `LocalEngine::render` renders as before and then calls
  `dark::invert_lightness`. Thumbnails stay as the paper looks (`dark` Off).
- **The maths:** HSL `L -> 1 - L` with hue and saturation kept is `c' = 255 + c - max - min` per channel (white <->
  black, a pure colour stays); alpha is untouched.
- **Contrast floor** (#177): HSL leaves pure blue as it is, which is unreadable on black. After the inversion a colour is
  mixed towards white in linear light until its contrast on black is what it had on white, at most 7 : 1
  (`FLOOR_MAX_LUMINANCE`). It only lightens; greys, red and green come out as before. So the function is no longer an
  involution for saturated colours.
- **Keep pictures** (#177; `pdf/pictures.rs` `dark_tile`): a kept picture is drawn **alone** in a second render of the tile
  (`picture_render::isolate` switches every other object off with `FPDFPageObj_SetIsActive`, also inside forms, and on again in
  `Drop`) on a transparent background, so its real alpha is known. `dark::compose_kept` then decides per pixel: no picture ->
  inverted page; bare paper under it -> the picture over black; something drawn over it -> the page's own colours by the alpha.
  Tiles without a kept picture need no second render.
- **Which pictures** (`picture_kind::classify`, pure, on a 160 px copy): photos, colourful pictures and soft shadows are
  kept; mostly white or transparent ones with few colours (line art, screenshots of text, pale backgrounds) are
  inverted like the page; so is an opaque picture with 8 or more paths drawn over it (a part of an illustration). An
  opaque kept picture with a white edge gets a `PaperMask` (flood fill from the edge) that turns its background dark.
  PDFium draws a picture on whole pixels, so it can reach over its box: `paper_alpha` also covers 2 px around the box
  with the nearest edge of the mask, otherwise a white line stays there.
  Limits: a grey photo on white counts as line art, a turned picture gets no paper mask.
- **Strips of one scan** (#179): `pictures::group_boxes` (pure) joins pictures that touch along a whole edge (slack 0.25 pt +
  0.2 % of the edge), transitively. A group is drawn together and judged once: kind, opacity, `drawn_over` and the paper mask
  (shared by `Arc`, paid for once in the cache). Kept **without** a mask (grey paper) it stays as a whole. Kept **with** one its
  paper is dark anyway, so the members that are text only are inverted (`Picture::seam`) to stay readable;
  `picture_render::cover` lets them win where they overlap a kept strip by a rounding error (else a white line stays).
- **Text of a scan in one picture** (#182, `pdf/picture_parts.rs`, pure): a kept picture with a paper mask gets a second mask
  `Paper::ink`, made once with it. The pixels that are not paper (the flood fill before it is grown, extended by near-white
  pixels, so JPEG smear does not join a caption to the photo) fall into connected pieces. A photo = many colours and a solid
  core (a coloured heading has as many colours from JPEG noise, but no core). The rest is grouped by distance (the median
  height of a piece); a group with few colours and thin strokes is ink, darkness is judged by the darkest quarter of its
  pixels (small text is a grey smear at 1024 px per page). `mark_lone` adds page numbers and thin rules when the picture
  has text elsewhere. In the tile `paper_alpha` sets the alpha of the picture to 0 there, so the inverted page shows through.
  Limits: a caption nearer than about 3 px to the photo, a lone piece beside a photo, a lone solid dot and a lone coloured
  piece keep their colours. About 28 ms per picture once, nothing per tile.
- **Fallback:** pages with over 60 000 objects or 200 pictures, or when PDFium refuses, keep the box of every picture as it is:
  the boxes are turned into pixel rectangles of the tile with PDFium's own page -> device conversion and their
  original pixels are put back after the inversion (`invert_lightness` with `keep`).
- **Pictures inside Form XObjects** (#36): the walk descends into form objects (at most 16 levels and 100 000 objects
  inside forms per page). PDFium gives the bounds of a child in the space of its form (the form's `/Matrix` already
  applied), so the four corners go through the matrices of the surrounding form objects, innermost first.
  A picture is cut to the boxes of the clip paths PDFium reports for it (`clip_path_boxes`, `cut`; the path points are in
  the space of the bounds, which includes the `/BBox` of a surrounding form) before the form matrices are applied (#51).
  Known limit: a clip path that is not a rectangle clips by its bounding box only.
- **Cache** (#35): the walk runs once per page, not once per tile: `PictureCache` in the backend keeps the boxes per
  (document, page). They are in page space, so one entry serves every zoom; only the conversion to tile pixels is done
  per tile. A document's entries go with `close` (a reopen by `trim_caches` keeps them: same file), and the whole
  cache starts again when the cached pages and picture boxes together pass 50 000 (a paper mask
  counts one per KiB).
- **State:** `DocTab::dark` (per document), saved in `session.json` (`SessionEntry::dark`); `Config::dark_start` (on / off as
  the last document was left) and `Config::dark_keep_images` (the last picture choice) give the start value of newly
  opened documents (like the zoom); the combine / toggle rules are the pure `Dark::new` / `toggled` / `toggled_images`. Commands `view.dark_pages`
  (toggle) and `view.dark_keep_images` (enabled while dark pages are on) in the View tab, page display group.
  A page whose tiles are not there yet is drawn black instead of white while dark.

## Printing (issue #10)

- **Vendored `pdfium-render`:** `vendor/pdfium-render` (0.9.7, `[patch.crates-io]`) with `PdfPage::page_handle()` made
  `pub` – the only way to hand the `FPDF_PAGE` to `FPDF_RenderPage`. Changes are listed in its `PATCHES.md`.
- **Threads:** a device context is a raw handle and PDFium is single-threaded, so the **worker creates and owns
  the print session** (`pdf::winprint::PrintSession`, kept in `LocalEngine::prints`); the UI sends only plain data
  (`print::PrintSettings`: printer name, `DEVMODE` bytes, scaling, flags, optional output file). The job is not one
  blocking request: `PrintStart` -> one `PrintSide` per side of a sheet (the UI sends the next when the answer arrives) ->
  `PrintEnd`; `PrintAbort` (High priority) drops the session, whose `Drop` calls `AbortDoc`. When the worker picks an abort, it
  first takes the still queued `PrintStart` / `PrintSide` / `PrintEnd` of that job out of the queue and answers them
  `Cancelled` (#56) – otherwise an abort that overtook the start would find no session, and the start would then open
  a spooler job (or a driver's Save dialog) that nobody ends. A page that fails (e.g.
  the tab was closed) aborts the job. The trait methods default to "not supported" (Linux); the mock records the calls.
- **Drawing:** `FPDF_RenderPage` (resolved with `GetProcAddress` per job) into the printer DC with
  `FPDF_PRINTING` (+ `FPDF_ANNOT`): text and vectors stay vector, images go at their own resolution, so no band
  rendering is needed (the 600 dpi A4 bitmap of ~140 MB never exists). `StartDocW` of "Microsoft Print to PDF" shows
  the driver's own save dialog, which blocks only the thread that opens the printer (#40, below).
- **Placement** (`print::place_page`, pure): from `GetDeviceCaps` (printable size, physical size and offset, dpi) –
  Fit / Shrink centre on the printable area, Actual size centres on the sheet (minus the physical offset, because the
  DC origin is the printable area's corner); a page whose orientation differs from the sheet is drawn with
  `rotate = 1`. The place is set with `SetViewportOrgEx` and PDFium draws at 0, 0 (#257): a page with an image mask goes
  through a bitmap of the size of the page, and a start position given to `FPDF_RenderPage` moves the page inside
  that bitmap too, so its right and bottom part were cut off.
- **Dialog / state:** `app/dialogs/print.rs` (tool window), `app/printing.rs` (`PrintDialog`, `PrintJob`, answers). The
  printer, scaling and flags are kept in `Config` (`print_*`). Copies are expanded by `print::print_sequence`
  (not `dmCopies`, which not every driver honours). Win32 declarations (`gdi32`, `winspool`) have `// SAFETY:` comments.
- **Tests:** pure range / sequence / placement tests; a service test with the mock; a Windows-only end-to-end test
  (`prints_into_a_pdf_through_the_print_driver`) prints two pages through "Microsoft Print to PDF" into a temp file
  and renders the result (skipped without the driver or `pdfium.dll`).
- **Forms (#41):** `FPDF_RenderPage` never draws widgets (PDFium leaves them to `FPDF_FFLDraw`), so a document with an
  AcroForm is printed from `print_copies` (the shown composite reopened, per job): pages flattened page by page,
  first stripped of all but widgets when *Print annotations* is off.
- **Driver boxes (#40):** the printer is opened on a thread of its own: `PdfService::print_start` spawns `pdf-print-open`,
  which runs `PdfBackend::open_print` (`CreateDCW`, `StartDocW`, device caps – no PDFium call; the driver's Save box of
  "Microsoft Print to PDF" blocks only this thread) and posts `Request::PrintOpened` to the worker queue, where
  `PdfBackend::print_start` installs the `PrintSession` (`unsafe impl Send`: a device context has no thread affinity;
  used by one thread at a time) and the answer `PrintStarted` goes out. The worker keeps serving tiles, thumbnails and
  searches meanwhile. An abort that comes first is remembered (`aborted_prints` in the worker loop): the printer is
  dropped when it arrives (`AbortDoc`) and the job is answered `Cancelled`. **Properties…** runs
  `printer_properties_for` on a short-lived thread over the window that had the focus (taken on the UI thread); Properties
  and Print are disabled while it is open and the thread repaints the UI when it ends.
- **Duplex and color** (#253): `PrintDialog::devmode` is the only place of the choices; `app/dialogs/print/device.rs` shows and
  changes it through `print/devmode.rs` (pure; every access is checked against the buffer and `dmSize`), and Properties… gets and
  returns the same bytes. What the printer can do and its default `DEVMODE` come from `remote::printer_support`: a helper
  process started only for this question, because a driver may crash or hang and the question is asked as soon as the
  window opens. Its `Watch` ends it when another printer is selected or the window is closed, a limit after 60 s; no answer
  means disabled controls and a job with the defaults. `PrintSession::start` sends a `DEVMODE` once more through the driver
  before `CreateDCW`. Black and white also sets `PrintSettings::grey` (`FPDF_GRAYSCALE`): "Microsoft Print to PDF" turns
  `dmColor` back to color; `devmode::after_box` keeps the choice over its property box.
- **Preview** (#254, `app/dialogs/print/preview.rs`): `chosen_pages` is the one function that makes the pages of the range, for the
  preview and for Print; its last answer is kept, so a list of thousands of pages is not made in every frame. The picture is
  a `PagePreview` ([Page organisation](#page-organisation-issue-16)); the comment summary has no tab and gives its own id and
  `summary_pdf::PAGE`. `end_print_dialog` releases the pictures, the question to the driver and the summary, however the
  window was closed.
- **Order with two sides** (#253): the answer `PrintStarted` carries the `Sides` the job really prints, and only then
  `print_sequence` makes the order. `None` in it is a blank side (a `Side` without pages, an empty `StartPage` / `EndPage`);
  collated copies get one after an odd number of pages, others repeat whole sheets. Debug builds: `MMPDFEDIT_ENGINE_FAULT` =
  `crash-printer` / `hang-printer`.
- **Several pages per sheet, booklet** (#260, `print/layout.rs`, pure, in points): `sides` makes the `Side`s of a job (pages of the cells, `None` =
  empty), and `print_sequence` orders their indices, so copies and blank sides work with sheets. `frame` gives the cells in a **reading frame**, which
  is the sheet or the sheet turned by 90° (the orientation of the printer is never changed): a grid takes what makes the first page
  largest, judged by the paper because the preview does not know the margins; a booklet is always landscape and centred on the physical sheet.
  Back sides of a booklet are turned by 180° when the job really prints over the long edge (`flipped`).
- **Drawing in a cell:** origin at the corner of the page (#257), `IntersectClipRect`, render, `SelectClipRgn(NULL)`. **No `SaveDC` / `RestoreDC`:**
  `FPDF_RenderPage` restores one state more than it saves and would take ours away. One page per sheet still goes through `place_page`, without a clip.
- **Booklet and the sides:** `start_print` sets the sides on a copy of the `DEVMODE` (short edge, or one side for front / back only), so Print
  waits for the answer of the driver. The preview of sheets (`dialogs/print/sheets.rs`) uses the same functions and shares the
  fetching of pictures (`page_preview::Pictures`) with `PagePreview`; the paper comes from `devmode::paper_points`.
- **Comment summary** (#136): `saving/summary.rs` takes the snapshot like the Summary copy, `summary_pdf.rs` (pure) lays the entries of
  `xfdf::entries` out on A4 pages, the in-memory engine opens the file and `App::print_summary` owns it; dropping it closes it. Its
  id is no tab's, so the ordinary checks of `PrintJob::doc()` leave the tabs alone.
- **Not done / not verified:** `EndDocW` is still called on the worker (no driver was seen to show a box there); `--print` without a dialog is #11 (it reuses
  `PrintSettings`).

## Command line and file association (issue #11)

- **`src/cli.rs`** – hand-written parser (`parse` → `Options`, errors `CliError` with translated messages, tests),
  `help_text`, `show_message` (message box on Windows + console). `src/console.rs` (from RusTrace) attaches the GUI
  exe to the parent console and writes in the right code page.
- **`main()` order:** `command_line()` (parse → `--lang` check → `i18n::set_language(--lang or cfg.language)` →
  help / version → missing file → `--print`) **before** `instance::claim`, then `claim(files, page)`, then
  `start(&Startup)`. `Startup` (files, page, lang) is cloned into the `run_native` closure (the glow → wgpu fallback
  calls `run` twice). `--lang` only goes to `App::new` (`lang_code`); it is never written into `Config`.
- **`--page`:** 1-based on the command line, 0-based inside. `App::open_file_at(path, activate, page)` sets `DocTab::page`
  (applied in `document_opened` like a restored session page) or, for a file that is already open, `show_page_of_tab`
  (`doc.goto`). `instance::Request` carries `page` (`#[serde(default)]`, so older versions still talk to us);
  `Server::poll` returns `Handover { paths, page }`.
- **`--print` (`src/cliprint.rs`):** no `eframe`, no `instance::claim` (a printing process must not own the window lock
  nor the session). It starts its own `PdfService`, and drives the same worker protocol as the Print dialog
  (`open` → `print_start` → `print_side`… → `print_end`) with blocking waits on `poll()`. All PDFium work stays on the
  worker. A password-protected file is an error (no prompt). Not Windows: a clean error.
- **`src/fileassoc.rs`** (from RusTrace): pure registry-value builder + `classify` / `decide` (tested everywhere) and
  the `unsafe extern "system"` advapi32 / shell32 calls (`os` module, Windows); a stub `other` module keeps the UI
  code free of `cfg`. After *Set as the default app* the window re-reads the state (`first_not_ours`): when Windows
  keeps another program (its `UserChoice` cannot be replaced) the message says so and the Windows settings page is
  opened; the state is re-read every 2 s while the window is open; a warning is shown when running elevated.
  The window title is `window_title` (program first, then the active document).
  `src/app/dialogs/assoc.rs` is the tool window (`Config::assoc_window`); the command is
  `help.default_app` (enabled on Windows only). The registry test works in `HKCU\Software\MMPdfEditTest-<pid>` and
  removes it. The status of an extension is a short label in the `assoc_grid`; the path of *another copy of MM
  PdfEdit* is a wrapping label on its own line under the grid (path also in the tooltip) – a wrapping label inside a
  `Grid` cell gets almost no wrap width, because a grid column is measured from the previous frame (#153).

## Network access and privacy (issue #247)

`docs/privacy.md` tells the user about every connection and everything that is stored. **A new network access, a new file with
data of the user or a new kind of temporary copy must be added there in the same commit**, with the way to turn it off. Internet
connections go only through `http.rs`: `http::get` (updates) and `http::post_time_stamp`. `instance.rs` listens on 127.0.0.1 only.
Certificate chains are built with `crypt32::CHAIN_FLAGS`, which forbid Windows to download anything; every new call of
`CertGetCertificateChain` has to use them. Checked on 2026-12-29 by polling the TCP and UDP tables for the processes of a released
portable copy (on a separate desktop) and of the tests of signatures and time stamps.

## Updates (issue #42)

Taken from RusTrace (`update.rs`, `http.rs`) with the window of MM PortLens (`app/dialogs/update.rs`).

- **Check:** `update::fetch_updates` (background thread) reads the releases of the GitHub repository over
  WinHTTP (system proxy and certificates, no TLS crate), drops drafts, pre-releases and tags that are no
  version, and returns the latest release plus the missed ones; `None` = nothing released yet. Transient
  failures are retried and explained (`http::retry`, `CheckError`) and do not count as a check.
  `Config::update_when` = `start` (default) / `daily` / `never` (Preferences -> General, and in the window),
  `update_last_check`, `update_skipped`. The check at start is silent: the window opens only for a newer
  version that was not skipped, and the status bar shows a button with it. Help -> Check for Updates asks now.
- **Requests** (`http::imp::send`, #229): WinHTTP in asynchronous mode for the updates and the time stamps, because only there a handle
  may be closed while the server is waited for. The calling thread starts each operation and waits on a condition variable; the callback
  `notify` only notes the result. About every 100 ms the wait asks `going`; its error closes the handle and is returned (`http::get`
  asks the Cancel flag of the Updates window there and after every block, so a stalled download ends at once, #232; the update check has
  no Cancel and always says yes; `download_and_install` looks at the flag once more before it installs, an installation that has
  started is not interrupted; tests: `http_tests.rs`, plain http through `http::fetch`). `Shared` holds all WinHTTP may touch after that (headers, body, read
  buffer); WinHTTP has its own reference, given with the handle and taken back in `HANDLE_CLOSING`, the last callback. Handles are
  used and closed only by the calling thread, and no lock is held during a WinHTTP call.
- **Install:** the release needs `MMPdfEdit-v<version>-windows-x64.zip` and its `.zip.sha256`. Download with
  progress (cancellable, at most 200 MB), SHA-256 compared, unpacked by the built-in reader (CRC checked, no
  absolute paths or `..`). The running exe and the loaded `pdfium.dll` cannot be overwritten, only renamed,
  and they must match each other: both are written as `.new`, then the old ones are renamed to `.old-<pid>`
  and the new ones moved in; any failure restores both (`update::swap`). Then `lang/`, `licenses/`,
  `LICENSE` and the notices are written (a failure there is only a warning). `cleanup_old` removes the
  `.old-<pid>` files at the next start; one still used by another window stays for later. The button is
  disabled while a print job runs.
- **Restart:** the settings are saved and the new exe is started with `--after-update <pid>` (not in the
  help). It first waits for that process to end (`wait_for_exit`), otherwise it would hand over to the
  closing single instance window and end. It restores the session even when *restore session* is off and
  does not check again. A window that does not own the session passes its files on the command line.
- **Testing:** `MMPDFEDIT_UPDATE_AS_VERSION=0.0.1` pretends an older version, `MMPDFEDIT_UPDATE_URL` replaces
  the releases URL. A **debug** build also accepts `file:<path>` URLs (for the list and the assets), so the
  whole update can be tried with a locally packaged archive. `cargo test packaged_archive -- --ignored`
  installs the archive of `scripts\package.ps1` into a temporary folder,
  `cargo test fetch_latest_release -- --ignored --nocapture` asks GitHub.

## Setup (issue #128)

- `installer/mmpdfedit.iss` (Inno Setup 6, per user, `%LOCALAPPDATA%\Programs\MM PdfEdit`) packs the stage folder of
  `scripts/package.ps1`. The `AppId` never changes; it is also in `installed::APP_ID` and `scripts/manifests.ps1` (a test compares them).
- Every process, the PDFium helpers too, holds the mutex `MMPdfEdit.Running` (`installed::hold_running_mutex`); setup and
  uninstaller ask to close the program and wait, a silent run stops without changes. Nothing is ended by force.
- File association: the setup runs `--register-files --lang <code>`, the uninstaller `--unregister-files`. Both are handled before
  settings and window; the second removes only a registration that starts this very exe. The keys are in `fileassoc.rs` alone.
- `installed::sync_version` (release build, not portable, background thread) writes the version into the *Installed apps* entry
  whose `InstallLocation` is the folder of the exe, because the updater replaces the files without the setup.
- `update::install` lists the files it wrote in `update-files.txt` next to an Inno uninstaller, which removes them; the user's own
  files stay. `download_and_install` checks write access before the download.
- Verified on Windows 11 (2026-12-23): install, a portable folder refused, install and uninstall while the program runs, the version
  entry, uninstall with leftovers of an update, the registration of another copy untouched. Not tried: an update from inside an installed
  copy, a clean VM.

## Typewriter (issue #12)

The plan and the write path are in `docs/issues/11-typewriter.md`, the user's view in `docs/typewriter.md`.

- **Coordinates** (`pdf/annot.rs`): annotations are kept in *view* coordinates (as the viewer shows the page);
  `PageGeometry` converts to PDF user space with the visible box (crop box cut to the media box) and
  `/Rotate`. The appearance stream is laid out upright and turned with its `/Matrix` (not with the NoRotate
  flag). A test compares both with what PDFium renders, for all four rotations on a cropped page.
- **Line breaks** (`annot::layout`) return byte ranges of the source, so the editor can break where the file
  will. `Font::layout` measures with the same rounded 1/1000 widths that go into `/W`.
- **Fonts** (`pdf/appearance.rs`): TrueType outlines only, no variable fonts. Embedding is refused for
  `fsType` *Restricted* (`permissions()`; `is_outline_embedding_allowed` alone only checks "bitmaps only") and
  the whole font is embedded when subsetting is not allowed. One font object is shared by the annotations of an
  update: `FontUse::add` the texts, `FontUse::embed`, then `appearance` per annotation. The subset tag is a
  hash of name, font file size and glyphs, so the same texts give the same bytes. A missing character is drawn as `.notdef`
  and reported by `Font::missing`.
- Tests use the Ubuntu font that egui carries, so they run without installed fonts (Linux CI too).
- **Types** (`pdf/annot.rs`): session, worker protocol and UI carry `Annot` – `Text(FreeText)`, `Markup`
  (highlight, underline, strikeout), `Note` (`/Text`), `Shape` (#97) or `Other` (listed, never drawn: squiggly, polygons, ink,
  stamps ...) – and `Access`, what may be done with it: `Full`, `Comment`, `Delete`, `View`. A value holds only
  what the user can change; author, date and reply parent are in `Listed::meta`. Code about text boxes alone
  (appearance, editor on the page, style bar) is typed to `FreeText`.
- **Scan** (`pdf/edit/scan.rs`): the only place that numbers the annotations of a file. Links, form fields,
  popups, hidden and NoView annotations get no key. `/IRT` becomes the key of the parent; a circle of replies
  has none. Read-only and locked annotations are `View`, locked contents `Delete`, marked text that runs at an
  angle `Comment` (its corners could not be written back). With NoRotate (notes have it) an annotation hangs
  upright from the top left corner of `/Rect` on a turned page, as PDFium draws it. `/QuadPoints` come in different orders: the bounds
  of each four corners are taken.
- **Groups:** the worker gets a list of `Change`s (`EditSession::apply_group`): all of them or none, one
  rebuild of the document and one undo step. Every page of a group is checked before anything is changed; a
  mismatch afterwards takes the whole group back (`revert`) and answers with one error.
- **Edit session** (`pdf/edit.rs`, `edit/types.rs`, `edit/tail.rs`, `edit/write.rs`, `edit_parse.rs`): the file as it was read (`Base`), the file parsed by `lopdf`
  and one entry per annotation (`AnnotKey`). `apply(key, new value)` returns the old value, so undo is
  applying that; a new annotation gets its key from the session and keeps it through undo / redo. `tail()`
  rebuilds **one** update from scratch against the base: an annotation equal to its value in the base is not
  written, so undoing everything gives an empty tail. `hide()` leaves one annotation out (its text is being
  edited on screen) without marking the document changed.
- **Foreign annotations:** all unknown keys of a dictionary survive a rewrite; a dictionary written directly
  into `/Annots` becomes an object of its own when it is changed; deleting removes the `/Popup` entry too. Boxes
  with something our appearance cannot draw (callout, cloudy or dashed border, centred / right text, mixed rich
  text, opacity, text turned against the page, NoRotate on a turned page (#65), locked contents) can only be
  deleted. Read-only and locked ones are left alone (the typewriter does not select them), hidden ones are not read.
- **What is written:** `/Contents` (UTF-16, CR line breaks), `/DA` with `/Helv`, `/DS`, the private `/MMFont`
  (PostScript name, to read our style back), `/BS` and `/Border` always (otherwise a reader may draw its
  default 1 pt border), `/IT /FreeTextTypeWriter` for a box without fill and border, `/Rotate` on turned pages,
  `/NM`, `/M`; `/RC` is removed (never stale).
- **Marked text and notes** (#13 step 3, `pdf/markup.rs`, dictionaries in `edit/write.rs`): what may change is
  checked by `apply` against the access (`Full` anything, `Comment` the comment alone, `Delete` / `View` nothing)
  and a kind never becomes another one. `tail()` compares with the **base**, comment ignored
  (`Annot::same_look`): when only the comment differs, the dictionary and `/AP` of the file stay and `/Contents`,
  `/M` are set (`comment_dictionary`); `/RC` is dropped whenever the comment changes, since readers show it
  instead. A redrawn highlight / underline / strikeout gets `/QuadPoints` (top left, top right, bottom left,
  bottom right **as its text reads**, `markup::view_corners`, converted with `to_user`), `/Rect` = their bounds
  and a stream **in user space** (no `/Matrix`, `/BBox` = `/Rect`), so a turned page needs nothing special.
  Highlight: filled quads with `/BM /Multiply` in a non-isolated transparency group (text under it stays dark);
  underline / strikeout: a line per quad 1/16 of its height wide, 0.14 / 0.43 of the height above the feet of
  the glyphs, along the text.
- **Way the text runs** (#66, `text::TextDir`): every character of `PageText` has a direction as seen (Right,
  Down, Left, Up) = PDFium's `FPDFText_GetCharAngle` (degrees clockwise in user space; 270 for text running up
  a page) plus the `/Rotate` of the page, rounded to a quarter turn when within 10° (a slanted glyph counts as
  Right). `PageText::lines` merges neighbours that run the same way and share a line (across the line: vertical
  overlap for sideways text, horizontal for text running up / down), so a column of text is one `TextLine`
  instead of a box per character; `line_rects` (selection, Find) is its rectangles. `Copied` (Copy / mark job of
  the worker) carries `TextLine`s and `Markup::quads` keeps the direction **per quad**, so one selection is one
  comment however its lines run. Reading `/QuadPoints` (`edit_parse::quad_dir`) takes the direction only from
  corners in our order (top edge along the text, left edge a quarter turn clockwise from it – what PDF-XChange
  Editor writes for text turned on the screen, checked 2026-12-09); any other order (e.g. the counter-clockwise
  one of the specification) stays Right, so a recoloured mark of another program is not drawn turned. A note is written with
  `/F` | 28 (NoRotate), `/Name /Comment` and `/Rect` hanging from the view's top left corner
  (`note_rect`); its stream is an upright 20 x 18 bubble scaled to the note. Checked by rendering with PDFium on
  a cropped page in all four turns (`pdf/markup_tests.rs`), also (`pdf/edit_textrect_tests.rs`) that the line rectangles of PDFium's text
  (Copy / Find) are the view coordinates of the session: on a page turned by 90 / 270 a line of the file runs
  down / up the screen and is one line with that direction (#66).
- **Typewriter boxes of PDF-XChange Editor** (checked with version installed in 2026-12): `/IT
  /FreeTextTypewriter` (lower-case w), CR in `/Contents`, `/Rotate` on turned pages, family in `/DS`, no
  padding inside `/Rect` – so `PADDING` is added around such a box when it is read, and its text does not
  move or wrap differently. It edits our boxes and keeps `/MMFont` and `/DS`.
- **Refused files** (`EditSession::load`): no `%PDF` at offset 0, unreadable, cross-reference table rebuilt by
  scanning, still encrypted. A DocMDP certification that forbids annotations is only reported (`certified()`).
- An update keeps the old bytes: deleted or replaced text stays recoverable in the saved file.
- **Worker** (`pdf/protocol.rs`, `pdf/backend_edit.rs`): `PdfService::prepare_edit` reads and parses the file on
  a thread of its own (as #58: it needs no PDFium) and hands the session to the worker, so the service keeps
  path and password of every open document in memory. The worker refuses a file changed on disk since it was
  opened, a document whose permissions forbid annotations or whose page count differs, and then shows it **from
  the base of the session** (`Composite`: base + tail, read without copying). Every change rebuilds the tail and reopens the
  document; page size and annotation count are compared with the session on the first change of a page, the
  count after every change – a mismatch takes the group back. Edits are not allowed while the document is
  printed; the cache trim of #26 reopens an edited document the same way.
- **Reading base + tail:** `pdfium-render`'s read callback calls `read` once per block, so `Composite::read`
  must fill the whole buffer across the boundary (the planning spike did not).
- **Showing changes:** `RenderSpec::revision` counts the changes of a page (`DocView::revisions`); tiles and
  thumbnails of the older revision stand in until the new ones arrive.
- **Memory (#64):** an edited document costs little more than an open one (a scan of 130 MB: +1 MB for the session,
  it was +430 MB with the copies).
  - **The base stays on disk** (`edit/base.rs`): a file of at least `MIN_ON_DISK` (16 MiB) on a fixed NTFS drive is read
    through a handle opened with `FILE_SHARE_READ | FILE_SHARE_DELETE`, from before it is parsed until the session (and
    every `Snapshot`) is dropped. Nobody can write into the file meanwhile, so the bytes cannot change; renaming,
    deleting and replacing it (Save, `ReplaceFileW`) work, and the handle goes on reading the old file. Everything
    else is kept in memory as before: small files, network shares, removable drives, FAT, files somebody has open for
    writing, and other systems, where an open file can be overwritten. Never relax the share mode: Save writes the base
    again, a base that changed would destroy the document.
  - **No copy for `IncrementalDocument`:** `tail()` makes one for the moment of writing, with zeros of the length of
    the base (lopdf writes them through `SkipWriter` and counts positions with them; the pages of that memory are never
    touched) and the real last byte, and a shell of the parsed file (trailer, kind of table, encryption).
  - **The parsed file has no stream data** (`edit/slim.rs`): dropped after `scan`, except the XMP packet and, in a file
    with our page marks, the content of the pages. Code of the session that wants to read a stream of the file has to be
    added to the exceptions. A dropped stream is marked (`start_position`), and `tail()` refuses to write one.
  - Reading the file needs twice its size for a moment (the bytes and the parsed objects). The first change of a form
    field reads the whole base once (`sigfield::signed`).

### The user interface

- **State** (`editing.rs`, `editing/history.rs`, `editing/textbox.rs`, pure, tested): `DocEdit` per document – the annotations as the UI knows them,
  what is going on (`Active`: idle, selected, dragging, typing), the undo history and an outbox. The pointer
  only changes this state; `App::send_edits` sends the outbox after the central panel, and every request is
  answered in order (`answered`). Undo applies the previous value of one annotation; a refused change gives
  the typed text back (it is copied to the clipboard).
- **Tool** (`tools::TypewriterTool`): `PointerKind::Release` makes a drag one change; handles are a fixed
  size on the screen. Nothing happens on a document that is being printed.
- **Session on first use** (`app/edits.rs`): the first click asks `prepare_edit`; the click is queued
  and done when the answer and the font list are there. A failed preparation is remembered
  (`DocEdit::failure`), the file is not read again on every click.
- **Editor on the page** (`app/texteditor.rs`): an egui `TextEdit` with a layouter that puts a line break
  where `Font::layout` wraps (a space becomes `\n`, so cursor positions stay), the same font file added to
  egui under its own family, hinting off, and a size factor measured against our advance widths. The edited
  annotation is hidden from the tiles (`EditOp::Hide`) meanwhile.
- **egui and embedded bitmaps:** egui 0.37 draws glyphs of monochrome bitmap strikes (`EBLC` / `EBDT`, e.g.
  Calibri) as coloured pictures, white and not tinted – invisible on a white page. The copy given to egui
  has these tables removed from its table list (`fonts::drop_bitmap_strikes`); the PDF uses the original.
- **Fonts** (`fonts.rs`): scanned once on a thread when the typewriter is first chosen; a font file is read
  when first used, on a thread of its own, and kept (`FontCache`; a collection can have tens of MB, #61).
  What needs a font that is still being read waits for it: the style of new boxes and the editor of a
  new box keep the old font, the font of a selected box is read ahead (the editor of an existing box
  appears only with its font), a font picked in the style bar is applied when it arrives (to the box it was picked for, if
  that is still the current one), and `send_edits` holds back **all** changes of a document, so they keep
  their order. Save therefore asks for the bytes only once the document's outbox is empty.

## Comments pane (issue #13)

The plan is in `docs/issues/12-markup-annotations.md`.

- **The list without a session** (decision 4): `PdfService::list_annotations` reads and parses the file on a
  thread of its own (`edit::list_file`: `lopdf` load, `scan`, drop) and hands the `Listing` (annotations, page
  count, stamp) to the worker as `Request::Listed`. `PdfBackend::listed` answers `Response::Annotations`: with a
  session the session's list; otherwise the stamp must be the one PDFium opened (`Changed`), the page count the
  same (`Mismatch`), and without the annotation permission every entry becomes `View`. A damaged file is listed
  read only; an encrypted one is listed with its password (the strings are decrypted by `lopdf`). Looking at the
  comments keeps no parsed document (#64).
- **Same keys:** `list_file` and `EditSession::load` both number with `scan` (tested), so a key of the list
  names the same annotation in a session read from the same file (same stamp).
- **UI states** (`panes::CommentList` in `PaneState`): `Unknown` → `Loading` → `Loaded` / `Failed`. Asked for
  only for the active tab while the pane is shown and the document has no session (`App::want_comments`), one
  document at a time (`App::listing`). `Failed` is final until the document is moved (Save / Save As reset the
  list), so a file changed on disk is not read again every frame. When the session is ready the pane shows
  `DocEdit` instead and the listing is dropped.
- **Actions** (`editing/comments.rs`, pure, tested): `DocEdit::request(op, stamp)` runs an action of the pane at
  once with a session, or queues it with the stamp of the list it came from (one action, next to a queued
  click of the typewriter). The queue starts the session (`App::run_queued`, called every frame whatever the
  tool); the action runs only when the session's stamp is the list's, otherwise it is dropped with a message.
- **Picked and written:** `DocEdit::picked` and the comment draft are separate from the typewriter's `Active`,
  so the per-frame end of typing for other tools does not touch them. The comment becomes one change when the
  field is left or another row is picked (`finish_comment`); Save, Print and closing send it and keep the field
  open with the sent text (`finish_all` → `commit_comment`), so a field that still has the focus cannot send the
  old text back. Undo / redo close it. `unsaved()` counts a draft that says something new. A text box is typed on
  the page instead: *Edit text* makes the typewriter the tool and starts typing (`CommentOp::Type`). An action
  of the pane first ends the typing of a box (a later end would bring a deleted box back).
- **Deleting** takes the replies (replies to replies too, read-only ones stay) in one group: one undo step
  brings them back as replies (`Edited::meta` carries author, time and parent of what the changes left).
- **Marking text** (step 5, `app/selection.rs`, `tools::MarkupTool`): the rectangles of a selection come from the
  same page walk as Copy: `Request::CopyText` answers `Copied { text, rects }` (`PageText::copy`, both from one
  `PageText`), and a `CopyJob` has a `Purpose` (clipboard or mark). Marking has a job slot of its own
  (`App::mark_job`), so Ctrl+C does not cancel it. When the text of every selected page is known the marks are
  made at once (`known_selected_rects`). `editing::markups` makes one `Markup` per page with lines (a page
  without text is left out, or the whole group would be refused); `DocEdit::mark` adds them as one group (one
  undo step), ends the typing of a box first, and queues them until the session is ready. The file is read
  while the pages are walked (`App::prepare_session`); queued marks and pane actions run in `edit_ready`, so a
  tab that is not active gets them too. A file that could not be prepared, or a document being printed, is
  refused before the walk. A refused group puts nothing on the clipboard (empty comments are not "lost
  text"). The tools select like Select Text and mark on the release of a drag or on a double click
  (`ToolContext::action` → `ToolAction::Mark`); the command marks a selection at once and only chooses the
  tool without one. Colours per kind are in `Config` and chosen in the bar of the tool.
- **Comments on the page** (step 6, `tools/comments.rs`, `app/markup.rs`): `DocEdit::hit_comment` finds a sticky
  note before marked text before other kinds (the smallest one), never a text box (the typewriter's, `hit`
  stays FreeText only) and never a reply (it is not drawn as a note). The markup tools pick with a click that
  selects no text; the Sticky Note tool picks a comment or places a note (`note_click`, `NOTE_SIZE` with its top
  left corner at the click, kept on the page) and drags a note (`note_press` / `move_to` / `end_move`, a state
  of its own beside `Active`, which the typewriter's per-frame clean-up would end). Before the session these
  clicks are queued (`Queued::NoteClick`, `Queued::Pick`) and decided once it is there, so a click on an
  existing note never places a second one. A placed note answers with `Waiting::Place`: its comment is opened
  and `focus_comment` makes the shell show the Comments pane and the pane focus the field (not on redo). While
  a comment is written, a press of the Sticky Note tool only ends it (`swallow_note`, as the typewriter's
  click that closes a box). The picked comment is outlined on the page (`canvas::comment_overlay`), Delete
  removes it and Escape lets it go (`comments_frame`, markup and note tools, no text field focused); its menu
  offers the colours, Edit comment and Delete, disabled while the document is printed
  (`Tool::changes_document` blocks the pointer of the note tool then).
- **Hand tool picks comments** (#68, `HandTool`, `app/markup.rs`): the Hand tool is the default tool and an edit
  session reads and parses the whole file (#64), so a click on a comment must not prepare one. The
  canvas senses clicks for a tool whose drag scrolls (`Sense::click()`: egui gives the drag to the scroll area
  and only a click without a drag to the canvas) and passes it only `Click` events. With a session the click
  picks from it (`hit_comment`); while one is being read it is queued (`pick_at`); without one it picks from
  the list the Comments pane read from the file (`DocEdit::hit_listed`, `ToolContext::listed`; the ranking is
  the pure `editing::hit_in`, shared with `hit_comment`). When that list is not there yet the tool asks for it
  (`ToolAction::PickListed`) and `DocView::pick_waiting` keeps the point until `comments_frame` can decide it
  (`want_comments` again while the single listing slot is busy). A right click that finds no list asks for it
  the same way (`Tool::menu_missed`) and the comment is picked, so the next right click opens its menu. The
  outline of a comment picked from the list comes from the list (`comment_overlay`). Every action of the menu
  and Delete go through `DocEdit::request(op, stamp)` (`access_listed` gives `None` with a session, so the
  markup tools act at once as before; the list's file otherwise, and `run_queued` prepares the session first).
  Edit comment requests `CommentOp::Edit` and sets `focus_comment`.
- **The latest value** (`DocEdit::pending` / `latest`): a change made before the answer to an earlier one starts
  from the value last asked for, not from `notes` (which the answer updates). Without it a colour chosen with the
  click that also leaves the comment field (the comment change is still on its way) sent the old comment back,
  and a note dragged twice jumped back. `sent_keys` tells which annotations a request on its way changes; an
  entry is dropped when its answer (or refusal) arrives and no later request changes the annotation again.
  Picking, hit testing, outlines and the comment field use the latest value too.
- **`/Subj`** of a mark or note made here is its kind ("Highlight", "Underline", "Strikeout", "Sticky Note"):
  PDF-XChange Editor shows it as the title of the comment ("Untitled" without it). One of the file keeps its own.
- **Author** (`Config::comment_author`, Preferences → Documents → Comments, empty by default): sent with every
  `EditOp::Apply` and set on the session (`set_author`); only annotations made in the session get it, written
  as `/T` (also for text boxes), so a comment of the file is never given one.
- **Shown:** rows by page, top to bottom, replies under their parent, oldest first (a reply in a circle is
  still shown); time in local time; `/M` is the time of the session's change only while the value differs from
  the file (undo back to the file shows the file's time).

### Hand click on a page without comments (issue #70)

`App::pick_listed` first asks `Request::AnnotCount` (`PdfBackend::annotation_count`: annotations that are not links,
popups or widgets; the default says 1) and keeps the answer per page in `DocView::comment_pages`; the list of the file
(`want_comments`) is read only for a page that has comments. Form documents read it at open anyway (#15).

### Replies and review states (issue #69)

- `StickyNote::state` (`/State`, empty for a plain note) and `StickyNote::parent` (the key of the annotation a **new**
  note replies to; `apply` copies it to `Meta::parent` when the entry is created and ignores it afterwards).
- `tail()` turns `meta.parent` into an object number (`ids` of the same update, or the slot id of an existing parent)
  and writes `/IRT`, `/RT /R` (+ `/StateModel (Review)` and `/State`) with an empty appearance
  (`markup::empty_appearance`): a reply is listed, not drawn. Replies read from a file keep their dictionary.
- `CommentOp::Reply` (opens the comment field, `Waiting::Place`) and `CommentOp::SetState` (an ordinary change);
  `Row::review` is the state of the newest child that has one. `/RT /Group` replies are still shown as replies.
- Not tried against PDF-XChange's own layout (no reply made there); the keys follow the PDF specification.

## Saving (issue #14)

The user's view is in `docs/saving.md`.

- **No rebase after a save.** The edit session keeps the file as it was first read for the life of the tab, and
  every save writes *that base + one update with all current changes* (`snapshot`). Annotation keys, the undo
  history and the session need no care, nothing is parsed again, and the file does not grow with every save.
  The price: a saved file is not a prefix of the next one (only the originally opened file is a prefix of
  all of them). The plan's "the saved bytes become the new base" was dropped for this.
- **Unsaved** (`DocEdit::unsaved`): the boxes differ from those of the last save (`mark_saved`), a change is on
  its way to the worker, or a box being typed says something new. The boxes of a save are taken when the
  snapshot arrives: the worker answers in order, so they are the ones in the bytes.
- **Order:** `App::ask_snapshots` runs after `send_edits` flushed the outbox, so the box finished by the
  command is in the file; a refused change drops the save.
- **Writing** (`save.rs`, tested, own thread, never the worker – see #58): temporary file in the folder of the
  target, `sync_all`, then `ReplaceFileW` (keeps rights, attributes and streams) or `rename`. Save checks the
  stamp of the file (before and after writing the temporary file) against the one it was read or saved with;
  Save As does not. `ReplaceFileW` without a backup name can fail after removing the old file: then the
  temporary file is renamed into place, or kept and named in the message.
- **Moved** (`PdfService::moved`): after a write the service and the worker learn path and stamp. A document
  that is not edited is reopened from the new file; an edited one is in memory.
- **Tab menu** (#87, `app/tabmenu.rs`, `dialogs/docprops.rs`, `pdf/fileinfo.rs`): right click on a tab returns a
  `TabCmd` for *that* tab, run after the strip is drawn. **Rename / Move** are a worker job (`PdfService::relocate`,
  `PdfBackend::relocate`, `Response::Relocated`): PDFium keeps a file it reads open and Windows does not rename an
  open file, so the worker drops the document, `fileinfo::move_file` renames (copy + delete across drives, never over
  an existing file) and the document is read from the new place again (an edited one is re-made from memory first).
  The UI then updates the tab (`path`, `lexical`, `canonical`), recent files, `edit.stamp` and the session, and tells
  the service (`PdfService::relocated`). Blocked (with a hint) when the document has unsaved changes, is recovered,
  saved, printed or not open yet (`relocate_blocked`); `DocTab::relocating` guards the time in between.
  **#92 additions:** *Close Other Tabs / to the Right* are `App::request_close_tabs` (`saving/closing.rs`, `Then::CloseTabs`
  through the same `Closing` machinery as closing the window, the clicked tab is re-activated afterwards; refused while
  another closing question is open). *Tab Title Style* is `tabs::TitleStyle` + `tab_label` (`Config::tab_title`).
  *Copy File* / *Move to Trash* live in `shellfile.rs` (`CF_HDROP` block, `SHFileOperationW` with
  `FOF_ALLOWUNDO | FOF_WANTNUKEWARNING`; 64-bit Windows only, stubs elsewhere). Trash closes the tab, sends
  `Request::Release` (answered by `Response::Released` after the worker closed the document) and only then moves the file
  (`App::trashing`); on failure the file is opened again.
- **Tab drag** (#86, `app/tabs/strip.rs`): `TabDrag` is made when a drag starts, from the tab rectangles of the last frame
  (`App::tab_rects`, nothing shifted yet). `drag_target` (pure) counts the other tabs whose middle is left of the pointer;
  a gap of the held tab's width is opened before the tab at that index, every gap width animated with
  `animate_value_with_time` (0.12 s; 0 when `Config::animations` is off or `motion::system_reduces_motion()` – Windows
  "Animation effects" off). The held tab is drawn faint in place and a ghost follows the pointer on a tooltip-order layer;
  the cursor is Grabbing; Escape (consumed only while dragging) sets `cancelled`, the drop then moves nothing. Idle: no
  repaint request after the gaps are closed (0 ms CPU in 3 s measured). Detaching a tab into a window is #130.
- **Document information** (#91, `pdf/edit/info.rs`): `EditOp::Info(InfoFields)` → `EditSession::apply_info` keeps the
  current and the file's values; `tail()` writes `/Info` (same object when indirect, else a new one named by the
  trailer) and, when the catalog has `/Metadata`, the packet (dc:title / dc:creator / dc:description / pdf:Keywords /
  xmp:ModifyDate, element or attribute form; the stream is written without a filter). The worker reads the document
  again (`rebuild`), the answer `Edited::info` (an `InfoChange` with base / before / after) is a `Step` of the history
  (`Step::info`); `DocEdit::info` is `None` while it equals the file's, so undoing everything is clean again.
  The Properties window re-asks the worker after an answer and the tab title (`DocView::title`) follows.
  **Duplicate** = `start_copy_full(.., open = true)`: the copy-with-changes path of *Save a Cleaned Copy*, opened in a
  tab when written (the one-tab-per-file rule stays). **Properties** (`PdfBackend::properties`, `Response::Properties`)
  reads the Info entries, version and file size on the worker; dates through `fileinfo::pdf_date_text`; read-only
  (editing: #91). Open folder uses `explorer /select,"<path>"` through `raw_arg` (quoting by hand).
- **Closing** (`app/saving/closing.rs`, `dialogs/unsaved.rs`): `request_close_tab` is for the user's paths, `close_tab`
  stays for internal ones (tabs without a document). `guard_window_close` (in `App::logic`, so it also runs for a
  minimized window, #148) cancels the viewport's close request while something is unsaved or being written; the updater restarts through the same flow. `advance_closing`
  asks about one document at a time and waits for its write. The question is always on top: a native window
  that is only opened gets covered by the main window. A dirty document is not closed by `fail_tab`.

## Page organisation (issue #16)

The plan and the decisions are in `docs/issues/15-page-organisation.md`; the user's view is `docs/organize.md`.

- **Page model** (`pdf/edit/pages.rs`, pure): a page is a **slot** (its index in the file as read; inserted pages
  get further slots later). `PageState { order, turn }` = the slots in view order + the extra turn of a slot
  (90 / 180 / 270). Operations (`rotated`, `deleted`) return a new state; **undo is applying the old state**
  (`PageOp::Set`), so do / undo / redo are one code path. A *view index* is the position in `order`.
- **Session** (`pdf/edit.rs`, `edit/pagestate.rs`): `Entry::page` is a slot; the boundary converts. `annotations()` / `Applied` /
  `page_of` / `annot_count` / `view_size` speak view indexes, `apply` ignores the page of an old value for an
  existing key (a new annotation names a view page and is converted), so annotation steps made before a move
  still undo. A deleted page's annotations are not listed and cannot be applied until the page comes back.
- **Page labels** (`pdf/edit/labels.rs`, #71): `/PageLabels` is keyed by page *index*, so `relabel(old, order)` computes the
  ranges for the new order (pure; each page keeps its label, merged into runs of consecutive numbers; a page of another
  file continues the one before it). `EditSession::write_labels` rewrites the catalog next to `write_tree` (only when the
  order changed or labels were set, #107; no labels → nothing written; unreadable tree → `/PageLabels` removed); `clean::keep_labels` does the
  same for Extract Pages. Rotate alone never touches the catalog.
- **Delete Pages** (#252, `app/dialogs/delete_pages.rs`): `open_delete_dialog(pages)` fills in the range; the pages are sorted
  and counted once before the "all pages" check. The window keeps the slots the numbers were typed for; when they change,
  Delete waits until the new preview was drawn.
- **Page menu** (#255): a right click remembers `tools::ClickedPage` (page, slot, number of pages); `still` gives the page only
  while all three are so, and is asked when the menu is drawn and again when the choice is done, so a page number that
  means another page meanwhile deletes nothing.
- **Page preview** (#252, `app/page_preview.rs`): `PagePreview` shows one page of a list with arrows. It knows no tab: the caller
  gives the document id, the pages, their sizes and revisions (`PreviewSource`), draws with `ui` and then calls `ask`, which
  requests one picture at a time (the shown page, the next, the one before). `App::page_previews` lists all of them:
  `thumb_rendered` offers them an answer first, each takes only the request it waits for, and `pages_answered` makes them
  forget their pictures.
- **Number Pages** (#107, `app/dialogs/number_pages.rs`): the labels the user sets are part of `PageState`
  (`labels: Option<Arc<LabelSet>>` = the ranges and the slot order they were made for), so undo / redo
  (`PageOp::Set`), the unsaved `*` and later page operations need nothing of their own. `PageOp::SetLabels`
  makes it (refused when `labels::is_sane` says no; plain numbers from 1 are stored as *no ranges* =
  `/PageLabels` is removed). `EditSession::ranges_now` relabels the set (or the file's tree) to the current
  order, mapping by the *origin* slot so that a replaced page keeps its label; `write_labels` writes that and
  `EditSession::label_ranges` hands it to the dialog (`EditInfo::label_ranges`, `Reorganised::label_ranges` →
  `DocEdit::label_ranges`). `tail()` therefore writes the catalog also when only the labels were set.
  `labels::format` is the preview; a test compares it with what PDFium reads (letters repeat: `z`, `aa`, `bb`).
  A step that changes labels only keeps the view, the selection and the caches (`DocView::reorganised`).
- **Page labels in the UI** (#80): the engine reads them with `PdfDocument::page_label` (vendor patch, `FPDF_GetPageLabel`, see `vendor/pdfium-render/PATCHES.md`); `pdfium::page_labels` gives one label per page, or **nothing** when no page has a label of its own (`pagelabels::worth_showing`). They come with `DocInfo::labels` (open) and `Reorganised::labels` (read from the rebuilt document after every page operation, so `relabel` is not duplicated), live in `PaneState::labels`, and `pagelabels::{label, resolve}` (pure) serve the status bar's page box and `paint_thumb`.
- **Turned pages:** the positions of an annotation are those of the page as turned when it was made
  (`Entry::turn`; 0 for the file's). It is editable only while the page has that turn (`Access::View`
  otherwise), so a step is always applied in the frame it was made in (the history is linear, a page step is
  undone before older annotation steps). `tail()` writes the annotation with `Page::turned(entry.turn)` and
  the page with `/Rotate` = file + turn.
- **Writing** (`EditSession::tail`, `write_tree`): the order of the file kept -> the tree is not touched, a
  turned page gets its own `/Rotate`; otherwise the **root `/Pages` object is rewritten flat** (same id, the
  catalog stays) with `/Kids` / `/Count`, and every page that hung from another node is rewritten with
  `/Parent` = root and the inheritable keys (`Resources`, `MediaBox`, `CropBox`, `Rotate`) copied from its old
  ancestors (unresolved, so a shared `/Resources` stays a reference). Old inner nodes stay in the file,
  unreferenced. Deleted pages stay in the file too (#60 removes them).
- **Worker** (`backend_edit.rs::apply_page_op`): `EditOp::Pages(PageOp)` -> session -> `rebuild` (reload
  composite, compare the page count and the size / annotations of the ends and of changed pages) -> on a mismatch
  the state is restored. `Editing::checked` is reset (its numbers mean other pages now), `Source::pages` /
  `touched` follow the new count (the #26 trim reopens an edited document from memory, base + tail, so a
  document with unsaved page operations is never reopened from its file; tested with a tiny `cache_limit`).
  `Edited::reorganised` carries the sizes, `from` (new view index -> old one when the picture is still right)
  and the annotations with their new view indexes. Permissions: `assemble_bit()` (vendor patch of
  `pdfium-render`; also AES-256) is read at install (`EditInfo::pages_allowed`, `EditError::PagesForbidden`).
- **Jobs in flight** (`protocol.rs::Layouts`): the service counts a *layout generation* per document, bumped when a
  `Pages` edit is sent; every request that names pages (render, thumbnail, outline, text, copy, find) is stamped
  with it and the worker **drops** one whose stamp is old (no answer). The UI forgets what it waited for
  (`DocView::forget_in_flight`) on every answer to a page operation, refused ones too.
- **UI** (`editing.rs`, `app/organize.rs`): `Step { changes, pages }` (a page step has no changes);
  `Out::Pages`, `Waiting::Pages`; `DocEdit::request_pages` waits for the session (queued) and is refused while
  anything is on its way; while a page operation is pending, `push_apply` drops annotation changes (they name
  the old numbering). `Saved { notes, pages }` makes a page operation unsaved and undoing everything clean.
  `DocView::reorganised` re-keys the tile, thumbnail and preview caches (`TileCache::rekey`, LRU order kept),
  the text cache and the revisions through `from`, gives changed pages a fresh revision, follows the current
  page, clears selection and Find (the Find is started again), asks for the outline again.
- **Thumbnails pane** (`panes/thumbnails.rs`): `PaneState::selected` / `anchor`; Ctrl / Shift click, a right click
  menu, the Delete key while the pointer is over the pane; the operation goes into `DocEdit::request_pages`.
- **Replace Pages** (#103, `app/dialogs/replace.rs`, `app/page_copy.rs`): no new page operation.
  Replace reads the other file like Insert Pages and sends `PageOp::Replace` (#90), the pages to replace named by slot
  from the click on, so a reorder while the file is read does no harm. For *Keep the
  comments* the old pages must be as shown (comments of the session, turns, inserted pages), so `page_copy` asks the
  worker for a `Snapshot` as a save does (after the outbox; a save asks after it, and both are refused while the other is on
  its way) and a `pdf-pages` thread opens it. The worker answers in order, so when the bytes arrive `view_of_slot`
  gives their page numbers. *Keep the comments* is `ImportSet::adopt_annotations`: the annotations of the old
  pages (same walk as `take`, links and widgets left out) are appended to the new pages of the set before the
  replacement, so they are ordinary imported comments and `Set(before)` still undoes everything; moving the
  session's entries to the new slot would not be undone by a `PageState`.
- **Layers of inserted pages** (#207): `ImportSet::layers` is the `LayerPart` of `merge_layers.rs` (of the kept comments too), shifted
  into the `Pool` of the pages. `tail()` lists the layers of the pools that have a page shown in `/OCProperties`
  (`add_to_catalog`): each one by name in `/ON` or `/OFF`, so the base state of the document does not matter; what the document has
  stays. Undo needs nothing: a pool without a shown page is not written. A document with layers and no `/Order` gets none.
  `/StructParents` and `/StructParent` of copied objects go. `marks::layers` does not reuse a mark layer the file hides.
- **Duplicate Pages** (`PageOp::Duplicate`, `pdf/edit/duplicate.rs`, #143) happens in the session, without a snapshot: a copy is a new slot
  whose dictionary refers to the **same** `/Contents` and `/Resources`, with the turn, crop box and marks of the original copied in the
  `PageState`. Its comments are its own: dictionaries under new numbers in a pool of the copy (appearances stay shared), entries with the
  same `original` / `current`, new `/NM`, replies pointed at the copied parent; links, fields and popups are not carried. The new slot
  joins the pools of its original, so they are written while either page is shown: look an object of a page up in **all** pools that
  have the slot. Whatever rewrites a page of a saved file must give the page objects of its own, not change the shared ones
  (tests: `edit_duplicate_saved_tests.rs`).
- **Inserted and blank pages** (`pdf/edit/import.rs`, #16 step 3): `Source::open` / `take` run on a thread of their
  own (`app/dialogs/insert.rs`; a file with a user password is refused with `EditError::Encrypted`, the window then shows a
  Password field and passes it only to that thread – a wrong one is `EditError::WrongPassword`, #73) and produce an `ImportSet`: the chosen pages with the inheritable keys written onto
  them (all four explicit, a missing `/CropBox` = the media box, so the root they go below cannot change them),
  what ties them to their file cut off **before** the objects are collected (`/Parent`, `/StructParents`, `/B`,
  `/AA`; Link / Widget / Popup annotations; `/P`, `/Popup`, `/Parent` of the others – an annotation that is an object of the file stays an object of the set, with `/IRT` kept when the annotation it replies to goes along too, else cut (#72); a reference to a page, a page
  tree node or the catalog becomes null, so a stray reference cannot pull the whole file in), numbered `1..=size`.
  The session only adds an offset (`EditSession::inserted_state`): object numbers are **reserved** for the session
  (`reserved`, starting at the file's highest number), the page gets a slot after those of the file, its
  dictionary lives in `inserted`, its other objects in a `Pool` that `tail()` writes while one of its pages is
  shown. `tail()` raises `update.max_id` to `reserved` right after `new_from_prev`, before fonts and annotations
  take numbers. `PageOp::Insert` carries the set, `PageOp::Blank` makes a one-object set the size of the page it
  follows as shown; undo / redo are `Set(state)` like every page operation (slots are never reused, so redo is
  byte-identical). The UI shows the first page that came (`pages_answered`). The annotations that came are numbered by the same code as a file's: `scan::Scanner::page` reads them from a small `Document` made of the set's shifted objects (`inserted_state`), so they have keys, replies linked (`Meta::parent`) and entries whose `Slot::id` is the shifted object of the pool. `tail()` writes the pools **before** the annotations, so a changed comment overwrites its pool object.
- **Runs and waits during a page operation** (#152): `PdfService::edit` with `EditOp::Pages` bumps the
  document's layout number and the worker drops the queued jobs that name pages, without an answer – also
  when the operation is then refused. Everything that waits for such an answer is told in
  `App::pages_answered` (organize operations, Crop, their Undo / Redo all arrive there): Export Images and OCR
  are stopped with a message when a page looks or stands differently (they name pages by number), else they ask
  for their strip again; Enhance Scans draws its current page again (found by its slot); Crop Pages asks for
  its picture again; the links of a page asked for are asked again; a search that runs is cleared (and started again when in view); bookmark generation and
  Link Web Addresses are stopped. A new waiter for a page answer belongs there too.

### Crop Pages (issue #104)

- **State:** `PageState::crop` maps a slot to its new `/CropBox` (`CropRect`, thousandths of a point, so states
  compare exactly); only boxes that differ from the file's are listed, so undo, redo and the unsaved `*` need
  nothing of their own. `PageOp::SetBox` names pages by slot and takes the part to keep in view points of the page
  as shown (`None` = the media box); `EditSession::cropped_state` clamps it, refuses slivers (`MIN_CROP`) and
  answers `EditError::Unchanged` when nothing would change. `tail()` writes `/CropBox` after `write_tree`, so it
  wins over one inherited from a node the page left. `/MediaBox` is never touched.
- **What assumes the visible box:** every view coordinate (`PageGeometry::visible` = crop ∩ media). PDFium
  (sizes, rendering, text, links, printing) reads the written file, so it needs nothing. In the session,
  `shown_geometry` includes the crop. The **values of annotations** count from the corner of the box: an `Entry`
  keeps the box it was made in (`Entry::crop`, like `Entry::turn`), `tail()` writes it with that box, and
  `annotations()` / `apply()` move the values by `crop_shift` (`Annot::translate`); `unshift` returns a value
  that did not move to the entry's exact numbers. Fields are read from their `/Rect` with the geometry shown.
- **UI:** `tools/crop.rs` (drag → `ToolAction::CropDrawn`), `app/dialogs/crop.rs` (window, shading over the
  pages), `cropbox.rs` (margins, units, content box of a bitmap; pure). White margins: one render at a time
  through the worker (`CROP_REVISION`, longer side 800 px, never dark), kept per slot until the pages change.

## Header, footer, watermark, Bates (issue #106)

- **State:** `PageState::marks` (slot → `Arc<Vec<Mark>>`, marks added in this session) and `PageState::stripped`
  (slot → bits of `MarkKind` taken off what the file has), so undo, redo, the unsaved `*` and page operations need
  nothing of their own. `PageOp::Mark { marks, replace }` / `PageOp::Unmark { pages, kinds }`. A `Mark` holds the
  texts already resolved for its page and an `Arc<MarkLook>` shared by the run (font, fixed-point numbers, so that
  states compare exactly).
- **Writing** (`pdf/edit/marks.rs`, from `tail()`): one content stream per mark, `/OC /MMLayer BDC q … Q EMC`, its
  dictionary tagged `/MMPdfEditMark` (kind) and `/MMPdfEditBehind`; the file's own content streams stay untouched
  between tagged `q` / `Q` streams. One OCG per kind (tagged the same, added to `/OCProperties` keeping what is
  there), one font subset, one `ExtGState` per opacity, one image per picture. The place is computed from the page
  as shown **when the tail is built**; the drawing is in view coordinates, mapped by one `cm`.
- **Removing:** tagged streams are dropped. A page whose streams another program joined is decoded and the
  marked content of our OCGs is cut out (`cut`).
- **Permissions:** the worker asks for the *modify* bit (`may_modify`, vendor patch `modify_bit`), not *assemble*.
- **Cost:** 300 marked pages add about 120 KB and `tail()` takes ~10 ms (release), so there is no progress bar.
- **UI:** `app/dialogs/marks.rs`, `markset.rs` (settings, presets in `Config`, texts per page; pure). The font and
  a watermark picture are loaded on their own threads before the operation is sent.

## Split and Merge (issue #105)

- **Split** (`pdf/edit/split.rs`, pure): `Splitter::open` reads the file once; `plan(SplitBy)` gives the parts
  (`every`, `ranges`, `from_starts` for the top-level bookmarks, `by_size`), `part_names` the file names
  (sanitised for Windows, unique regardless of case). `part(pages)` clones the `Document`, takes out bookmarks
  that lead to other parts (`prune` + `outline_io::write`; numbered destinations are rewritten as references) and
  calls `clean::write_document`, the writer Extract Pages uses (`Security::Keep`). Sizes are estimated: the bytes
  of the objects reachable from a page without crossing into the page tree, shared ones once per part.
- **Merge** (`pdf/edit/merge.rs`): `Merger::add` takes pages with `Source::take` (one source in memory at a
  time), shifts the set behind the objects already taken and collects a new outline whose slots are page indexes
  of the result; `finish` writes a flat `/Pages` root, catalog and outline and drops unreachable objects.
- **What a merge carries** (#145, `merge_form.rs`): `Source::take_linked` shares the code of `take` (Insert, Replace and
  Duplicate Pages pass no `Linker` and stay as they were). A page taken twice cuts the list into runs, each taken like a
  source of its own, so no annotation is shared. `Copy::number` writes `Null` for any reference to a page, so a link's target is
  resolved **before** copying (`LinkSlot`) and `/Dest` is set when the pages have their place. Widgets come with exactly the
  field nodes above them (`/Kids` rebuilt, cycles cut); signed signature fields do not. `FormMerge` renames root
  fields (`name_2`), joins `/DR` (equal resources shared, others renamed and `/DA` with them) and writes `/DA` / `/Q` of a
  source onto its root fields. Labels: `labels::relabel` per run, a source without labels counts by position. Web
  bookmarks keep title bytes, colour and style through a small `Document` given to `outline_io::write` as `prev`.
- **Layers, attachments, tags** (#203): `take_linked` runs pages → `Linker::finish` → `Copy::finish` → `merge_tags::read` →
  `Copy::finish` → `merge_layers::read`, because the tags have to know which forms and annotations came along (`Copy::map`, `Copy::annots`
  for links) and the layers which `/OCG`s did. `Copy::blocked` holds the elements of the old tree, so no attribute pulls them in.
  - `merge_layers.rs`: one `/D` with `BaseState ON` and one `/OFF` list of all sources; `/Order`, `/RBGroups`, `/Locked`, `/AS` reduced to what
    came along. Later runs of the same source use the layers of the first one and only add what is new. `/OC` of links and fields stays.
  - `merge_files.rs`: clean file specifications, named by `/UF` / `/F` and not by the key of the tree (some programs write
    `Untitled Object` there); equal names with other data become `name (2).ext`.
  - `merge_tags.rs` (reads, never the old `/ParentTree`) and `merge_tags_join.rs` (`/Document` → `/Part` per run, new parent tree, roles, classes and IDs
    renamed on a clash). An element that lost pages loses `/Alt`, `/E`, `/ActualText`. Past the limits a source comes along without tags.
- **Owner password of a source** (#166): lopdf tries the empty password first and then ignores the one given, and
  `permissions()` is the raw `/P`, so `Source::open` checks the password itself when the file forbids assembling:
  `security::password_guard` is a small document with only `/ID` and the re-encoded `/Encrypt`. The owner's password
  makes `may_assemble()` true; another one is `WrongPassword` when the file opens without any, else the file stays
  `PagesForbidden`. Insert, Replace and Merge show their password field for both.
- `splitmerge.rs` adds the files (targets, progress + cancel flag, messages) for the window and the CLI
  (`cliconvert.rs`; neither path starts the PDF worker).
- **GUI:** a split is a `Job` of `app/saving/` with `derive.split`, so it gets the document as shown (the
  worker's `Snapshot`) like Extract Pages; its thread asks about signatures and existing files through
  `CopyEvent`. `app/dialogs/merge.rs` has its own threads (page count per file, then the merge) and never touches
  the worker. Files dropped while the Merge window is embedded go to it (`handle_dropped_files`): Windows gives
  no pointer position during a drop, so it cannot be told where they landed.

## Cleaned copy and extracted pages (issue #60, #16)

`pdf/edit/clean.rs` is pure: `clean(bytes, password, keep)` loads the file as it stands (the base followed by the
update of a session; lopdf follows `/Prev`) and writes it again.

1. `keep` (extract) rebuilds the root `/Pages` flat with just those pages in that order (each takes its inherited
   keys); otherwise the pages `get_pages` returns are the pages.
2. **Dead objects** are the `/Type /Page` objects that are not among the kept pages and the annotation-shaped
   dictionaries (`/Subtype` + `/Rect`) that no kept page lists in `/Annots` (a comment's popup counts as listed).
3. `scrub` takes every reference to a dead object out of every object, with the key as context: from a list
   (`Kids`, `Annots`, `Fields`, `K`, `Nums`, `Names`) the element goes, from a dictionary the entry (`/P`, `/IRT`,
   `/Pg`, …), from any other array it becomes null so a destination keeps its shape. Without this one bookmark
   would keep a deleted page alive through the next step.
4. `/Prev` and `/XRefStm` leave the trailer, `prune_objects()` removes everything not reachable from it (replaced
   contents, old annotations and their appearance streams, deleted pages), `renumber_objects()`.
5. Written with object and cross-reference streams; an **encrypted** file is encrypted again with the state lopdf
   read (`doc.encrypt`), as a plain table (the streams of the other layout are written unencrypted by the
   writer, so they are not used).
   A file whose XMP says `pdfaid:part` 1 (`declares_pdfa1`) is written as a plain table as well (ISO 19005-1,
   6.1.4; #192): the table type is set on the document and what a cross-reference stream left in the trailer is
   removed. Parts 2 and 3 allow the streams. The XMP may be UTF-16 / UTF-32: zero bytes are dropped before the search.

The count of `/ByteRange` dictionaries is returned as `Cleaned::signatures` (the copy cannot keep them valid).
Issue #60 says "warn first": the thread cleans in memory, and when there are signatures it sends
`CopyEvent::Signed` and **waits** for the answer of the UI (`rfd::MessageDialog`, Yes / No) before it writes
anything. A form field whose widgets are all gone is dead too (`empty_fields`, bottom-up), or its `/V` would stay
reachable from `/Fields`; `Names` / `Nums` are not lists (their pairs stay pairs, a dead destination becomes
`[null /Fit]`). In a tagged PDF a structure element is dead too when its page is dead and every content item and child
element below it is (`dead_structure` / `element_is_gone`, #74): bottom-up with the page inherited from the element
above, every child visited (one that stays must not hide the others), memoised per element, depth-capped; an element
with a marked-content reference on a kept page stays with its `/ActualText` / `/Alt`.
`app/saving/copies.rs`: a `Job` with `derive` is not a save: after the worker's `Snapshot` (base + tail + the password
of an encrypted file, `Secret` with a redacted `Debug`; a document that was never edited carries its path and
stamp instead, and the thread reads the file – never the PDF worker) a thread concatenates, cleans and writes the new file with `save::write`
(`Content::Bytes`), the tab, its path and its unsaved state stay untouched. The tests search the bytes **and every
decompressed stream** (also as UTF-16 and as hexadecimal digits, which is how comments are stored) for text of a
deleted page, a deleted comment, a form field value and a typed-then-deleted box.

## OCR (issue #20)

`ocr.rs` is pure: `OcrWord/Line/Page` (boxes in picture pixels), `OcrEngine` (`languages`, blocking `recognize`),
`dpi_for` (300 dpi, lowered so the longer side stays within 10 000 px, the limit of Windows.Media.Ocr),
`default_language`. `ocr_windows.rs` (Windows only; the `windows` crate is allowed for WinRT) joins the MTA, converts
RGB to BGRA and blocks on `RecognizeAsync`; it offers only languages whose OCR pack is installed. The window
(`dialogs/ocr.rs`) draws pages by strips like Export Images (`OCR_REVISION = u32::MAX - 1`), sends each picture to one
`pdf-ocr` thread, and collects `(page, OcrPage)`; a changed page count aborts. Output: a derived copy
(`start_copy_with`, `Derive.layers`), clipboard, or `.txt` (UTF-8 with BOM).

`pdf/edit/ocrlayer.rs::add_text_layer` runs inside `rewrite` (so encryption is kept and the file is read and written
once): the original content is wrapped in `q … Q`, the layer is a stream with `3 Tr` text, one word per `Tm` with
`Tz` fitting the box (the matrix includes the page rotation and crop box via `PageGeometry`). The font is a simple
Type1 with a made-up BaseFont, all widths 500, `/Differences` mapping every code to glyph `H` (PDFium drops a rotated
text object whose glyphs have no box) and a `/ToUnicode` for the real characters; more than 255 distinct characters
start another font. A name that is taken in the resources is avoided; inherited resources are copied onto the page.
Pages that already show text (`Tj/TJ`) are skipped and counted (`Cleaned.ocr_skipped`). Known limit: the OCR still runs
for such pages (they are only skipped when writing).

## Export of pages as pictures (issue #21)

`export.rs` is pure: `page_pixels(points, dpi)` (rounds, refuses more than `MAX_PIXELS` = 150 Mpx), `strips` (full-width
rows of at most ~6 Mpx, so no request is bigger than a viewer tile of a large page), `PageImage` (RGB, filled with the
strips, `encode` to PNG with the `png` crate or JPEG with `jpeg-encoder`, the dpi written as `pHYs` / JFIF density, #191), `file_name` (the number has as many digits as
the document has pages). Both front ends drive the same pieces:

- `cliconvert.rs` (`--convert png|jpg|txt`): the blocking loop of `cliprint.rs` – open, render the strips one by one,
  write; `txt` asks `Request::PageText` per page and writes `PageText::all_text` with a form feed between pages.
- `app/dialogs/export.rs` (Convert → Export Images…): a job in `ExportDialog` renders **one strip at a time** with
  `RenderSpec::revision == EXPORT_REVISION`, which `Response::Rendered` hands to `App::export_tile` instead of the tile
  cache of the viewer (the viewer never uses that revision). A finished page is encoded and written on a thread of its own
  (at most two wait at once), the strip after it is asked meanwhile. Cancel / closing the window drops the job; a strip
  that arrives later is not wanted any more (`asked` + page + tile are compared). Pages are as shown (page operations
  of the session included), dark pages are never applied.

## Passwords and permissions (issue #19)

`pdf/edit/security.rs` is pure. `clean_with(bytes, password, keep, &Security)` is `clean` with a third thing the copy
can change: `Security::Keep` (the encryption state read, as before), or `Security::Change(SecurityChange { current_owner,
new })` with `new: None` = remove, `Some(NewSecurity { open, owner, permissions })` = set / change.

1. `authorise` runs first: the file is loaded **without** a password and `authenticate_owner_password(current_owner)`
   must succeed – the open password does not count. lopdf tries the empty password while loading, so a file that opens
   without one (restrictions only) comes back already decrypted, without `/Encrypt`: the dictionary is put back from
   `EncryptionState::encode()` before the check (skipping it was a hole: anyone could strip the restrictions with an empty
   field). A file that was never encrypted has no owner to ask. `NewSecurity::check` is called there too (and by the window before the file dialog).
2. `check`: an empty owner password is refused when something is forbidden or when there is no open password either
   (every reader accepts the empty string as the owner password, which would defeat the restriction); a file with only
   an open password takes it as the owner password; the same word for both together with a restriction is refused too
   (the open password would be the owner's). `COPYABLE_FOR_ACCESSIBILITY` is always set.
3. `NewSecurity::state` builds an `EncryptionVersion::V5` (AES-256, R6) state; the **file key is 32 bytes from
   `getrandom`** (the OS), the salts lopdf takes itself. V4 is not offered: its key comes from the trailer `/ID`, which a
   file may lack. After `read_document` the in-memory document is decrypted, so *remove* just writes it without a state.
4. The rest is the cleaned-copy path (`prune_objects`, plain table for an encrypted file). `Passwords` never reach a
   `Debug` (`Security` prints only whether something is set).

**Filters of streams and strings** (v0.16.15, `pdf/stream_filters.rs`):

- *Change* and *remove* write the filters of every stream inline and without `Crypt` (`detach`): the new protection holds for all of
  them. *Keep* leaves them, a file may protect only some of its streams. Pages and stamps of another file follow the document that gets
  them, copies within one file keep their entries.
- What the trailer holds directly (`/Info`) becomes an object of its own when the output is encrypted (`trailer_to_objects`); strings are
  written with the filter of the streams.
- A stream whose content could not be decrypted, or whose filter the file does not declare, makes a rewrite, an import or an update that
  uses it end with an error instead of writing wrong content. A string that cannot be decrypted is taken as it stands: some producers
  leave strings unencrypted.
- `EditError::AddedReadable`, `AttachmentReadable`, `TextReadable`: the encryption of the file would leave what is added or changed
  readable. An update cannot change `/Encrypt`, so nothing is written; a cleaned copy can. For such a document no recovery record is written.

`app/dialogs/security.rs` is the window (a `ToolWindow`, state in `Config::security_window`): password fields are
`password(true)` with an `id_salt` that changes when the passwords are wiped (the undo history of a text edit would hold
them). Apply → `App::start_copy_of(None, security, …)` (the same file dialog, `Derive::security`, thread and
signature question as a cleaned copy); `CopyFailure::Clean(OwnerPassword | OwnerRequired)` reopens the window with the
message (`security_failed`). The document itself (PDFium, session, recovery) is not touched – there is no "change the open
file in place", which would mean reloading the PDFium document, the session and `Source::password`.

### Owner password of an open document (issue #172)

- `Request::Unlock` loads the document again on the worker and replaces `docs[doc]` (`unlock_document`): from memory
  (session base + tail) when it has an edit session, otherwise from its file, and only while its stamp is the one of the
  opened file. Nothing changes unless everything succeeded; refused while the document is printed.
- PDFium checks a non-empty password as the owner's first, then as the user's. A user password opens the file with the
  old permissions, so only a result with **all** rights (`Rights::all`) counts, anything else is `UnlockError::Password`.
- Then the `may_*` flags of the session and `Source.password` are updated and the picture cache is dropped. The session,
  undo and the view are not touched; a session refused with `Forbidden` starts again at the next change.
- `PdfService` holds the password (a `Secret`, never logged) until the answer and then makes it the password of
  `source_of`, which the threads that read the file again use. lopdf ignores it for a file that opens without one;
  `Source::open` checks it through `password_guard` (#166).
- Saving writes the encryption state the session has read, so the file keeps its restrictions.

## Recovery of unsaved changes (issue #62)

The user's view is in `docs/saving.md`; the plan is `docs/issues/61-recovery.md`.

- **What is kept** (`src/recovery.rs`, pure, folder as a parameter): the session is always *base + one update*, and
  the page operations of #16 live in that update too, so the record is `Header` (path, stamp of the file with
  nanoseconds, `prefix_len`, pid, time, pages) + the bytes that follow the prefix. **`prefix_len`**: the first bytes
  of the file on disk that are a prefix of the session's base. Never saved: the whole file; after a save the file is
  `base + tail`, so the base is still its prefix (no rebase). A recovered, not yet saved document has a base longer
  than its file (file + old tail): the record keeps `base[prefix_len..] + tail`, so recovery can repeat. File:
  `MMPDFREC1\n`, u32 header length, JSON, bytes; named by an FNV hash of `lexical_key`; written to a temporary file
  and renamed. `bytes_of` checks the stamp before and after reading the prefix.
- **Writing** (`app/recover.rs::recovery_tick`, every frame): per `Phase::Ready` document `DocEdit::revision`
  (bumped by every answered change) is compared with the revision written; after `WRITE_DELAY` (4 s) of quiet, or
  `MAX_STALE` (30 s) of continuous changes, the UI asks the worker for a `Snapshot` (the request Save uses: Save
  and recovery never ask at the same time, `ask_snapshots` waits while `RecoverState::asking`, and
  `snapshot_received` hands the answer to `recovery_snapshot` first) and a thread writes the record. Documents
  with a Save on its way, unsettled changes, or an empty tail are skipped. The record is removed when the document is
  clean (saved, undone), on `Don't Save` (`recovery_discarded`, and not written while the question is open), when the
  tab closes (`recovery_closed`; a write still going on is removed when it ends, `leftovers`) and, for the records of
  the own pid, at a normal exit (`recovery_exit`, not while Windows ends the session).
- **Restore**: `recovery_start` (a thread: `tidy` removes damaged and 30-day-old records and leftovers of dead
  processes, records of a living other pid are not offered, the stamp is checked) -> `dialogs/recovery.rs` ->
  `recover_chosen` (a thread: `bytes_of` -> `recovery-open\open-<pid>-<n>.pdf`) -> `recovered_tab`: a tab with the
  **original path**, `DocTab::read_from` = the copy (the worker opens that; PDFium and the session are made from the
  same bytes, so `install_session`'s page-count check holds), `DocTab::restored` (the stamp of the original, `prefix_len`,
  the copy). `DocEdit::restored` keeps it **unsaved** until `mark_saved`; `edit_ready` puts the original's stamp into
  `DocEdit::stamp`, so Save checks the real file. After a save `read_from` / `restored` are dropped and the copy is
  removed.
- **Windows ending the session** (`src/endsession.rs`, `unsafe`, `cfg(windows)`): the main window is subclassed
  (`SetWindowLongPtrW`, HWND from `CreationContext::window_handle`). `WM_QUERYENDSESSION` -> TRUE at once, an
  `AtomicBool` says `ending()`, a block reason is created when a record is stale (`set_stale`, published each frame;
  Create / Destroy only on the UI thread, as required) and the loop is woken; `recovery_tick` then `finish_all`s
  every document, writes without delay and calls `finished()` (also after `BLOCK_LIMIT`, 10 s). `WM_ENDSESSION`
  waits up to 4 s for running writer threads (`Writer` counter); FALSE (cancelled) resets. The window procedure only
  touches atomics. Verified by sending both messages to the test window (the record appeared in about a second
  instead of 4 s, the process stayed alive), also with the window minimized (#149); a real shutdown was not tried.
- **Minimized window** (#149, #150): eframe calls only `App::logic` while every window of the program is hidden
  (with any window shown, e.g. the Export or OCR window of its own, it runs `ui` itself), and records, saving,
  the session end and long jobs live in `App::ui`. `work_while_hidden` (in `logic`) then sends
  `ViewportCommand::RequestPaintWhileHidden` on every tick while something waits (eframe runs `ui`, about ten
  times a second at most): the session is ending, a save or copy job runs, a change is not yet answered by the
  worker (`!settled()`), a record is being made (`recovery_busy`) or is due (`RecoverState::due`, set by
  `recovery_tick`; until then only a delayed repaint is requested), or a job runs (`jobs_running`: print, export,
  OCR, enhance, scan, merge, bookmark generation, Link Web Addresses, the finds, copying and marking of text,
  page copies, Move to Trash). A job counts only while this program's code asked for a repaint
  (`repaint_causes` with a `src…` file; the request egui files for the command itself is not counted, it would
  keep the loop going): a printer waiting in its *Save as* dialog, and a run whose answer never comes (#152),
  cause no frames. Every condition must end by itself or be guarded like this. Two delayed requests of our own
  also count and end by themselves: the wait for a due record (at most `MAX_STALE`, 30 s) and the 1 s timers at
  the end of `ui`. A job that polls its thread (scanning) paints as often as it does in a shown window. Left out: the short reads that follow a click (Insert,
  Replace, page marks, stamps, attachments, comment import) and the updater.
- **Settings**: `Config::recovery` (default on), turned off -> `recovery_turned_off` removes the records.

## Forms (issue #15)

The plan is in `docs/issues/14-forms.md`, the user's view in `docs/forms.md`.

- **Font of a value (#211):** `FieldDesign::base_font` is the `/BaseFont` behind `FormFont::Other` in `/AcroForm /DR /Font`, read with the file
  and never written; it is cleared when the font changes. `editing/form_font.rs` `form_font_name` is the only place that names the font of
  a value (typing, copying, calculating, reset, import, properties). The name may not be installed: `send_edits` replaces it with the
  typewriter font, and `cover_missing_letters` does the same when the loaded font lacks a letter the typewriter font has. The name of the
  typewriter font is **empty** until one is chosen in the settings. `--convert fillform` and `refresh_looks` use one font for everything.
- **Decision: values live in the edit session.** PDFium's form-fill layer keeps typed values only in its own
  environment, and the document is reopened from memory after every change (and by the cache trim, and recovery),
  so it would lose them. Input is done in egui; PDFium only renders `/V` + `/AP`. Undo, saved state, Save, recovery
  (the tail bytes) and printing then follow from the annotation code.
- **Model** (`pdf/annot.rs`, `pdf/form.rs`): a widget is `Annot::Field(Field)` with one key from the same numbering
  as the annotations (`scan` numbers widgets too, so `list_file` and `EditSession::load` agree). `Field::group` is
  the object number of the terminal field node: widgets of one field share it. `/FT /Ff /V /DA /Q /Opt /MaxLen` are
  inherited up `/Parent`; the on-state of a button is a key of `/AP /N` (never assumed `Yes`). Push buttons and
  signatures get no entry; read-only widgets and streams as values are
  `Access::View`. `Annot::Field` is not a comment: `DocEdit::comments()` and the pane's list skip it, `hit_in` never
  hits it.
- **Multi-select list boxes** (#75): `FieldKind::List { multi }` + `Field::selected` (sorted indexes, so two choices with
  the same export value stay apart). `form::selection` reads `/V` (string or array) and `/I`; `/V` wins when they
  disagree, a value that is not a choice makes the field `View` (a change would lose it). `FieldOp::Pick` toggles one
  index against the latest state (never collapsed in the queue like `Set`); the write is `/V` (a string for one choice,
  an array for several or none, in choice order) + `/I` on the same node, and every selected row is highlighted in the
  appearance. The menu of `choices_menu` closes only on a click outside.
- **Combo box button** (`app/forms.rs`, #75): the arrow PDFium draws lies under the egui overlay, so `layer` paints its own
  drop-down button (`arrow_rect` / `paint_arrow`) over the right end of every combo box; on an editable one it is a
  second click area (above the field's) that opens `choices_menu`.
- **Tab back to the same field:** `value_now` begins the typing with what was just typed; the list of the frame has the old value.
- **Keyboard on buttons** (#75): check boxes and radio buttons are focusable click areas (egui: Space / Enter on the focused widget is a click); `tab_order` includes them, a focused button takes Tab with a focus lock filter and passes it on through `tabbed`, the next stop being an editor (`begin_field`) or a button (`request_focus`). `layer` notes the pass in `button_focus_id()` so the viewer does not scroll the page on that Space.
- **Scripts notice** (#76, #78): `form::has_scripts` → `form_script::has_unrun_scripts` (pure; only for a file that has an `/AcroForm`) looks for scripts the program does **not** carry out: `/Names /JavaScript`, a catalog `/AA`, actions of pages, links and buttons, any `/AA` of a field that is not recognised, a `/CO` with a field that is not calculated. `list_file` stores the result in `Listing::scripts`; `comments_listed` sets `DocView::scripts` (kept, also when the session's list replaces the file's) and says it once with `info`; `status_messages` draws the persistent marker.
- **Form scripts** (#78). No script engine. `pdf/form_script.rs` reads `/AA` `/F /K /C` of a widget and its field node (one literal call, strict tokenizer, 64 KB, no `/Next`) into `FieldDesign::scripts`; `scan` adds the place in `/CO`. Scripts are never written: new widgets and copies drop them, `/AA` and `/CO` stay as the file has them.
  - `pdf/form_format.rs` formats and parses; `Field::shown_text` (and the red of a number format) feeds `form_ap`, `/V` stays raw. A typed value the keystroke script does not take is refused in `set_value` (`FormReport::Refused`); imported data is not.
  - `editing/form_calc::with_calculations` appends the calculated values to the **same group** of changes (typing, clicks, import, reset, `fillform`; not undo / redo or designing), one pass in the order of `/CO`, only for what depends on the change. A field that cannot be calculated blocks everything that reads it.
  - `pdf/form_sources.rs` checks that a calculation can read all it names (listed fields against the field tree, once per document); a hidden or unreadable source means it is not run and the notice shows. Never let a source count as 0 because it could not be read.
  - A read-only calculated field stays `Access::View`; `EditSession::apply` takes only a change of its value (`Field::takes_calculated_value`).
- **XFA notice** (#79): `LocalEngine::open` asks `FPDF_GetFormType` (`PdfFormType::XfaFull` / `XfaForeground`; PDFium decides from `/AcroForm /XFA` alone, also in a build without XFA) and returns `DocInfo::xfa` → `DocView::xfa`. The status bar shows *⚠ XFA form* while the document is shown and the info line says it once when the document is opened. Detection needs no listing of the file (an XFA fallback page often has no fields). Rendering the XFA layout is not planned.
- **Rotated widgets** (#77, `/MK /R`): `form::widget_turn` reads 0 / 90 / 180 / 270; `fields.rs` draws the appearance (`form_ap::appearance`, `check_mark`) upright in a box of the widget's size with the sides swapped for 90 / 270 and `form_ap::turn_appearance` sets the `/Matrix` ([0 1 -1 0 w 0], [-1 0 0 -1 w h], [0 -1 1 0 0 h]; counterclockwise). Check: the test renders a field on pages with `/Rotate` 90 / 180 / 270 and the same `/MK /R` and asserts the text is wider than tall and starts at the left end of the box on the screen (swapping two matrices fails it; mutation-checked). The egui editor is not turned (egui cannot turn a `TextEdit`), like on a page turned in the session.
- **Apply rules** (`EditSession::apply`): a field is never deleted or added, only `value`, `checked` and `font`
  change (`Field::same_widget`), a text longer than `/MaxLen` or a choice that is not listed (not editable combo) is
  refused, a drawn value needs its font. A page turned in the session does not stop fields (#77): the entry keeps the place of the file's page, `EditSession::field_shown` gives the rect in the geometry of the page as shown (`annotations()` and the `Applied` answer), `apply` puts the entry's rect on an incoming field before comparing (also an undo from before a turn) and skips the turn check for fields, since the write never uses the place.
- **Writing** (`edit/fields.rs`, `form_ap.rs`): `tail()` writes a changed widget as its dictionary with a new `/AS`
  (buttons; a missing on-state stream is drawn by `check_mark`) or `/AP /N` (text, combo, list: the embedded font of
  `appearance.rs`, `/DA` size or auto fit, `/Q`, `/MK` colours, border width, multi-line wrapping, comb cells,
  password dots), and `/V` on the field node (`form::parent_node`: the parent when the widget has no `/T`, else the
  widget itself). The parent dictionary is read from the base and written once per node. A button field's `/V` is
  the on-state of the checked widget of the group, else `/Off`. `/RV` is dropped. The font of an `Annot::Field`
  (`Annot::font`) goes through the same replacement / loading as the font of a text box (`take_outbox`).
- **Permissions:** `backend_edit.rs` allows a request whose changes are all fields with the *fill forms* permission
  (`PdfPermissions::form_fill_bit`, vendor patch: bit 9 or bit 6), anything else needs the annotation permission;
  the list read from a file marks fields / comments `View` by the same rule.
- **UI state** (`editing/fields.rs`): `FieldOp::Toggle` / `Set` become one group of changes (all widgets of the field
  that end up different: a radio group, widgets with the same on-state turn on together, a check box of several
  widgets); `request_field` queues with the stamp of the list like the pane's actions (`Queued::Field`). The text
  being typed is a `FieldDraft` in `DocEdit` (counts as unsaved, sent by `finish_all`).
- **On the page** (`app/forms.rs`): the fields come from the session when it is ready, else from the list the
  Comments pane reads (`App::want_form_fields` asks for it when `DocInfo::has_form`, PDFium's form type). With the
  Hand tool or Select Text (`FormLook::enabled`, #75; PDF-XChange fills with both) every editable field is a click area (`ui.interact`), the editor is an egui `TextEdit` over an opaque
  rectangle of the paper colour; Tab order is `tab_order` (page, y, x). Highlight is an egui rectangle, so it is
  never printed and needs no new tiles (`Config::highlight_fields`).
- **Form data** (#123): `pdf/formdata.rs` = an ordered list of (full name, values) made by `collect` from the document (one
  entry per field; no push buttons, signatures or passwords); writers and readers for XFDF, FDF and CSV. FDF has its own
  strict parser (nesting, object, field and value limits, an object is walked once). `editing/form_fill.rs` turns a file,
  *Reset Form* (`Field::default` = `/DV`) and *Clear Field* into **one** group of changes; every value is checked with
  `field_value_fits`, the function `apply` uses, so a value that does not fit is skipped and counted instead of failing the
  group. Buttons are set, never toggled. The export is a copy made on a thread (`CopyOutput::FormData`).
- **Export values of buttons** (#198): `form::export_value` reads `/Opt` at the position of the widget in the `/Kids` of its field
  (not the number in the on-state name) into `Field::export`. Files carry the export value; `state_named` takes the export value
  first on import and the on-state first for `/DV`. The document itself (`/V`, `/AS`) always has on-state names.
- **One copy per CSV row** (#197, `fillform.rs`, `--convert fillform`): `formdata_csv::read_table` gives all rows; every copy is a new
  `EditSession` from the original bytes, without PDFium. `plan_fill` (`editing/form_fill.rs`) is the rule book of the window and the
  command: values → changes of widgets and the names of what was skipped. File names share `clean_stem` / `unique_pdf_names` with
  Split. All targets are checked before the first write; nothing is replaced.
- **Flatten Form** (#123): `Flatten { comments, form }` of `rewrite_flattened`; `flatten_comments.rs` draws the widgets by
  the rule of the comments (an appearance without resources gets `/DR`), then `/AcroForm` goes. A filled field without an
  appearance refuses the copy (`EditError::NoLook`). With `/NeedAppearances true` (#198) `refresh_looks.rs` first makes the
  appearances of the visible text and choice widgets new from their values; `rewrite_flattened_with` asks its `font` closure
  only then, on the copy thread (`fonts::load_wanted`, which lists the installed fonts when nobody did yet). No font or a
  missing glyph refuses the copy (`EditError::NoRefresh`).
- **Required fields** (#123): `Field::required` (`/Ff` bit 2), a red egui outline inside the field
  (`Config::highlight_required`).
- **Creating and changing fields** (#122, plan in `docs/issues/121-create-form-fields.md`). `Field::design` (`pdf/field_design.rs`,
  an `Arc`) holds what the properties window shows. The session tells *filling* (`Field::same_widget`) from *designing*
  (`EditSession::designs`), which needs the permission to modify the form and is refused by `form_index` (read once, on the first
  such change) for signed documents, XFA and trees that are not understood. `check_design` judges **only what changes**: a file
  may have what a new field cannot, and undo must always bring it back. Rules about several fields (unique names, equal
  properties in a group) are checked at the end of `apply_group` (`check_groups`); `revert` puts the very old values back.
  - **Writing** (`edit/fields.rs`, `edit/design.rs`): only the keys whose property changed; `/V` only when the value changed (a
    stream, rich text or a hidden button that is on would be lost otherwise); the picture stays when size, look and value do.
    A radio group is always a node with `/Kids`; `/Opt` is kept in step with them. A property written to the node is taken out of
    the widget below it, where it would hide the new one. `write_form` makes `/AcroForm`, `/DR` and `/DA` where they are missing;
    `cut_fields` (`sigfield.rs`) takes deleted fields out of the tree.
  - **Places:** an entry keeps the place in the frame (turn, crop) it was made in; `settle_field` brings back what the UI sends. In
    another frame a field is filled but not moved.
  - **Tab order** (`edit/taborder.rs`, `pdf/field_order.rs`): `Field::tab` is the place among the widgets of `/Annots`, read only
    where the page says `/Tabs /W` or `/A`. Writing changes the places of the listed widgets among themselves and sets `/Tabs /W`.
  - **UI:** `editing/form_design.rs` (selection, gestures, new fields; `arrange.rs`, `copies.rs`, `tab_order.rs`),
    `editing/field_props.rs` (properties → one group of changes, pure), `tools/form_design.rs`, `app/form_design.rs`,
    `app/dialogs/field_props.rs`. A change without a font name waits until the installed fonts are listed (`outbox_fonts`).
    `DocView::is_form` counts fields made here.
  - **Arrow keys** (#205): `Gesture::Nudge` (`form_design/nudge.rs`), read and consumed in `form_design_frame` before the
    viewport scrolls, shown and committed like a drag: one step when the keys are let go. `finish_form_nudge` makes a move
    that is still shown before anything else happens (`finish_typing`, `run_action`, a selection, a press, copy, paste,
    delete, another tab, a lost focus). The typewriter ends the typing in **every frame**, so it calls `end_typing`, which
    leaves the move alone.
  - **Copies** (#205): `FieldClip` knows the `DocId` it was taken from; inside that document a copy keeps a font of the file.
    `check_design` turns `FormFont::Other` of a new field into Helvetica when `/AcroForm /DR /Font` lacks the name.

## Scanning (issue #17)

`scan.rs` is pure: `Scanner` (`devices`, `caps`, blocking `scan(device, settings, &Arc<ScanControl>)`), `ScanControl`
(percent written by the backend, cancel flag written by the window), `decode_bmp` (with / without the file header, 1 / 4 / 8 /
24 / 32 bits, bottom-up and top-down, padded rows, the dpi of the header with a fallback, size limits), `to_grey`,
`otsu_threshold`, `to_black_white` (1 bit, 1 = white), `dpis_of_range`, `pick_dpi`, `encode_page` (colour / grey JPEG with
`jpeg-encoder`, black and white zlib 1-bit) and a thumbnail drawn in the mode of the page. The grey / black and white modes
are **always made here**, from a colour scan: the real device accepts only colour and only the listed dpi.

`scan_wia.rs` (Windows) is the only COM code. Every call joins an STA on its own thread (`Apartment` guard, `CoUninitialize`
on drop) and keeps every interface inside the call. It picks the child item of category `WIA_CATEGORY_FLATBED`, reads the dpi
list (`GetPropertyAttributes`: `WIA_PROP_LIST` = `[count, nominal, values…]` or `WIA_PROP_RANGE`), writes XRES / YRES (the value
must be listed) and the colour datatype, and runs `IWiaTransfer::Download` with an `#[implement]` callback: `GetNextStream`
gives a `CreateStreamOnHGlobal` stream, `TransferCallback` stores the percent and returns `S_FALSE` after a cancel (`Download`
then still returns `Ok`, so the cancel flag decides). The bytes are decoded straight from the stream.
`windows-core` is a direct dependency only because `#[implement]` names it.

`pdf/edit/scanpage.rs`: `ImportSet::from_scans` builds one page per picture (page `3i+1`, content `3i+2`, image XObject
`3i+3`, `/DCTDecode` or 1-bit `/FlateDecode`, size = pixels / dpi * 72 pt) – the set goes through `PageOp::Insert` like any
imported page; `ScannedPage::turn` (0/90/180/270, set by the turn buttons in the window, which turn the preview with `scan::rotate_rgb`) becomes the page's `/Rotate` and geometry. `into_pdf` writes the same set as a file of its own (catalog, page tree) for a new document.

The window (`app/dialogs/scan.rs`, `ToolWindow` "scan", state in `Config::scan_*`) starts a short-lived thread per task
(list the devices, ask the caps, scan + encode one page) that answers over a channel; the window never touches COM. A scanned
page (encoded, a few MB) is kept in the window with its preview texture until *Create* / *Add*; cancelling the file dialog or a
write error keeps it. *Create* writes through `save::write` (`Content::Bytes`) and opens the file as a tab; *Add* issues
`PageOp::Insert` (`Place::End` / `Place::After`). Where there is no backend (Linux) the command is disabled.

Scan area (#83): `ScanSettings::area` is the size in 1/1000 inch (`scan::area_mil` from `scan::Paper` and the custom size in
`Config::scan_paper` / `scan_custom_w` / `scan_custom_h`). `scan_wia.rs` writes `WIA_IPS_XPOS/YPOS = 0` and
`XEXTENT/YEXTENT = scan::area_pixels(area, dpi)` (after the resolution, limited by `WIA_IPS_MAX_HORIZONTAL/VERTICAL_SIZE`);
the write errors are ignored and the decoded picture is **always** cut to the wanted size by `scan::crop_top_left`, so
a device that ignores the extents still delivers the right page.

## Enhancing scans (issue #18)

`enhance.rs` is pure and works on `scan::ScanImage` (RGB): `enhance(image, &Options)` runs, in this order,
`crop_dark_edges` (rows / columns from the outside with an average luma <= 90, at most a third of a side, plus a rim of
`dpi/100` px; a side that is dark for the whole third is not a border), `skew_angle` + `rotate` (the angle in ±7° that
maximises the sum of squares of the row counts of the dark pixels, coarse 0.5° then 0.05°, on at most ~1000 px; bilinear,
same canvas, white corners; `rotate` and `skew_angle` use the same rotation, so `rotate(img, skew_angle(img))` straightens),
a 256-entry lookup table (auto levels = black at the 0.5 % and white at the 98 % luma percentile, then contrast / brightness;
skipped when the range is < 40), `median3` (colour / grey) or Otsu / manual threshold + `remove_specks` (8-connected black
groups of at most `(dpi/150)^2` pixels). Plain Rust: no `image` crate (the issue named it; the program has no raster crate).

The window (`app/dialogs/enhance.rs`, `ToolWindow` "enhance", settings in `Config::enhance` = `EnhanceSettings`) works like OCR:
the pages are drawn in strips by the PDF worker (`ENHANCE_REVISION = u32::MAX - 2`, routed in `document.rs`), put together
as `PageImage` and sent to a thread (`pdf-enhance`, at most `MAX_WAITING` pictures in flight) that builds a `ScanImage`, calls
`enhance` and `scan::encode_page` (JPEG / 1-bit). *Preview* (`preview` job) draws one page at 100 dpi and answers two
thumbnails (`scan::thumbnail_to`) shown as textures. PDFium draws the page with annotations and form data, so they become
part of the picture; the page is replaced, so its text layer, links and annotations go.

The replacement is one `PageOp::Replace { targets: Vec<(PageId, usize)>, set }` (#90, `EditSession::replaced_state`):
`inserted_state` takes the enhanced pages into the session as new slots, and each target slot's place in `order` is taken
by its new slot – one `PageChange`, one undo step, the order stays. The old slot's turn is dropped (the picture is the page
as shown) and its annotations go with it. `EditSession::replaced` maps a new slot to the file page it stands for, so
`write_labels` gives it the old page's label (also when it starts a label range). The job names pages by slot id
(`DocEdit::slot_of` / `view_of_slot`; the index while the session is not there yet), so a page moved while the pictures are
made is drawn where it is now and a deleted one is skipped. `Replacing` sends the op when the session takes it
(`request_pages`) and waits until `pages_pending` is false; an unchanged `DocEdit::revision` means it was refused
(`enhance.err.replace`), as does 30 s of waiting. PDFium's `trim_caches` reopens an
edited document from memory (`reopen_edited`), so the unsaved replacement survives it. A page whose picture would be too large
is drawn at a lower resolution (`ocr::dpi_for`).

## Links (issue #93)

- **Engine** (`pdf/links.rs`, `LocalEngine::read_page_links`): `PageLink { rect, target }`, the rectangle in view
  coordinates through the same page → device conversion (1/64 pt) as the page text (`to_view`), so rotation and the
  page box are handled in one place. `LinkTarget`: `Page { page, at, zoom }` (an `/XYZ`, `/FitH`, `/FitV` point is
  converted on the *target* page; a coordinate the destination leaves out stays `None`, on a page turned by a quarter
  the user x runs down the view), `Uri`, `File { path }` (`/Launch`, `/GoToR`), `Unsupported`. The **action decides
  first**: PDFium's `FPDFLink_GetDest` also reports the `/D` of a GoToR action, which is a page of the *other* file.
  Named destinations (`/Dests` name tree, `/Dest (name)`) are resolved by PDFium. The file path needs
  `FPDFAction_GetFilePath`, added to the vendored `pdfium-render` (`file_path()`, `PATCHES.md`); PDFium returns it
  with the separators of the system. At most `MAX_PAGE_LINKS` (5000) per page.
- **Protocol:** `Request::PageLinks` (Normal, its own job: the Hand tool needs links but never text), page-bound like
  the text. **UI cache** (`app/links.rs`, `DocView::links`): asked for the pages in view while the tool
  `follows_links()` (Hand, Select Text), kept for pages within 24 of the current one; `page_changed` forgets a page,
  a page operation clears everything (indices shift). An answer for a page that is no longer pending is dropped.
- **Tool pipeline** (`canvas::tool_layer`): for a tool that follows links, a `Click` on a link is taken out of the
  events and becomes `ToolAction::FollowLink(PagePos)` (the app looks the link up again); Press / Drag still reach the
  tool, so a drag from a link pans or selects. **The link wins over the Hand's comment pick** (#68 / #70) and works
  while the document is printed (it changes nothing). Over a link the cursor is `PointingHand` with a tip naming the
  target (`describe`).
- **Safety rules** (pure, tested): `uri_kind` lets only `http`, `https`, `mailto` (and `www.` without a scheme)
  through; any other scheme is refused before `open::that_detached`, which on Windows would start whatever program
  registered it. `Config::web_links` (Ask / Open / Never, default Ask): the question is an rfd `YesNo` box (Windows'
  message box ignores custom button labels). `uri_to_open` percent-encodes `"`, space, `<`, `>`, `^`, `|`, `` ` ``,
  `{`, `}`, `\` and `'` (`open` 5.4 starts the browser through PowerShell with the address in an environment
  variable, so nothing breaks out today; the encoding keeps it so with any launcher). A file link is resolved
  against the folder of the document (`link_file`) **without touching the file system on the UI thread** (a dead
  share would stop the window for ~20 s, #57 / #58, and even a look sends the user's NTLM credentials to the
  server): a `.pdf` inside the document's folder opens as a tab at once (the opening reports a missing file), one
  elsewhere (absolute, UNC, `..`) after a question that shows the path; anything else is never started – only
  *Show in folder* (`tabmenu::reveal`) after a question. JavaScript / named / other actions are reported, never run.
- **Back / Forward** (`pdf::links::History`, per `DocView`): places are `ViewPlace { page, y }` (points below the
  top of the page, negative in the gap above it), not scroll offsets, so a zoom change keeps them meaningful. The
  viewer writes `DocView::top` every frame; a link jump, a pane jump (`PaneAction::GoToPage`) push it; Back /
  Forward and link targets go through `DocView::goto_place` (`GotoPlace`), which the viewer resolves like `goto`
  but with the point at the **top left** (`goto_point` puts a hit in the upper third). Commands `nav.back` /
  `nav.forward` (Alt+Left / Alt+Right), mouse buttons Extra1 / Extra2 in `handle_shortcuts`. Cleared by
  page operations. **Current page after a jump** (`view::page_after_jump`, #167): a restored place (`GotoPlace::restored`,
  set by `goto_for`) is recorded by the page at the top edge, which may be only a strip, so `show_view` sets no `sticky`
  page for it and takes `Layout::most_visible` of the clamped scroll; links, bookmarks and the page box keep their target.
- **Remembered positions** (#175). `History` has a limit (`Config::view_history_max`). `reading::Settled` (pure, in
  every `ViewState`) sees the top of the view in each frame of `show_view`: after 2 s at rest a page or more from the last
  settled place it gives that place to push, so Back never leads to the place already shown; it asks for one repaint
  when the rest ends. Explicit jumps go through `DocView::record_jump` (the settled place not recorded yet, then the
  current one) and set `arriving`: the frame that arrives makes the place the settled one without a record. A change of
  the layout (zoom, size, mode, turn) does the same.
- **Store** (`places.rs`, `app/placesync.rs`): `places.json` holds back, left, forward and the zoom of 200 documents by
  `lexical_key` (no file access; another spelling of a path is another document). `sync_places` copies the open tabs into
  it every frame; one `Writer` thread writes only the newest content, at most every 5 s, at once when a tab is closed, and
  the exit waits for it. Only the instance that owns the session writes. A document opened by the user gets back + left,
  a tab of the session back and forward. `App::zoom_for` is the only place that decides the zoom of an opened document.

## Editing the outline (issue #94)

- **Model** (`pdf/edit/outline.rs`, pure): `OutlineNode { title, open, target, origin, children }`; `OutlineTarget::Page
  { slot, view }` names the page by its **slot** of the session (moving, turning, inserting and undoing a delete keep
  it right without rewriting anything), `view` is `DestView` in the user space of the file (`/XYZ` with nulls,
  `/Fit*`); `At { slot, y }` is a new target given as a place of the page *as shown*, which `apply_outline`
  (`outline_session.rs`) turns into `/XYZ left? top null` through `PageGeometry` (left only on a page turned by a
  quarter); `Kept` is any other action (URI, launch, JavaScript, named) – shown read-only, written as the file had it.
  The pane's operations are `TreeOp`s applied by the pure `outline::apply` (add, add child, rename, delete, up / down,
  indent / outdent, `MoveTo` with the drop place given in the tree as shown, set target); `count_of` / `root_count`
  give `/Count` (open: +shown below, closed: −shown below when opened, root: all shown).
- **From selected text** (#140): the menu of the selection sends `BookmarkRequest::AddAt` (title = the text as one line, at
  most 200 characters; the top of the first selected line). `bookmarks_edit::place_for` (pure) finds the path after the
  last bookmark in list order that leads there or before, `TreeOp::Insert` puts it exactly there. `BookmarkEdit::reveal`
  scrolls the pane to a new bookmark and the filter is cleared. Refused when copying is forbidden (the title is the text).
- **Reading** (`outline_io::read`, lopdf on the base): `/First` / `/Next` with a visited set, `MAX_OUTLINE_DEPTH` /
  `MAX_OUTLINE_ITEMS`; `/Dest` or `/A /S /GoTo /D`; names from the `/Names /Dests` name tree (`/Kids`, `/Names`,
  value array or `<< /D >>`) and the PDF 1.1 catalog `/Dests`; a page object → slot, an integer → slot of that page;
  anything unresolvable is `None`. `read_with_base` also keeps what the file had per item object (`BaseItem`: target,
  title, whether the page is given **by number**). Text strings are decoded with lopdf's `decode_text_string`
  (PDFDocEncoding, not Latin-1: LaTeX writes en dashes as 0x85; this also fixed `info::decode_text` of #91).
- **Writing** (`tail()` → `write_catalog`): the outline is written when it differs from the base, or when pages were
  rebuilt and a target's slot is not shown any more. Items read from the file keep their object number and dictionary
  (colour `/C`, `/F`, `/SE`, unknown keys); `/Parent`, `/Prev`, `/Next`, `/First`, `/Last`, `/Count` are set, `/Title`
  only when it differs from what was read (an untouched title keeps its bytes, double spaces and PDFDocEncoding
  included; `clean_title` runs only on Add / Rename). The destination stays as the file had it (a named destination
  stays named) when the target is unchanged and its page object is still shown – for a destination that names its
  page **by number**, when the page is still at that position (any page rebuild rewrites the outline of such a
  file); otherwise `/Dest [page view]` is written and `/A` dropped;
  a slot that was replaced (#90) maps to its replacement, a deleted one leaves the item **without a target**. An
  empty tree removes `/Outlines`. **The catalog is written once** (`write_catalog`): page labels of a new order and
  the outline go into the same dictionary (writing them separately made the second overwrite the first).
- **Protocol / history:** `EditOp::Outline(tree)` (the whole new tree, needs the assemble permission like #91) →
  `Edited::outline: OutlineChange { base, before, after }`; `EditInfo::outline` gives the session's tree to the UI
  (`DocEdit::outline`). `Out::Outline`, `Waiting::Outline`, `Step::outline` mirror Info: undo sends `before`, redo
  `after`, `Saved::outline` decides *unsaved*. `PdfBackend::outline` answers **from the session** when the document
  has one (`edited_outline` → `outline_items`: pages as shown, the place on the page in view points, zoom, open,
  kept; on a page turned by a quarter the place comes from the user x, as in `dest_target`), so the pane shows
  exactly the tree its paths address; PDFium is asked only for documents without a session
  (`bookmark_item` now also gives the place and zoom of a destination).
- **Pane** (`panes/bookmarks.rs`, `bookmarks_edit.rs`): rows keep their pre-order ids; `path_of` / `id_of` map them
  to tree paths. Selection, inline rename (whole title selected, Enter / focus loss keeps, Esc cancels), F2 / Delete
  while the pointer is over the pane, the row menu, `+`, drag and drop (`dnd_set_drag_payload`, the drop zone is
  the upper / lower quarter or the middle of the row). The pane only sets `PaneState::marks.request`
  (`BookmarkRequest`: `AddHere`, `SetHere`, `Tree(TreeOp)`); `app/bookmarks.rs` turns "here" into `At { slot of
  DocView::top, y }`, applies the op to `DocEdit::outline` and sends the tree. A request made before the session is
  ready is queued on the `DocView` with the rows shown then and sent only when `same_shape(session tree, rows)`
  (on a damaged outline PDFium and lopdf may read different trees; never address the session by a path of the
  PDFium tree). After an answer the outline is read again (`take_outline_answered`); the selection to make
  (`pending_select` → `select_after` only once the session answered, so an older outline answer cannot take it)
  and the open bookmarks (by their title paths, `open_paths` / `open_ids`) are carried over in `outline_replaced`.
  A bookmark click is `PaneAction::GoToPlace { page, top, zoom }` → `jump_in_document` (Back works from it).
- **Cleaned copy / Extract Pages** (`clean.rs`): the copy is read with the current outline; `scrub` turns a
  reference to a page that is not copied into `null` inside the destination array, so the item has no target
  (no dangling reference). An integer page destination is not renumbered.

## Bookmarks as text (issue #95)

- **Format** (`src/outline_text.rs`, pure): `export` writes a tab per level, the title (controls and tabs as
  spaces), a tab and the 1-based page (empty without one), `\n` after every line. `parse(text, pages)` reads it
  back: the indentation (tab = 4 spaces) is compared with a stack of the indentations on the way to the last
  bookmark – deeper is a child, equal to an earlier one is its sibling, between two levels belongs under the
  shallower one (Python-like, so tabs and spaces both work). The page is the part after the last tab; without a
  tab a trailing number counts only after leaders (`.`, `·`, `…`, `_`) or at least two spaces, so `Windows 11`
  and `COVID-19` stay titles. Lines with a page out of range or a non-number are reported (`Problem`, 1-based line)
  and left out; blank lines are skipped. Round trip export → parse → export is tested.
- **UI:** `BookmarkRequest::Import { bookmarks, append }`, `DeleteAll` (rfd Yes / No, then `TreeOp::Replace(vec![])`),
  `OpenImport`, `CopyText`, `ExportFile`; commands `bookmark.import` / `export` / `copy_text` / `delete_all` in the
  Bookmarks tab, the same entries plus Expand / Collapse all in the pane menu (also offered when the outline
  cannot be edited, except the editing ones). `app/bookmarks.rs` turns imported pages into `At { slot, y: 0 }`
  through the page order and sends `TreeOp::Replace(existing + new or new)` – so an import before the session is
  ready waits like any other request. The Import window (`dialogs/bookmarks_import.rs`, a `ToolWindow`,
  `Config::bookmark_import_window`) re-parses only when the text changed, reads a file as lossy UTF-8, and imports
  only into the document it was opened for. A file is read by `text_of_file`: UTF-8 without its BOM, or UTF-16 LE / BE
  by their BOM (Notepad's "Unicode", the `>` of Windows PowerShell 5.1); bad sequences become U+FFFD. Export uses the pane's items, so it works without an edit session.

## Generating bookmarks (issue #85)

- **Worker** (`pdf/styles.rs` pure, `pdf/pdfium_styles.rs` PDFium): `Request::PageStyles` (Background priority, page
  bound) → `PageStyles { width, height, lines: Vec<StyledLine>, links }`. Characters go through the page → device
  conversion of the page text; the **size includes the text matrix** (`unscaled_font_size × |(b, d)|` of the char
  matrix – `1 Tf` with a `24 0 0 24 Tm` is 24 pt; tested), bold is sampled every 3rd character (weight ≥ 600, a
  Bold / Black / Heavy / Semibold / Demi font name after the subset prefix, or the force-bold flag; a line is bold at
  70 %). `build_lines` ends a line at the engine's line break, except when text that **starts with a digit or a
  small roman numeral** goes on to the right on the same baseline (a right-aligned TOC page number is a separate
  text object, PDFium breaks before it; restricting it to numbers keeps the two columns of a page apart).
  `trailing` finds the number at the end of a line (digits, or a valid roman numeral – `roman_value` rejects
  "Civil"), the gap before it and whether leaders lead to it. Caps: 400 lines per page, 200 chars per line.
- **Generator** (`src/outline_gen.rs`, pure, tested on hand-made pages): headings – body size = most characters
  (0.5 pt), a candidate is ≥ body + max(1 pt, 10 %) or a bold line of body size (≤ 80 chars) not next to another bold
  line of its size; consecutive candidates of one style close together merge (multi-line heading); sizes within
  0.6 pt are one style, ranked by size then bold; a style with more than 5 lines per page where it occurs is text;
  the title (largest style, once, page 1; with *skip title* also everything before the first table-of-contents
  page – the title pages of a book) and running lines (top / bottom 8 %, digits normalised, on ≥ 3 pages) are
  left out; only `dir == Right`; TOC pages are excluded. Contents – a page among the first 30 with ≥ 5 lines, ≥ 40 %
  of them with a page number after leaders or a gap ≥ 2 × size, numbers mostly growing; wrapped titles joined;
  levels from clustered x0; target from an overlapping #93 link, else the page labels, else the offset most entries
  vote for (title found on page printed + k), `verified` when the title was found there. Output: a flat
  `Vec<GenItem>` with levels; `to_tree` nests by level (no empty parents; unchecked items' children go to the
  kept item before them).
- **UI** (`dialogs/bookmarks_gen.rs`, a `ToolWindow`, `Config::bookmark_gen_window`, options in `Config::gen_*`):
  16 page jobs at a time like a search, progress; `generate` runs on a thread whenever an option changes (the pages
  are read once; they are moved into one `Arc` when the reading ends, and the scan check is made then, not per
  frame). The pages as they were (`PageState`, an empty order = the file's pages) are kept: a page operation cancels the reading and marks
  the window stale (`bookmark_gen_pages_changed` from `pages_answered`), Apply refuses a changed page state.
  Apply sends `BookmarkRequest::Generated` → `At { slot of the page, y of the heading }` → `TreeOp::Replace` (one
  Undo step, waits for the session like every outline request). Drag and drop in the review list (#131): every row has a grip `≡` as the drag source (the title is a
  `TextEdit`) and is a drop target with the zones of the Bookmarks pane; the move is the pure
  `outline_gen::move_to(items, from, onto, Zone)` → `move_block(items, from, to, level)`: the block (the row and the
  deeper rows below it, `block_end`) shifts its levels by one delta, capped at one level below the row above it; rows outside the block keep
  their levels (the generator's first row need not be level 0); a drop into the block itself is refused.

## Making and changing links (issue #96)

- **Model** (`pdf/annot.rs`): `Annot::Link(LinkAnnot { page, rect, target })`, `LinkDest::Page { slot, view }` /
  `At { slot, y }` (settled by `apply` through `settle_at`, shared with the outline) / `Uri` / `File` (GoToR, the
  path as written) / `Kept`. `Annot::is_comment()` is false for fields and links: the Comments pane, its listing
  of the file and the Hand pick leave links out.
- **Reading** (`edit/scan.rs`, `edit/links.rs`): links are **numbered in a second pass**, after every other
  annotation of the file (their destinations need every page's slot, and the keys of comments and fields stay
  those v0.9.0 gave them); inserted pages give their links no key. Destinations go through
  `outline_io::resolve_dest` (explicit, named, numbered); `/A` GoTo, URI, GoToR are read, anything else is
  `Kept`. Access: Full, `/QuadPoints` → Delete, read-only / locked → View. Both sides of the page check of the
  worker count the whole `/Annots`, so keys for links change nothing there.
- **Writing** (`EditSession::link_dictionary`): starts from the file's dictionary; `/Rect` (through the page
  geometry) only when the place changed, then `/QuadPoints` is dropped; `/Border [0 0 0]` when there is no
  border entry (the default would be a black frame); an unchanged target keeps its own `/Dest` / `/A` (a named
  destination keeps its name), else `/Dest [page view]` without `/A`, `/A URI`, or `/A GoToR` with `/F` (a
  `/Filespec` with `/UF` for a non-ASCII name) and `/D [0 /Fit]`. An unchanged link is not written at all.
- **UI:** `editing/links.rs` (`links_on`, `link_at`, `all_links`, `add_links` – queued until the session is
  ready, `change_link`); the Link tool (`tools/links.rs`: draw / move / corner resize / double click, overlay of
  every link, Delete through the comment keys – `"link"` is one of the `COMMENT_TOOLS`); choosing it prepares
  the edit session. `dialogs/link_props.rs` is the target window (a `ToolWindow`). *Link Web Addresses*
  (`app/link_urls.rs`): `Request::PageUrls` per page (Background, 16 at a time; `PdfBackend::page_urls` =
  `links::find_urls` over the page text, pure and tested), the links are added as one group once the session
  is ready, skipping any address that overlaps a link of the file or one found before; a page operation stops
  it. *Link Borders* (`Config::link_borders`) draws the rectangles of the #93 link cache, which it then fills
  for the pages in view whatever the tool.

## Shapes (issue #97)

- **Data** (`pdf/shape.rs`, pure): `Annot::Shape(Shape { page, geometry, style, comment })`. `Geometry` is
  `Rectangle` / `Oval` (a view rectangle, the line runs inside it) or `Line { from, to, arrow }`; `ShapeStyle`
  (colour, fill, width, dashed, opacity) is shared with the style bar and `Config::shapes` (one per tool). Bounds,
  hit testing (outline or line, anywhere in a filled box), handles, dragging and the Shift rules are here.
  `bounds()` of a line is padded (arrow head), so a level line never gives an empty `/Rect`.
- **File** (`pdf/shape_ap.rs`): `/Square`, `/Circle`, `/Line` with `/C`, `/IC`, `/BS` (`/S /D` + `/D` when
  dashed), `/CA`, `/L`, `/LE [/None /OpenArrow]`, `/Subj` Rectangle / Oval / Line / Arrow. The appearance is in user
  space without `/Matrix`, `/BBox` = `/Rect` (as marked text); opacity is an `ExtGState` in the stream, since
  readers ignore `/CA` when there is an `/AP`. `/CA` is written too, for readers that rebuild it.
- **Reading:** a shape with something our appearance cannot draw (cloudy `/BE`, `/RD`, beveled / underlined
  border, no `/C`, leader lines, caption, an `/IT` other than `LineArrow`, other line endings, NoRotate on a turned
  page) is `Access::Comment`: its dictionary and appearance stay. `/LE [/OpenArrow /None]` is read with the ends
  exchanged. A `/Line` without `/L` is `Annot::Other`.
- **On the page** (`tools/shapes.rs`, `editing/shapes.rs`): one `ShapeTool` per kind. Press on a handle of the
  picked shape or on a shape starts dragging it, elsewhere a new one; while the button is down `Shaping` holds the
  value and the overlay paints it, release makes one change (a new shape stays picked). A click picks. Before the
  edit session is ready a new shape is queued (`Queued::Add`), existing ones are only picked. Choosing a shape tool
  lets the pick go, so the bar is for what is drawn next. The picked shape is the same `picked` as in the Comments
  pane, so Delete, Escape, the outline and the pane work as for other comments.

## Measuring (issue #125)

For the user, with the entries of the file: `docs/measure.md`.

- **Data:** a measurement is a `Shape` with `measure: Option<Scale>` (`Geometry::Line`, `PolyLine`, `Polygon` → kinds Distance,
  Perimeter, Area), so picking, handles (`Grab::Vertex`), the style bar, the Comments pane and undo are those of the shapes.
  `pdf/measure.rs` is the scale (`mm_per_point`, unit), its maths, `/Measure` and `/VP`; `pdf/shape_measure.rs::caption` gives
  text, box and size once for the bounds, the appearance and the overlay. The caption is always computed; the comment
  follows it only while it still equals the old value.
- **Which scale** (`DocEdit::scale_at`, `editing/measure.rs`): page calibrated → document calibrated → `/VP` (from the page walk of the
  session, `EditInfo::viewports`) → newest measurement → 1:1. The fourth brings a calibration back after reopening; `/VP` is never
  written. Because the scale comes from the session, the tools start preparing it (`prepare_for_tool`) and ignore presses before.
- **Access:** only a dictionary with the private `/MMMeasure` and nothing we cannot draw is `Full`; those of other programs are
  `Comment`. Without a readable `/Measure` polylines and polygons stay `Other`.
- **Placing** a perimeter or area lives in `MeasureState::placing`, not in `shaping`, since it goes on between clicks. The hover comes
  through `Tool::wants_hover` / `hover` (`canvas.rs`); Enter, Backspace and Escape are taken in `app/markup.rs`. Another tool, another
  document or a page operation drops it.
- **Calibrate** keeps its line in `MeasureState::line`; `ToolAction::Calibrate` opens `dialogs/calibrate.rs`.
- Verified in the running program and in PDF-XChange Editor (2026-12-22): it lists Distance / Area / Perimeter with the values and
  shows our appearance.
- **Snapping** (#200): `RawEngine::page_snap_points` walks the page objects with the code of `page_rules` (`pdf/pdfium_rules.rs`) and
  gives vertices, corners and rule ends in the space of the page as shown (at most 100 000, through the helper process like the
  rules). `editing/snap.rs` keeps them per page: asked once when a measuring tool is over the page (`viewer.rs`), thrown away when a
  page changes, an answer asked before the change is dropped (`stale`), a failed page is not asked again. `DocEdit::aimed` turns
  the pointer into the point and sets the marker; only the measuring tools call it, Shift and Alt switch it off.
- **`/VP` boxes** are kept in user space (`UserViewport`) and converted for the page as shown; `Reorganised::viewports` refreshes them
  after every page operation, undo and redo.
- **XFDF** carries the scale in attributes of our own (`mm-measure`, `mm-measure-own`), checked on import; the content of the `<measure>`
  element of ISO 19444-1 could not be confirmed, so it is neither written nor read.

## Pencil and Eraser (issue #98)

- A free-hand drawing is `Geometry::Ink(strokes)` of the shapes above, so picking, the style bar, the Comments pane
  and undo are those of #97. While the button is down the points are sampled (0.5 pt apart); on release each
  stroke is simplified (Ramer-Douglas-Peucker, 0.4 pt). Written as `/Ink` with `/InkList` and an appearance of
  smooth curves (Catmull-Rom as Bézier, `shape_ap::curves`) with round ends.
- **Pencil:** a press draws even over another shape; only the *picked* drawing is moved or resized (its box has the
  eight handles, the points keep their place in it). A new drawing is not picked, or the next stroke would move it.
- **Eraser** (`EraserTool`, `DocEdit::erase_*`): the drawings the pointer passes over are collected (the path between
  two positions is walked every 2 pt) and deleted together on release, as one group.
  The eraser needs the edit session at its first press (#134): while it is the tool, `App::prepare_for_tool`
  (frame loop, after `open_active_tab`) starts preparing the session of the active document (no message, no
  repaint; a no-op once started or failed). A drag that still comes before the session is ready keeps its path in
  `Erasing::waiting` (thinned to 2 pt, plus whether the button went up); `DocEdit::ready` replays it through the
  normal marking (`erase_replay`) and deletes as one step; `DocEdit::fail` drops it.
- Not done: joining quick strokes into one annotation and pen pressure (both optional in the issue).

## Stamps and images (issue #99)

- `Annot::Stamp` (`pdf/stamp.rs`): a box, opacity, comment and a `StampLook` – `Image(Arc<EncodedImage>)`,
  `Text` (label, second line, colour, font) or `Kept`.
- `pdf/picture.rs` makes the image object once, off the UI thread: a JPEG goes in unchanged (`/DCTDecode`, the SOF
  marker is checked, the EXIF orientation is read and applied by the drawing matrix); a JPEG with a side longer
  than the limit (#133) is decoded with `zune-jpeg`, shrunk by the same box filter and encoded again with
  `jpeg-encoder` (quality 88) – the EXIF block is lost, so the orientation read from the original is kept in
  `EncodedImage`; when decoding fails it goes in unchanged; a PNG or clipboard pixels
  are shrunk with a box filter and written as Flate, transparency as an `/SMask`. `tail()` writes each distinct
  picture once (`stamp_ap::Images`), with compression off.
- **Kept** is every `/Stamp` with an `/AP /N` stream read from a file, ours included: only `/Rect` is written
  again, so a later move adds a few hundred bytes, not the picture. Without an appearance (or NoRotate on a
  turned page) a stamp stays comment-only.
- A new stamp is drawn upright in its box; `/Matrix` turns it with the page. Text stamps use the embedded subset of
  the typewriter's font (`FontUse`, like text boxes), so changes wait for the font like those.
- **Rotation** (#132): `Stamp::angle` (degrees clockwise as shown); `rect` is the unturned box, `bounds()` the box on the page
  (`/Rect`). A turned stamp is a wrapper form (`stamp_ap::wrap`: `/BBox [0 0 w h]`, `/Matrix` = the turn) that draws the
  upright appearance with `Do`; `/MMWrap << /Inner /Angle >>` in it lets a later turn wrap the inner form again instead of nesting.
  The annotation has `/MMStamp << /Angle /Size >>`, believed only while it agrees with `/Rect` (another program resized it:
  angle 0). Angle 0 writes none of this. The bar turns the picked stamp as one undo step (`DocEdit::turn_stamp`).
- UI: `tools/stamps.rs` (`StampTool`), `editing/stamps.rs` (drag and resize), `app/stamps.rs` (the window, the
  `stamps` folder, reading pictures on a thread, `Event::PasteImage`).

### Handwritten signatures (issue #259)

- A signature is `handwriting::Ink`, a mask of how much ink each pixel has, always with an empty border. It is coloured only when it is
  chosen, so one file serves black and blue. `StampState::Chosen::Signature` places it as an ordinary image stamp (opacity 1, at
  most 150 × 60 pt); moving, saving and printing are those of stamps.
- `handwriting/paper.rs`: the paper is the brightness that 15 % of the pixels of a cell reach (median of the neighbours, interpolated), ink is
  how much darker a pixel is than the paper there, in the channel where that shows best, on a soft ramp; specks are dropped.
- `handwriting/strokes.rs` draws the strokes into the mask; the window reads every pointer event of a frame, not only the last position.
- `handwriting/store.rs`: PNG files in `handwriting\` of the settings folder, decoded with limits; damaged, huge or opaque ones are skipped. No name
  and no path goes into the log or `Config` (test `the_settings_export_holds_nothing_of_the_signatures`).
- `pdf/picture.rs::decode` is the one decoder of PNG and JPEG files for stamps and signatures.

## Cut, copy, paste, duplicate (issue #101)

- `editing/clipboard.rs` (pure): `copyable(annot, access, same_document)` is the one rule for the menus, the
  ribbon and the keys; `placed_at` and `duplicate` move a copy and keep it on the page (a note loses `parent`).
- `app/clipboard.rs`: the program keeps one `Clip`. **Ctrl+C / X / V never arrive as key presses** – egui-winit
  turns them into `Event::Copy / Cut / Paste / PasteImage`, and Ctrl+V with an empty system clipboard gives no
  event at all. So a copy puts a short text on the system clipboard; `Paste(s)` with that same text pastes the
  comment, other text becomes a `FreeText` box (after the typewriter has its font), `PasteImage` a stamp. Events
  are ignored while a text field or the editor on the page has the keys.
- A paste goes to the right click of the page menu, else to `DocView::view_centre`.
- A copy of a kept stamp names the same appearance object (`StampLook::Kept(Some(id))`), checked in `apply`;
  therefore only in its own document.

## Callout and attached files (issue #100)

- A callout is a `FreeText` with `callout: Some(Callout { end, knee })`; `rect` stays the text box, so the
  editor and fonts work unchanged, and `Annot::bounds()` covers the line. Written as `/Rect` = bounds,
  `/RD` = box inside it (user space), `/CL` = end, knee, start, `/IT /FreeTextCallout`; read back as ours only
  with `/MMFont`, `/CL` and `/RD` (another program's stays deletable only). The Callout tool is
  `TypewriterTool { callout: true }`: `DocEdit::callout_next` makes `click` start a callout; `Active::Leader`
  drags the knee or the end. `tools::is_text_tool` covers both tools.
- `Annot::Attachment`: `AttachedFile::New { name, data: Arc }` or `Kept { name, size, stream }` – the id of
  the embedded file stream (a stream is always an object). The data is never read while listing;
  `edit::extract_file` reads it on a thread when asked. A copy of a kept one gets a new file specification
  on the same stream. New data is compressed and written once per save (`attach::Files`).
- `pdf/attach.rs` holds the rules for the untrusted name (`safe_name`) and what is never opened
  (`is_executable`); `app/attach.rs` does the dialogs and writes on threads. The tool is
  `NoteTool { attach: true }`: a click sets `DocEdit::attach_at`, answered by `attach_frame` **after** the
  central panel (no further frame may follow a click).
- **Opened copies** (`openedcopy.rs`, #249): *Open* writes into `%TEMP%\MMPdfEdit\attachments\<pid>-<time>\<name>` (Unix: below
  `MMPdfEdit-<uid>`, 0700) and a record `<pid>-<time>.json` beside the folder (name, length, SHA-256, time). `remove_old` (thread at the
  start) removes a copy older than 30 days when length and hash still fit; Windows then holds it so that no other program can write,
  and one that is open waits for the next start. A changed copy loses its record and is never looked at again; a copy without a record
  (0.17.2 and older), other files in the folder and anything behind a link stay. The time of the file is not used: programs set it.

## Filter, sort, XFDF, flatten (issue #102)

- `panes/comment_filter.rs` (pure apart from the bar): `apply` groups the rows into threads (depth 0 and what
  follows) and filters / sorts the threads by their first row; a thread with the picked or focused comment is
  kept. Dates are compared as times (`comments::pdf_date`), not as strings. The choice lives in the pane.
- `pdf/xfdf.rs` (pure): an `Item` is page + **annotation dictionary** + name + name replied to. `collect`
  makes items from a file, `write` / `read` turn them into XFDF and back (`roxmltree`, which refuses a DTD;
  size and count limits, finite numbers, unknown elements counted). The summary is made from the same items.
  Identity is `/NM` (else `pdf-<object>-<generation>`), never an `AnnotKey`. Our font goes as `mm-font`.
- **Data of stamps and files** (#135, `pdf/xfdf_data.rs`): `Item::data` is filled only by `comments_with_data` (the export); summaries
  stay without. `<data>` is hex of the stored (deflated) bytes, `<appearance>` base64 of the XML form of `/AP` (`DICT`, `STREAM`, …;
  `MODE="RAW"` = as stored, with its `/Filter`), as Acrobat and PDF-XChange write it (checked with PDF-XChange in both directions);
  `<imagedata>` is only read. Budgets: 256 MB a file read, 512 MB decoded, about 240 MB written; what does not fit is
  written without data and counted in the message (`CopyEvent::DataLeftOut`).
- `pdf/stamp_form.rs`: `StampForm` is an appearance outside of a document (a tree, streams in place). `take` applies **one allow
  list** and the limits on both ways in; the XML is built into a small document first and goes through the same `take`. The refused
  keys do not apply to dictionaries of chosen names (`/Font`, `/CharProcs` …), where `/A` and `/F` are names of fonts and glyphs.
  `StampLook::Form` writes it once per `Arc` as the `/AP /N` itself. A turned stamp of ours carries `mm-angle` / `mm-size` and gets its inner form back.
- `pdf/edit/xfdf_import.rs`: `EditSession::import` reads each dictionary with the same reader as a file
  (`parse::annotation`) and adds it with `apply`; only what is understood fully; parents before replies;
  names already there skipped; items with data go to `data_annot` instead. `EditOp::Import` is one history step. A box whose font is missing gets the
  style font of the typewriter.
- Export, summary and flattened copy are **copies** (`app/saving/copies.rs`, `app/comment_files.rs::CopyOutput`):
  made on a thread from the snapshot with the changes not saved, so the open document is untouched.
- `pdf/edit/flatten_comments.rs`: called by `rewrite(.., flatten_comments)`. The appearance picked by `/AS`
  is placed by the rule of the specification (`BBox`×`Matrix` fitted to `/Rect`), `NoRotate` turned back on a
  turned page, the old content wrapped in `q … Q`, resources copied per page. Widgets and links are left,
  popups go with their parent, hidden ones are dropped.
- `send_edits` waits for (and starts) the scan of the installed fonts when a change needs a font: a box can
  be pasted or imported before any text tool was chosen.


## Two-page view (issue #112)

- **Modes** (`view::ViewMode`): `Single`, `Continuous`, `TwoPages`, `TwoPagesContinuous`; the viewer asks the
  predicates `scrolls()` (the continuous kinds: sticky scrolling, the current page follows the scroll) and
  `two_pages()`, never a single mode, so no single-column check is left. Each `DocTab` keeps its `view`; the session
  entry stores it as text (`view_mode`, empty = the default of the settings, so old sessions load); the settings keep
  the default for new documents in the old `view_continuous` plus `view_two_pages`, and `two_page_cover`.
- **Spreads** (pure): `spread_of(page, n, two, cover)` – without cover (0,1)(2,3)…, with cover (0)(1,2)…, a last
  page alone; `step_spread` moves to the first page of the next / previous spread or stays. Next / Previous / First /
  Last, the overscroll turn and the command states use them, so a spread is never "stuck" on its second page.
- **Layout rows**: `Layout` keeps a rect per page (`page_rect`, tiles, Find reveal, link places unchanged) and
  `rows` (page range, top, bottom). A row is two slots with `PAGE_GAP` between them; a lone page keeps its side (the
  cover on the right, a last page on the left, the empty slot as wide as the page); pages are centred vertically in
  the row and the pair horizontally in the content. `visible`, `page_at`, `most_visible` search the rows (monotone)
  and return pages; `row_top` is where a jump scrolls to. `TwoPages` lays out only the spread of `current`.
  `effective_percent` fits the spread (sum of the widths + gap, the higher height), `TwoPagesContinuous` the widest
  row. The page sizes come in already oriented (a view rotation, #113, swaps them before the call).
- The pointer finds its page by 2-D distance (`canvas::nearest`), so selection, comments and tools work on the
  right page without changes.
- **Scroll bar** (#174, `app/scrolltrack.rs`): egui's bar centres the handle under a press beside it. Two own areas
  registered after the `ScrollArea` lie over the track above and below the handle and take that press; it moves by
  `step_spread` through `goto` (on the first / last page to the start / end), held it repeats after 0.4 s. The handle stays
  egui's. The areas take the hover from the bar, so `track_style` draws it at full width all the time. The file has no
  dependency on the rest of the program and can be taken over.

## Snapshot, Zoom tool, loupe (issue #115)

- **Snapshot** (`tools/snapshot.rs`, tool id `snapshot`): the rubber band of the Crop tool → `ToolAction` with the
  page rectangle. The area is rendered with the existing `Request::Render` (no protocol change) in bands of at most
  4 Mpx at the page width of the chosen dpi, marked with `SNAPSHOT_REVISION`, stitched into an `export::PageImage`
  and put on the clipboard. Pure helpers: pixel size at a dpi, clipping
  to the page with outward rounding, the bands, lowering the dpi above 64 Mpx. `Config::snapshot_dpi`; *Save as PNG…*
  encodes on a thread. **Clipboard** (#161, `src/winclip.rs`): egui writes text and image separately and the second
  replaces the first, so on Windows `CF_UNICODETEXT` and `CF_DIB` are set in one transaction (also used for `CF_HDROP` by
  `shellfile.rs`); the byte layouts are pure and tested. The text is that of the page inside the upright rectangle
  (`text_in_rect`), asked for with `want_text` and waited for 3 s at most. When copying is forbidden the command is disabled (`can_export`,
  like Export Images) and `snapshot_drawn` refuses, because the tool stays chosen on a tab switch (#169). Other systems
  and a failure use `ctx.copy_image`, picture only.
- **Zoom tool** (`tools/zoom.rs`): a rectangle → the percent at which it fills the view (`DocView::view_rect`, set
  in `canvas::tool_layer`) and a `goto_place` that centres it; click / Alt+click = `step_zoom` keeping the clicked
  point under the pointer. It sets `goto_place` directly, so no Back entry is made. The pointer is a magnifier with
  plus, with minus while Alt is held (`cursors.rs`; winit shows both system pointers as the arrow on Windows).
- **Loupe** (`app/loupe.rs`, a `ToolWindow`, `Config::loupe_window` / `loupe_zoom`): draws the tiles the view has
  already rendered around `DocView::hover` scaled up, repainted with the main window. Over them a sharp picture (#161):
  when the pointer has rested 150 ms and the kept picture does not cover the area, one tile at the magnified zoom is
  rendered (`LOUPE_REVISION`, low priority, one at a time, bounded size). One texture is kept; its `Key` (document, page,
  content revision, size, scale, turn, dark mode) decides whether it still belongs to what is shown.

## Share tab (issue #118)

- `app/share.rs` runs the commands of `group.share`, enabled by `CommandState::has_file` (a document that is not a
  recovered copy; the file is not checked on the UI thread, #57). Copy File and Show in Folder call the tab menu's
  `TabCmd::CopyFile` / `OpenFolder` for the active tab; Open in Default Program is `open::that_detached`; Open With…
  is `SHOpenWithDialog` on a COM thread (`shellfile::open_with`, Windows only).
- **Mail** (`src/mail.rs`): Windows loads `MAPISendMailW` from `mapi32.dll` at run time (`LoadLibraryW` +
  `GetProcAddress`; a missing library or function = "no mail program") and calls it on a thread with
  `MAPI_LOGON_UI | MAPI_DIALOG`, one `MapiFileDescW`, no recipients (`#[repr(C)]` per `MAPI.h`, sizes asserted at
  compile time). The library is not unloaded: clients may keep threads in the process. Linux: `xdg-email --attach`.
  Results come back through a channel polled by `poll_share` (status bar).
- **Unsaved changes**: a Yes / No / Cancel question (the Windows message box of `rfd` ignores custom button labels,
  so the meaning is in the text). *Yes* writes a copy through the normal copy job without a save dialog
  (`saving::AfterCopy::{Nothing, Open, Mail}`, `start_mail_copy`) into `%TEMP%\MMPdfEdit\mail\<time-pid-n>\<name>`
  and sends it when written. Copies are not deleted after the call (some clients read the attachment later);
  `mail::remove_stale` deletes folders older than a day on a thread at start.

## Rotate View (issue #113)

- **One transform** (`src/pageview.rs`, pure, tested): `Turn` (quarter turns clockwise, `swaps()` for 90 / 270,
  stored as `view_turn` in the session entry, default 0) and `PageTransform` (upright page size, turn, scale, origin
  of the turned page box): `to_page`, `to_screen` of a point, `rect_to_screen` (normalised, min / max swap), turned
  texture coordinates, `scroll_to` of a place. `PageOnScreen` (`app/search.rs`) holds it; every overlay (Find hits,
  selection, link borders, comment outlines, tool overlays through the `to_screen` closure, form fields, the text box
  editor, the crop preview) goes through it – nothing adds page coordinates to `rect.min` any more. `event.scale`
  stays screen points per PDF point (a turn does not change it), so tool reach distances are unchanged.
- **Layout and rendering**: the viewer builds one vector of turned sizes (`turned_sizes`) for `effective_percent`,
  `Layout::new` and `page_pixels`; `view.rs` knows nothing of the turn. `RenderSpec::turn` is part of the tile-cache key
  and PDFium renders with `PdfRenderConfig::rotate(…, false)` (`page_config(spec)`; the target size is the turned
  bitmap); `view::placeholders` uses only tiles of the same turn. Previews and thumbnails are rendered upright and
  painted with turned texture coordinates (`app/rotateview.rs`), so there is no blank flash. Print, thumbnails,
  export, OCR keep `Turn::R0`.
- **Jumps**: `GotoPlace` has an `upright` flag; links, bookmarks and places recorded upright show what follows the
  destination at any turn. `ViewPlace.y` keeps its meaning (the highest page point in view, the value bookmarks
  store); `ViewPlace.exact` holds the top-left page point recorded in a turned view, so Back returns exactly.
  At another turn than the recorded one `rotateview::goto_for` puts `ViewPlace::centre` of `centre_page` (the page in the
  middle of the view, not the strip at its top) in the middle again (#163).
- **Resize pointers and the combo arrow** (#163): the tools name directions on the page, `pageview::turned_cursor` turns them
  once in `canvas::tool_layer`; `forms::arrow_rect` takes the page-right end of the field through the transform.
- **Pointers drawn in code** (#141, `src/cursors.rs`): open / closed hand, cross with an I-beam, one bitmap per size, kept
  (egui-winit uploads again only when the `Arc` changes). Size (#178): display scale x `Config::pointer_size_percent` x
  `CursorBaseSize` / 32 of Windows (read at start and when the window gets the focus) x a fit per kind, so that the default is
  as large as the Windows pointers (cross 19 x 19). The cross is built from whole pixels, outlines are at least one pixel. egui-winit prefers a bitmap over an icon, so the canvas only
  `request`s one and sets the system icon as the fallback; `cursors::apply` at the end of `App::ui` sets the bitmap only
  if that icon is still the final one – whatever sets another pointer later wins. `Tool::cursor_at` / `cursor_picture` get a
  `CursorContext` (place, scale, document, text, button held).
- **Typing only upright** (`app/rotateview.rs`): egui's `TextEdit` cannot draw turned text, so in a turned view a
  form text-field draft is cancelled and a text box being typed is finished every frame, with the status message
  `view.rotate.upright_to_type`; check boxes, radio buttons and lists work through the mapped rects.
- Commands `view.rotate_view_cw` (Ctrl+Shift+Plus), `view.rotate_view_ccw` (Ctrl+Shift+Minus),
  `view.rotate_view_reset` in `group.rotate_view`; the shortcut loop consumes them before `route_zoom` (#176,
  ignores an extra Shift) can see them. Layouts with an unshifted
  `+`: `src/keylayout.rs` (#162, see *Shortcuts*).

## Full screen and presentation (issue #116)

- `app/fullscreen.rs`: `App::full_screen: Option<FullScreen>` (never saved). While it is set, `App::ui` does not show
  the ribbon, tabs, bars, status bar and side panes – no setting is changed, so leaving restores the layout; the
  window uses `ViewportCommand::Fullscreen` (winit keeps the maximised flag). A thin toolbar (`egui::Area`, buttons from
  the registry) shows on a mouse move and hides after ~2 s with `request_repaint_after`.
- **Presentation**: `App::view_mode()` / `zoom_mode()` answer `Single` / `FitPage` while presenting, so the tab's mode,
  the zoom and the settings stay untouched. `presentation_keys` runs before `handle_shortcuts` and consumes its keys
  (pure mapping, black / white screen, auto-advance and wheel accumulation in `src/presentation.rs`); the viewer reads
  one `presenting` flag that skips its key / wheel block, locks editing and does not call `canvas::tool_layer`.
  `Config::presentation_advance_secs` (0 = off).
- **Edges of a presentation** (#164): `presentation::view_command_applies` stops every zoom / view command in the functions of
  `viewmode.rs` that write the settings (Preferences uses the `*_chosen` variants). `presentation::Wheel` counts raw
  `MouseWheel` events: one page per notch, touchpad points add up. A window inside the main window (a layer of order
  `Middle`, `windows_shield_keys`) keeps the keys; the loupe only Esc; clicks and the wheel on the page still turn it.
- **Esc** leaves at the end of the frame only if nobody consumed it and no popup / text edit had it; tool windows
  (`native_window.rs`) now consume the Esc they act on. In a presentation `presentation_keys` takes Esc (leaves at
  once) and Delete (ignored) first, so the comment / text box handlers later in the frame cannot drop or delete a
  selected comment instead.
- **Screen awake** (`src/power.rs`): `AwakeGuard` calls `SetThreadExecutionState(ES_CONTINUOUS | ES_DISPLAY_REQUIRED |
  ES_SYSTEM_REQUIRED)` on the UI thread (values checked against `winnt.h`) and `ES_CONTINUOUS` on drop; it lives in the
  presentation state, so leaving or dropping the `App` releases it. No-op on other systems.

## Right-to-left spreads (issue #158)

- `view::Layout::directed(.., cover, rtl, ..)`: with `rtl` the two slots of every row are swapped (the earlier page
  right, a lone cover left, a lone last page right); spreads, `visible`, `page_at`, `most_visible` and the one-page
  modes are unchanged (`Layout::new` is the left-to-right shortcut used by the tests).
- The document's wish is read on the worker at open: `LocalEngine::reads_right_to_left` loads the file a second
  time through the public `Pdfium::bindings()` (`FPDF_LoadDocument` parses lazily – trailer, xref, catalog),
  `FPDF_VIEWERREF_GetName("Direction")`, `FPDF_CloseDocument`; pdfium-render keeps the `FPDF_DOCUMENT` of an open
  `PdfDocument` private. An earlier version read the whole file into memory and parsed it with lopdf on every open –
  replaced in review because of the cost on big files. `DocInfo::right_to_left`; `DocTab::rtl: Option<bool>`
  (None = follow the document, kept in the session), command `view.right_to_left`.

## Digital signatures (issue #109)

- **Opening** only counts them (PDFium, asked only for documents with a form because it visits every object):
  `DocInfo::signature_fields` are all signature fields (the command and the window), `DocInfo::signatures` those with a
  `/Contents` (#199). For the latter the status bar shows *Signed*, without a tick: nothing is verified yet.
- **Lost signatures after opening** (#230): `app/lost_signatures.rs` starts `siglost::in_file` on a thread of its own for every document that
  was opened. It reads the file in pieces of 1 MB and looks for `/ByteRange`; only a file with that word is read into memory, and only
  one with a signed gap (`signature_raw.rs`) is parsed. The status bar warns when `DocView::lost_signatures` is not 0. When the parser
  cannot read the file, it warns only if PDFium lists no signature either (`Lost::told`).
- **The check** (`dialogs/signatures.rs` → `sigverify::verify_file`) runs on a thread of its own on the file on disk, with the
  password from `PdfService::source_of`; not a job of the PDF worker.
- **Parsing** (`pdf/signature.rs`, pure): signature fields (inherited `/FT`, depth and cycle bounds) and `/Perms`. `/ByteRange`
  must be exactly `[0 a b c]` and the gap exactly one hex string; the CMS bytes are taken **from that gap in the raw file**,
  never from `/Contents`.
- **The state** is one pure function, `sigverify::derive(Facts)`, tested over all inputs. The rule: **`Valid` only when the
  signature covers the file to its last byte** and the signer is trusted without a reservation. Anything after the
  signed range = `Extended`, whatever the comparison says.
- **Why so strict:** the first version called allowed later changes valid. The independent review forged ten files (a page
  showing another amount, also under a certification that allows no change) that passed the comparison: objects
  excused because an allowed change refers to them, streams typed `/XRef`, cross-reference tables that lopdf corrects
  and PDFium rebuilds. They are in `tests/signatures/attacks/` with the test
  `forgeries_after_signing_are_never_valid`. `pdf/signature_diff.rs` (the signed prefix against the whole file, by
  object) therefore only fills the list in the window, whose texts say that it may be incomplete (#173).
- **Cryptography** (`sigverify_win.rs`, crypt32 declared by hand, guards for every handle): detached CMS
  (`adbe.pkcs7.detached`, `ETSI.CAdES.detached`) over the two ranges, `adbe.pkcs7.sha1` (SHA-1 of the ranges = the content of the
  message); exactly one signer. MD2 / MD4 / MD5 prove nothing = cannot be verified; SHA-1 = `Qualified`.
- **Signed attributes** (`sigattrs.rs`, pure, on the strict DER reader `der.rs`; #173): read only after crypt32 found the
  signature right. The content type of the message must be id-data, and `contentType` and `messageDigest` must be there exactly once
  (crypt32 accepts a doubled digest). `signingCertificateV2` / `signingCertificate` must name the certificate the signature was
  verified with **by its hash**, because the signer identifier is not signed: another or unreadable hash = *invalid*, an unknown
  algorithm = *cannot be verified*. A right hash with a wrong issuer / serial number or something unreadable after it, or no
  attribute with `ETSI.CAdES.detached`: at best `Qualified`. All certificates that fit the identifier are tried (at most 8,
  crypt32 is asked once per public key) and the one the attributes name is taken.
- **Content inside a detached message is refused:** crypt32 hashes it *before* the bytes of the file, so a signature over a long
  text would be right for a file that is only its end.
- **Limits against hostile files:** 256 attributes (the time of crypt32 grows with their square) and 8 digest algorithms (the whole
  file is hashed once for each); more = *cannot be verified*, counted before the slow call.
- `crypt32.rs` holds the declarations and guards shared by `sigverify_win.rs` and `sign_win.rs`.
- **Certificate** (`judge_chain`, pure): `CertGetCertificateChain` with the cache-only flags, so opening the window never
  contacts the network; a missing revocation answer is a remark. An unknown status bit = not trusted. An expired
  certificate is looked at again at the time the signer claims, which excuses **only** the time: all other errors
  of now stay (a revocation would vanish at an earlier time) and the result is at best `Qualified`. The key usage and the
  extended key usage must fit (`signs_documents`): a web server certificate does not sign documents.
- **Samples:** `tests/signatures/`, made by `scripts/make_signature_samples.py` with throw-away keys. Trust is tested with a chain
  engine that has an exclusive root in memory; no certificate is ever installed.

### Time stamps (issue #173)

- `timestamp.rs` (pure) reads `TSTInfo` and `TimeStampResp` in strict DER and writes the request. `timestamp_win::check(der, parts)` checks a
  token about `parts`: `cms_win::Message` (shared with `sigverify_win`; at most 256 attributes, 8 algorithms, 1000 certificates or
  revocation lists) gives the only signer; content type and digest are compared once more on our side; the signing certificate
  attribute must name the certificate; the imprint must be SHA-2.
- **The server's certificate** must have time stamping as its **only** extended use (else the owner of any such certificate could
  backdate; not critical is a remark), be valid at the stated time and trusted now for that use (cache only). A time more than 5
  minutes from now is no proof. SHA-1 or a doubtful certificate attribute is no proof either.
- **Signature time stamp:** `of_signature` looks at the unsigned attribute 1.2.840.113549.1.9.16.2.14, exactly one with one value.
  Anybody can add it without the key, so it can only help: a bad one is a remark and the signature is judged as if there were none.
- **What it gives:** `sigchain::judge_chain(now, at_stamp, at_signing)` asks for another time only when the chain now has the fault
  *time*: first the proven time (plus the accuracy), then the claimed one. Every other fault of now stays. The result is **at best
  `Qualified`**, with a time stamp too (`Note::RevocationLost`): an authority may drop a revoked certificate from its list once it
  has expired, so a thief could wait for that. `Valid` would need validation data kept since then (LTV), which is not read. A
  time after now is never asked about, so *not valid yet* is never excused.
- **Document time stamp:** `Content::TimeStamp(Located)` goes through `timestamp_win::verify_document` and the same `derive`.
  `SigReport::document_stamp` selects the texts and `SigReport::trust` the hint; the window hides `/Name`, `/Reason`, `/Location` and
  `/M`. It is never shown as a certification (`Note::StampAsCertification`), but `/P` still applies, and it does not improve the
  signatures before it.
- Names out of a file or from a server go through `timestamp::brief` before they get into a `Note` (one could be megabytes long).

### What came after a signature (issues #173, #212, #215)

- `signature_diff::compare_within` holds the signed revision against the whole file, object by object. `roles.rs` walks each once
  from the trailer and gives every object a role per kind of place it is named from; behind a container with two roles everything has
  both. A changed or new object is excused only as its **one** role in both revisions, anything else is `Other`.
- `between.rs`: a new object nothing leads to (#212: the first save's appearance after a second one) is ignored only when the revision
  that wrote it used it and all changes up to there are allowed; otherwise it is `Other`.
- Places that only name an object (destinations, `/P`, `/CO` …) are listed in `Walk::entry` with the reason. A new place that should be allowed
  goes there; never exempt a key in a role whose dictionaries go by free names (resources, `/Dests`).
- `usage.rs` counts references and finds looks with one owner; `form.rs`, `annotations.rs`, `document.rs` and `rules.rs` judge each kind.
  The DocMDP level and the locks come from the signed revision, the tighter level counts.
- **Entries that come along** (#215): `/Tabs` of a page with a comment on it; with a new value of a field `/F 4`, and `/DA` when the field has
  a look of its own and neither revision has `/NeedAppearances`. `structure.rs`: the element of a new comment, when the tree grows by
  nothing else; the comment must be a new entry of a page's `/Annots`, and each changed object of the tree counts as `Comment`. All or
  nothing: anything odd (a list two nodes share, an indirect `/StructParent`) makes every change of the tree `Other`. A pop-up or an
  answer no page lists is a `Comment` too.
- When everything is allowed, `readers.rs` checks that PDFium reads the same file, otherwise the answer is *not examined*. `strict.rs` is a
  whitelist lexer independent of lopdf: every byte after the signed part, all objects the table names and the signed objects that were
  replaced must be plain. `table.rs` works out the cross-reference table as PDFium (chromium/8193) makes it, also when classic tables and
  streams follow each other, and compares it with lopdf's; whatever makes PDFium rebuild it ends there, and so does a newest trailer without
  the `/Encrypt` or `/Info` of an older one (PDFium takes them over, lopdf does not). **Check both files when PDFium is updated.**
- **A CR as it is in `(...)`** is LF for lopdf and CR for PDFium. `RawCr` says where it may be: in unchanged objects, in new ones whose text
  nobody compares (comments, looks, signatures, validation data, metadata), and in the `/ID` of a trailer without encryption. Not in a
  signed object that was replaced. Which other signed objects must have none is not a list of roles: `held.rs` walks in both
  directions (`named_only_in`): what a replaced object or the trailer named before and does not name now, and what it names now and did not
  before, which may be an object of the signed part. Everything behind both counts as compared, except roles where another object is only
  looked at by number, counted or refused (`BY_NUMBER`). **A new comparison that looks into the content of such
  a role has to take it out of that list.** A field or lock name in `(...)` with an LF byte is not certain (`field_lock::certain_text`), so
  the lock is unclear. In an encrypted file the CR is in the ciphertext and gives any letter, so with a lock the objects the names are
  really read from (`names_read_from`) are read without one. A hidden time stamp is free of a lock only with a certain name of its own (no
  `/Parent`), and when the names of all signed fields are certain.
- **Texts that were not decrypted** (`decrypted.rs`): lopdf keeps them as they are in the file. Names of fields and in locks are read from the
  file and decrypted once more, with the error; one that fails is not certain, so the lock is unclear. Other texts of the same objects do
  not count there. The check of the signatures wants all texts of the objects it compares decrypted, and only the names where nothing else
  is compared. `is_decrypted_alike`: the crypt filter must be a known one, `/Encrypt` without references, and with `/EncryptMetadata false`
  `/Metadata` of the catalog must be a metadata stream (PDFium leaves that object alone, whatever it is). An object stream that was not decrypted counts as lost objects. `bounded_load::load_object` reads the single object.
- **Work** (`work.rs`): one purse for all revisions of a verification, signed ones and those in between; nothing is free. `Work::load` is the
  only way to read a revision: it pays for the bytes, the rows of the table and the unpacked object streams before, corrects the price
  after, refuses unusual packing, and charges for failed reads (after one, revisions with a price nobody knows are refused). The walk over the roles is paid while it goes on, comparisons before they
  start. Counted, not timed: 60 million units, about 12 s in a release build. An empty purse is *not examined* with its own warning
  (`Note::TooMuchWork`) for everything after it. Tests set a smaller one with `with_limit`.
- **Limits while reading** (`pdf/bounded_load.rs`, patched lopdf): the objects of a file may take four times its size and 1 MB together, each place
  counted once (ordinary files need once their size), and its cross-reference streams may have 4 million rows and one more for every four bytes. Beyond
  that the file is refused as a whole (`Error::ObjectsOverlap`, `Error::TooManyRows`).
- **Memory** (#240, `pdf/bounded_load.rs`, **patched lopdf** in `vendor/lopdf`): lopdf makes values of 120 bytes out of two characters, and an
  allocation that fails ends the program. `bounded_load::load` is the only way the program reads a file with lopdf (the check of the signatures and the
  edit session). It gives lopdf a budget of 4 million values and one more for each byte of the file, for all object streams together. Our copy
  counts the values of a stream (a tagged element is about 21) before it makes them (each number of the list by itself: several may lead to the same place, so 2 KB
  can hold millions). Too much: the file counts as unreadable, a signed revision as *not examined*.
  **Every new version of lopdf needs the patch again**: `vendor/lopdf/PATCHES.md` has the changes and the steps. Without it the program does not compile.
  - Two versions that counted outside of lopdf, with its load filter, were given up: lopdf reads the object stream with a `/Length` before any
    filter, and two reviews found ten ways to make it read something else than what was counted.
- **The same value in another spelling** (#230): a look may be written over only with a value a person reads differently. `value.rs`
  follows references in lists and compares the decoded texts (UTF-16, UTF-8, PDFDocEncoding, also in streams). Too deep, too long or
  unreadable is "not filled in"; the steps (every entry, opened list and
  followed reference) are paid with the entries of lists; a stream costs its packed and unpacked length, and the most possible when it
  cannot be unpacked, has a predictor or several filters. A list of one entry is the same as the entry, null entries at the end of a list
  or in a dictionary are none, the language escape is left out after the UTF-16 and UTF-8 marks. Names or numbers against texts are
  different values. A missing `/V` against an empty text still counts as
  another value, because ordinary programs write that.
- Other bounds that end in *not examined*: 16 MB of field names (inherited ones count each time), 100,000 fields, 4 million table entries.
  The field tree is built once per document (`DocumentLocks::tree`). A widget only a page lists, below a field that does not name it,
  makes every lock unclear.
- **Lost signatures** (#215): `signature_raw.rs` finds signed gaps by the bytes alone, without a parser or a password (only the first 1000
  gaps are looked at, usage rights are left out). `Report::lost` and the errors of `verify_bytes` say how many the document does not
  list. No state is derived from them.
- Known limit: visible overlays (a new signature or comment over the page) are listed, not judged. `Valid` does not depend on the comparison.

### The signed version (issue #173)

- `signedversion.rs` cuts the covered bytes out of the checked file (same stamp and length) into
  `%TEMP%/MMPdfEdit/signed/<pid>-<time>/signed.pdf` (Unix: `MMPdfEdit-<uid>`, 0700) next to a locked `in-use` file. It does nothing when the root
  or its parent is a link. `remove_unused` takes only unlocked folders with such a name and deletes only these two files.
- `app/signed_tab.rs` opens it: `DocTab::signed` is set, `read_from` is the temporary file, `path` is only a name for copies, and `lexical`
  (`signed:<digest>:<original>`) can equal no path. Session, places, recent files and the restart of the updater leave such tabs out.
- Read-only: `DocEdit::make_read_only`, `PdfService::open_read_only` (no edit session, so the worker refuses changes),
  `Action::changes_document` (exhaustive; `Command::is_enabled` and `run_action`), and `Derive::changes_document` for copies.
- All *save as* dialogs go through `App::save_target` (`save_target_as` completes the extension before the check), which refuses the original of an open signed version; Split gets `kept_files`.

## Signing a document (issue #110)

Design: `docs/issues/109-sign.md` (approved 2026-12-20).

- **Core** (`pdf/edit/sign.rs`, pure, no certificate): `prepare(bytes, password, &SignSpec, reserve)` writes one incremental update
  (signature dictionary, field + widget, `/AcroForm` `/Fields` `/SigFlags 3`, optional DocMDP) and returns the file with
  placeholders; `seal(prepared, &dyn Signer)` sets `/ByteRange`, asks the signer for the CMS of the two ranges and puts it
  in the gap. Refused: an encryption that is not understood or permissions that forbid it (#186, below), damaged, certified with `/P 1`, a certification
  that is not the first signature, a field that has a value or `/SV`, a field an earlier signature locks (#188, below); a CMS larger than the reservation
  is `TooSmall`, never cut.
- **Placeholders:** `/ByteRange [0 1000000001 1000000002 1000000003]` and `/Contents` as a hex string of zeros; both are looked
  for in the appended update only (each exactly once) and overwritten at the same width (`{:<10}`), so nothing moves after
  the hash. The incremental writer writes plain objects, follows the xref type of the file and prints a hex string as
  `<UPPER>`, which is what `signature::locate` accepts.
- **Spike (2026-12-20, not in the repository):** `CryptMsgOpenToEncode` (detached, SHA-256) accepts an ephemeral NCrypt key
  (`CERT_NCRYPT_KEY_SPEC`), RSA and ECDSA P-256; OpenSSL verifies it and notices a changed byte. crypt32 adds **no**
  `signing-time`; with our `signing-certificate-v2` attribute the signed attributes are content type, message digest and
  that one; without any attribute it writes none. For ECDSA it writes `id-ecPublicKey` as the signature algorithm (to be
  checked in PDF-XChange; `HashEncryptionAlgorithm` of the CMS fields can set it).
- **Windows signer** (`sign_win.rs`): `certificates()` lists the *Personal* store (entries with a private key);
  `WinSigner::from_store` takes the key with `CryptAcquireCertificatePrivateKey` (CNG preferred; a smart card asks for its
  PIN in the system window, owned by the main window; cancelling is `SignError::Cancelled`). The CMS is
  `CryptMsgOpenToEncode` detached, SHA-256, with the signed attribute `signing-certificate-v2`, for ECDSA
  `ecdsa-with-SHA256` named explicitly, the certificate and chain without the root. The reservation is the certificates plus
  3 KB, rounded to 1 KB. Chain building and the usage rule are shared with `sigverify_win`. Tests (`sign_win_tests.rs`)
  use an unnamed CNG key and a self-signed certificate (`CERT_CREATE_SELFSIGN_NO_KEY_INFO`, else crypt32 searches the
  providers and hangs); checked with OpenSSL `cms -verify -cades` as well.
- **Encrypted documents** (#186): lopdf encrypts every string and stream of the update and leaves a direct `/Contents` of a
  signature in clear. `edit/sign_rights.rs` accepts only V1 / V2 (RC4), V4 with V2 / AESV2 and V5 with AESV3, with one named filter for
  strings and streams, because lopdf takes RC4 for an unknown name and no encryption for a missing one. Rights: an existing field =
  bit 9 (from revision 3) or 6, a new field = 6 and 4, certifying = also 4; the owner password lifts all, an empty one never
  counts. `edit/sign_source.rs` reads every object that is written again from the file once more: lopdf keeps a string it
  cannot decrypt as it is, and it would be encrypted twice. The window reads again when `doc.rights` change. The verifier compares
  `/Contents` with the gap in encrypted files too (not an indirect one), and a later change of `/Encrypt` is never allowed
  (`signature_diff/encryption.rs`). Verified with PDF-XChange Editor (2026-12-23): two signatures each with RC4, AES-128 and
  AES-256, *not modified*.
- **Look** (`pdf/edit/sign_look.rs`): a form XObject with text in the embedded Ubuntu Light (subset, so diacritics
  work) that shrinks to fit, an optional picture on the left, turned by the page rotation. The rectangle of a new field
  is given as the page is shown (as for stamps) and converted to user space by the core.
- **Flow** (`signing.rs`, run on the thread of the window `app/dialogs/sign.rs`): bytes of the open document = bytes on
  disk, else *changed*; the signer; `prepare` / `seal`; **then** the check (`sigverify::verify_bytes`: the new
  signature covers the file and is not damaged; PDFium opens it with the same number of pages) and only then an atomic
  write into a file that is not open in a tab. A job whose window goes away moves to `App::sign_left` (`Leftovers`) with its
  cancel flag set; when the file was written after all the user is told (#189). The open document is never changed, so nothing of it is saved into the
  signed file later. The drawn rectangle is `DocEdit::sign_area` (tool `tools/sign.rs`).
- From the independent review (forgeries are tests in `pdf/edit_sign_tests.rs`): the page is found by the lopdf list
  **and** a walk by `/Kids` as PDFium does it, a difference refuses; the page gets an `/Annots` array of its own (an
  indirect one may be shared); an empty field has no value of its own **or inherited**, no kids and is not read-only;
  locks of earlier signatures are honoured (#188, below); the check also compares with the
  signatures the file already had, none may become damaged or get changes its rules do not allow.
- Verified with PDF-XChange Editor (2026-12-21): an RSA and then an ECDSA signature, both *VALID*, visible on a page
  turned by 90°. Not tried: a real smart card, Adobe Acrobat.
- Verified with PDF-XChange Editor (2026-12-23, #190): a second signature in a **new** field of a document certified with DocMDP
  `/P 2` (the certification stays intact, the change counts as allowed); a new and an existing field in a form with
  `/NeedAppearances true` (our look is kept; a text field without an appearance is drawn by the viewer, so signing leaves the
  flag as the file has it); a page with an indirect `/Annots`.
- **Unseen fields** (#190): `EmptyField::unseen` (`NoPage`, `Hidden`, `NoSize`) only drives a warning in the window; the bytes
  written are the same. `SigEntry` / `SigReport` carry `field_id`, so *Sign…* in the Signatures window opens the Sign window
  by object, not by name (`SignDialog::wanted`, resolved by `take_wanted` when the fields of the current revision are read).
  The form part of the window is in `dialogs/sign_form.rs`.
- Tests: `pdf/edit_sign_tests.rs` with a fake signer (a DER sequence holding the SHA-256 of the two ranges), every result
  read back with `signature::scan`.

### Adding a time stamp (issue #173, PAdES B-T)

- `signing::with_stamp` wraps the signer in `stamping_win::Stamping`, itself a `Signer`: it checks the address (before the PIN), signs, asks
  the server and accepts the token when nonce, imprint and SHA-256 fit and `timestamp_win::check` finds it right (a server Windows does
  not trust is accepted and reported). Every failure is `SignError::TimeStamp` and nothing is written; it is never left out silently.
- `Stamping::ask` does the retries and looks at Cancel and the limit of 60 s before, between and during the attempts. An attempt is
  `http::post_time_stamp`, the only use of plain http; no redirect, cookies or log-on. When it is given up, its connection is closed at
  once, whatever the server does (#229, see *Requests* under Updates).
- The token is added with `CMSG_CTRL_ADD_SIGNER_UNAUTH_ATTR`; `timestamp::message_parts` asserts that everything else is byte for byte the
  same. 16 KB more are reserved.
- `sign.time_stamp` and `sign.time_stamp_url` never travel in a settings file: a foreign one could name a server.
- Checked with OpenSSL (`cms -verify -cades`, `ts -verify`) and a real server (DigiCert, 2026-12-24; ignored test
  `a_document_signed_with_a_real_time_stamp_server`).

### Fields locked by a signature (issue #188)

- **One source:** `pdf/field_lock.rs` has the rules (`FieldLock`: All / Include / Exclude / Unclear; `Restriction`: all locks of one
  signature and `/P` of `/Lock`), `field_lock/document.rs` reads them for a whole document (`DocumentLocks`, `Blocked`). The signer,
  the verifier and the edit session all ask there. A restriction is the union of the `/Lock` of the signed field and every
  FieldMDP reference of its signature. A named field stands for itself and all below it, in Include and in Exclude.
- **Fail closed:** what is not understood is `Unclear` and locks everything: a bad `/Action` or `/Fields`, a name that does not
  decode for certain or has a dot of its own, `/Parent` against `/Kids`, a FieldMDP reference no signature leads to (unless the
  trailer does not reach it: a leftover of a removed signature), a tree not read to its end when there is any sign of a lock,
  and more work than the caps allow (100 rules per signature, 2 million names, 5 million rule-against-field checks).
- **Parents:** `covered_nodes` passes a lock up to the nodes above, because `/V` is inherited.
- **Signer:** a covered field is refused, a new field under All / Exclude / Unclear too, everything after a level 1 (`/Lock /P 1` or a
  DocMDP reference of any signature, also without `/Perms`). A field with a `/Lock` of its own gets the FieldMDP reference (`/Data` = the
  catalog); `/P` stays in the `/Lock` only. Removing an empty field still refuses any `/Lock`.
- **Verifier:** `compare(prefix, full, &Restriction)` takes the lock from the **signed revision**; `ChangeKind::LockedField` is never
  allowed. *Claimed* (reached from a known change) and *classified* (looked at itself) are separate, so a new field cannot
  hide behind `/DSS`. `signature_diff/rules.rs`: a new time stamp beside a lock must be complete and unseen; `/NeedAppearances
  true` and a new `/DR` / `/DA` count against a lock; the order of `/Annots`; objects the signed part already refers to. The
  list may still miss something (a visible signature or comment laid over a locked field, #173); `Valid` is not affected.
- **Encrypted files** (#230): a CR as it is in the encrypted bytes of a name gives another letter, and the document does not show it.
  The editor and the signer read the locks with `DocumentLocks::read_from(&Source)`; `signature_diff/source.rs` looks at the bytes of the
  names (only `/T` and the `/Fields` of locks) when a rule goes by names. A raw CR, an object that is not plain, a table that names an
  object by another number or a rebuilt table make the locks unclear. So do an object on the way to a name that is only a reference to another
  one (also as a member of an object stream), a chain of more than 33 references (lopdf follows 128), a file that does not start with
  `%PDF-` (lopdf counts all places from there), a row of the table that leads beyond the end, and an object of the table lopdf does
  not have (it ends an encrypted object at the first `endobj`, even in a text). An empty signature field whose own `/Lock` is not certain is not
  offered and not signed. The bytes must be those the document was read from.
- **Files that may hide a lock** (#234, #235, #236): `Source::is_misread` (`signature_diff/misread.rs`) is asked whether a signature was seen or
  not, once per `Source`; yes makes the locks unclear and offers no empty signature field for removal.
  - *Not decrypted by lopdf, but encrypted for PDFium*: a trailer of the chain (`/Prev`, `/XRefStm`) has `/Encrypt` and lopdf saw none
    (`table::any_encrypted`; the tables are not unpacked). PDFium merges all trailers when it rebuilds the table, so a file with the name
    `/Encrypt` anywhere and a signature has to be sound too (`readers::plain_file`, at least one page).
    `edit::read_document` refuses such a file, signed or not, with `EditError::Undecrypted` (`misread::is_left_encrypted`): what is added
    would not be encrypted, and other programs would decrypt it all the same. So it is view only: no edit, copy, signature or list of
    comments. A mention of `/Encrypt` is forgiven only when PDFium opens the file by
    the same table as lopdf (`readers::opens_by_table`: the tables, the header of every object they name, the encryption, the catalog and the pages
    are written plainly; other objects may be odd). Its conditions were taken one by one from
    the source of PDFium (`CPDF_Parser::StartParseInternal`, chromium/8193) and are to be compared with it again when PDFium is raised; the cipher and what PDFium
    does not decrypt (`/ID`, metadata) belong to them. The same is asked of every file lopdf decrypted (`misread::is_decrypted_otherwise`), because
    PDFium looks for the encryption anew when it makes the table anew. So an encrypted file with a damaged table is view only, and so is a damaged file with the word in it.
  - *Decrypted, but an object is lost* (`lost.rs`): its row leads to its header, read as loosely as PDFium does (`7. 0 obj`), and lopdf does
    not have it; or a member an object stream lists. Counts only in a file with a signature, listed or not. It need not be the signed field:
    any lost object locks all fields. A row that leads to nothing is harmless.
  - `%PDF` at the start and `%PDF-` later: the programs count the places from different ones; always unclear.
  - *Another object is taken* (`taken.rs`, #236), with and without encryption, only in a file with a signature. lopdf stores an object by the
    number in its header and forgets freed ones; PDFium goes by the row of the number (`table.rs`) and never frees an object of a classic table.
    An object lopdf has from another place is always unclear: a row of another number that leads to a copy, an older generation PDFium
    keeps, a number twice in the list of an object stream. One lopdf does **not** have (freed, odd header, unreadable), or may have from an older
    object stream, counts only when a form or a signature uses it (`Taken::matters`, by the roles of `roles.rs`; a comment does not). The dictionary of the
    encryption and an object named by another generation count as missing too. When `table.rs` cannot read the table, or starts at another
    one than lopdf, nobody knows what PDFium takes: any sign of a lock or a certification in the file (`has_lock`) makes it unclear.
    A signed file with such a table (rows of 19 characters, for example) and any lock is unclear as a whole (#239, closed as not planned). An object stream counts only when all
    programs unpack it alike (`table::unpacked`).
  - Cost: a search for the name `/Encrypt` and for signed gaps through the file; in a signed file the table is read once more and the object
    streams are unpacked again.
- **Editor:** `scan()` sets `FieldDesign::locked`, the field is view-only and says why (`app/lock_text.rs`); `EditSession::apply` refuses it
  with `FormLock::Field(Blocked)`.
- Reviewed twice by an independent agent. Tests: `field_lock_tests.rs`, `edit_lock_tests.rs`, `edit_lock_forgery_tests.rs`, attacks 40–45
  (`make_signature_samples.py --locks`). Not tried: a file signed this way in Adobe Acrobat or PDF-XChange.

### Removing an empty signature field (issue #187)

- `pdf/edit/sigfield.rs`. The session gives every removable field an entry `Annot::EmptySignature` (`Access::Delete`, numbered after the
  links, so no other key moves); deleting it is an ordinary change with undo. `tail()` calls `cut_fields` **last**: it takes
  the reference out of `/Fields` or the parent's `/Kids` (empty containers too), `/CO`, and sets `/SigFlags` 0 when no signature field
  is left, reading each object from the update first, so what filling, the outline or labels wrote is merged. A field that could not
  be cut fails the edit.
- **Nothing is offered** in a document with any signature, time stamp or certification: `signed()` searches all objects with their
  nested values **and** asks `signature::scan_document`. Also not: XFA forms, field trees that are too deep, too large or have direct
  nodes, a widget listed twice, constraints (`/Lock`, `/SV`). When in doubt it says no.
- From the independent review (each a test in `pdf/edit_sigfield_tests.rs`): inline signature dictionaries with an indirect `/FT` or an
  inherited one were not seen as signatures; references to references left the field in the form; orphans of an earlier
  removal kept `/SigFlags`.

## Redaction (issue #108)

Design, promises and limits: `docs/issues/107-redaction.md`; for the user `docs/redaction.md`.

- **Core** (`pdf/edit/redact/`, pure; `mod.rs` has a table of its files): `check` (what would happen, which pages need a
  picture and why), `apply_forced` (the new file), `verify` (what a written file still has in the areas). *Fail closed*: what
  is not understood for certain is a `RasterReason`, and a page that needs a picture and has none is an error. Content is
  read by a strict lexer of its own (lopdf drops an unreadable rest silently); operators that stay keep their bytes.
  Written with `clean::write_document`, never as an update. Objects that held something removed leave the file unless
  something still draws them (`live.rs`).
- **Where readers differ** (text state before a form, odd widths, damaged Flate data, `Do` with two names …) PDFium may show text
  elsewhere than the specification says: such content near an area asks for a picture. Found by attack tests, now
  `edit_redact_leak_tests.rs`, `_damage_`, `_limits_` (bombs, cycles) and `_fuzz_`.
- **Marks** (`pdf/redactmark.rs`, `Annot::Redact`): `/Redact` annotations in the edit session. Marks of text are lower than the line, so
  the neighbours are not touched; the core removes a glyph whole when its cell meets the area.
- **The way to the file** (`redaction.rs`): `plan` works on a snapshot (base + tail) on a thread, `perform` draws the pages that need it
  (`content_only`: no annotations), applies, then asks `verify` **and** PDFium's text (`Eyes`, a trait, so tests can use an engine
  that lies). Something left → that page becomes a picture → checked again → otherwise no file. The bytes are written last.
  On pages with pictures `covering` grows the areas to whole characters (and over the space between two of them), or the
  upper ends of scanned letters would stay above the mark.
- `pdf/inmemory.rs`: a thread asks the PDFium worker about bytes in memory and waits; the library is never used elsewhere.
- UI: `tools/redact.rs`, `app/redact.rs`, `dialogs/redact_search.rs`, `dialogs/redact_apply.rs`.

## Sanitize Document (issue #111)

For the user `docs/sanitize.md`.

- **Core** (`pdf/edit/sanitize.rs`, pure): `Item` (ten kinds), `Items` (a bit set, `Copy` so it can sit in `CopyOutput`),
  `Found` (a count per item and the older revisions), `survey` and `sanitize`. Both go through one function, `strip`: the
  survey strips a copy of everything and counts what went, so the number in the window is what the item removes.
  `sanitize` reads the file, strips, and writes it with `clean::write_document` (`Security::Keep`, so an encrypted file stays
  encrypted): older revisions and every object nothing reaches are gone, and removing an annotation from `/Annots` lets
  `dead_objects` / `scrub` clean the references to it (`/Popup`, `/IRT`, structure tree).
- Where each item lives: *Metadata* = trailer `/Info`, `/Metadata`, `/PieceInfo`, `/LastModified` on **every** object (pages,
  images, forms); *Attachments* = `/Names /EmbeddedFiles`, `FileAttachment` annotations, `/AF`, `/Collection`; *Comments* =
  the markup subtypes of `classify` (not `Link`, `Widget`, `Redact`); *Forms* = `Widget` annotations and `/AcroForm`
  (clearing `/V` alone would leave the value in the appearance stream, so the whole form goes); *Scripts* = `/Names /JavaScript`,
  `/AA` everywhere, `/A` and `/OpenAction` that are or lead (by `/Next`) to a JavaScript action, `/AcroForm /XFA`; *Links* =
  `Link` annotations; *Thumbnails* = `/Thumb`; *Bookmarks* = `/Outlines` (and `/PageMode /UseOutlines` is reset).
- **Hidden layers and hidden text** (#184, `pdf/edit/hidden/`): one function for the survey and the removal, on the strict lexer, fonts and
  structure code of redaction. `layers.rs` decides what a viewer hides (`/BaseState`, `/ON`, `/OFF`, `/AS` for View, `/OCMD` with `/P` and
  `/VE`); a state that cannot be told, or that PDFium reads the other way, is *unsure* and refused when content depends on it.
  `walk.rs` / `run.rs` read every stream that is drawn, once per way it is drawn (resources, inherited text state), and all ways must give
  the same bytes. In a hidden span painting goes and the graphics state stays (readers apply it); the advance of removed text is
  written only when visible text goes on from there. `reach.rs` counts only resources that something visible draws, so a
  shared dictionary keeps nothing alive; `groups.rs` takes unused groups out of `/OCProperties` (deleting it whole would show the
  content). *Fail closed*: `EditError::Hidden(Blocked)` with reasons and pages; `sanitize` surveys its own result and gives no file
  when something is left. Without `/OCProperties` and without the operator `Tr` no page is read strictly.
- **Matrices and clip paths around hidden content** (#184, #208, `hidden/paths.rs`): decided at the end of a stream
  (`settle_frames`). They form a tree of frames; one that hidden content touched is *affected*. Without anything visible under it, it goes; an
  affected matrix with nothing painted directly and one matrix inside that leads to something visible is multiplied into
  that one. A clip path or a soft mask that visible content needs stops the joining.
- Where it runs: `CopyOutput::Sanitized(Items)` goes through the same thread as a cleaned copy (`saving/copies.rs`
  `start_cleaning`): the file dialog, the check that the target is not an open tab and the question about signatures that a
  rewrite ends all come from there.
- UI: `dialogs/sanitize.rs` is a `ToolWindow`. It waits until the changes of the document are on the worker, then a thread asks the
  worker for the bytes (`Engine::snapshot`, like Apply Redactions) and surveys them; a change of the document makes the list
  again, and what the owner checked is kept. Not checked at the start: what only makes the document less interactive
  (`Item::default_on`).
- Tests (`pdf/edit_sanitize_tests.rs`): a file with a secret text in every item, as plain objects and in object streams; each
  item alone removes its own texts and nothing else, all items leave a plain document, none changes nothing. The check reads the
  copy **object by object** (the bytes of a copy written with object streams do not show a string).

## Export to Word (issue #121)

For the user `docs/convert-to-word.md`.

- `textflow.rs` (pure): `page_lines` walks the `PageText` characters in PDFium order and cuts a line at a generated line
  break, where the next letter is on another line (overlap of the boxes under 40 %), jumps back, or is more than 1.2 line
  heights to the right (the other column of an interleaved stream; not right after a bullet). A character without a box
  (space, break) only adds text; a gap of 0.3 line heights without a space character gets one. `LINE_HYPHEN` ends a line and
  sets `Line::hyphen`.
- `reading_order`: lines sorted by centre y; a line over 70 % of the page width ends a *band*; `split_columns` cuts a band
  at every x gap of 1.2 × the median size that no line crosses and needs two lines per column (a smaller column joins its
  neighbour – a page number is not a column). Bands without a gutter and the wide lines stay one region; columns are
  regions of their own, so a heading is followed by its columns. Pieces of one row are joined again by `join_rows`.
- `region_blocks`: paragraph breaks from the line pitch (lower quartile of the pitches × 1.35), an indented line after a
  flush one (not after a list item), a last line shorter than 75 % of the region, a marker (`marker_len`) or a change of
  heading level; headings from `size / body` (body = median over the characters of **all** pages: `FlowBuilder::finish`).
  `join_line` does the hyphen rule.
- **Look of the text** (#194): `Request::StyledText` reads the characters with `PageText::styles`, a side table of runs
  (`pdf/textstyle.rs`: bold, italic, family, colour); the viewer and the search ask for the plain `PageText`, because the
  font calls make the read about 50 % slower (3.0 → 4.6 ms for 4400 characters). `textflow_runs.rs` keeps `Run`s beside
  the plain text of every line and block: the analysis works on the text, each join is mirrored on the runs. The family
  most letters have is `Flow::default_family` and no run names it; black and near-white are no colours. A line that is bold
  throughout, shorter than 75 % of the column, not ending like a sentence and apart from other bold lines is a heading of
  level 3, unless most of the document is bold. Web and mail links only (`links::uri_to_open`); the job asks for the
  links of a page after its text (`word_links_received` takes only the answer it waits for).
- **Running lines, rotated text** (#196, `textflow_edges.rs`): the builder keeps the lines of all pages until `finish()`. A line in the
  outer 12 % of the height, outermost after peeling from the edge, not as big as a heading, goes when the same text is at the same
  distance from the edge on three pages, or when it is a page number that follows the pages (`number - position` constant). A
  word with a number (*Question 5*) is never one, and nothing is removed when nothing would be left. `Config::word_leave_out_edges`,
  `--keep-headers`. Letters that run down, up or upside down are cut into lines in a frame turned to them (`to_frame`) and become
  paragraphs of their own after the regions that start above them. Diagonal watermarks (five letters or more along a slanted
  line; PDFium calls them `Right`) are always dropped. `reading_order` and the gutters are in `textflow_order.rs`.
- `textflow_write.rs`: `WordFormat` (`Docx`, `Rtf`, `Html`, stored in `Config::word_format`). XML text drops characters XML 1.0
  forbids (a form feed would make Word refuse the file); RTF writes `\uN?` with a signed 16-bit N, a UTF-16 pair above the
  BMP. DOCX = `[Content_Types].xml`, `_rels/.rels`, `word/document.xml`, `word/styles.xml` (Normal, Heading1–3),
  `word/_rels/document.xml.rels`, `docProps/core.xml`; `zip()` writes a deflated ZIP by hand (`flate2` + `crc32fast`, local
  headers, central directory, end record, fixed 1980-01-01 time stamp; no ZIP64).
- UI (`dialogs/word.rs`): a `ToolWindow` like Export Images. The job asks the worker for one page text at a time; the answer
  is taken in `opening.rs` by `word_text_received` (only for the page the job asked for) and does **not** enter the viewer's
  text cache (which keeps only a few pages). Layout of a page runs on the UI thread (milliseconds); `finish()` and the file
  write run on a thread. The command is `convert.word` (`can_export`: not for documents that forbid copying text).
- **Pictures** (#193): `Request::PagePictures` → `pdf/pdfium_pictures.rs`: the walk of the dark pages (`pictures.rs`,
  strips joined, clips applied), the pure rules `textflow_pictures::wanted` (no bullets, nothing that fills 80 % of the page, no
  text over it: a scan with an OCR layer stays text), then `render_kept` draws each picture alone (at most 220 dpi and
  4 Mpx). The window encodes a page on a thread before it asks for the next one (PNG, JPEG when under two thirds; 50 MB in
  all). `arrange` cuts the region the picture overlaps at its centre, or the whole page when it lies across columns;
  without pictures `reading_order` runs as before. A paragraph that goes on below a picture stays one paragraph. Repeated logos
  in the margins go with the running lines. Writers in `textflow_write_pictures.rs`. `Config::word_pictures`, `--no-pictures`.
- **Tables** (#195): `Request::PageRules` → `pdf/pdfium_rules.rs` gives the straight rules of a page (also in form XObjects; none for
  a drawing of more than 20 000). `textflow_tables.rs` joins them, makes a grid of every connected set (missing inner rules =
  merged cells, a cell that is no rectangle = no table); lines are cut at the vertical rules while they are read.
  `textflow_tables_aligned.rs` finds tables without rules (one line per cell) and is conservative: three rows of short one-line cells in line, no
  sentences, lists or contents. The lines of a table leave the page before `reading_order`; the table is placed like a
  picture (`Kind::Table(i)` into `Flow::tables`). Writers in `textflow_write_tables.rs`.
- **More tables** (#204): `textflow_tables_page.rs` runs the detectors for one text direction in the order of trust: grids,
  `_hrules` (two or more horizontal rules of one extent, at least 100 pt, with a header between the first two or above the first;
  at most one column of running text unless rules part every row), `_multiline` (rows told by a larger gap or by the first
  column; two columns need the gaps and a bold header), `_aligned`. Turned text is searched in its own frame with the rules
  turned (`RawTable::turned`) and placed like turned paragraphs; a grid that holds upright letters is no turned table.
  `textflow_tables_join.rs` (`FlowTables`): `finish()` appends the table that begins a page to the one that ended the page before
  when the columns and borders are the same; a repeated header goes, another header keeps them apart, a row split by the
  break stays two rows. Two tables without a header and with the same columns are joined too. `_multiline` leaves the
  columns of an index alone (`is_index`: entries that end with a comma and a page in two columns).
- CLI: `Target::Word(WordFormat)`, `cliconvert::write_word`.
- Tests: synthetic pages (columns row by row, heading over columns, indent, short last line, lists, hyphen, boxes without a
  space), the writers (the DOCX is read back with `update::unzip`), and `pdf/edit_textflow_tests.rs` – a real two-column
  PDF whose stream alternates the columns, read by PDFium.

## Export of tables (issue #258)

For the user `docs/export-tables.md`.

- The tables are those of `Flow::tables` (the same reading as Export to Word, without pictures). `tables_sheet::grid` puts the cells into columns;
  a merged cell covers its places, so merged ranges never overlap. `Cell::several_lines` marks text joined from more lines: never a number.
- `tables_number.rs`: `parse` says what a cell is by itself (`Number`, `Ambiguous` for `1,234`, `Spaced` for `421 905 123`), `Column` collects what
  the column shows, `resolve` decides; without evidence it stays text. Numbers are kept as digits, nothing goes through a float.
- `tables_xlsx.rs`: inline strings with the text format, no formulas; number formats keep decimals and grouping; the container is `textflow_write::zip`.
  `tables_csv.rs`: BOM, CRLF, an apostrophe before text a spreadsheet would run.
- Both windows get `Response::StyledText` and `PageRules`; `opening.rs` offers them to the tables first, which take only the page they asked for.

## Compare Documents (issue #124)

For the user `docs/compare.md`.

- **No page alignment:** the words of a whole document are one sequence (`compare.rs`, `Word::key`: line hyphen dropped, ligatures
  written out; case and punctuation count). Text that reflows over a page break stays equal and an inserted page is one run of
  added words. Headers, footers and page numbers would stand in the middle, so they are left out by default
  (`textflow_edges::running_rects`, `Config::compare_leave_out_edges`).
- `compare_diff.rs` (pure, on numbers): common ends off, anchors = runs of 4, then 1 words unique on both sides, longest
  rising chain, gaps on an explicit stack; a gap without anchors goes to Myers with at most 1000 edits, beyond that it is one
  edit. So unrelated documents cost a bounded time (2 × 250 000 words: under a second in a debug build).
- After the diff: a pair that differs only in a hyphen at a line end is equal; a pure insertion / deletion **slides** to a page,
  line or sentence start (else an inserted page takes the first word of the next one); whole pages become `PagesAdded` /
  `PagesRemoved`; changes with at most 2 equal words between them are joined.
- Window (`dialogs/compare.rs`): a thread reads both documents through `Engine::text` (no change of the worker protocol). The result
  belongs to two (`DocId`, `edit.revision`) pairs: after an edit or a close the overlay goes and the list is greyed. The overlay
  is painted in `viewport.rs` after `search::text_layer`, from marks indexed by page.
- `compare_report.rs` (pure): HTML (escaped, no script) or text; off when a document forbids copying text.
- **Marked copy** (#202): `compare_comments.rs` makes exactly one annotation per change (highlight, or a note where the newer side
  has no words); `write_copy` puts them with an `EditSession` of its own behind the bytes of the snapshot as one incremental
  update, so signatures and encryption stay. `saving/marked.rs` runs it as a copy job (`Derive::marked`) for the `DocId` of the
  newer document, whichever tab is active, and checks the compared `edit.revision` again when the snapshot arrives.
  `EditSession::set_subject` sets `/Subj` of what is added.
- **Visual mode** (#201): the result is the same `Comparison` with `visual: Some(Visual { boxes, sizes, unrendered })`
  (`compare_visual_model.rs`): no words, word ranges `0..0`, places from `place_at(n, side)`. `compare_visual.rs` is pure, pictures come
  from a function; the window gives `Engine::render` (whole page, background priority, the existing `MemoryOp::Render`).
  Steps: `compare_visual_pages.rs` = fingerprints of levelled thumbnails (64 × 64, high-pass, common structure out) and
  Needleman-Wunsch over them (a band above 120 × 120 pages); `compare_visual_align.rs` = registration (levels by percentiles, turn from
  `enhance::skew_angle`, shift on a pyramid, affine fit on ink blocks without outliers, identity when not plausible);
  `compare_visual_diff.rs` = masks, specks, boxes; `compare_visual_tiles.rs` = other letters in the same place.
- **Test the visual mode with real letters** (`compare_visual_pdf_tests.rs::letter`), not only with the drawn blocks of
  `compare_visual_synth.rs`: strokes of other words lie within half a millimetre of each other nearly everywhere, so "ink without ink
  nearby" saw a replaced paragraph as three specks. The tiles compare shapes: two scans of the same text correlate at 0.9 and more in
  every tile, other words mostly below 0.8.

## Optimise (issue #120)

For the user `docs/optimise.md`.

- **Core** (`pdf/edit/optimise.rs` + `optimise_images.rs`, pure): `space()` adds up the stored stream lengths per kind;
  `optimise()` strips thumbnails / metadata with `sanitize::strip`, recompresses pictures, `compress()`es unfiltered
  streams, keeps identical streams once (hash of dictionary and data, two passes for masks) and writes with
  `clean::write_document` (unreachable objects and older revisions go, encryption stays).
- **Which pictures** (`placed`): only those a page content draws, directly or through forms (CTM and form `/Matrix`,
  the largest size over all uses, `/UserUnit`). Pictures reachable from `/AP`, patterns, Type 3 fonts, soft-mask groups
  or from the resources of a page whose content cannot be read are pinned. Soft masks are never drawn by `Do`, so they
  stay; a base picture may shrink alone unless the mask has `/Matte`.
- **Decoding** is the strict one of redaction (`redact/decode.rs`, `images::jpeg_samples`): Gray / RGB 8 bit and 1 bit;
  anything else is left. Box filter for downsampling; a JPEG that keeps its size must shrink by 20 %, everything else by
  5 %. A lossless source takes JPEG only when it is under two thirds of Flate (drawings stay exact). 1 bit: CCITT G4
  (`fax` crate, `/BlackIs1` false) when smaller than Flate.
- **Thread and UI:** `CopyOutput::Optimised(Options)` goes through `saving/copies.rs` `start_cleaning` (file dialog,
  open-tab check, signature question); `OptimiseProgress` (in the job and in `dialogs/optimise.rs`) carries the count,
  cancel and the sizes. A result that is not smaller is not written (`CopyFailure::NotSmaller`). Closing the window does
  not stop a run.
- Tests (`pdf/edit_optimise_tests.rs`): every skip rule leaves the picture byte for byte, PDFium renders the G4 page
  identically and the downsampled page nearly so.

## Create PDF from pictures (issue #119)

- `imagepdf_read.rs` finds the kind from the first bytes and makes `Picture`s: size, dpi (10–5000, else none), EXIF
  orientation and the data: `Jpeg` = the bytes of the file, `Raw` = deflated grey / RGB / CMYK / indexed samples. More than
  120 megapixels or a side over 60000 is refused before anything is allocated. `imagepdf_tiff.rs`: the pages of a TIFF
  (`tiff` crate, also CCITT fax).
- `imagepdf.rs` (pure): `place()` = page size and rectangle; `PdfBuilder` writes with lopdf, a page and an image object each;
  the orientation goes into the matrix (`pdf::picture::orientation_matrix`), never into the pixels. `convert()` decodes one
  picture at a time; `skip_failed` is on in the window and off on the command line.
- `dialogs/create_pdf.rs`: files are looked at on threads, *Create* runs on a thread with `Progress`; the result is written with
  `save::write` and opened, like in the Scan window. *From clipboard* reads the picture itself (`arboard`): a paste
  request to the window answers with the text when the clipboard holds both, and that text would go into the document.

## Diagnostics (issue #126)

- `diag/mod.rs`: a logger of our own, no dependency. Nothing is written before `diag::init` (main only), so tests never touch the
  settings folder; they use a `Log` in a temporary one. One `write_all` per line on a file opened for appending,
  so several processes can write; over 512 KB the file becomes `mmpdfedit.old.log`.
- **Privacy:** call sites log facts, not texts (`io_kind` instead of the message of an I/O error, `doc_label` = `doc 3`). As the
  second line every text goes through `scrub.rs` (paths, user name, `*.pdf` names) and `escape` (no forged lines).
- **Panics:** the hook of `install_panic_hook` writes thread, place and message and calls the previous hook. Messages of
  the standard library can quote the string they worked on, so `without_values` cuts it out. The hook never waits for
  the lock of the logger (`try_lock`), and a thread-local flag keeps the logger from calling itself.
- **Report** (`diag/report.rs`, pure): built from fixed fields, shown completely in `dialogs/report.rs` before it is copied;
  the address of the GitHub page has no content in it.

## Split View (issue #114)

- **Per-view state** (#159): `ViewState` (`app/viewstate.rs`) holds what belongs to one view – current page, scroll,
  content, percent, zoom, jumps (`jump`, `goto`, `goto_point`, `goto_place`), `sticky`, `overscroll`, `top`,
  `view_rect`, `hover`, `view_centre`, Back / Forward `history`. `DocView` keeps the per-document rest (tiles,
  pending, previews, panes, text, selection, find, edit, links …). `DocTab::start_zoom` is only the zoom a document
  opens with; the view mode and Rotate View stay per tab and are shared by both views.
- **Focus by swapping**: `DocView::view` is always the focused view; `DocView::split: Option<Split { dir, ratio,
  focused_slot, other }>` holds the second one. Moving the focus swaps them, so every command that used `doc.view`
  (navigation, zoom, page box, Find reveal, links, Back / Forward, bookmarks, thumbnails, the session zoom) acts on the
  focused view without changes. The focus moves at the start of the frame to the half under a button press, wheel or
  pinch (not over a menu or window), so the click belongs to the newly focused view. Only raw wheel events count
  (`splitview::takes_focus`, #165): the smoothed scroll coasts on and would take the focus when the pointer crosses over.
- **Loupe**: `ViewState::hover_pass` is the egui pass the hover was set in; `DocView::hovered_place` gives the place and the
  zoom of the half hovered last, so the loupe works in either half without moving the focus (#165).
- **Drawing** (`app/viewport.rs` `show_view`, `app/viewer.rs` coordinates): the other view is swapped into
  `doc.view` while it is drawn, so `view_rect`, `hover`, `view_centre`, `top` land in it; scroll-area id
  `("document", id, slot)`. Pending tiles are cancelled once per frame against the **union** of both views' wanted
  tiles (`merge_frames`) and previews use `previews::order_of_views` – otherwise each view would cancel the other's
  requests every frame. `text.shown` is cleared once per frame and each view adds its pages. Keys, the Find reveal,
  form typing and the text box editor belong to the focused view only.
- **Form fields of the other half** (#170): egui hit-tests a press against the widgets of the frame before, so the view
  without the focus registers the same widgets (`forms::passive`: `Sense::CLICK`, not focusable, no action) and the press
  that moves the focus already hits the field. Sibling uis share the `scope_id` in egui 0.37, so the **slot is part of
  the id** (`forms::field_id`); without it the passive widget replaced the live one of the same field. Moving the focus
  finishes the typing (`finish_field` in `show_split`).
- Pure rules in `src/splitview.rs` (toggle, halves, divider drag 10–90 %, focus choice). Organize renumbering clamps
  both views; view mode / cover / turn changes keep both on their pages (`stay_on_shown_pages`). Full screen and
  presentation show the focused view. The split is not stored in the session.

## Several windows (issue #130)

- **One process, one `App`, one list of tabs.** The first window is the root viewport of eframe, every further one an immediate
  viewport drawn from the frame of the root (`app/windows.rs`, `draw_windows`). `App::tabs` holds the tabs of all windows,
  `DocTab::window` says where one is; so everything that finds a document by its `DocId` or path (worker answers, saving, recovery) knows
  nothing of windows. The active tab is a `TabKey`, not an index.
- **`WindowState`** (`app/window_state.rs`): what belongs to one main window (active tab, strip, ribbon popup, find bar, page box, full screen, mouse
  tools). `App::win` is the *current* window: the one being drawn, otherwise the main window focused last. `App::in_window(id, ..)` is the
  one way to work with another one; it swaps the state in and back. A new field of `App` that describes a window goes there.
- **While windows are drawn nothing about them changes**: a moved tab is a `Request`, `raise_window` is noted; `after_drawing` carries them out,
  then `settle_windows` lets go of windows without tabs.
- **The end of the root viewport is the end of the program.** When the first window closes while others exist, `take_over` gives it the state,
  place and size of the one used last, and that OS window goes instead. The root's id stays `WinId::ROOT`.
- **Closing** (`app/saving/closing.rs`): the close requests of all main viewports are read together in `App::logic`, also while everything is
  minimised (no `ui` then). All windows at once = Exit. Edits made after *Don't Save* are asked about again (`DocEdit::requests`).
- **A close request that comes with input waits** (#245, `close_to_judge`): `logic` runs before `ui`, so what the input of the same frame changes is not known yet.
  The request is held (`SaveState::held`) until `ui` has run, then judged. The waiting input is read in `raw_input_hook`, because eframe may run `logic` alone (an overdue redraw)
  and egui does not show it there. The input of other viewports cannot be seen before they are drawn, so with several windows or an open dialog every request waits one frame.
  Not held at the end of the Windows session or while everything is hidden; after three passes without `ui` it is judged anyway.
- **Changes that wait for the edit session** (`editing/waiting.rs`, `App::waiting_frame`): comments, fields, page operations, bookmarks and properties asked for
  before the session is ready are in one queue of `DocEdit` and count as unsaved; Save and closing wait for them. Page operations go last, because the others were
  asked for on the pages as the file has them. A change that cannot be carried out stops a waiting save or close (`queued_lost`) and is told.
- **Dialogs** (`frame.rs`): a tool window that works with a document has an owner (`ToolWindow::open_from`) and runs with that window as the current
  one; `dialogs_follow` gives it a new owner when the tab of its document moves. Those that keep values of a document keep its `DocId` and refuse
  another one (`dialog.err.other_document`). Preferences, About and the like have no owner. A new dialog goes into the table there.
- **One document in several windows** (`app/second_view.rs`): every view is a tab, the views of a document have the same `DocTab::of`. The `DocView` is in
  exactly one of them and **travels**: the active tab of the current window always has it (`claim_document`); the others are `parked` and their
  `ViewState`, split and pane state wait in `DocView::seats`. Whatever looks for a tab without a document must mind `parked` (`holder_of`). Requests for tiles,
  previews and thumbnails are cancelled against the union of all views (`Shown`), as for the halves of Split View.
- **Dragging** (`app/tabs/drag.rs`, `drag_native.rs`): within 40 points of the strip a tab is reordered, farther away torn off. Positions go through physical
  pixels, because every monitor has its scale; the window under the pointer comes from `WindowFromPoint`. The small window at the pointer is drawn by egui
  but shown and moved by `SetWindowPos`: winit would give it a taskbar button.
- **Placing** (`app/placing.rs`, `monitor.rs`): a new window is made hidden, then moved by commands in physical pixels (`place_made`), for new, torn off and
  restored windows alike.
- **Session**: `Session::tabs` stays one flat list (an older version reads it), `SessionEntry::window` and `Session::windows` add the windows; broken values
  fall back so that no tab is lost (`Session::layout`). After a crash the active document of every window stays closed. The place of the first
  window is in the settings (`Config::main_window`, `windows/first.rs`), so it comes back without a session too; on Windows it is moved while still hidden (`monitor::put`),
  because eframe shows it before it carries out the commands of the first frame.
- **Traps**: `Context::data` is common to all viewports (only focus, areas and popups are per viewport), so an id for something of one window contains its
  `WinId`; `send_viewport_cmd` goes to the viewport drawn now, use `send_viewport_cmd_to`.
- **Tests**: `windows_app_tests.rs` runs the whole `App` (`logic` and `ui`) with several windows in a headless egui context; after every frame it checks that
  each document is in exactly one tab.

## Status bar view-mode button (issue #157)

`statusbar.rs` `view_mode_button`: a frameless menu button with the icon of the current mode's command; its entries
(`STATUS_MENU`, ids checked by a test) are the registry commands `view.single_page` … `view.cover_page` with their
labels, checked / enabled states and customisable shortcuts, run through `run_action`. The status bar keeps its #59
rule: the right-to-left controls are laid out first, the messages get the rest.
