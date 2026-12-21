# Roadmap

What is still open. Finished phases: [roadmap-done.md](roadmap-done.md).

The order in which the GitHub issues are solved, agreed with the owner. Issue numbers are the GitHub numbers (the draft file `docs/issues/NN-*.md` is `#NN+1`). The owner refers to the
phases by number ("fáza 1" = phase 1). Keep the status column up to date: mark an issue done when
its commit lands, add new issues to the phase where they fit. When every issue of a phase is done,
add "(done)" to the phase heading, and once a release ships it, name that release there
("(done, released in vX.Y.Z)"; "(done, not released yet)" until then) and move its section to
`docs/roadmap-done.md`.

Every issue follows the procedure of `CLAUDE.md`: take the code from the sibling projects where it
exists (`docs/reuse.md`), `t!` strings in both languages (en, sk), `Config` defaults, fmt + clippy +
tests, check in the running program, README / `docs/architecture.md` / `docs/history.md`, detailed
commit with `Closes #N` (or `Refs #N` for a part of it). Pushing and releases: `docs/parallel-agents.md` → Releases.

## How the new phases are organised
- Phases 5–13 were agreed with the owner on 2026-12-11 (groups of features that belong together, modelled on the
  PDF-XChange Editor ribbon). The phases are independent of each other except where a *Depends on* is named; the
  owner picks the next one. Recommended order: **5 → 6 → 7 → 8 → 9 → 10 → 11 → 12 → 13**, with the reliability
  issues #27 / #64 / #55 pulled forward whenever a big file or a hostile PDF hurts.
- **Advisor column:** *yes* = the issue changes the worker protocol, the edit layer, `unsafe` Win32 code or needs a
  design choice, so it needs a written plan **before** the first code – by the Opus main session itself, or with the
  advisor when the main session runs on a weaker model (`CLAUDE.md` → Advisor and independent review). The questions are in
  the issue (section *To discuss with the advisor*) and summarised at the end of this file.
- Every issue also follows the procedure at the top of this file.

## Phase 11 – Create, optimise, export
Scanning exists; this phase makes the scanned documents easier to produce and smaller.

| Order | Issue | What | Approach | Advisor | Status |
|-------|-------|------|----------|---------|--------|
| 1 | #119 | Create a PDF from pictures (files, clipboard, scanner) | page size + JPEG pass-through, `--convert images` | no | done |
| 2 | #120 | Optimise: reduce the file size of scans | presets, downsample / recompress on a thread, cleaned-copy path | yes – codecs, risk to masks | done |
| 3 | #121 | Export text as HTML / RTF / Word (.docx) with the text flow | layout analysis on the page text, OCR layer for scans | yes – scope of layout analysis | open |

## Phase 12 – Forms and review
| Order | Issue | What | Approach | Advisor | Status |
|-------|-------|------|----------|---------|--------|
| 1 | #123 | Form data: import / export (FDF, XFDF, CSV), reset, flatten | pure parsers / writers | no | open |
| 2 | #122 | Create form fields and edit their properties | new AcroForm structure through the edit layer | yes – field tree, `/DR` fonts | open |
| 3 | #78 | Common Acrobat formats and calculate scripts without a script engine (moved here from *Later*) | interpreter of the few standard scripts | yes | later → open when wanted |
| 4 | #124 | Compare Documents | word diff with page alignment; visual mode for scans | yes – alignment, cost | open |
| 5 | #125 | Measure tools with a calibrated scale | `/Measure` annotations | no | open |

