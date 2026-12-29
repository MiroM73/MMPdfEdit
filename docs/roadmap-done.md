# Roadmap – finished phases

[← Open phases](roadmap.md) · the order in which the issues were solved; a line per issue and release is in
[history.md](history.md).

## Phase 1 – foundation and reading (viewer + printing) (done, released in v0.1.0 and v0.5.2)
Released in v0.1.0; the leftovers #40, #51 and #52 were done in v0.5.2.

| Issue | What | Status |
|-------|------|--------|
| #1 | **Spike**: prove PDFium on Typewriter (Slovak diacritics), incremental save, 150 MB scan, page ops, print, encryption | done |
| #2 | Architecture skeleton: `PdfBackend` trait + PDFium, command registry, `Tool` trait, side-pane trait, undo/redo | done |
| #3 | Open a PDF, render pages (background thread, tile cache), single / continuous view, zoom, large-file handling | done |
| #4 | Document tabs, recent files, session restore, single instance (files open as tabs) | done |
| #5 | Ribbon (custom panel) with embedded SVG icons, status bar with page navigation and zoom | done |
| #6 | Side panes: Thumbnails and Bookmarks (plan: `docs/issues/05-thumbnails-and-bookmarks.md`) | done |
| #7 | Search, select and copy text (Select Text / Hand tools, Find bar, background search) | done |
| #8 | Dark pages (render-time inversion) + UI theme check | done |
| #9 | Password-protected PDFs (open) | done |
| #10 | Printing (Win32) | done |
| #11 | Command line `--page`, `--print`; `.pdf` file association | done |
| #23 | Ship `pdfium.dll`, third-party notices, updater handles the DLL | done (updater part: #42) |
| #42 | Update check and in-place updater that also replaces `pdfium.dll` | done |
| #24 | Viewer: keep old tiles as a placeholder while new ones render (no white flash on zoom) | done (previews for fast scrolling: #44) |
| #25 | Viewer: keyboard scrolling (arrow keys, Home / End, Space) | done (text-field key conflict → #43) |
| #26 | PDFium per-document cache grows with the pages touched (~0.5 MB per page) | done |
| #28 | Recent Files: filter the list by typed text (like Show Sorted Tabs) | done |
| #29 | Preferences: configurable number of recent files (and related options) | done (file name / missing files → #45) |
| #37 | Bookmarks pane follows the current page: highlight (and scroll to) the current bookmark | done |
| #43 | Shortcut registry steals keys from focused text fields (Ctrl+End, PageUp ...) | done |
| #44 | Viewer: low-resolution page previews as a placeholder for fast scrolling | done |
| #45 | Recent files: show the full path, hide entries of missing files (options) | done |
| #38 | Find in all open documents (results grouped by document) | done |
| #39 | Find in the PDF files of a folder and its subfolders | done |
| #32 | Route the mouse tools (Hand, Select Text) through the `Tool` trait | done |
| #33 | Select text across pages and Select All | done |
| #34 | Find: whole word option (the results list exists since #38) | done |
| #35 | Dark pages: cache the picture rectangles per page | done |
| #36 | Dark pages: keep pictures that are inside Form XObjects | done |
| #30 | `path_key` never strips the Windows verbatim prefix (`\\?\`) | done |
| #31 | Viewer: a tile finished after its tab was left is cached in the inactive tab | done |
| #47 | CI: Windows job fails once the cache holds `target\pdfium` | done |
| #40 | Printing: driver dialogs block the UI thread / the PDF worker | done (v0.5.2) |
| #46 | Tests leave temporary PDF files behind in `%TEMP%` | done |
| #48 | Find: join words divided by a hyphen at a line end | done |
| #49 | Find: search with regular expressions | done |
| #50 | Find: search speed is limited by the frame rate | done |
| #51 | Dark pages: cropped (clipped) pictures keep their whole box un-inverted | done (v0.5.2) |
| #52 | Copy of a long selection is limited by the frame rate | done (v0.5.2) |
| #53 | Copy: a hyphen at a line end is copied as the control character U+0002 | done |
| #54 | Find: regular expressions with Whole words or very many hits can be slow | done |
| #56 | Printing: cancelling before the job started leaves an orphaned print session | done |
| #57 | Opening a file canonicalizes every tab and Recent Files entry on the UI thread (freeze on an unreachable share) | done |
| #58 | Opening a file on an unreachable share blocks the PDF worker for ~20 s (all tabs stop loading) | done |
| #59 | Status bar: long messages run under the page navigation and zoom controls | done |

