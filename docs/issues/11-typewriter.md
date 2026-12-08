# Typewriter / Text Box annotation

Click on the page and type; the text stays an editable FreeText annotation (move, resize, edit, delete).
Font, size, colour, default style remembered; works on scanned pages. Part of the owner's main use case
(filling in worksheets).

Review additions: Slovak diacritics are outside WinAnsi – the appearance stream needs an embedded Unicode
font (proven in the spike, issue 00). Check the result in PDF-XChange Editor and Edge.

Owner requirement (font): the user **picks the font from a list of the installed fonts** (Windows
fonts folder), the choice is **remembered** (`Config`) and can be **changed** at any time, also per
annotation. The spike proved that any chosen TrueType font works: the font is embedded in the
appearance stream as Type0 / CIDFontType2 (Identity-H, ToUnicode), all Slovak diacritics render
correctly (checked with Calibri). Embed only the used glyphs (subset) in the real implementation;
check the font licence flag (fsType) and warn for fonts that forbid embedding.

## Implementation plan

### The write path (decided, proven in `docs/spike/spike_incremental.rs`)

PDFium cannot give a FreeText annotation our font: `FPDFAnnot_AppendObject` takes ink and stamp only,
`FPDFAnnot_SetAP` takes a bare content string without resources. So **PDFium never edits the document**.
It only displays it:

- an edited document has an **edit session** on the PDF worker: the base bytes (the file as read), a
  `lopdf::IncrementalDocument` made from them, and the annotation model (plain data);
- after every edit the session builds the **tail** (one incremental update with all changes against the
  base) with `IncrementalDocument::save_to` into a writer that drops the first `base.len()` bytes:
  `new_document = Document::new_from_prev(prev)`, then the changed objects;
- PDFium is reopened with `load_pdf_from_reader` over *base + tail*. The saved file is exactly those bytes,
  so what is on screen is what gets saved;
- no `pdfium-render` patch for saving is needed.

Measured (release, synthetic 155 MB / 470 pages): session setup 34 ms, each edit 2.5 ms including the
PDFium reopen and the page render. **Memory: an edited document holds about three times its size** (about
450 MB here): the base for PDFium's reader, the copy inside `IncrementalDocument` (+297 MB together with
the parsed objects) – today PDFium reads from disk. Accepted for the first version and to be stated in the
docs; if the real 126 MB scan shows it matters, the reader can take the base from the file on disk (open
with `FILE_SHARE_DELETE`, or #14 cannot replace it). lopdf's setup cost grows with the number of objects
and the synthetic file has few: **measure setup time and memory on a real large book** in step 2.

Measured again for #63 (2026-12-08, release, two synthetic scans of 130 MiB, 300 pages with a grey 200 dpi
JPEG and an invisible OCR text layer; the second with 46 500 objects in object streams, 150 links a page):

| | scan | many objects |
|---|---|---|
| session setup (file already cached by Windows) | 80 ms | 220 ms |
| memory of the session | +395 MB | +548 MB |
| building the update with one box | under 1 ms | 2 ms |

In the program with the second file: 305 MB private memory when open, 853 MB after the first edit, the same
after Save, which finished in under a second. A book from a real scanner was not measured. Reducing the memory is #64.

**When the session is created:** when the Typewriter tool is used on a document for the first time (it
needs the annotations to hit-test), not at opening. It runs on the worker, so tiles of all tabs wait: show
"preparing for editing" in the status bar. If a real book takes more than about a second, parse on a
separate thread (lopdf needs no PDFium).

Proven:
the base stays an exact prefix; classic xref and xref / object streams; AES-128, AES-256, user and owner
password (lopdf encrypts the appended objects); a second update on top of a saved one; 19 PDF files of
installed programs; subset of Calibri 1.6 MB -> 33 KB with correct diacritics.

**Not** proven yet (tests of this issue): files encrypted by another producer (RC4 too), hybrid-reference
files, rotated pages, annotations on other pages than the first, PDF-XChange Editor and Edge.

Dependencies: `lopdf = { version = "0.48", default-features = false }` (the spike used the defaults, which
add `rayon` and `chrono-clock`: measure the load again without them), `ttf-parser`, `subsetter`; all MIT or
MIT / Apache-2.0. Add them and their dependencies to `THIRD-PARTY-NOTICES.txt`.

### Modules

| File | Content |
|------|---------|
| `src/pdf/annot.rs` | pure: `FreeText` (page, rectangle, text, font, size, colour), conversion page view coordinates <-> PDF user space (CropBox, `/Rotate`), line layout with the font's advance widths |
| `src/pdf/appearance.rs` | pure: font objects (subset, `W`, `ToUnicode`, descriptor) and the `/AP` stream |
| `src/pdf/edit.rs` | the edit session: read annotations of a page, apply an operation, build the tail |
| `src/fonts.rs` | installed fonts: scan, names, embedding rules (pure filter, tested) |
| `src/app/typewriter.rs` | the tool's UI: text editor on the page, style bar, handles |

