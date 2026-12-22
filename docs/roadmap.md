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

## Order of the next work
Agreed with the owner on 2026-12-22. Batches run with parallel workers (`docs/parallel-agents.md`), the rest one issue
at a time; collisions in the code are checked before each batch.

1. Batch A: #199, #198, #202 (done)
2. Batch B: #122 (in steps, after a plan), #195, #136 – finishes phase 12
3. One at a time: #64, then #27
4. Batch C: #200, #127, #143
5. Batch D: #135 (after #200, both change XFDF), #203, #201
6. Batch E: #184, #197, #144
7. One at a time: signatures #190 → #188 → #186 → #173, then #55, #128, #130

## Phase 12 – Forms and review
| Order | Issue | What | Approach | Advisor | Status |
|-------|-------|------|----------|---------|--------|
| 1 | #123 | Form data: import / export (FDF, XFDF, CSV), reset, flatten | pure parsers / writers | no | done |
| 2 | #122 | Create form fields and edit their properties | new AcroForm structure through the edit layer | yes – field tree, `/DR` fonts | open |
| 3 | #124 | Compare Documents | diff of the whole text as one word sequence; visual mode → #201, comments in a copy → #202 | yes – alignment, cost | done |
| 4 | #125 | Measure tools with a calibrated scale | `/Measure` annotations | no | done |

## Phase 13 – Reliability, distribution, maintenance
| Order | Issue | What | Approach | Advisor | Status |
|-------|-------|------|----------|---------|--------|
| 1 | #126 | Diagnostics: log file, Help → Report a problem | small rolling log, no document content | no | done |
| 2 | #27 | PDFium in a separate process (crash / hang affects one document) | the `PdfBackend` boundary already speaks in messages; shared memory for bitmaps | **yes – process model** | open – pulled forward, before batch C (2026-12-22) |
| 3 | #64 | Reduce the memory an edited document takes | read the base from the file (`FILE_SHARE_DELETE`), no second copy in `IncrementalDocument` | yes | open – pulled forward, before batch C (2026-12-22) |
| 4 | #55 | Find: quadratic regular expressions, long pages searched in part | word-boundary rule inside the matcher (`regex-automata`) | yes | open |
| 5 | #127 | Portable mode, export / import settings | `Config::dir()` next to the exe | no | open |
| 6 | #128 | Installer and winget / Scoop manifests | per-user installer that keeps the updater (#42) working | yes – installer technology | open |
| 7 | #129 | Linux build: release archive with `libpdfium.so` | Linux job in the release workflow; unsupported commands disabled with a hint | yes – is it worth it now | postponed by the owner (2026-12-20) |

## Phase 14 – Several windows
Moved here from phase 10 by the owner (2026-12-17): the program is built for one window, so this is the largest refactoring so far; it gets its own plan with the advisor first.

| Order | Issue | What | Approach | Advisor | Status |
|-------|-------|------|----------|---------|--------|
| 1 | #130 | Move a tab into its own window (detach / attach, Move to New Window) and New Window for the same document (from #114) | one process with several OS windows: per-window state in a `WindowState` (one instance first, no behaviour change), then Move to New Window, then drag out / in; keys per window; session per window | **yes – process model, step 1 estimate** | open |

Follow-ups of phase 8: #143 (Duplicate Pages shares the page content instead of copying it), #145 (Merge carries links, form fields and page labels; done), #146 (Insert / Replace Pages ignore the permissions of the source file; done 2026-12-18), #166 (offer the owner password of such a source file; done).

## Small follow-ups (outside the phases)
Done next to the large issues of the phases, where they do not touch the same files.

| Issue | What | Status |
|-------|------|--------|
| #182 | Dark pages: black text of a scan stored as one picture with a photo | done |
| #135 | XFDF: the data of stamps, pictures and attached files | open |
| #136 | Comments: print the summary | open |
| #143 | Duplicate Pages shares the page content | open |
| #144 | Separately opened tool windows expose no controls to UI Automation | open |
| #145 | Merge Files carries links, form fields and page labels | done |
| #173 | Signatures: open the signed version, better comparison of revisions, time stamps (checking and adding) | open |
| #184 | Sanitize: hidden layers and hidden text | open |
| #186 | Sign: encrypted documents | open |
| #187 | Sign: clear an empty signature field | done |
| #188 | Sign: proper support of `/Lock` and FieldMDP | open |
| #189 | Sign: closing the window while signing does not report the written file | done |
| #190 | Sign: questions left open by the review | open |
| #193 | Export to Word: pictures | done |
| #194 | Export to Word: bold, italic, fonts, colours, hyperlinks | done |
| #195 | Export to Word: tables as Word tables | open |
| #196 | Export to Word: running headers, footers, page numbers, rotated text | done |
| #197 | Fill many copies of a form from the rows of a CSV file | open |
| #198 | Form data: export values in `/Opt` of buttons, `/NeedAppearances` when flattening | done |
| #199 | Status bar says *Signed* for empty signature fields | done |
| #200 | Measuring: snapping, ratio, XFDF, digit groups | open |
| #201 | Compare Documents: visual mode for scans | open |
| #202 | Compare Documents: a copy with the differences as comments | done |
| #203 | Merge Files: layers, attachments, structure tree | open |

## Later / ideas
Issues put aside:

| Issue | What | Approach | Advisor | Status |
|-------|------|----------|---------|--------|
| #22 | Optional Tesseract OCR engine (from phase 11) | second `OcrEngine`; matters for Linux and more languages | yes | postponed by the owner (2026-12-20) |
| #82 | Scan: document feeder (ADF) and duplex (from phase 11) | needs a scanner with a feeder to check | no | later → open when a scanner is available |
| #78 | Common Acrobat formats and calculate scripts without a script engine (from phase 12) | interpreter of the few standard scripts | yes | put aside by the owner (2026-12-22) |

Ideas without an issue yet:

- Accessibility: document language, tag check, reading order, read aloud (Windows speech); accessibility of the program itself.
- Excel export of tables (with #195), PDF/A and PDF/UA conversion and checks, JavaScript in forms (a script engine is not planned, #78 covers the common cases).
- Mobile / macOS builds, cloud services, collaboration.

## To discuss with the advisor (before the first code of each)
1. **#130 + #114 (tab detach, split view, new window):** one process with several OS windows (`DocView` with several viewports, shared edit session) – the architecture for both at once.
2. **#122 (create fields):** writing a new AcroForm structure.
3. **#27 (separate PDFium process):** one process or one per document, shared-memory bitmaps, what must become serialisable; whether to do it before the big new write features.
4. **#128 / #129 (installer, Linux):** technology and whether Linux is worth the upkeep now.
