# Architecture skeleton: backend trait, command registry, tools, panes, undo

Create the modular base every later feature plugs into.

- `src/pdf/`: `PdfBackend` / `PdfDocument` traits (open with optional password, page count and sizes,
  render a page region at a scale, page text with positions, outline, annotations, save incremental).
  First implementation on PDFium (`pdfium-render`), loading `pdfium.dll` from next to the exe.
- `src/commands.rs`: command registry. A command = id, `t!` label key, icon id, ribbon tab + group,
  shortcut, enabled predicate, handler. Ribbon, menus and the shortcuts window are generated from it.
- `Tool` trait (pointer events on the page canvas + overlay drawing) with Hand and Select Text stubs.
- `SidePane` trait for Bookmarks / Thumbnails / Comments.
- Undo/redo stack (`Action` with do / undo).
- Unit tests for the registry (unique ids, every label key exists in `lang/en.lang` and `sk.lang`).

Verify: `cargo test`, clippy clean, a command added in one place appears in the ribbon and shortcuts.

Review additions:
- PDFium is **not thread-safe**: `PdfBackend` is a job / message API on a **single worker thread that owns
  all documents**. Render, thumbnails, search, text extraction and print rendering are queued with priority
  and cancellation of stale jobs; the UI never calls PDFium directly.
- Decide the **undo strategy** (the library mutates in place, so plain do / undo does not work for page
  delete): an in-memory snapshot before destructive operations, or edits kept in an app model and applied
  on save.
- Save over the open path = temp file, replace, reload (Windows file locking).
