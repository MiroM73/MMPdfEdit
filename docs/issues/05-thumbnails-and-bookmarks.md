# Side panes: Thumbnails and Bookmarks

Left pane strip with Thumbnails (lazy, background-rendered, click to go to the page) and Bookmarks
(outline tree, expand / collapse all, find). The pane framework is the `SidePane` trait of issue 01.

> **Status (2026-12-06): implemented in commit `cd35c61` (+ follow-up).** Where the code differs from
> this plan, **`docs/architecture.md` -> "Side panes: Thumbnails and Bookmarks (issue #6)" is
> authoritative**. Deviations from the plan below, decided with the advisor:
> - thumbnails have their own `Request::Thumbnail` -> `Response::Thumbnail` instead of "look up
>   `thumb_pending` first in `tile_rendered`" (that routing would let a cancelled thumbnail's late
>   error fall through to `fail_tab`);
> - the thumbnail cache is a `TileCache<RenderSpec, _>` (not keyed by page), so another width is simply
>   another key; `PaneContext` carries `&mut PaneState` and the output list `thumbs_wanted`
>   (`Vec<PaneAction>` was not needed);
> - Bookmarks use the pure `visible_rows` + `show_rows` instead of `CollapsingHeader`.
>
## Implementation plan (written after the code review of 2026-12-06)

This plan was written by Claude Opus 5.5 for the model that implements the issue (e.g. Sonnet).
**Follow it step by step.** It lists traps in the current code that are easy to miss; do not skip
them. If something in the code differs from what is written here (the code moved on), trust the
code, but say so to the advisor before you build on the difference.

### Consult the advisor – more often than usual

This issue touches several modules (PDF engine, worker protocol, document state, viewer, new UI
part, config). **Call the advisor (the stronger model) at each checkpoint below**, not only at the
start and the end. A short call is cheap; redoing a wrong design is not.

1. **Before writing any code** – after reading this plan and the files it names: present the design
   (where the per-document pane state lives, how the `SidePane` trait changes, the new
   `Request` / `Response` variants) and get it confirmed.
2. **Before changing the worker protocol** (`pdf/service.rs`, `pdf/mod.rs`, `pdf/pdfium.rs`) –
   show the new trait method and the outline data type.
3. **Before changing `tile_rendered` / `release_tiles` / the viewer** – the routing of thumbnail
   answers is the riskiest part (see "Traps").
4. **Whenever the same compile or test error appears a second time**, or a design choice is not
   covered by this plan (e.g. how the pane gets textures, how wide the pane is, keyboard focus).
5. **When the UI works in the running program** – before docs and commit; describe what you tested.
6. **Before the final commit.**

Do not make the big decisions alone "because it seemed simplest" – ask.

### Traps in the current code (must be handled)

The viewer's tile plumbing (`src/app/viewer.rs`, `src/app/document.rs`) **must not be reused for
thumbnails as it is**:

- **Pending requests are cancelled every frame.** At the end of `central_panel`,
  `doc.pending.retain(|spec, _| wanted.contains(spec))` cancels every request the viewer did not ask
  for in that frame. A thumbnail request put into `doc.pending` would be cancelled at once.
- **Zoom changes purge the tile cache.** `doc.tiles.retain(...)` keeps only tiles of the current
  zoom, so thumbnails stored in `doc.tiles` would disappear on every zoom.
- **A render error fails the whole tab.** `tile_rendered` calls `fail_tab` for any error other than
  `NoSuchTarget`. A failed thumbnail must only show a placeholder for that page, never close the
  document.
- **Shared request budget.** Viewer tiles are limited by `MAX_PENDING_TILES`; thumbnails must not
  eat this budget (the visible page would wait for thumbnails).