## Phase 13 – Reliability, distribution, maintenance
| Order | Issue | What | Approach | Advisor | Status |
|-------|-------|------|----------|---------|--------|
| 1 | #126 | Diagnostics: log file, Help → Report a problem | small rolling log, no document content | no | done |
| 2 | #27 | PDFium in a separate process (crash / hang affects one document) | the `PdfBackend` boundary already speaks in messages; shared memory for bitmaps | **yes – process model** | open (pull forward when crashes hurt) |
| 3 | #64 | Reduce the memory an edited document takes | read the base from the file (`FILE_SHARE_DELETE`), no second copy in `IncrementalDocument` | yes | open |
| 4 | #55 | Find: quadratic regular expressions, long pages searched in part | word-boundary rule inside the matcher (`regex-automata`) | yes | open |
| 5 | #127 | Portable mode, export / import settings | `Config::dir()` next to the exe | no | open |
| 6 | #128 | Installer and winget / Scoop manifests | per-user installer that keeps the updater (#42) working | yes – installer technology | open |
| 7 | #129 | Linux build: release archive with `libpdfium.so` | Linux job in the release workflow; unsupported commands disabled with a hint | yes – is it worth it now | postponed by the owner (2026-12-20) |

## Phase 14 – Several windows
Moved here from phase 10 by the owner (2026-12-17): the program is built for one window, so this is the largest refactoring so far; it gets its own plan with the advisor first.

| Order | Issue | What | Approach | Advisor | Status |
|-------|-------|------|----------|---------|--------|
| 1 | #130 | Move a tab into its own window (detach / attach, Move to New Window) and New Window for the same document (from #114) | one process with several OS windows: per-window state in a `WindowState` (one instance first, no behaviour change), then Move to New Window, then drag out / in; keys per window; session per window | **yes – process model, step 1 estimate** | open |

Follow-ups of phase 8: #143 (Duplicate Pages shares the page content instead of copying it), #145 (Merge carries links, form fields and page labels), #146 (Insert / Replace Pages ignore the permissions of the source file; done 2026-12-18), #166 (offer the owner password of such a source file; done).

## Small follow-ups (outside the phases)
Done next to the large issues of the phases, where they do not touch the same files.

| Issue | What | Status |
|-------|------|--------|
| #182 | Dark pages: black text of a scan stored as one picture with a photo | open |
| #135 | XFDF: the data of stamps, pictures and attached files | open |
| #136 | Comments: print the summary | open |
| #143 | Duplicate Pages shares the page content | open |
| #144 | Separately opened tool windows expose no controls to UI Automation | open |
| #145 | Merge Files carries links, form fields and page labels | open |
| #173 | Signatures: open the signed version, better comparison of revisions, time stamps (checking and adding) | open |
| #184 | Sanitize: hidden layers and hidden text | open |
| #186 | Sign: encrypted documents | open |
| #187 | Sign: clear an empty signature field | open |
| #191 | Export Images: write the resolution (DPI) into the pictures | open |
| #192 | Rewritten copies: object / xref streams and PDF/A-1 | open |
| #188 | Sign: proper support of `/Lock` and FieldMDP | open |
| #189 | Sign: closing the window while signing does not report the written file | open |
| #190 | Sign: questions left open by the review | open |

## Later / ideas
Issues put aside:

| Issue | What | Approach | Advisor | Status |
|-------|------|----------|---------|--------|
| #22 | Optional Tesseract OCR engine (from phase 11) | second `OcrEngine`; matters for Linux and more languages | yes | postponed by the owner (2026-12-20) |
| #82 | Scan: document feeder (ADF) and duplex (from phase 11) | needs a scanner with a feeder to check | no | later → open when a scanner is available |

Ideas without an issue yet:

- Accessibility: document language, tag check, reading order, read aloud (Windows speech); accessibility of the program itself.
- Word / Excel export of tables beyond #121, PDF/A and PDF/UA conversion and checks, JavaScript in forms (a script engine is not planned, #78 covers the common cases).
- Mobile / macOS builds, cloud services, collaboration.

## To discuss with the advisor (before the first code of each)
1. **#130 + #114 (tab detach, split view, new window):** one process with several OS windows (`DocView` with several viewports, shared edit session) – the architecture for both at once.
2. **#120 / #121 (optimise, export to Word):** codecs to take; scope of layout analysis.
3. **#122 (create fields):** writing a new AcroForm structure.
4. **#27 (separate PDFium process):** one process or one per document, shared-memory bitmaps, what must become serialisable; whether to do it before the big new write features.
5. **#128 / #129 (installer, Linux):** technology and whether Linux is worth the upkeep now.
