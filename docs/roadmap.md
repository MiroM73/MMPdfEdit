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
  issue #55 pulled forward whenever a big file or a hostile PDF hurts.
- **Advisor column:** *yes* = the issue changes the worker protocol, the edit layer, `unsafe` Win32 code or needs a
  design choice, so it needs a written plan **before** the first code – by the Opus main session itself, or with the
  advisor when the main session runs on a weaker model (`CLAUDE.md` → Advisor and independent review). The questions are in
  the issue (section *To discuss with the advisor*) and summarised at the end of this file.
- Every issue also follows the procedure at the top of this file.

## Order of the next work
Agreed with the owner on 2026-12-23. The batches A–E of the order of 2026-12-22 are done (`docs/history.md`).

Batches run with at most three parallel workers (`docs/parallel-agents.md`). The signature issues change the same files,
so they go one after another, one in each batch; the other workers take issues that do not touch those files.
The files, dependencies and traps of every issue are in its section *Checked against the code*.

| Batch | Worker 1 | Worker 2 | Worker 3 | Status |
|-------|----------|----------|----------|--------|
| F | #190 Sign: open questions | #204 Export to Word: tables | #205 Edit Form: follow-ups | done (v0.16.4) |
| G | #188 `/Lock` and FieldMDP | #209 Quick Launch | #206 Find in a folder: skip a file | done (v0.16.5) |
| H | #186 Sign: encrypted documents | #208 Sanitize: moves and clip paths | #55 Find: regular expressions | done (v0.16.6) |
| I | #173 A + B: signed version, comparison | #173 C: signed attributes | #128 installer (and #212) | done (v0.16.7) |
| J | #173 D: time stamps | #78 Acrobat formats and calculations | #210 test that hangs, then #213 test helper | open |
| K | #130 several windows, step by step | – | – | open |
| L | #214 publish in winget (and Scoop) | – | – | open, when all other batches are done (owner, 2026-12-24) |

- Workers run on Sonnet; #188, #186, #173 and #130 on Opus. These and #208 get an independent review.
- After each batch: merge, tests, a check in the running program, push and a release.
- #130 touches most of `src/app/`, so nothing else runs next to it.
- Not planned: #22, #129 (postponed), #82 (needs a scanner with a feeder).

## Phase 13 – Reliability, distribution, maintenance
| Order | Issue | What | Approach | Advisor | Status |
|-------|-------|------|----------|---------|--------|
| 1 | #126 | Diagnostics: log file, Help → Report a problem | small rolling log, no document content | no | done |
| 2 | #27 | PDFium in a separate process (crash / hang affects one document) | one process per document, edit sessions stay in the program, messages over pipes | **yes – process model** | done (2026-12-22) |
| 3 | #64 | Reduce the memory an edited document takes | read the base from the file (`FILE_SHARE_DELETE`), no second copy in `IncrementalDocument` | yes | done (2026-12-22) |
| 4 | #55 | Find: quadratic regular expressions, long pages searched in part | word-boundary rule inside the matcher (`regex-automata`) | yes | done (2026-12-23) |
| 5 | #127 | Portable mode, export / import settings | `Config::dir()` next to the exe | no | done (2026-12-22) |
| 6 | #128 | Installer and winget / Scoop manifests | Inno Setup, per user without administrator rights, so the updater (#42) keeps working (owner, 2026-12-23) | decided | done (2026-12-24) |
| 7 | #129 | Linux build: release archive with `libpdfium.so` | Linux job in the release workflow; unsupported commands disabled with a hint | yes – is it worth it now | postponed by the owner (2026-12-20) |

## Phase 14 – Several windows
Moved here from phase 10 by the owner (2026-12-17): the program is built for one window, so this is the largest refactoring so far; it gets its own plan with the advisor first.

| Order | Issue | What | Approach | Advisor | Status |
|-------|-------|------|----------|---------|--------|
| 1 | #130 | Move a tab into its own window (detach / attach, Move to New Window) and New Window for the same document (from #114) | one process with several OS windows: per-window state in a `WindowState` (one instance first, no behaviour change), then Move to New Window, then drag out / in; keys per window; session per window | **yes – process model, step 1 estimate** | open |

Follow-ups of phase 8: #143 (Duplicate Pages shares the page content instead of copying it; done), #145 (Merge carries links, form fields and page labels; done), #146 (Insert / Replace Pages ignore the permissions of the source file; done 2026-12-18), #166 (offer the owner password of such a source file; done).

## Small follow-ups (outside the phases)
Done next to the large issues of the phases, where they do not touch the same files.
A finished row moves to `docs/roadmap-done.md` once a release ships it, with the version.

| Issue | What | Status |
|-------|------|--------|
| #173 | Signatures: time stamps (checking and adding); the signed version, the comparison and the signed attributes are done | open (part D) |
| #210 | Test `an_abort_overtakes_the_end_of_a_job` hangs now and then | open (batch J) |
| #213 | Tests: the helper `saved()` writes a cross-reference stream, not a plain table | open (batch J) |
| #211 | Forms: fields with a font of the file are drawn with the typewriter font | open |
| #215 | Signatures: false alarms of the strict comparison, an encrypted file whose signatures disappear | open |
| #212 | Signatures: a second allowed change after a save is reported as not allowed | done (2026-12-24) |
| #78 | Forms: common Acrobat formats and calculate scripts without a script engine (an interpreter of the few standard scripts; needs a plan first) | open |

## Later / ideas
Issues put aside:

| Issue | What | Approach | Advisor | Status |
|-------|------|----------|---------|--------|
| #22 | Optional Tesseract OCR engine (from phase 11) | second `OcrEngine`; matters for Linux and more languages | yes | postponed by the owner (2026-12-20) |
| #82 | Scan: document feeder (ADF) and duplex (from phase 11) | needs a scanner with a feeder to check | no | later → open when a scanner is available |

Ideas without an issue yet:

- Accessibility: document language, tag check, reading order, read aloud (Windows speech); accessibility of the program itself.
- Excel export of tables (with #195), PDF/A and PDF/UA conversion and checks, JavaScript in forms (a script engine is not planned, #78 covers the common cases).
- Mobile / macOS builds, cloud services, collaboration.

## To discuss with the advisor (before the first code of each)
1. **#130 + #114 (tab detach, split view, new window):** one process with several OS windows (`DocView` with several viewports, shared edit session) – the architecture for both at once.
2. **#129 (Linux):** whether Linux is worth the upkeep now.
