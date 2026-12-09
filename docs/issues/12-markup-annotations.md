# Highlight, Underline, Strikeout, Sticky Note and Comments pane

Text markup tools on the selected text, Sticky Note, Comments pane listing all annotations with
jump-to, edit and delete. All are standard PDF annotations.

> **One write path (planned in #12, `11-typewriter.md`):** PDFium only displays an edited document; changes go
> through the edit session on the worker (lopdf, an incremental update on the base bytes), never through the
> PDFium editing API – a PDFium change would be lost at the next reopen.

## Implementation plan

Call the advisor at every **checkpoint** below. Each step ends with tests and its own commit
(`Refs #13`; the last one `Closes #13`).

### Scope
- Create: Highlight, Underline, Strikeout (from selected text), Sticky Note.
- Comments pane: every annotation a user would call a comment (also FreeText and the kinds of other
  programs: Squiggly, Ink, shapes, stamps …), without `Link`, `Widget`, `Popup` and hidden ones. Grouped by
  page; icon, author, date, text. Jump to, edit the comment text, change the colour, delete.
- Replies (`/IRT`) are shown under their parent and deleted with it. Creating replies and review states
  is not part of this issue.
- Kinds of other programs that we do not draw can be listed, commented and deleted, never redrawn.

### Decisions
1. **One enum, not a trait.** `pdf::annot::Annot = Text(FreeText) | Markup(Markup) | Note(StickyNote) |
   Other(Other)`, with `page()`, `rect()`, `contents()` and the shared `Meta { author, modified }`. It
   replaces `FreeText` in `Listed`, `Applied`, `EditOp`, `Out`, `Step`, `Saved` and the session `Entry`.
   History, saved state and the worker protocol need `Clone + PartialEq`, and an exhaustive `match`
   finds every place that has to learn a new kind.
   - `Markup { page, kind, quads: Vec<TextRect>, color, comment }`
   - `StickyNote { page, at: (f32, f32), color, comment }`
   - `Other { page, rect, subtype: String, comment }`
2. **A change is a group.** `EditOp::Apply` takes a list of `(Option<AnnotKey>, Option<Annot>)` (plus the
   fonts needed), applies all or none, and the worker rebuilds the tail and reopens **once**. One undo
   step is one group: marking a selection over several pages, or deleting a comment with its replies.
3. **Redraw only what changed in its look.** A new `/AP` is written only when geometry, colour or kind
   (or the text of a FreeText) differ from the base. Editing only the comment keeps the dictionary and
   the appearance of the other program (remove `/RC`, set `/Contents`, `/M`).
4. **The list without a session.** Showing the pane must not cost the memory of editing (#64). A listing
   job reads and parses the file on a thread of its own (as `prepare_edit`, no PDFium), returns
   `Vec<Listed>` + stamp and drops the document. It uses **the same function** as `EditSession::load`, so the
   keys are the same for the same file; when the session arrives its list replaces the listing. A change
   asked on a listed key is sent only if the stamps agree, otherwise the list is read again.
   Listing also works for damaged files that editing refuses (read only then).

   Measured on synthetic 130 MiB files of 300 pages (as #63):

   | way to get the list | time | memory while working | kept afterwards |
   |---|---|---|---|
   | edit session (`EditSession::load`) | 70 - 110 ms | +392 - 415 MB | all of it |
   | `lopdf` load, list, drop | 65 - 105 ms | +262 - 288 MB | +1 - 2 MB |
   | PDFium, annotations of every page | 50 - 60 ms | +124 - 131 MB | until the #26 trim |

   The listing job is chosen for what it keeps: looking at comments in several files must not add up.
   PDFium would need a second parser of the annotation dictionaries and would occupy the worker.
5. **Rectangles of the marked text** are collected the way Copy collects text: a selection may cover
   pages whose text the UI does not have (Select All), and `app/selection.rs` (`CopyJob`, `start_copy`)
   already walks it page by page through the worker. Extend that walk to return `line_rects` per page
   (it has the same speed limit, #52), then send one change group.
6. **Tools.** Highlight / Underline / Strikeout (Comment tab): with text selected the command marks it at
   once; without a selection it chooses a tool that selects like Select Text and marks on release.
   Sticky Note: a click places a note and opens its text in the pane; drag moves it.
7. **Selecting on the page** works with the markup tools and the Sticky Note tool (click without drag;
   Delete removes, context menu: colour, edit comment, delete). Hand and Select Text keep behaving as
   today – making annotations clickable there would need the list of every opened file.
8. **Comment text is edited in the pane** (a multiline field under the selected row), not in a window on
   the page. It becomes one change when the field is left. For a FreeText "edit" starts typing in the
   box on the page instead (its comment is its visible text – never two editors for it).
9. **Appearances** (new module `pdf/markup.rs`):
   - Highlight: filled quads in a transparency group with an `ExtGState` `/BM /Multiply`.
   - Underline / Strikeout: a line per quad, width relative to the quad height.
   - Sticky Note: a small drawn icon, `/Name /Comment`, flags Print + NoZoom + NoRotate, no `/Popup`.
   - `/QuadPoints` in the order readers really use (top left, top right, bottom left, bottom right as
     seen); reading accepts any order and takes the bounds of each four points. Skewed quads of other
     programs are never redrawn (colour is then not offered).
   - Checked with PDF-XChange Editor 2026-12-08: `/QuadPoints` are in that order, also on a page turned
     by 90° (corners as the reader sees them). Highlight: colour `1 0.933 0.345`, no `/CA`, `/BM /Multiply`.
     Underline / strikeout: width 1/16 of the quad height, the line 0.14 / 0.43 of the height above its
     bottom. Note: `/F 28`, `/Name /Comment`, `/Rect` 20 × 18, **the icon hangs upright from the top left
     corner of `/Rect` in user space** (PDFium draws it there too) – write a new note so that this corner
     is where the user clicked. PDFium scales the icon with the zoom (PDF-XChange does not).
     It writes `/RC` for every comment, and a `/Popup` for notes (a reply is a `/Text` with `/IRT`).
10. **Author** (`/T`): `Config::comment_author`, a field in Preferences (empty by default, decided by the owner).
    Colours per tool are remembered in `Config`.
11. **What may be done with an annotation** is one value, replacing `editable: bool`:
    `Full` (draw, comment, delete), `Comment` (comment, delete – kinds and shapes we do not draw),
    `Delete` (a FreeText we cannot draw: its `/Contents` *is* the drawn text), `View` (read only).
    Flags: `ReadOnly` and `Locked` → `View` (listed, no longer left out as today), `LockedContents` →
    comment not editable. `EditSession::apply` refuses what the value does not allow. Hidden and NoView
    annotations stay unlisted. Step 1 brings the type with `Full` and `Delete`; `Comment` and
    `View` come with the parser in step 2 (listing read-only boxes earlier would let the typewriter hit them).

### Modules
- `pdf/annot.rs` – the enum and the data. `pdf/markup.rs` – appearances of markup and notes.
- `pdf/edit.rs` – writing of dictionaries is in its child module `pdf/edit/write.rs`.
- `pdf/edit_parse.rs` – parsing of all kinds, `/IRT`, `/T`.
- `editing.rs` keeps state, history and outbox; its child module `editing/textbox.rs` has the pointer and
  typing of FreeText.
- `app/edits.rs` – prepare, send, answers, undo (out of `app/typewriter.rs`). New `app/markup.rs`.
  `panes/comments.rs` replaces the placeholder.

### Steps
1. Refactoring only: the splits above, `Annot` with the single variant `Text`, change groups. No visible
   change; all tests of #12 / #14 pass. **Checkpoint: advisor on the types and the protocol before the code,
   and on the diff after it.**
2. Parsing of all kinds and the one function that numbers them (`pdf/edit/scan.rs`). Tests with
   dictionaries written by hand after a local file of PDF-XChange Editor that has every kind, including a
   highlight on a page turned by 90°: read its `/QuadPoints` and settle decision 9 with it.
3. Writing markup and notes (`pdf/markup.rs`). Test as in #12: render with PDFium and compare pixels, all
   four rotations on a cropped page; check that `annot_count` of PDFium matches the session.
   **Checkpoint: advisor, before the UI is built on it.**
4. Comments pane: list, jump to, delete, edit comment, colour. It starts with the **listing job** of
   decision 4 (**checkpoint before it: new worker protocol**; moved from step 2, nothing used it there):
   a thread as `prepare_edit` runs `scan`, the worker checks stamp and page count and answers (with the
   session's list when there is one; the UI ignores a listing once the session is ready). Ask only for the
   active tab while the pane is shown, one at a time.
5. Highlight / Underline / Strikeout: rectangles of the selection (**checkpoint before it: the copy walk
   and its protocol**), commands, tools, ribbon, icons.
6. Sticky Note tool, selecting on the page, Preferences (author).
7. Docs (`README.md`, `docs/comments.md`, `docs/architecture.md`, `docs/history.md`), check in
   PDF-XChange Editor (display, editing there, back again), a rotated page, a signed file, dark pages,
   printing. **Checkpoint: advisor before the final commit.**

### Traps
- `typewriter_frame` ends typing and **deselects** every frame while another tool is chosen, and it alone
  prepares the session and runs queued clicks. Make this independent of the tool before adding one.
- The queued action before the session is ready is a click today; marking and deleting have to be
  queued too.
- `DocEdit::hit` / `handle_at` must only find FreeText for the typewriter.
- A comment being typed in the pane counts for `unsaved()` and must be finished by Save, Save As, closing
  a tab or the window and restarting for an update (every caller of `finish_typing`).
- `send_edits` waits for fonts (#61); a group without text must not wait, and Save asks for the bytes
  only when the outbox is empty.
- **Taking back a group on the worker:** check the size of every page it touches before applying
  anything; when the annotation count differs afterwards, apply all `before` values in reverse order and
  answer with **one** error, so `answered` takes one entry. Test it in step 1.
- Reply annotations are `/Text` annotations: they must not be drawn or hit as sticky notes.
- Deleting removes the `/Popup` entry already; do the same for the popups of replies.
- Text rectangles are in the view coordinates of PDFium, annotations in those of `PageGeometry`; prove
  they agree on a cropped and rotated page (step 3).
- Text running vertically gives one rectangle per character (`line_rects`); acceptable, do not
  special-case it.
- Printing blocks edits; the pane's buttons are disabled then.
- Check how PDFium treats NoZoom / NoRotate when rendering tiles; if it ignores them, the note simply
  scales with the page – do not draw a second layer for it.

### Notes
- **No file made by another program goes into the repository** (agreed with the owner). The PDF-XChange
  Editor file stays local: read how it writes the annotations, check the parser against it once, and write
  those structures into the tests by hand, as small synthetic files without names, paths or metadata.
- Step 3 (done 2026-12-09): `apply` also lets the comment of a `Comment` annotation change (decision 3); a
  highlight made from PDFium's line rectangles covers the rendered text in all four turns of a cropped page,
  and on a page turned by 90 / 270 a line of the file gives one rectangle per character (as the traps say).
  `NOTE_SIZE` and `NOTE_FLAGS` in `pdf/markup.rs` are for the Sticky Note tool (step 6).
- Step 4: until step 3 `apply` refused every Markup and Note change, so the UI met text boxes only. Its
  uses of `as_text()` (`editing.rs`, `editing/textbox.rs`, `app/edits.rs`) all go through `Option` and were
  checked not to panic; keep it so when the pane sends highlights and notes.
- Step 4: a `/Text` with `/IRT` and `/RT /Group` is part of its parent, one with `/State` is a review
  state (Accepted ...). Both are listed as replies now; decide whether the pane shows them differently.

- Step 4 (done 2026-12-09): replies with `/RT /Group` and review states (`/State`) are shown as "Reply" like
  any other reply for now. An encrypted file is listed with its password (tested). Colours are offered for
  marked text and notes only (a text box has the typewriter's style bar). The pane has no Delete key yet (it
  comes with selecting on the page, step 6). The per-frame end of typing for other tools leaves the pane's pick
  and draft alone; `run_queued` runs whatever the tool is.

- Step 5 (done 2026-12-09): default colours highlight `[255, 238, 88]` (decision 9), underline `[40, 90, 230]`,
  strikeout `[230, 40, 40]`; chosen in a bar of the tool from the eight colours of the pane. A mark over pages
  without text marks the pages that have text; Ctrl+C during a long mark does not cancel it (own job).

- Step 6 (done 2026-12-09): a click of the Sticky Note tool on a comment picks it instead of placing a note; a
  click that ends writing a comment places none. The note colour is remembered (`Config::note_color`, yellow).
  The picked comment is outlined on the page with every tool; Delete and Escape work with the markup and note
  tools. `tools/comments.rs` holds the comment tools (`tools.rs` grew over 800 lines).

- Step 7 (done 2026-12-09): checked in PDF-XChange Editor (our marks and notes shown in place, a highlight added
  there listed here with its author, its comment and colour changed here and shown there), on pages turned by 90°
  and 180° with a crop box (here and there), a signed file (PDF-XChange: only "subsequent changes"; pyHanko judges
  our update like its own minimal annotation, because the page object the signature field names is rewritten),
  printing (a test through "Microsoft Print to PDF": the highlight with annotations on, none with them off) and
  dark pages. Found on the way and fixed: a colour chosen while the comment was on its way sent the old comment
  back (`DocEdit::latest`); `/Subj` is written so other programs name the kind.

### Decided by the owner (2026-12-08)
- The author field is **empty** by default: no personal data is written into files unless a name is
  entered.
- At first annotations are clickable with the markup and Sticky Note tools and from the pane only, not
  with the Hand tool (decision 7); it can be added later.