## Phase 2 – writing and page order (done, released in v0.5.1, v0.6.0 and v0.7.0)
The core (#12, #13, #14, #15, #16, #41, #69) is done and released (v0.2.0 – v0.5.0). With #67 and #70 (v0.5.1) the phase is done; the follow-ups #72 and #75–#77 are done (v0.6.0), #79 too (v0.7.0); the rest of the form ideas moved to *Later* (#78).

| Issue | What | Status |
|-------|------|--------|
| #12 | Typewriter / Text Box annotation (the main use case; plan: `docs/issues/11-typewriter.md`) | done |
| #14 | Incremental save of standard annotations, Save / Save As (plan: `docs/issues/13-save.md`; release after it) | done |
| #13 | Highlight, Underline, Strikeout, Sticky Note + Comments pane (plan: `docs/issues/12-markup-annotations.md`) | done |
| #66 | Underline / Strikeout on text that runs downwards on screen: one line along the text | done |
| #67 | Highlight tool: a drag from the first character of a line leaves it out | done (v0.5.1; never reproduced, the press now uses the position where the button went down) |
| #68 | Comments: pick and delete comments with the Hand tool too | done |
| #69 | Comments: reply to a comment and set a review state | done (v0.5.0) |
| #70 | Hand tool: the first click reads the whole file for the list of comments, also on a page without any | done (v0.5.1) |
| #15 | Fill existing forms (values written as `/V` + generated `/AP` by the edit session; plan: `docs/issues/14-forms.md`) | done (v0.5.0) |
| #75 | Forms: multi-select list boxes, visible combo arrow, keyboard use of buttons, fields with Select Text | done – follow-up of #15 |
| #76 | Forms: tell the user that a form has scripts the program does not run | done – follow-up of #15 |
| #77 | Forms: rotated widgets and fields of turned pages | done – follow-up of #15 |
| #79 | Forms: XFA forms – detect and tell the user (rendering is not planned) | done (v0.7.0) – follow-up of #15 |
| #41 | Printing: filled form fields on paper (flattened print copy instead of `FPDF_FFLDraw`) | done (v0.5.0) |
| #16 | Page organisation: insert, delete, extract, move (drag in Thumbnails), rotate (plan: `docs/issues/15-page-organisation.md`) | done (v0.4.0) |
| #60 | Save a cleaned copy without deleted and replaced content | done (v0.4.0) |
| #61 | Typewriter: font files are read on the UI thread | done |
| #62 | Recover unsaved changes after a crash or when Windows ends the session | done |
| #63 | Measure editing setup time and memory on a large scan | done (synthetic files) |
| #71 | Page operations: keep page labels (`/PageLabels`) with their pages | done – follow-up of #16 |
| #72 | Inserted pages: list and edit the comments that came with them | done – follow-up of #16 |
| #73 | Insert Pages: ask for the password of a protected source file | done – follow-up of #16 |
| #74 | Cleaned copy: structure elements of deleted pages keep their `/ActualText` and `/Alt` | done – follow-up of #60 |

## Phase 3 – scans and security (done, released in v0.7.0 / v0.8.0 / v0.8.1)
| Issue | What | Status |
|-------|------|--------|
| #17 | Scanner acquisition (WIA) into a PDF | done (v0.8.0) – WIA only (the owner's Canon MG6150 is a WSD device); flatbed, one page at a time, turn pages in the preview |
| #18 | Enhance scans: deskew, edge crop, contrast, threshold | done (v0.8.1) – plain Rust; the pages are replaced by pictures |
| #19 | Password: change / remove security | done (v0.7.0) |
| #81 | Honour the print and copy permissions of protected documents | done (v0.7.0) |
| #83 | Scan: paper size / scan area instead of the whole glass | done (v0.8.1) |

## Phase 4 – OCR and conversion (done, released in v0.7.0; the Tesseract engine #22 is in phase 15)
| Issue | What | Status |
|-------|------|--------|
| #20 | `OcrEngine` trait + Windows OCR; searchable text layer; extract text to clipboard / `.txt`; `--convert ocr` | done (v0.7.0; OCR also runs for pages that already have text; they are only skipped when writing) |
| #21 | Export pages as images; `--convert` | done (v0.7.0) |

> ### End of the finished phases = the foundation
> Phases 1–4 together are the **foundation of a simple but functional PDF reader and editor** with
> printing, scanning and a few more useful functions (OCR, export of pictures, password handling,
> forms, page organisation). Everything below builds on it step by step: each phase is a group of
> features that belong together, can be released on its own and is worth using without the later ones.
> The order inside a phase is a proposal (reasons in the *Approach* column); the owner decides.

## Phase 5 – Everyday polish (done, released in v0.9.0; moving a tab into its own window moved to #130)
Small things the owner found while using the program, and the follow-ups of #87 / #90.

| Order | Issue | What | Approach | Advisor | Status |
|-------|-------|------|----------|---------|--------|
| – | #89 | Window title: program name and version first | `window_title()` | no | done (released in v0.9.0) |
| – | #84 | Default app: the message told success while Windows kept the other program | re-read the state, open the Windows settings, refresh while the window is open | no | done (released in v0.9.0) |
| – | #88 | Context menu on the document page | menu built from the command registry (`PAGE_MENU`) | no | done (released in v0.9.0) |
| – | #87 | Context menu on the tab of an open document | worker `relocate` for Rename / Move; Duplicate = copy + open; read-only Properties | yes (done) | done (released in v0.9.0) |
| 1 | #91 | Edit Title / Author / Subject / Keywords in Document Properties | new `EditOp` writing `/Info` (+ XMP when present), UTF-16BE strings, one Undo step | yes – encrypted / signed files, XMP | done |
| 2 | #90 | Enhance Scans: one undo step, keep annotations, survive page reordering | `PageOp::Replace` keeps page slots; the window names pages by identity, not by index | yes – page-slot identity | done (annotations: dropped knowingly) |
| 3 | #92 | Tab menu: close others / to the right, tab title style, copy file, move to trash | reuse `dialogs/unsaved.rs`; *Move to New Window* waits for #86 | no | done |
| 4 | #86 | Animate moving a tab (reorder) | gap slides open, ghost, Escape, setting, reduce motion | no | done; detaching into a window split off as #130 (needs the multi-window architecture, with #114) |

## Phase 6 – Links and bookmarks (done, released in v0.10.0; drag and drop in the review window of #85 moved to #131)
A reader that does not follow links is missing the most visible basic function, so **#93 comes first**.

| Order | Issue | What | Approach | Advisor | Status |
|-------|-------|------|----------|---------|--------|
| 1 | #93 | Follow links (page, URL, file), hand cursor, Back / Forward | worker `page_links`; link click wins over Hand / Select; nothing is executed automatically | yes – tool pipeline, launch safety | done |
| 2 | #94 | Bookmarks: edit the outline (add, rename, delete, move, indent) | `EditOp::Outline`; pane menu + drag and drop; *Add Bookmark* for the page menu | yes – outline in the edit layer, page ops | done |
| 3 | #85 | Generate bookmarks automatically (headings by font size, table of contents, per page) | pure analysis on the worker; review window; applies through #94 | yes – heuristics | done (drag and drop in the review window: #131) |
| 4 | #95 | Bookmarks: import / export as a text outline, expand / collapse | pure parser / writer; also feeds #85 | no | done |
| 5 | #96 | Links: create and edit (Add Links tool, links from URLs in the text) | `/Link` annotations through the edit session | no | done |

## Phase 7 – More comment tools (done, released in v0.11.0)
The Comment tab gets the annotation kinds the owner knows from PDF-XChange. One shape / style base is built once (#97) and reused.

| Order | Issue | What | Approach | Advisor | Status |
|-------|-------|------|----------|---------|--------|
| 1 | #97 | Rectangle, Oval, Line, Arrow | `ShapeKind` enum, shared style bar, appearance streams | yes – shared appearance code | done |
| 2 | #98 | Pencil (Ink) and eraser | point simplification (pure), `Ink` annotation | no | done |
| 3 | #99 | Stamps and images | image XObject in the appearance; palette window | yes – image embedding | done |
| 4 | #101 | Cut / copy / paste / duplicate comments; page menu entries | internal annotation clipboard | no | done |
| 5 | #100 | Callout and Attach File | `FreeText` callout, `FileAttachment`; attachments never run automatically | no | done |
| 6 | #102 | Comments pane: filter, sort, summary, XFDF export / import | pure filter + XFDF parser | yes – XFDF import | done |

## Phase 8 – Organize extras (done, released in v0.12.0)
| Order | Issue | What | Approach | Advisor | Status |
|-------|-------|------|----------|---------|--------|
| 1 | #103 | Replace Pages and Duplicate Pages | on top of `PageOp::Replace` from #90 | no | done |
| 2 | #107 | Edit page labels (Number Pages) | writer for `/PageLabels` next to the existing parser | no | done |
| 3 | #104 | Crop Pages (+ remove white margins) | `PageOp::SetBox`; check every place that assumes the media box | yes – media box assumptions | done |
| 4 | #105 | Split a document, Merge files | copy machinery of the saving code, list window, `--convert` | no | done |
| 5 | #106 | Header, footer, page numbers, watermark, Bates | page content marks in an optional content group so they can be removed | yes – removable marks, cost on many pages | done |

## Phase 9 – Protect: redaction and signatures (done, released in v0.14.0)
Highest risk of the roadmap: a wrong redaction or signature is worse than none.

| Order | Issue | What | Approach | Advisor | Status |
|-------|-------|------|----------|---------|--------|
| 1 | #109 | Show and verify digital signatures | CMS verification (crate or CryptoAPI), revisions after signing | yes – crate vs Win32, PAdES level | done |
| 2 | #108 | Redaction | content-stream rewriting, rasterise what cannot be rewritten, **never** an incremental save, verify afterwards | **yes – whole design first** | done |
| 3 | #111 | Sanitize document | checklist over the cleaned-copy path (#60) and #91 | no | done (hidden layers and hidden text: #184) |
| 4 | #110 | Sign a document | incremental update with reserved `/Contents` and `/ByteRange`, CNG signing | **yes – whole flow** | done |

Follow-ups: #173 (open the signed version, better comparison of revisions, time stamps), #184, #185–#190 (signing).

## Phase 10 – Views and user interface (done, released in v0.13.0; moving a tab into its own window and New Window moved to phase 14, #130)
| Order | Issue | What | Approach | Advisor | Status |
|-------|-------|------|----------|---------|--------|
| 1 | #117 | Shortcuts window, customise shortcuts, quick access toolbar, minimised ribbon | everything is generated from the command registry | no | done |
| 2 | #115 | Snapshot, Zoom tool, loupe | three `Tool` implementations | no | done |
| 3 | #112 | Two Pages and Two Pages Continuous (+ cover page) | one layout abstraction that every mode implements | yes – layout abstraction | done |
| 4 | #113 | Rotate View | view rotation mapped through tools and text | no | done |
| 5 | #116 | Full screen and presentation mode | window state + layout switch, keep the screen awake | no | done |
| 6 | #118 | Share tab: e-mail, copy file, open in the default program | MAPI | no | done |
| 7 | #114 | Split View and New Window for the same document | several viewports on one `DocView`; shares the multi-window work of #130 | yes | done (Split View; New Window moved to #130) |
| 8 | #130 | Move a tab into its own window (detach / attach, Move to New Window) | one process with several OS windows; built together with #114 | yes | moved to phase 14 (split off #86) |
| 9 | #131 | Generate Bookmarks: drag and drop in the review window | `move_block` of a row with its sub-rows (pure), the zones of the Bookmarks pane | no | done (split off #85) |
| 10 | #157 | View-mode button in the status bar (left from #112) | the registry commands in `statusbar.rs` | no | done |
| 11 | #158 | Right-to-left spreads in the two-page modes | swap the slots of a layout row; `/Direction /R2L` | no | done |

## Reading comfort (outside the phases) (done, released in v0.13.4 and v0.13.6)
Found by the owner while reading (2026-12-19), done before the rest of phase 9. #174, #177 and #178 were released in v0.13.4, #180 and #181 (found on the way) in v0.13.5, #172, #175 and #176 in v0.13.6.

| Batch | Issue | What | Approach | Plan first | Status |
|-------|-------|------|----------|------------|--------|
| A | #174 | Scroll bar: a click beside the handle moves by one page | own press areas over the track of the `ScrollArea` | no | done |
| A | #177 | Dark pages: unreadable or unnatural pictures, white boxes | contrast floor of the inversion; pictures rendered alone for their transparency | yes | done |
| A | #178 | Mouse pointers as large as the system ones, size in Preferences | scale the drawn shapes | no | done |
| B | #175 | Remember positions and the zoom of every document | `History` limit, a file of its own in the settings folder | no | done |
| B | #172 | Enter the owner password of an open document | reopen with the password, permissions again | yes | done |
| C | #176 | Zoom of the interface, the left pane and the windows | text zoom of MM PortLens in `ToolWindow`; after #175 | yes | done |

## Small follow-ups (outside the phases)
| Issue | What | Status |
|-------|------|--------|
| #179 | Dark pages: a scan stored as strips is decided as one picture | done (v0.13.7) |
| #132 | Stamps: rotation | done (v0.13.7) |
| #182 | Dark pages: black text of a scan stored as one picture with a photo | done (v0.15.1) |
| #194 | Export to Word: bold, italic, fonts, colours, hyperlinks | done (v0.15.1) |
| #187 | Sign: clear an empty signature field | done (v0.15.2) |
| #189 | Sign: closing the window while signing does not report the written file | done (v0.15.2) |
| #196 | Export to Word: running headers, footers, page numbers, rotated text | done (v0.15.2) |
| #145 | Merge Files carries links, form fields and page labels | done (v0.15.3) |
| #193 | Export to Word: pictures | done (v0.15.3) |
| #198 | Form data: export values in `/Opt` of buttons, `/NeedAppearances` when flattening | done (v0.15.4) |
| #199 | Status bar says *Signed* for empty signature fields | done (v0.15.4) |
| #202 | Compare Documents: a copy with the differences as comments | done (v0.15.4) |
| #136 | Comments: print the summary | done (v0.16.0) |
| #195 | Export to Word: tables as Word tables | done (v0.16.0) |
| #143 | Duplicate Pages shares the page content | done (v0.16.1) |
| #200 | Measuring: snapping, ratio, XFDF, digit groups | done (v0.16.1) |
| #135 | XFDF: the data of stamps, pictures and attached files | done (v0.16.2) |
| #201 | Compare Documents: visual mode for scans | done (v0.16.2) |
| #203 | Merge Files: layers, attachments, structure tree | done (v0.16.2) |
| #144 | Separately opened tool windows expose no controls to UI Automation | done (v0.16.3) |
| #184 | Sanitize: hidden layers and hidden text | done (v0.16.3) |
| #197 | Fill many copies of a form from the rows of a CSV file | done (v0.16.3) |
| #207 | Insert / Replace Pages: the content of a hidden layer becomes visible | done (v0.16.3) |
| #190 | Sign: questions left open by the review | done (v0.16.4) |
| #204 | Export to Word: more kinds of tables, tables over a page break | done (v0.16.4) |
| #205 | Edit Form: small follow-ups | done (v0.16.4) |
| #188 | Sign: proper support of `/Lock` and FieldMDP | done (v0.16.5) |
| #206 | Find in a folder: skip a file the PDF engine hangs on | done (v0.16.5) |
| #209 | Quick Launch: search box for commands in the quick access toolbar | done (v0.16.5) |
| #186 | Sign: encrypted documents | done (v0.16.6) |
| #208 | Sanitize: moves by `cm` and visible clip paths around removed content | done (v0.16.6) |
| #212 | Signatures: a second allowed change after a save is reported as not allowed | done (v0.16.7) |
| #173 | Signatures: open the signed version, better comparison of revisions, signed attributes (v0.16.7), time stamps | done (v0.16.8) |
| #78 | Forms: common Acrobat format and calculate scripts without a script engine | done (v0.16.8) |
| #210 | Test `an_abort_overtakes_the_end_of_a_job` hangs now and then | done (v0.16.8) |
| #213 | Tests: the helper `saved()` writes a cross-reference stream, not a plain table | done (v0.16.8) |
| #211 | Forms: fields with a font of the file are drawn with the typewriter font | done (v0.16.9) |
| #215 | Signatures: false alarms of the strict comparison, an encrypted file whose signatures disappear | done (v0.16.9) |
| #228 | Tests: waits without a time limit in `src/pdf/remote/tests.rs` | done (v0.16.10) |
| #229 | Time stamps: an abandoned request to a hostile server keeps running (asynchronous WinHTTP) | done (v0.16.10) |
| #230 | Signatures: leftovers of the reviews of #215 (lock names in encrypted files, spellings of a value) | done (v0.16.11) |
| #232 | Updates: Cancel of a stalled download; offline tests of a GET | done (v0.16.11) |
| #234 | Encrypted files: an object lopdf loses takes a signature and its lock with it | done (v0.16.12) |
| #235 | Encrypted files: an update without `/Encrypt` opens locked fields | done (v0.16.12) |
| #236 | Locks: lopdf and PDFium take different objects for a signed field, also without encryption | done (v0.16.13) |
| #240 | Object streams of a small file can ask for gigabytes of memory | done (v0.16.14) |

## Questions discussed before the code (finished issues)
1. **#87 follow-up – Rename of an edited document:** now refused for unsaved changes because the recovery copy holds the old path; is it worth updating the recovery header instead?
2. **#91 (properties):** `/Info` + XMP in the edit layer, encrypted and signed files, `ModDate`.
3. **#90 + #103 (Replace Pages):** page-slot identity in `PageOp::Replace`, what happens to annotations, links, labels and the OCR layer; the window must name pages by identity.
4. **#93 (links):** where a link click sits in the `Tool` pipeline; launch / URL safety rules.
5. **#94 / #85 (outline):** representation in the edit layer; page operations versus destinations; heuristics of the generator.
6. **#97 – #100 (shapes, ink, stamps, attachments):** one appearance-generation design for all kinds; image embedding in the incremental update.
7. **#104 / #106 (crop, page marks):** every media-box assumption in the code; marks as optional content; cost of touching every page (#64).
8. **#108 (redaction):** the full design first – rewriting vs. rasterising, proof of removal, why only the cleaned-copy path, what the feature may promise.
9. **#109 / #110 (signatures):** CMS crate vs. CryptoAPI / CNG, PAdES level, reserved size and `/ByteRange` with the incremental writer, timestamps.
10. **#112 (two-page view):** a layout abstraction instead of the single-column assumptions of `central_panel`.

## Phase 11 – Create, optimise, export (done, released in v0.15.0)
Scanning exists; this phase makes the scanned documents easier to produce and smaller.

| Order | Issue | What | Approach | Advisor | Status |
|-------|-------|------|----------|---------|--------|
| 1 | #119 | Create a PDF from pictures (files, clipboard, scanner) | page size + JPEG pass-through, `--convert images` | no | done |
| 2 | #120 | Optimise: reduce the file size of scans | presets, downsample / recompress on a thread, cleaned-copy path | yes – codecs, risk to masks | done |
| 3 | #121 | Export text as HTML / RTF / Word (.docx) with the text flow | layout analysis on the page text, OCR layer for scans | yes – scope of layout analysis | done |

Follow-ups: #191 (Export Images DPI, done), #192 (PDF/A-1 and object streams, done), #193–#196 (Export to Word: pictures, character formatting, tables, headers and footers). #22 (Tesseract) and #82 (feeder, duplex) moved to Later.

## Phase 12 – Forms and review (done, released in v0.16.0)
| Order | Issue | What | Approach | Advisor | Status |
|-------|-------|------|----------|---------|--------|
| 1 | #123 | Form data: import / export (FDF, XFDF, CSV), reset, flatten | pure parsers / writers | no | done |
| 2 | #122 | Create form fields and edit their properties | new AcroForm structure through the edit layer | yes – field tree, `/DR` fonts | done |
| 3 | #124 | Compare Documents | diff of the whole text as one word sequence; visual mode → #201, comments in a copy → #202 | yes – alignment, cost | done |
| 4 | #125 | Measure tools with a calibrated scale | `/Measure` annotations | no | done |

## Phase 13 – Reliability, distribution, maintenance (done, last part released in v0.16.7; the Linux archive #129 moved to phase 15)
| Order | Issue | What | Approach | Advisor | Status |
|-------|-------|------|----------|---------|--------|
| 1 | #126 | Diagnostics: log file, Help → Report a problem | small rolling log, no document content | no | done |
| 2 | #27 | PDFium in a separate process (crash / hang affects one document) | one process per document, edit sessions stay in the program, messages over pipes | **yes – process model** | done (2026-12-22) |
| 3 | #64 | Reduce the memory an edited document takes | read the base from the file (`FILE_SHARE_DELETE`), no second copy in `IncrementalDocument` | yes | done (2026-12-22) |
| 4 | #55 | Find: quadratic regular expressions, long pages searched in part | word-boundary rule inside the matcher (`regex-automata`) | yes | done (2026-12-23) |
| 5 | #127 | Portable mode, export / import settings | `Config::dir()` next to the exe | no | done (2026-12-22) |
| 6 | #128 | Installer and winget / Scoop manifests | Inno Setup, per user without administrator rights, so the updater (#42) keeps working (owner, 2026-12-23) | decided | done (2026-12-24) |

## Phase 14 – Several windows (done, released in v0.17.0)
Moved here from phase 10 by the owner (2026-12-17): the program is built for one window, so this is the largest refactoring so far; it gets its own plan with the advisor first.

| Order | Issue | What | Approach | Advisor | Status |
|-------|-------|------|----------|---------|--------|
| 1 | #130 | Move a tab into its own window (detach / attach, Move to New Window) and New Window for the same document (from #114) | one process with several OS windows: per-window state in a `WindowState` (one instance first, no behaviour change), then Move to New Window, then drag out / in; keys per window; session per window | **yes – process model, step 1 estimate** | done ([plan](issues/129-several-windows.md)) |

Follow-ups of phase 8: #143 (Duplicate Pages shares the page content instead of copying it; done), #145 (Merge carries links, form fields and page labels; done), #146 (Insert / Replace Pages ignore the permissions of the source file; done 2026-12-18), #166 (offer the owner password of such a source file; done).
