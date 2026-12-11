# Roadmap

The order in which the GitHub issues are solved, agreed with the owner. Issue numbers are the GitHub numbers (the draft file `docs/issues/NN-*.md` is `#NN+1`). The owner refers to the
phases by number ("fáza 1" = phase 1). Keep the status column up to date: mark an issue done when
its commit lands, add new issues to the phase where they fit. When every issue of a phase is done,
add "(done)" to the phase heading, and once a release ships it, name that release there
("(done, released in vX.Y.Z)"; "(done, not released yet)" until then).

Every issue follows the procedure of `CLAUDE.md`: take the code from the sibling projects where it
exists (`docs/reuse.md`), `t!` strings in both languages (en, sk), `Config` defaults, fmt + clippy +
tests, check in the running program, README / `docs/architecture.md` / `docs/history.md`, detailed
commit with `Closes #N` (or `Refs #N` for a part of it). Nothing is pushed or released without asking.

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

## Phase 4 – OCR and conversion (done, released in v0.7.0; the Tesseract engine #22 moved to *Later*)
| Issue | What | Status |
|-------|------|--------|
| #20 | `OcrEngine` trait + Windows OCR; searchable text layer; extract text to clipboard / `.txt`; `--convert ocr` | done (v0.7.0; OCR also runs for pages that already have text; they are only skipped when writing) |
| #21 | Export pages as images; `--convert` | done (v0.7.0) |

## Later / ideas
| Issue | What | Status |
|-------|------|--------|
| #22 | Optional Tesseract engine – postponed until OCR is needed on Linux; notes and the download design are in the issue | later |
| #27 | Run PDFium in a separate process (a crash or hang affects only one document) | open |
| #64 | Reduce the memory an edited document takes (measured after #16: copying pages is not what costs) | later |
| #78 | Forms: common Acrobat format and calculate scripts without a script engine (split off #76) | later |
| #80 | Page box and Thumbnails: show page labels ("iii" instead of 3) | done |
| #82 | Scan: use the document feeder (ADF) and duplex – needs a scanner with a feeder to be checked | later |
| #55 | Find: some regular expressions are still quadratic, long pages searched only in part (bounded since #54) | open |

Facing and split views, rotate view, Word / Excel export, more annotation types, signatures,
Linux / macOS builds.
