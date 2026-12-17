# History

What was done when (one line per issue / release) and the open ideas of the owner.

[← Back to README](../README.md)

## Log

- Project created from the MMPdfEdit (skeleton: window, menu, theme, languages, settings, About,
  CI and release scripts).
- 2026-11-20: convention added – every separately opened window must be movable outside the main
  window (own OS window with in-window fallback, MM PortLens `native_window.rs`); `CLAUDE.md`,
  `TEMPLATE.md`, `docs/reuse.md`. RusTrace migration: issues #68, #69.
- 2026-12-06: PDFium spike done (#1) – big file, Slovak FreeText with an embedded font, incremental save,
  page ops, HDC printing, AES-256 via `lopdf`; results in `docs/architecture.md`, code in `docs/spike/`.

- 2026-12-06: architecture skeleton (#2) – `PdfBackend` + PDFium on a worker thread, command registry,
  `Tool` / `SidePane` traits, undo stack with a byte budget.
- 2026-12-06: open a PDF and view it (#3) – tiles rendered on the worker, single / continuous view, zoom,
  bounded tile cache; checked with a 126 MB scan.
- 2026-12-06: document tabs, recent files, session restore, single instance (#4) – a bad document stays in
  its own tab; a crash marker prevents a crash loop; files from other processes open as tabs.
- 2026-12-06: ribbon built from the command registry with embedded Tabler SVG icons, status bar with page
  navigation and zoom slider (#5).
- 2026-12-06: menu bar removed (the ribbon has everything), Preferences window (language, theme, windows,
  documents, page display) and tool windows that can leave the main window.
- 2026-12-06: single page mode scrolls with the wheel / arrow keys / Space and turns pages at the page
  end (#25 partly); the tab strip moved under the ribbon.
- 2026-12-06: review fixes – `path_key` strips the real `\\?\` prefix, so a missing file keeps the key
  of the existing one (#30); a tile that arrives after its request was cancelled (tab left, view moved
  on) is not cached (#31); stale notes in `docs/architecture.md`, #27 added to the roadmap.
- 2026-12-06: side panes (#6): Thumbnails (lazy, only the rows in view, own request type so the view's
  clean-up cannot touch them) and Bookmarks (outline tree, expand / collapse all, find); F4 or a click on the shown
  pane's button hides the pane (the strip of buttons stays); its width, shown pane and visibility are kept.
- 2026-12-06: search, select and copy text (#7): page text with boxes from PDFium (rotation / page box handled
  once), a per-page chained Find job on the worker, Hand / Select Text tools (drag, double click = word, Ctrl+C), the
  find bar (Ctrl+F, Enter / F3, hit highlighting, "n of m").
- 2026-12-06: password-protected PDFs (#9): a file that needs a password shows a password form in its tab; a wrong
  password is reported and asked again; the password is never stored.
- 2026-12-06: dark pages (#8): View → Dark Pages (Ctrl+Shift+D) inverts the lightness of the rendered tiles (hue
  kept), View → Keep Pictures in Colour leaves the pictures alone; per document, kept in the session and as the start
  value of the next documents.
- 2026-12-06: printing (#10): Home → Print… (Ctrl+P) with printer + driver properties, page range, copies / collate,
  scaling (fit / shrink / actual size), annotations on / off; PDFium draws straight into the printer's device
  context (vector, no huge bitmaps), page by page from the worker with progress and cancel in the status bar.
  `pdfium-render` is vendored with `page_handle()` made public (`vendor/pdfium-render/PATCHES.md`).
- 2026-12-06: command line and file association (#11): `mmpdfedit file.pdf --page N`, `--print` (silent printing on the
  default / `--printer` printer, exit codes, no window), `--lang`, `--help`, `--version`; Help → Default app for PDF files
  (registers `.pdf` and the Explorer Print verb per user). `--page` also works through the single-instance handover.
- 2026-12-06: distribution (#23): the release archives ship `pdfium.dll` (pinned `chromium/8193`, SHA-256 checked by
  `scripts/get-pdfium.ps1`), `licenses/` and `THIRD-PARTY-NOTICES.txt`; Windows CI and the release workflow fetch
  the DLL so the real-engine tests run. `PdfiumBackend::load` now reuses the process-wide handle (a second bind failed, so real-engine tests had been skipping). The updater half is split out as #42 (no updater exists yet).
- 2026-12-06: PDFium cache trimming (#26): a document is reopened in the worker when the process memory grew
  by 256 MB since its last open and it touched 64+ pages; see architecture.md → Document view.
- 2026-12-06: keyboard scrolling (#25): arrow keys and Space were added with single page scrolling (7501ef8); Home / End
  now go to the start / end of the document, ignored while a text field has focus.
- 2026-12-06: Bookmarks pane follows the current page (#37): the bookmark of the section in view is highlighted,
  its ancestors are expanded and it is scrolled into view when it changes; see architecture.md → Side panes.
- 2026-12-06: viewer keeps the tiles of the previous zoom as a scaled placeholder (#24): no blank page on a zoom
  step; low-resolution page previews for fast scrolling split out as #44.
- 2026-12-06: shortcut registry no longer steals keys from text fields (#43): `Command::scope`
  (`Global` / `Viewer`); PageUp / PageDown / Ctrl+Home / Ctrl+End are `Viewer` and skipped (not consumed) while a
  text field has focus.
- 2026-12-06: Recent Files list has a filter field (#28), same behaviour as Show Sorted Tabs; pure `text_matches`
  shared with the tab filter.
- 2026-12-06: Preferences → Documents → Recent files: the number of remembered files is a setting (#29), 0..100,
  lowering it trims the list at once. Showing only the file name / hiding missing files split out as #45.
- 2026-12-07: Find in all open documents (#38) – scope "All open documents" in the find bar, documents searched one
  after another (shown tab first), results window grouped by document with page + snippet, click = tab + page + hit.
  The results list asked for in #34 now exists (Whole words is still open there).
- 2026-12-07: Find in the PDF files of a folder (#39) – scope "PDF files of a folder" (folder picker, subfolders option),
  files walked on a thread and searched one at a time (opened, searched, closed), results per file in the same window,
  damaged / protected files listed as skipped, files without text counted, a click opens the file at the hit.
- 2026-12-07: Recent Files options (#45) – show the full path instead of the file name, hide files that no longer
  exist (checked in the background, kept in the settings; entries of an unreachable drive or share stay visible).
- 2026-12-07: page previews for fast scrolling (#44) – small pictures of the pages around the view are prepared while
  the viewer is idle and shown until the tiles arrive.
- 2026-12-07: update check and in-place update (#42) – Help → Check for Updates, replaces the program and
  `pdfium.dll` together and restarts with the open documents.
- 2026-12-07: the mouse tools go through the `Tool` trait (#32) – Hand and Select Text behave as before; the
  annotation tools can be added without changing the viewer.
- 2026-12-07: CI fixed (#47) – the Windows job unpacks PDFium outside the cached `target` folder.
- 2026-12-07: tests remove their temporary PDF files even when they fail (#46).
- 2026-12-07: Find has a *Whole words* option (#34) – "cat" no longer matches inside "concatenate"; it applies to all
  three scopes.
- 2026-12-07: text can be selected across pages (drag, with scrolling at the edge of the view, or Shift+click), and
  there are *Select All* (Ctrl+A) and *Select Page* (Ctrl+Shift+A); copying a long range reads the pages in the
  background (#33).
- 2026-12-07: dark pages with *Keep Pictures in Colour* also keep the pictures that sit inside Form XObjects,
  nested ones included (#36).
- 2026-12-07: the picture positions of a page are found once per page instead of for every tile in dark view (#35).
- 2026-12-07: Find is no longer held back by the frame rate (also in all open documents and in a folder): up to
  16 times faster on simple pages, about a third less time on a real book (#50).
- 2026-12-07: Find joins words divided by a hyphen at a line end: `concatenate` finds `concate-` / `nate`,
  highlighted on both lines (#48).
- 2026-12-07: Find has a *Regular expression* option (for example `\d{4}-\d{2}-\d{2}`), in all three scopes and in
  the results list; an invalid pattern is reported in the find bar (#49).
- 2026-12-07: copied text no longer contains an invisible control character where a line ends with a hyphen:
  the hyphen and the line break are copied, as the page shows them (#53).
- 2026-12-07: a search stops at 10 000 hits, and a regular expression gets at most 200 ms per page (the worst
  case measured took 66 s on one very long page); the find bar says when either limit applied (#54).
- 2026-12-07: **release v0.1.0**, the first one: reading, text search and printing; editing is not there yet.
- 2026-12-07: implementation plans for #12 (Typewriter) and #14 (Save); #14 now comes before #13. Edits will be
  written by lopdf as an incremental update, PDFium only displays them (`docs/spike/spike_incremental.rs`).
- 2026-12-07: cancelling a print right after starting it no longer leaves a print job behind in the printer queue
  (nor shows the Save dialog of *Microsoft Print to PDF* after the cancel) (#56).
- 2026-12-07: opening a file and starting the program no longer freeze for ~20 s when a Recent Files entry or a
  session tab is on a server that does not answer; tabs of session files that are gone still disappear, those
  on an unreachable share stay (#57).
- 2026-12-07: a file on a server that does not answer no longer stops the loading of all other tabs for ~20 s:
  it is checked on its own thread first, and its tab says the file is missing or its share does not answer (#58).
- 2026-12-08: a long status bar message no longer runs under the page navigation and zoom controls: it ends
  with "…" (the whole text is in its tooltip), and the administrator warning shrinks to a warning sign when
  both do not fit (#59).
- 2026-12-08: **Typewriter** (#12): text boxes on any page with an installed font, size and colour; move, resize,
  edit, delete, undo / redo; Save As writes a copy as an incremental update. Released together with Save (#14);
  checked in PDF-XChange Editor (display, editing there, a rotated page with its own text box edited here);
  checked in Edge. Follow-ups: #60, #61, #63.
- 2026-12-08: **Save** (#14): Save and Save As write the changes safely over or beside the file, unsaved documents
  are marked with `*` and closing a tab, the window or restarting after an update asks first. A signed file keeps its signature
  (checked in PDF-XChange Editor: only "subsequent changes"). Follow-up: #62.
- 2026-12-08: **release v0.2.0**: Typewriter and saving, fixes #56 - #59.
- 2026-12-08: the typewriter reads font files off the UI thread, so choosing a large font collection no
  longer stops the window for a moment; changes and Save wait for the font (#61).
- 2026-12-09: a text box of another program that stays upright on a turned page (NoRotate) is selected where
  it is shown and can only be deleted; before, its frame was beside the text and a change would have moved it (#65).
- 2026-12-09: **Comments** (#13): Highlight, Underline and Strikeout on selected text (also over many pages),
  Sticky Notes (place, move, write), the Comments pane (every comment by page with its replies, read without
  preparing the file for editing; jump, write the comment, colour, delete with replies), comments picked on the
  page (Delete, right-click menu), an optional author (Preferences). Checked in PDF-XChange Editor (display,
  a highlight added there edited here and back), on pages turned by 90° and 180° with a crop box, a signed
  file (only "subsequent changes"), printing (with and without annotations) and dark pages. Follow-ups: #66 - #69.
- 2026-12-09: Underline and Strikeout on text that runs up or down the screen (a page turned by 90° / 270°,
  turned text) draw one line along the text on the side of the feet of the glyphs instead of a tick across every
  character; on upside-down text (a page turned by 180°) the line is now at the feet of the glyphs (the top as
  seen) instead of across their heads. The text knows the way it runs, `/QuadPoints` are written in that order
  like PDF-XChange Editor does (#66).
- 2026-12-09: the **Hand** tool picks comments too: a click outlines the comment and selects its row in the
  Comments pane, Delete removes it, a right click opens its menu (colours, Edit comment, Delete). The file is
  read for editing only when something is changed; a drag still scrolls (#68).
- 2026-12-09: **Organize** (#16), step 1: Rotate Left / Right and Delete Pages (Organize tab, Thumbnails context
  menu and Delete key, Ctrl / Shift click picks pages), undoable and unsaved-marked. Written into the same
  incremental update as the annotations (a flat page tree, `/Rotate`), PDFium only reloads it; the page model
  with stable page slots, the undo history shared with the annotations and the renumbering of tiles,
  thumbnails and text are in `docs/architecture.md`. Plan: `docs/issues/15-page-organisation.md`.
- 2026-12-09: **Organize** (#16), step 2: Move – drag pages in Thumbnails (drop line, scrolling at the ends), Move to Start / End in the
  menu; a block keeps its order. Also: a copy / mark / Find over all documents no longer waits after a page
  operation, Delete over Thumbnails acts on the page in view when nothing is picked and leaves a selected
  comment or box alone; page labels are #71.
- 2026-12-09: **Organize** (#16), step 3a: Insert Pages… (pages of another PDF, read on a thread of its own into an
  import set, so the PDF worker never parses the other file) and Blank Page; both undoable. Checked in
  PDF-XChange Editor (page order, count, content). Follow-ups: #72, #73.
- 2026-12-09: **Cleaned copy** (#60) and **Extract Pages** (#16, step 3b): Home → Cleaned Copy… writes the document
  again from what the shown pages reach (no old revisions, deleted pages, comments, typed text; encrypted files
  stay encrypted; a file with signatures asks first), Organize → Extract Pages… does the same for the picked pages.
  Tested on the bytes and on every decompressed stream; the plain Save of the same document still has the text
  (so the test can fail). Checked in PDF-XChange Editor. Follow-up: #74.
- 2026-12-10: **Recover unsaved changes** (#62): a few seconds after a change the tail of the edit session (comments and page
  operations, not the whole file) is written to `%APPDATA%\MMPdfEdit\recovery` with the path and stamp of the file; the
  next start offers it (window *Recover unsaved changes*), the document opens in a tab of its original file and is
  unsaved until Save. `WM_QUERYENDSESSION` is answered, the copies are written at once and Windows is asked to wait
  (block reason, at most 10 s). Preferences → Documents turns it off. Verified: kill → offer → Recover → Save, and the
  two messages sent to the running window.
- 2026-12-10: **#64 measured after #16** (`PROBE_SYNTH_MB=130 PROBE_INSERT=100 cargo test --release probe_session -- --ignored --nocapture`,
  synthetic scan, 300 pages, 130 MiB): the session takes +298 MB (130 MB of it the copy of the file the probe keeps); inserting 100
  pages (45 MB) adds 45 MB for the import set and a 45 MB update while it is written. Copying pages is not what costs, so #64
  stays in *Later* (its ideas: no own copy of the base in `IncrementalDocument`, PDFium reading the file). Note for the
  recovery copy (#62): a large inserted set makes every snapshot large.
- 2026-12-10: **#40 driver boxes** (phase 1 leftover): the printer is opened on its own thread (`PrintOpened` request, the
  worker keeps working while the Save box of a print-to-file driver is open); Properties… runs on a helper thread.
- 2026-12-10: **#51 and #52** (phase 1 leftovers): a picture cropped by a clip path or a form `/BBox` keeps only its visible part
  on dark pages; a long copy keeps 64 page jobs with the worker at `Background` priority.
- 2026-12-10: **Phase 2 closed** (v0.5.1): #70 – a Hand click asks the worker whether the page has comments (`Request::AnnotCount`)
  before it reads the file for the list; #67 – a pointer press takes the position where the button went down
  (`press_origin`); the bug itself was never reproduced (live attempts with a one-line page, slow and fast drags).
- 2026-12-10: **Phase 2 follow-ups split**: #76 is now only the notice that a form has scripts, #77 only rotated widgets and
  fields of turned pages; recognising Acrobat format / calculate patterns became #78 and XFA became #79 (both *Later*).
- 2026-12-10: **Page labels travel with their pages** (#71): `pdf/edit/labels.rs` rebuilds `/PageLabels` for the new order after a
  delete / move / insert and for Extract Pages; unit tests of the pure function and session tests read the labels back.
- 2026-12-10: **Insert Pages asks for a password** (#73): `EditError::WrongPassword` (lopdf `InvalidPassword`), a Password field in
  the window after the first refusal; verified in the running program (refusal, wrong password, right password → 5 pages).
- 2026-12-10: **Cleaned copy drops the structure of deleted pages** (#74): `clean::dead_structure` removes tagged-PDF structure elements
  whose page and content are all gone, with their `/ActualText` / `/Alt`; an element with content on a kept page stays.
- 2026-12-10: **Multi-select list boxes** (#75, part 1): `Field::selected` + `FieldOp::Pick`, `/V` + `/I` written, every selected row drawn;
  verified in the running program (three rows picked in the menu that stays open, also before the session was ready).
- 2026-12-10: **Drop-down button of combo boxes** (#75, part 2): painted over the field, opens the choices of an editable combo box;
  verified in the running program.
- 2026-12-10: **Keyboard use of check boxes and radio buttons** (#75, part 3): Tab visits them, Space toggles; verified in the running program with real key events (SendInput with scan codes).
- 2026-12-10: **Replies and review states** (#69): Reply and Set state (Accepted / Rejected / Cancelled / Completed) in the
- 2026-12-10: **Notice that a form has scripts** (#76): `form::has_scripts` + `Listing::scripts`; the status bar shows *⚠ Scripts are not run* while such a form is shown; verified in the running program with a widget `/AA`, unit test `scripts_of_a_form_are_found`.
- 2026-12-11: **Export pages as pictures** (#21): Convert → Export Images… (PNG / JPEG, pages, dpi, folder; progress, cancel) and `--convert png|jpg|txt [--dpi N] [--page N] [--output PATH]`; pure `export.rs` (strips, encoders: `png`, `jpeg-encoder`), tests; checked in the running program and with a 258-page book from the command line. `--convert ocr` comes with #20.
- 2026-12-11: **Enhance scans** (#18): Convert → Enhance Scans… (pages, crop dark edges, deskew, automatic levels, despeckle, brightness / contrast, colour / grey / black and white with an automatic or own level, resolution, preview before / after); pure `enhance.rs` (plain Rust instead of the `image` crate named in the issue; tested with synthetic pages: a skew of −4…5° is found within 0.3°); the pages are drawn like for OCR, enhanced on a thread and replaced through `PageOp::Insert` + `Delete` per run (two undo steps). Checked in the running program on a 3-page skewed sample with a dark border: preview and *Enhance* all pages (straight lines, document marked as changed). Several runs and Undo step by step: `replacing_runs_of_pages_keeps_the_order_and_is_undone_step_by_step`. Cancel and Close are off while the pages are being replaced (stopped between an insertion and its deletion both pages would stay). Not tried: a real scan of the Canon through Enhance. A page becomes a picture (text, links, comments are lost; told in the window).
- 2026-12-11: **Scan: paper size** (#83): Convert → Scan… has *Paper size* (whole glass, A4, A5, Letter, Legal, custom in mm); the area starts at the top left corner of the glass; asked from the device through `WIA_IPS_XPOS/YPOS/XEXTENT/YEXTENT` and cut to size by the program anyway (`crop_top_left`), so the page is right whether or not the device honours the extents. Checked with the real Canon MG6150: custom 100 x 150 mm at 300 dpi gives 1180 x 1770 px (the crop alone would give 1181 x 1772, so the device honours the extents); *Whole glass* scanned after a custom size in the same program run gives 2550 x 3504 again. Unit tests: `area_mil`, `area_pixels`, `crop_top_left`.
- 2026-12-11: **Scan into a PDF** (#17): Convert → Scan… (scanner, resolution, colour / grey / black and white, JPEG quality; page after page with preview, progress and cancel; a new document through *Save as* or into the open one through the insert path, undoable); `Scanner` trait (`scan.rs`, pure: BMP decoder, grey / Otsu black and white, resolution lists from a list or a range, page encoder), WIA 2.0 backend `scan_wia.rs` (`windows` crate, COM), `ImportSet::from_scans` / `into_pdf` (`pdf/edit/scanpage.rs`). Found with the real scanner (Canon MG6150, WSD): only 150 / 300 / 600 dpi and only colour are accepted (anything else is `0x80070057`), so grey and black and white are made by the program; cancel by `S_FALSE` from the transfer callback ends `Download` with `Ok`; several scans in a row work. Checked in the running program with the real scanner: colour, grey and black and white pages (previews and the page with Dark Pages off), cancel half-way and a scan after it, several pages, insert into an open document, new document (written on a thread). The same-thread behaviour of the WIA callback was logged in the program (three scans). Not tried: 600 dpi (a very large page) and a scanner with a feeder. No feeder on this device, so ADF is not implemented. See [scanning](scanning.md).
- 2026-12-11: **OCR** (#20): Convert → OCR… (pages, language, result: searchable copy / text to clipboard / `.txt`) and `--convert ocr [--ocr-lang TAG]`; `OcrEngine` trait, Windows.Media.Ocr engine (`windows` crate, WinRT only), invisible text layer (render mode 3) written by `clean_with`/`rewrite` in one load + write; tested with PDFium for all four rotations and a crop box. Not yet checked: selecting text in the window on a real scan. Tesseract is #22.
- 2026-12-11: **Print and copy permissions honoured** (#81): `print_bit` / `copy_bit` in the vendored `pdfium-render` (also AES-256), `DocInfo.may_print` / `may_copy`; File → Print, `--print`, Ctrl+C, Export Images and `--convert png|jpg|txt` are refused with a message when the file forbids them; the owner password lifts it (PDFium reports every permission then). PDFium test with a file without print / copy, with and without the owner password.
- 2026-12-11: **Change and remove password security** (#19): Protect → Security Properties… writes a new AES-256 file (random key via `getrandom`) or one without security through `clean_with` (`pdf/edit/security.rs`); only the owner password may change a protected file; a restriction needs an owner password of its own; follow-up fix: a file that opens without a password is no longer changed without its owner password; #81 (print and copy permissions are not honoured) opened; tests with lopdf and PDFium (also diacritics, old password refused, strings not readable in the bytes).
- 2026-12-11: **XFA forms are recognised** (#79): `DocInfo::xfa` from PDFium's form type; the status bar shows *⚠ XFA form* and says once that the program cannot show the form (decision: detect and tell, no rendering); test with PDFium.
- 2026-12-11: **Window title** (#89): `MM PdfEdit vX.Y.Z – document` (program first, so a long document name is the part cut off); `window_title`, tested; checked in the running program.
- 2026-12-11: **Default app** (#84): the *Set as the default app* message no longer claims success when Windows keeps another program – it says so, opens the Windows default apps settings and the window re-reads the state every 2 s; a warning when the program runs as administrator (the registration goes to that account). `fileassoc::first_not_ours`, tested. Not tried: the click itself with a foreign default (would change the registry of the machine).
- 2026-12-11: **Page context menu** (#88): right click on a page (not on a comment / selection) opens a menu built from the command registry: Hand / Select Text (checked), Copy, Select All / Page, page navigation, Print, Find; commands that do not apply are grayed. Cut / Paste / Delete / Add … are left out until the features exist. Checked in the running program (menu with the Hand tool checked, navigation grayed on a one-page file); test that every entry is a registered command.
- 2026-12-11: **Tab context menu** (#87): right click on a tab – Rename…, Move File…, Close This Tab, Duplicate Tab…, Copy Full File Name, Open Containing Folder…, Document Properties…; works on the clicked tab. Rename / Move go through the worker (`relocate`: PDFium holds the file open), refused for unsaved / recovered / printed documents (the recovery copy holds the old path); Duplicate saves a copy with the changes and opens it (one tab per file stays); Properties is a movable window, read-only (editing split off as #91). Checked in the running program: the menu, the Properties window and a rename of the open file (tab, title and file follow, the page stays shown); `the_file_of_an_open_document_is_moved` runs against real PDFium; tests for names, dates, sizes, `move_file`. Not tried in the running program: Duplicate up to the written copy, Move across drives, Open Containing Folder.
- 2026-12-11: **Tab menu, the rest** (#92): Close Other Tabs, Close Tabs to the Right (one closing run over several documents, asks about unsaved ones one by one, keeps the clicked tab), Tab Title Style (file name / document title / both; `Config::tab_title`, title read from the PDF info), Copy File (CF_HDROP on the clipboard, Explorer pastes it), Move to Trash (asks, closes the tab, the worker releases the file, then `SHFileOperationW` to the Recycle Bin; reopened when it fails). Move to New Window waits for #86. Checked in the running program: menu, all three title styles, Copy File (clipboard holds the file), Move to Trash (file in the Recycle Bin, tab gone); tests for labels and the closing sets.
- 2026-12-11: **Edit document information** (#91): Document Properties now has editable Title / Author / Subject / Keywords and an Apply button – one Undo step (`EditOp::Info`, `edit/info.rs`), `/Info` rewritten in the incremental update (kept entries stay, an empty field removes its entry, `ModDate` set, text as ASCII or UTF-16BE) and the XMP packet of the catalog updated too when there is one. Tests: encoding, three Info shapes (none / direct / indirect), XMP element and attribute forms, PDFium read-back with Slovak diacritics, undo / unsaved state. Checked in the running program: typing an author and pressing Apply updates Modified in the window and marks the tab as changed; the worker round trip runs against real PDFium (`the_document_information_is_edited_through_the_engine`). Not checked: reading the saved file in PDF-XChange. Not handled: encrypted files (the edit layer refuses them anyway) and the signed-file warning.
- 2026-12-14: **release v0.10.0**: phase 6 (links and bookmarks) – #85, #93, #94, #95, #96; drag and drop in the review window of Generate Bookmarks split off as #131 (roadmap phase 10).
- 2026-12-14: **Shapes** (#97): Comment → Rectangle, Oval, Line, Arrow – drag to draw (Shift: square, circle, 45°), move, resize by handles, style bar (line and fill colour, width, dashed, opacity, remembered per tool), comment, review state, Undo. One `Annot::Shape` and one tool type for the four; shapes of other programs are redrawn only when our appearance can draw all they have. Tests: geometry, round trip with PDFium on a cropped page in all four turns, foreign cloudy / closed-arrow shapes keep their look. Checked in the running program (drawn, moved, resized, filled, dashed, half opaque, saved) and in PDF-XChange (identical).
- 2026-12-14: **Pencil and Eraser** (#98): free-hand `/Ink` drawings (sampled, simplified, smoothed), one annotation and one Undo step per stroke, picked strokes moved and resized, the Eraser removes whole strokes. Built on the shapes of #97. Joining strokes and pen pressure were not done. Tests: sampling / simplification, stretching, rendering with PDFium in all four turns, eraser as one step. Checked in the running program (three strokes, Undo / Redo, resize, two strokes erased in one drag).
- 2026-12-14: **Stamps and images** (#99): text stamps drawn in code (optionally with date and author), pictures from PNG / JPEG files, the user's `stamps` folder and the clipboard, placed by a click, moved and resized with the ratio kept, opacity, big pictures shrunk (setting). JPEGs go in unchanged; a stamp read back keeps its appearance, so moving it does not copy the picture. Tests: four page turns, EXIF orientation, transparency, file growth, a picture used twice, foreign stamps. Checked in the running program and in PDF-XChange.
- 2026-12-14: **Cut, copy, paste, duplicate** (#101): for comments, between pages and documents, from the keys, a new Clipboard group of Home, the page menu (new Cut / Copy / Paste / Delete) and the menu of a comment (also *Duplicate* and *Use as default style*); text from another program pastes as a text box. Stamps of a file only within that file. Tests: what can be copied, placing and duplicating, paste as one Undo step, a shared stamp appearance. Checked in the running program.
- 2026-12-14: **Callout and Attach File** (#100): a text box with a leader line and arrow (knee and end are dragged), and files stored in the PDF behind an icon, with *Save attachment as…* and *Open* (asks first; files that run programs are refused). Both are standard annotations, checked in PDF-XChange. Tests: callout read back on turned pages without growing, attachment extracted byte-identical, moved and copied without writing the file again, unsafe names.
- 2026-12-14: **Filter, sort, summary, XFDF, flatten** (#102): the Comments pane filters by author / type / state / colour and sorts by page / date / author (threads stay together); Comment → Manage saves a `.txt` / `.html` summary, exports and imports XFDF (one Undo step, names already there skipped, limits, no DOCTYPE; new dependency `roxmltree`) and saves a flattened copy. The ribbon scrolls sideways when narrow. Fixed: a text box pasted or imported before any text tool was chosen had no font. Stamp / attachment data (#135) and printing the summary (#136) left out. Tests: filter and sort on hand-built rows, export → import into a clean copy (0° and 90°) with the same items and picture, flattened copy looks the same in all four turns. Checked in the running program.
- 2026-12-14: **release v0.11.0**: phase 7 (more comment tools) – #97, #98, #99, #100, #101, #102; follow-ups #132, #133, #134, #135, #136.
- 2026-12-16: **release v0.12.0**: phase 8 (Organize extras) – #103, #104, #105, #106, #107; follow-ups #143, #145, #146.
- 2026-12-16: **Minimized window** (#147, #148): a PDF opened from Explorer while the window was minimized stayed in the background until the window was restored by hand, and closing a minimized window with unsaved changes ended the program without asking. eframe calls only `App::logic` for a hidden window; the handover of other instances and the close guard moved there. Checked in the running program with real Enter presses in Explorer (not running, behind another window, minimized) and by closing the minimized window with a rotated page.
- 2026-12-16: **Recovery while minimized** (#149): a change made just before minimizing got no recovery copy until the window was restored, and the end of the Windows session did not write it either. A minimized window now runs a `ui` pass (`RequestPaintWhileHidden`) while a save, a change or a recovery record waits. Checked in the running program: record written while minimized, at once after `WM_QUERYENDSESSION` (old build: not until restore), Save followed by minimize, 0 ms CPU in 10 s when nothing waits; a real shutdown was not tried.
- 2026-12-16: **Jobs while minimized** (#150): printing, OCR and other long jobs stopped while every window of the program was minimized (printing has no window of its own; OCR and export with their window shown went on). They now go on. Checked in the running program: OCR with both windows minimized (17 s, visible 15 s), 60 pages to Microsoft Print to PDF with the window minimized, 0 ms CPU after and at the printer's save dialog; export, enhancing, scanning, merging and the other jobs were not tried. Found on the way: #151 (CPU load of a dialog opened while minimized, older), #152 (a run may wait forever after a page change, from the code).
- 2026-12-16: **CPU load while a dialog is open** (#151): a file or message dialog kept one processor core busy after the window was restored or resized while it was open. winit asks again at once for a paint it cannot serve inside its event handler; while a dialog is shown (all of them go through `src/modal.rs` now), the paint messages of the program's windows are answered by the program. Checked in the running program with *Open* and the OCR save dialog: 4.9 s of CPU in 5 s before, 0 ms after.
- 2026-12-16: **Page changes during a run** (#152): changing pages while Export Images or OCR ran could leave the run waiting forever, or let it go on with the old page numbers. A run whose pages moved now ends with a message; after an operation that changed nothing it goes on. Enhance Scans, Crop Pages and a running search are treated the same way. Checked in the running program: a page rotated during an export of 80 pages (message), a refused *Show whole pages* during an export (all 80 written), a page rotated during Enhance Scans (finished), a page rotated during OCR (message) and a refused *Show whole pages* during OCR (the run reached the save dialog); the endless wait itself was not reproduced, and Crop and search were not tried.
- 2026-12-16: **release v0.12.1**: fixes outside the phases – #147, #148, #149, #150, #151, #152.
- 2026-12-17: **Pilot: parallel agents** – #133 and #138 were done at the same time by two Sonnet agents in their own git worktrees, reviewed, merged and checked by the coordinating session (Opus). 15:44–15:58 from the start to the merge; the agents used about 134k tokens, the coordinating session's own review, tests and UI checks come on top.
- 2026-12-17: **Parallel agents set up** (`docs/parallel-agents.md`): Sonnet workers coordinated by the Opus session; project status line writes the rate limits to `.claude/usage.json`, a `PreToolUse` hook on `Agent` refuses new agents at 70 % weekly usage and waits at 90 % of the 5-hour window (tested: refused with the threshold lowered); Claude may push and release (phase → `0.<minor+1>.0`, fixes → patch); `.claude/worktrees/` and `.claude/usage.json` ignored.
- 2026-12-17: **Large JPEG stamps made smaller** (#133): a JPEG picture with a side longer than Preferences → Comments (2000 px) is decoded (`zune-jpeg`), shrunk and encoded again (quality 88), keeping its EXIF orientation; smaller ones still go in byte for byte, unsupported kinds are still refused before decoding. Tests: a 400×200 JPEG turned by EXIF made 100×50 (orientation, shown size, matrix, read back), a grey one stays grey, small ones byte-identical; rendered by PDFium (`a_large_jpeg_goes_in_smaller_and_still_turned`): a 1024 px JPEG with orientation 6 goes in at 128 px, upright, the file grows by under 1/20 of it (the test fails when the orientation is dropped). Not placed by hand in the running program.
- 2026-12-17: **About as in RusTrace** (#138): Help → About shows a description, author, project / releases / issues links, who created it, license, command line hint, build and settings file, and *Copy version information*. Default size 560 × 460, minimum 460 × 400, so a size saved by an older version shows every row. Checked in the running program: separate window (EN, old saved 420 × 160 opened at the minimum with all rows), inside the main window (SK), the copy button (clipboard text and the status message); light theme; not checked: opening the links (plain `ui.hyperlink`).
- 2026-12-17: **release v0.12.2**: fixes outside the phases – #133, #138, #134, #139, #142, #153, #154.
- 2026-12-17: **First parallel batch** (#139, #142, #153, #154, #134): four Sonnet workers (#139 and #142 in one, both in the ribbon), cherry-picked onto `master`, one UI check of the debug build. The worktrees branch off `origin/master`, not the local `master` (it was five unpushed commits ahead – #133, #138 and the parallel-agents setup): harmless for cherry-picks, but a diff against `master` shows those commits reverted. Follow-ups: #155, #156.
- 2026-12-17: **Ribbon icon for Copy Bookmarks as Text** (#139): the command uses the `copy` icon; test `every_command_has_an_icon`. Checked in the running program: light (EN) and dark (SK) theme.
- 2026-12-17: **Ribbon labels on two lines at most** (#142): `TextWrapping::max_rows = 2`; a button widens up to 1.5× (`fit_label_width`) so the label fits, otherwise it ends in `…` and the tooltip shows the whole label. Tests of the width helper. Checked in the running program: Bookmarks, View and Help tabs in EN (light) and SK (dark) – every label on at most two lines, none over the group name; not checked: a scaled display.
- 2026-12-17: **Default app window: path of another copy on its own line** (#153): the status in the grid is short (*opened by another copy of MM PdfEdit*), the path is a wrapping line under the grid (also in the tooltip). Checked in the running program with `.pdf` set to the release build and the debug build running (EN, embedded window). Not checked: SK, a separate OS window. `docprops.rs` has the same pattern (wrapping labels in a grid) – not checked, #155.
- 2026-12-17: **Timing-free service tests** (#154): the mock signals when it enters the gated render (`entered`), four tests wait for it instead of sleeping 100 ms; the real flake was the answer order of two print starts (each printer opens on its own thread) – the test now accepts both orders, `wait_for` has a 30 s deadline. Under a parallel release build: 50/50 (before: 4 to 9 of 50 failed), all `pdf::service` tests 20/20. Two tests still assert on elapsed time: #156.
- 2026-12-17: **Eraser erases on the first drag** (#134): the session is prepared as soon as the Eraser is the tool (`prepare_for_eraser`, also after a tab switch or with the tool remembered), and a drag made while it is still being read is replayed when it is ready (one undo step). Unit test for the replay, the release before ready and a failed preparation. Checked in the running program: a just opened PDF with two pencil drawings, Eraser chosen, the first drag removed both.
- 2026-12-16: **Header & footer, watermark, Bates numbering** (#106, phase 8): Organize → *Page marks*: text with `{page}` / `{pages}` / `{date}` / `{name}` in six places, a text or picture watermark, Bates numbers; presets; *Remove* also from saved files. Marks are tagged content streams in optional content groups, kept in `PageState` (one undo step). Checked: tests (300 pages numbered, read back and removed after save, turned and cropped pages, joined streams, foreign layers) and in the running program (all three kinds with Slovak diacritics, save, remove, undo, 0 CPU idle); not checked: PDF-XChange, a picture watermark through the file dialog, the window as a separate OS window, printing.
- 2026-12-16: **Crop Pages** (#104, phase 8): Organize → Crop Pages… and the Thumbnails menu: margins (mm / % / pt), a rectangle dragged on the page, or white margins found on every page; this / picked / all / odd / even pages or a range; *Show whole pages* resets to the media box. `PageOp::SetBox` writes `/CropBox` (one undo step); comments, links and fields stay on their content. Tests: written box and PDFium size (also a turned page and a box inherited from a tree node of a moved page), comment rectangles unchanged in the file, undo to an empty tail, content box (also a grey scan with a dark edge). Checked in the running program (white margins, undo, redo, save, drag, reset, the refusal of a reset that changes nothing, 0 ms idle CPU) and by printing the cropped file to Microsoft Print to PDF; not checked: PDF-XChange, a real scan.
- 2026-12-14: **Split Document and Merge Files** (#105, phase 8): Organize → Split Document (every N pages, page ranges, top-level bookmarks, approximate size; name template; asks before replacing) and Merge Files (list window with pages and password per file, keep / per-file bookmarks, result opened); also `--convert split|merge`. A split rewrites the document per part like Extract Pages; a merge copies pages like Insert Pages. Follow-up #145 (Merge does not carry links, form fields, page labels).
- 2026-12-14: **Number Pages** (#107, phase 8): Organize → Number Pages… edits the page labels as ranges (decimal, roman, letters, none; prefix; first number) with a preview of every page. `PageOp::SetLabels` keeps them in `PageState` against slots, so undo and later page operations work unchanged; Save writes `/PageLabels`.
- 2026-12-14: **Replace Pages and Duplicate Pages** (#103, phase 8): Organize tab and the Thumbnails menu. Replace takes pages of another PDF 1:1 (one `PageOp::Replace`, labels and bookmarks stay) and can keep the comments of the old pages; Duplicate copies the picked pages as shown (comments included) behind the last of them. Pages of the document are read from a worker snapshot on a thread of its own (`app/page_copy.rs`), no new page operation. Follow-up #143 (share the page content instead of copying it).
- 2026-12-14: **Make and change links** (#96): Comment → Link (draw, move, resize, double click for the target window: page / place in view, web or mail address, PDF file; Delete), Comment → Link Web Addresses (all pages, one Undo step, addresses already linked are skipped), View → Link Borders. Links are annotations of the edit session (numbered after the comments, so their keys do not change); written from the file's dictionary, `/Border [0 0 0]`, named destinations kept. Tests: round trip read back by PDFium (page target on a turned page, URI, GoToR with a Slovak name), move / delete / undo, named destination kept, QuadPoints delete-only, comment keys unchanged, `find_urls`. Checked in the running program (drawn link to page 2 followed with the Hand tool after Save, two addresses linked and the linked one skipped, a second run added 0, move, Delete, Undo, link borders) and in PDF-XChange (no frame, the link opens page 2).
- 2026-12-14: **Generate bookmarks** (#85): Bookmarks → Generate Bookmarks… reads every page once on the worker (`PageStyles`: lines with size incl. the text matrix, bold, a trailing page number with its gap, links) and proposes bookmarks from headings, from the table of contents (links, page labels or the voted offset; unconfirmed pages marked) or one per page (scans); a review window (keep, title, page, move, level, delete) adds them as one Undo step, at the heading's place. Tests: real-PDFium styles (24 / 18 / 11 pt bold, `1 Tf` + scaling `Tm`, leaders and a right-aligned number), generator (levels, title / running header / page number / sideways / bold paragraph, multi-line heading, TOC offset, wrapped entry, labels, links, scans, tree). Checked in the running program on a generated handbook: headings and contents both found the 7 entries on the right pages, an unchecked entry was left out, a bookmark jumps to its heading, Undo removes them. Drag and drop in the review window: #131.
- 2026-12-13: **Bookmarks as text** (#95): Copy Bookmarks as Text, Export Bookmarks… (`Title<TAB>page`, a tab per level), Import Bookmarks… (a tool window with a preview and the lines left out, append or replace, one Undo step; also reads `Chapter 3 ........ 45`), Delete All Bookmarks (asks), Expand / Collapse all in the pane menu. Tests: round trip, table-of-contents lines, bad lines reported, indentation levels, import pages → slots. Checked in the running program: import of four lines (one with page 99 listed and left out), the tree, Copy as Text (the clipboard text, the owner's empty clipboard cleared again), Delete All with the question and Undo.
- 2026-12-13: **Edit bookmarks** (#94): the edit session keeps the outline as a tree with page **slots** (`pdf/edit/outline.rs`, read / written by `outline_io.rs`: explicit, named (name tree and old `/Dests`) and numbered destinations, kept actions); the pane adds (Ctrl+Shift+B, page menu, `+`), renames (double click / F2), deletes, moves (drag and drop, up / down, indent / outdent) and sets the destination; the whole tree is sent, one Undo step, written as one update that keeps the item objects, their colour / style and unchanged named destinations. A bookmark of a deleted page loses its target (Undo restores it), a moved or replaced page keeps its bookmarks; labels and outline share the one catalog write. Tests: tree operations and `/Count`, reading every destination kind, a cycle, write + read back by lopdf and PDFium (Slovak titles, place on the page, a turned page), page delete / move / undo (also a destination by page number), labels + outline, encrypted file, extract, untouched PDFDocEncoding titles keep their bytes, the worker round trip. Fixed on the way: text strings without a byte order mark are PDFDocEncoding, not Latin-1 (also the document information of #91). Checked in the running program (add, rename with diacritics, indent, undo / redo, save, drag and drop and F2 before the session existed) and in PDF-XChange (titles, nesting, page 3).
- 2026-12-13: **Follow links** (#93): Hand / Select Text show a pointing hand and a tip over links and follow them on click (page with its place and zoom, named destinations, other PDF files as tabs); web / mail addresses only after a question (Preferences → Documents → Links), other schemes and non-PDF files are never opened; View → Previous / Next View (Alt+Left / Alt+Right, mouse buttons). Tests: real-PDFium link list (XYZ on a turned page, name tree, URI, Launch, GoToR, JavaScript, GoTo action), scheme whitelist, path resolution, history. Checked in the running program: TOC jump to the exact place, Back / Forward with keys and mouse button, web question, script refused, missing / present PDF file link.
- 2026-12-11: **Enhance Scans: one undo step, survives reordering** (#90): the result is one `PageOp::Replace` (new pages take the places of the old ones; order and page labels stay, the old page's turn and annotations go with it) instead of Insert + Delete per run; the job names pages by slot id, so pages moved meanwhile are enhanced where they are and deleted ones are skipped. Tests: order, one step with undo / redo, lookup by slot, labels (also a range start), the job's targets. Not checked in the running program (the driving script clicked into another window; stopped). Not done: keeping annotations on the new page and *Keep the text layer*.
- 2026-12-11: **Tab reorder animation** (#86): dragging a tab opens a gap that slides (0.12 s), the held tab leaves a faint trace and a ghost follows the pointer, Grabbing cursor, Escape cancels, Preferences → *Animate moving tabs* (and the Windows reduce-motion setting). Checked in the running program: gap and ghost while dragging, the drop reorders, Escape keeps the order, 0 ms CPU in 3 s after the drop. Moving a tab into its own window was split off as #130. Also fixed in Enhance Scans (#90): a page operation drops the worker's pending strip request without an answer, so the run now asks the strip again when the page structure changed.
- 2026-12-11: **Default app message** (#84): `other_program` names only a real other program (no `-` for “no program”).
- 2026-12-11: **release v0.9.0**: phase 5 (everyday polish) – #84, #86, #87, #88, #89, #90, #91, #92; detaching a tab
  into its own window moved to #130 (roadmap phase 10, with #114).
- 2026-12-11: **Roadmap phases 5–13** (`docs/roadmap.md`): the finished phases 1–4 are named the foundation of a simple but functional reader / editor with print and scan; the open issues were put into an order with their approach and the points to discuss with the advisor; 38 new issues (#92–#129) were opened in logical groups: polish (#92), links and bookmarks (#93–#96), comment tools (#97–#102), Organize (#103–#107), Protect (#108–#111), views / UI (#112–#118), create / convert (#119–#121), forms / review (#122–#125), reliability / distribution (#126–#129).
- 2026-12-10: **Fields of turned pages** (#77, part 1): a page turned in the session (Organize → Rotate) keeps its fields fillable; `EditSession::field_shown` maps the widget's `/Rect` to the turned page; verified in the running program (turned page, typed value drawn on it).
- 2026-12-10: **Rotated widgets** (#77, part 2): `/MK /R` widgets are fillable, their appearance gets a `/Matrix` (`form_ap::turn_appearance`); test with PDFium render on a `/Rotate 90` page, mutation-checked; verified in the running program. XFA stays a documented limit (#79, later).
- 2026-12-10: **Comments of inserted pages** (#72): `scan::Scanner` numbers the annotations that came with an insertion like those of a file; replies are re-linked (`/IRT` inside the import set), popups are not carried; list / change / delete / undo / write / reopen tested (`the_comments_of_an_inserted_page_are_listed_and_editable`).
- 2026-12-10: **Page labels in the page box and Thumbnails** (#80): `PdfDocument::page_label` (vendor patch) → `DocInfo::labels` / `Reorganised::labels` → `PaneState::labels`; the page box shows `iii (3 of 12)` and takes a label; verified in the running program with a roman + decimal file.
- 2026-12-10: **Fields with Select Text** (#75, part 4): checked in PDF-XChange (its default Select Text tool fills fields), now the same here; verified in the running program.
  Comments pane, written as `/IRT` replies; verified in the running program, saved dictionary read back.
- 2026-12-10: **Print filled forms** (#41): a document with a form prints from a flattened copy (PDFium draws fields only
  through the form-fill layer), the fields also with *Print annotations* off; test with Microsoft Print to PDF.
- 2026-12-10: **Forms** (#15): text, check box, radio, combo and list fields are filled on the page (Hand tool), Tab between
  fields, View → Highlight Fields, undo, save. Values live in the edit session, not in PDFium's form-fill layer (it is
  reopened after every change): a widget is an `Annot::Field` entry, written as `/V` on the field node, `/AS` or a
  generated `/AP` (embedded font, so `č ť ľ ň` work). Gate: the *fill forms* permission. Verified in the program
  (typed Slovak text, check, radio, combo, list, multi-line, comb, Tab, Esc, undo, save, reopen, a value typed before the session
  existed and saved from the *Save changes?* question) and in PDF-XChange Editor, also with `/NeedAppearances true`.
  Follow-ups: #75, #76, #77.

## Open ideas

- _(none yet)_