`pdfium.rs` is already over 1400 lines: put the *base + tail* reader and the reopening into their own file.

### Steps

1. **Done.** **Annotation geometry and appearance** (`annot.rs`, `appearance.rs`), unit tests only. Text with line
   breaks and word wrap to the box width; the box grows downwards. Font metrics (bbox, ascent, descent,
   cap height, italic angle) come from the font, not the constants of the spike. One subset per font per
   tail, shared by all annotations that use it; subset name with a six-letter prefix.
   A character the font does not have: `/Contents` keeps it, the appearance shows `.notdef`, the editor
   says which characters are missing.
2. **Done** (except the measurement on the real large book: the file is still needed, `probe_session` in
   `edit_tests.rs` takes it). **Edit session** (`edit.rs`). Operations are `before: Option<Annot>` / `after: Option<Annot>` under a
   session-local key (so undo is the swap, and keys survive a save). Reading existing annotations: keep
   every unknown dictionary key; keep the original dictionary of a deleted one so undo restores it;
   `/Annots` may be direct, indirect or missing, and an entry may be a direct dictionary. Deleting removes
   the `/Popup` too.
   Written annotation: `/F 4` (print flag), `/Contents` as UTF-16BE, `/DA` with a standard font name
   (`/Helv size Tf r g b rg`, not our resource name), `/DS` with family, size and colour, `/RC` matching the
   text (or removed – never left stale), private key `/MMFont` (PostScript name) to read our own style back.
   `/NM` unique, `/M` set.
   Decided after step 1:
   - **Page geometry:** `/MediaBox`, `/CropBox`, `/Rotate` may be inherited from the `/Pages` tree (scanners
     often set `/Rotate` there): walk `/Parent`. `PageGeometry::view_size()` must equal PDFium's size of the
     page (`DocInfo`), otherwise the page is not editable. Test with rotation and crop box on the Pages node,
     rendered by PDFium.
   - **No operations = no tail:** `save_to` is expected to write an xref and trailer even without objects
     (check), so an empty change set gives zero bytes without calling it.
   - **Object numbers:** a changed existing annotation is rewritten under its own number (`/Popup`, `/IRT`
     keep pointing at it, `/Annots` is untouched). New ones get numbers at every build, so building the tail
     returns the map key -> `ObjectId`; after a save (#14) it ties the keys to the new base.
   - **Grown box:** `appearance` clips what does not fit, so apply `FreeText::grown_to` and keep the grown
     rectangle in the model, so file, model and undo agree.
3. **Done.** **Documents that must not be edited** (tool disabled, message in the status bar): lopdf cannot load the
   file; its page count or the page's annotation count differ from PDFium's; the xref was recovered by
   scanning (`xref_start == 0`, an update would have no `/Prev`); the permissions of an encrypted file
   forbid annotations. After each edit compare the annotation count of the page through PDFium; if wrong,
   drop the edit and report it.
4. **Done.** **Worker protocol** – *advisor checkpoint before writing it.* Requests: annotations of a page, apply an
   operation, hide / show one annotation (a tail rebuild without a change, used while its text is edited),
   save a copy to a new path. Answer to an edit: page, new page revision, dirty flag. Never
   cancelled. The password stays on the worker (`Source`), as now.
   `PdfBackend` gets these methods; extend `mock.rs`.
5. **Done.** **Showing the change.** `RenderSpec` gets the page revision, so tiles, previews and thumbnails are
   rendered again; the old ones stay as placeholders (#24) until the new ones arrive – no white flash.
   Check every place that builds or compares a `RenderSpec` (`viewer.rs`, `previews.rs`, `thumbnails.rs`,
   `view.rs`, `panes/mod.rs`). Annotations are rendered by default (`render_annotations`), add a backend
   test that an added text appears in a tile.
6. **Done.** **Undo / redo** with `UndoStack` (remove the `allow(dead_code)`), commands in the registry. `Ctrl+Z` /
   `Ctrl+Y` must be `Viewer` scoped, a text field has its own (`text_field_uses`).
7. **Done.** **Fonts** (`fonts.rs`), scanned once on a background thread: `%WINDIR%\Fonts` and
   `%LOCALAPPDATA%\Microsoft\Windows\Fonts` (Linux: the usual font folders, must compile and run). TTC
   files give several faces (keep the face index). First version offers **TrueType (`glyf`) static fonts
   only**: leave out CFF `.otf` (needs CIDFontType0 / FontFile3), variable fonts and fonts whose `fsType`
   forbids embedding; `appearance::Font::new` (step 1) has these rules, use it as the filter. Default: Calibri, then Arial, then the first one.
8. **Done** (the UI is `typewriter.rs`, `texteditor.rs`, `typebar.rs` and `editing.rs`). **Tool and UI** (`tools.rs`, `canvas.rs`, `typewriter.rs`), command in the Comment tab.
   - Click on empty page = new box; click on a FreeText = select (move, resize by handles, Delete);
     double click = edit the text; Esc or click outside = finish; an empty new box is dropped.
   - `PointerKind` has no release event: add it, so a move / resize is one operation.
   - The `Tool` trait only paints; the text editor is a widget, so the trait needs a UI hook.
   - While typing, an egui `TextEdit` over the page uses the same font file (`ctx.add_font`) and our line
     breaks; the edited annotation is left out of the tiles. One operation is sent when editing ends.
   - Style bar (like the find bar) with a searchable font list, size, colour; it changes the selected box
     and becomes the default (`Config`: font, size, colour, with serde defaults).
   - Callout FreeText (`/CL`) of other programs: delete only. Their boxes with a fill (`/C`) or a plain
     border (`/BS`, `/Border`): our appearance draws them again; any other effect (`/BE` cloudy border,
     rich text with mixed styles): delete only, never dropped silently.
9. **Done.** **Save As** to a new file (never over an open one), so the result can be checked outside the program and
   typed text is not trapped. `Save`, the dirty marker and the prompts are #14. **Do not release between
   #12 and #14**: without the prompts closing a tab loses the text.

### Traps

- `PdfiumBackend::trim_caches` (#26) reopens from the file: for an edited document it must reopen from
  *base + tail* (and skip the "file changed on disk" check).
- `fail_tab` closes the document in the worker after a render error: an edited document must keep its
  session, or the changes are gone.
- A running print job uses the PDFium document: no edits (tool disabled) until it ends.
- Typed text is not part of the page text: Find and Select Text do not see it. Say so in the docs.
- An update keeps the old bytes: **deleted or changed text stays recoverable in the saved file**. Say so in
  the docs and create an issue for a "save a cleaned copy" (full rewrite).
- A certified document (DocMDP) may forbid annotations even though the original bytes are kept: warn.
- **Unreachable files (#58):** creating the session reads the whole file again (the base bytes) and parses
  it with lopdf. Neither needs PDFium, so do it on its own thread from the start (not "if it takes more than
  a second"): on a share that stopped answering the read waits ~20 s, and on the worker it would stop the
  tiles of every tab – the bug #58 just fixed. Follow the #58 pattern (`PdfService::check_before_open`,
  `Request::Unreachable`): the thread answers with the session data or an error, only the PDFium reopen over
  *base + tail* goes to the worker. Writing a copy (step 9) is the same: write on its own thread.
- **File size:** `service.rs` is over 1100 lines and gets the new requests of step 4; split it (for
  example the request / response types, or the open-check thread, into their own file) before adding to it,
  like `pdfium.rs`.
- **Owner files:** step 2 needs the real large book (126 MB scan), step 8 a two-line text box made by
  PDF-XChange on a rotated page. Ask the owner for them at the start of the issue, not at the step.

### Checks

- Tests: geometry on rotated and cropped pages (cross-checked with PDFium), appearance with
  `Čťľňĺŕôžšď ČŤĽŇĹŔÔŽŠĎ`, base is a prefix, classic and object-stream files, encrypted files (one made by
  another program, RC4 if possible), hybrid-reference file, second page, undo back to the base gives an empty
  tail, damaged file is refused; a file with free entries at the end of the xref (new objects must not reuse
  their numbers – lopdf counts them into `max_id`, read in the source, not yet tested).
- For every test file: the edited page rendered **without** annotations is pixel-identical before and after
  the update (a damaged page dictionary or lost inherited resources would show; the spike compared counts
  only).
- In the program: type, move, resize, delete, undo, zoom, thumbnails, dark pages, print preview to PDF.
- **Owner check:** the saved file in PDF-XChange Editor and Edge – display **and editing the text there**.
- **Before step 8**, look into a two-line text box that PDF-XChange made on a rotated page: does it write
  `/Rotate` in the annotation (a reader that rebuilds the appearance may need it), CR or LF in `/Contents`
  and `/RC`? And does it edit our `/DA /Helv` without an AcroForm `/DR` with a sensible font?

*Advisor checkpoints:* before step 4, after step 8, before the final commit.

**Results (2026-12-08):** PDF-XChange Editor shows and edits the saved file; its own two-line box on a
rotated page is read and edited here (see `docs/architecture.md`). Still open: Edge, and the measurement
on a real large book.