- **Late tiles (#31).** `tile_rendered` keeps a successful tile only if it was still in `pending`.
  Keep this rule for thumbnails too.
- **PDFium memory (#26).** Every page PDFium touches costs about 0.5 MB until the document is closed
  (≈ 265 MB for a 467-page scan). **Never render thumbnails of all pages in advance** – only the
  rows visible in the pane (plus a small margin), at a small size.
- **PDFium is not thread-safe.** The outline is read on the worker thread, like everything else.

### Design

**1. Per-document state lives in `DocView`** (`src/app/document.rs`), not in the global pane
objects (`panes::all()` holds one object per pane type for the whole program, but thumbnails and
the outline belong to one document):

- `thumbs: TileCache<usize /* page */, egui::TextureHandle>` with its own small byte budget
  (e.g. a new `Config::thumb_cache_mb`, default 32, `#[serde(default)]`),
- `thumb_pending: HashMap<RenderSpec, CancelToken>` – separate from `pending`,
- `thumb_failed: HashSet<usize>` – pages whose thumbnail failed (placeholder, not asked again),
- `outline: Option<Vec<OutlineItem>>` (None = not loaded yet) and the pane UI state that must stay
  per document (expanded nodes, find text, scroll position) – a small struct, e.g. `PaneState`.

`release_tiles` (tab left) also cancels `thumb_pending` and clears `thumbs` (the outline stays, it is
small). `fail_tab` and `close_tab` cancel `thumb_pending` too.

**2. Routing of rendered answers.** In `tile_rendered`: if `spec` is in `thumb_pending`, it is a
thumbnail → store it in `thumbs` (or mark `thumb_failed` on error) and return; **only otherwise**
continue with the existing viewer logic. A thumbnail spec is a whole page at thumbnail size
(`tile = {0, 0, width, height}`); it could in theory equal a viewer tile spec at a tiny zoom, so
look it up in `thumb_pending` first. Thumbnails are requested with `Priority::Low` (already in
`service.rs`; remove its `#[allow(dead_code)]`). Limit to e.g. 16 thumbnail requests at a time.

**3. Outline from the engine.**
- `src/pdf/mod.rs`: `pub struct OutlineItem { pub title: String, pub page: Option<usize>, pub children: Vec<OutlineItem> }`
  and a new trait method `fn outline(&mut self, doc: DocId) -> Result<Vec<OutlineItem>, PdfError>;`
  (the trait comment already reserves "outline (#6)").
- `src/pdf/service.rs`: `Request::Outline { doc }` → `Response::Outline { doc, result }`; add it to
  `failure()` and `run()`; a method `PdfService::outline(doc)`; Priority `Normal`. Request the
  outline right after `Response::Opened` succeeds (in `document_opened`), not on every frame.
- `src/pdf/pdfium.rs` (pdfium-render 0.9.7): `document.bookmarks().root()`, then
  `iter_siblings()` / `iter_direct_children()`, `title()`, and the target page from
  `destination()` → `page_index()`; when there is no destination, try `action()` (a GoTo action
  carries a local destination – check the crate API, `src/pdf/document/bookmark.rs` and
  `src/pdf/action*.rs` in `~/.cargo/registry/src/*/pdfium-render-0.9.7`). **Guard against broken
  files:** limit the depth (e.g. 64) and the total count (e.g. 10 000) – a malformed outline can
  contain a cycle.
- `src/pdf/mock.rs`: return a small fixed tree so the service and UI logic can be tested without
  the DLL. Add a real-engine test in `pdfium.rs` with a minimal PDF that has an `/Outlines`
  dictionary (it skips itself without the DLL, like `open_and_render_a_minimal_file`).

**4. The `SidePane` trait** (`src/panes.rs`) gets what the panes need, without giving them the
`PdfService` (panes stay UI-only and testable):
- extend `PaneContext` (or pass a `&mut PaneState` / doc data) with: doc id, page sizes, current
  page, the thumbnail textures, the outline;
- extend `PaneAction` with `RenderThumb(usize /* page */)` (the shell sends the request, applying
  the limits) next to `GoToPage(usize)`. Several actions per frame → return a `Vec<PaneAction>`.
- The `Placeholder` stays for Comments (#13).
Present the exact signature to the advisor (checkpoint 1) before writing it.

**5. The UI** – a new file `src/app/sidepane.rs` (`impl App`, `use crate::app::*;`, keep it under
~800 lines; the panes themselves may go into `src/panes/thumbnails.rs` and
`src/panes/bookmarks.rs` if `panes.rs` grows):
- `egui::Panel::left("sidepane")` in `App::ui` (`src/app/mod.rs`), **before** `CentralPanel`,
  resizable, width kept in `Config` (`side_pane_width`, `side_pane_visible`, `side_pane_active`
  with serde defaults).
- A vertical strip of pane buttons (Bookmarks / Thumbnails / Comments, icons from `icons.rs`,
  tooltips with `t!`); clicking the active one hides the pane, like PDF-XChange.
- A command in `src/commands.rs` to show / hide the pane (View tab of the ribbon, e.g. F4 if free
  – check the existing shortcuts), so it appears in the ribbon automatically.
- **Thumbnails:** `ScrollArea::vertical().show_rows` (only visible rows are laid out), thumbnail
  width ~ pane width minus margins, height from the page aspect ratio, rendered at
  `pixels_per_point`; a white rectangle placeholder until the texture comes; the page number under
  each; the current page highlighted; click → `GoToPage`; when the current page changes (scrolling
  in the viewer), scroll the pane so it is visible – but not while the user scrolls the pane.
  When the pane width changes much, the thumbnail size changes: drop `thumbs` of the old size.
- **Bookmarks:** `egui::CollapsingHeader` (or `egui::collapsing_header::CollapsingState` with ids
  per node), click on a title → `GoToPage`; buttons Expand all / Collapse all; a find box that
  filters by title (case-insensitive, keeps the parents of matches; put the filter into a pure,
  unit-tested function); "No bookmarks" when the outline is empty.
- Idle CPU: no repaint loop; the worker's `wake` already repaints when a thumbnail arrives.

**6. Strings and docs**
- Every visible string through `t!`, keys in **both** `lang/en.lang` and `lang/sk.lang`.
- `docs/architecture.md` (a new "Side panes (#6)" section and the Panes line of the skeleton
  section), `docs/history.md` (one line), `docs/roadmap.md` (#6 done), README feature list.

### Tests (pure functions, no UI)
- outline filter (matches, parents kept, case-insensitive, empty filter = everything);
- which thumbnail rows are visible / requested for a scroll offset (if you put it into a function);
- service: `Request::Outline` round-trip with the mock, and the failure answer without an engine;
- pdfium: outline of a minimal PDF (skips without the DLL);
- the thumbnail answer routing: a thumbnail error does not fail the tab (if testable without egui,
  otherwise verify in the running program and say so).

### Verify in the running program
Back up `%APPDATA%\MMPdfEdit` first and restore it afterwards (see `CLAUDE.md`). Check: a document
with bookmarks (click, expand / collapse all, find), a large document (467 pages scan in
`target/spike` or similar) – scroll the thumbnails fast, watch the memory in Task Manager stay
bounded, the viewer still renders the visible page first; zoom the document – thumbnails stay;
switch tabs – each tab has its own outline state; close a tab while thumbnails load; hide / show
the pane; restart – the pane width / visibility / active pane are kept.

### Commit
Detailed English message, ends with `Closes #6`. Do not push.
