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
| J | #173 D: time stamps | #78 Acrobat formats and calculations | #210 test that hangs, then #213 test helper | done (v0.16.8) |
| M | #215 false alarms of the strict comparison | #211 forms: font of the file | – | done (v0.16.9) |
| N | #229 asynchronous request for a time stamp | #228 tests: waits without a limit | – | done (v0.16.10) |
| O | #230 signatures: leftovers of the reviews | #232 updates: Cancel of a stalled download | – | done (v0.16.11) |
| K | #130 several windows, step by step ([plan](issues/129-several-windows.md)) | – | – | done (v0.17.1) |
| L | #214 publish in winget (and Scoop) | – | – | open, when all other batches are done (owner, 2026-12-24) |

- The batches run in the order of the table: M, N and O (added 2026-12-24) before K, because #130 needs an empty list, and L last. K and L keep their letters.
- Workers run on Sonnet; #188, #186, #173, #215, #229, #230 and #130 on Opus. These and #208 get an independent review.
- After each batch: merge, tests, a check in the running program, push and a release.
- #130 touches most of `src/app/`, so nothing else runs next to it.
- Next are the batches Q–W of the phases 16–20 (below), then phase 15 (owner, 2027-01-02).
- Phase 15 (Linux and macOS) has no batches yet. Not planned: #82 (needs a scanner with a feeder).

## Phases 16–20 – comfort and new tools
Proposed by Claude and entered at the owner's wish (2027-01-02). The phases are divided into batches for parallel agents (`docs/parallel-agents.md`): the issues
of one batch work in different areas, and an issue that needs another one is in a later batch. The phases are independent of each other except for the column *Needs*;
the order of the batches is a proposal. **All of them come before phase 15** (owner, 2027-01-02).

| Batch | Phase | Worker 1 | Worker 2 | Worker 3 | Status |
|-------|-------|----------|----------|----------|--------|
| P | 16 | #258 Export tables to Excel (XLSX) and CSV | #259 Handwritten signature: drawn or from a picture | #260 Print: several pages per sheet, booklet | done (v0.17.5) |
| Q | 16 | #261 Comment tools: Polygon, Polyline, Cloud | #262 Start page with recent and pinned files | #263 Print: poster over several sheets | open |
| R | 17 | #264 Layers pane | #265 Links: preview of the target | #266 Read aloud | open |
| S | 17 | #267 Attachments pane | #268 Automatic scrolling | – | open |
| T | 18 | #269 Saved styles of tools | #270 Rulers, guides and grid | #271 QR and bar codes: read and insert | open |
| U | 19 | #272 Batch processing of many files | #273 Split scans by blank pages or codes | – | open |
| V | 20 | #274 Trial: change existing text | #275 Save as PDF/A | – | open |
| W | 20 | #276 Edit existing text | – | – | open |

- **Model:** Sonnet, or Opus where the tables say so. *Plan first*: the coordinator writes the plan and asks the owner about the choices before the worker starts.
- **Shared files** – `src/commands/`, `src/app/ribbon.rs`, `src/config.rs`, `src/app/mod.rs`, `lang/*.lang`, `Cargo.toml`: a worker only adds its own lines; the coordinator resolves the rest when merging.
- A free place in a batch may be filled with an issue of another phase when its *Needs* are merged and the areas differ.
- Independent review by a separate Opus agent: #264, #267, #271, #276 and #275 (foreign data or changes of the document).
- After each batch: merge, tests, a check in the running program, push and a release.

### Phase 16 – Everyday work
Most useful for the least work: everything builds on parts that are finished.

| Order | Issue | What | Approach | Plan first | Model | Batch | Needs | Status |
|-------|-------|------|----------|------------|-------|-------|-------|--------|
| 1 | #258 | Export tables to Excel (XLSX) and CSV | tables of the Word export, own small XLSX writer | no | Sonnet | P | – | done |
| 2 | #259 | Handwritten signature: drawn or from a picture | on top of the stamps | no | Sonnet | P | – | done |
| 3 | #260 | Print: several pages per sheet, booklet | pure layout of a sheet, several pages into one printed side | yes – order of the sheets | Sonnet | P | – | done |
| 4 | #261 | Comment tools: Polygon, Polyline, Cloud | new kinds of shapes | no | Sonnet | Q | – | open |
| 5 | #262 | Start page with recent and pinned files | replaces the empty view | no | Sonnet | Q | – | open |
| 6 | #263 | Print: poster over several sheets | the layout of #260 | no | Sonnet | Q | #260 | open |

### Phase 17 – Reading and the parts of a document
| Order | Issue | What | Approach | Plan first | Model | Batch | Needs | Status |
|-------|-------|------|----------|------------|-------|-------|-------|--------|
| 1 | #264 | Layers pane | optional content, for the view only | yes – how PDFium gets the state | Opus | R | – | open |
| 2 | #265 | Links: preview of the target | small picture of the target place | no | Sonnet | R | – | open |
| 3 | #266 | Read aloud | Windows.Media.SpeechSynthesis | yes – playing of the sound | Sonnet | R | – | open |
| 4 | #267 | Attachments pane | `/EmbeddedFiles` and attached comments | no | Sonnet | S | #264 | open |
| 5 | #268 | Automatic scrolling | time-based scroll of a view | no | Sonnet | S | – | open |

### Phase 18 – Precise work and codes
| Order | Issue | What | Approach | Plan first | Model | Batch | Needs | Status |
|-------|-------|------|----------|------------|-------|-------|-------|--------|
| 1 | #269 | Saved styles of tools | named settings for the tool bars | no | Sonnet | T | #261 | open |
| 2 | #270 | Rulers, guides and grid | drawn over the view, snapping | yes – snapping of all tools | Sonnet | T | – | open |
| 3 | #271 | QR and bar codes: read and insert | an existing crate behind a module of ours | yes – which crate | Sonnet | T | – | open |

### Phase 19 – Many files at once
| Order | Issue | What | Approach | Plan first | Model | Batch | Needs | Status |
|-------|-------|------|----------|------------|-------|-------|-------|--------|
| 1 | #272 | Batch processing of many files | existing operations put in a row | yes – form of the steps | Opus | U | – | open |
| 2 | #273 | Split scans by blank pages or codes | further ways in the Split window | no | Sonnet | U | #271 | open |

### Phase 20 – Changing text and archiving
The hardest part; the trial decides how much of the editing of text is possible.

| Order | Issue | What | Approach | Plan first | Model | Batch | Needs | Status |
|-------|-------|------|----------|------------|-------|-------|-------|--------|
| 1 | #274 | Trial: change existing text | measure on real files before the design | yes – the whole issue | Opus | V | – | open |
| 2 | #275 | Save as PDF/A | a new converted copy, PDF/A-2b first | yes – scope | Opus | V | – | open |
| 3 | #276 | Edit existing text | by the result of #274 | yes – from the trial | Opus | W | #274 | open |

## Phase 15 – Linux and macOS
Created by the owner (2026-12-24): the program shall run on Linux and macOS and offer there everything it offers on Windows. This replaces
*Windows first, Linux must build*. #129 came from phase 13, #22 from *Later / ideas*; the others were found by going through the code
for parts that exist on Windows only. Not in a batch yet; the order below is a proposal.

| Order | Issue | What | Approach | Advisor | Needs | Status |
|-------|-------|------|----------|---------|-------|--------|
| 1 | #216 | macOS: build, tests and CI | PDFium for every system pinned by hash; CI job on macOS; the tests with PDFium also on Linux | yes – PDFium builds | first, everything on macOS needs it | open |
| 2 | #129 | Linux: release archive with `libpdfium.so` | Linux job in the release workflow; what is missing is disabled with a hint | no | after the PDFium part of #216 | open |
| 3 | #217 | Network access and the check for updates | one HTTPS client behind `http.rs`, proxy and certificates of the system | yes – which library | – | open |
| 4 | #222 | Behaviour with the system: signing out, screen, motion, memory, reports | system calls behind the existing modules | yes – base of an edited file | – | open |
| 5 | #221 | Work with files: clipboard, trash, default app, Open With, e-mail | freedesktop.org / D-Bus / portal; `NSWorkspace`, `NSPasteboard` | no | – | open |
| 6 | #218 | Linux: packages and updating | AppImage first, then `.deb` / Flatpak | yes – formats | #129, #217 | open |
| 7 | #223 | Printing | CUPS on both systems, a PDF of the chosen sheets | yes – how much without a driver window | – | open |
| 8 | #22 | OCR: Tesseract engine | second `OcrEngine`, a process of its own; on macOS compare with the Vision framework | yes – distribution | – | open |
| 9 | #224 | Checking signatures | CMS and certificate chains without crypt32, the same rules | **yes – security**, independent review | – | open |
| 10 | #225 | Signing documents | Keychain; `.p12` files and PKCS#11 on Linux | **yes – security**, independent review | #224 | open |
| 11 | #226 | Scanning | SANE and ImageCaptureCore, or eSCL for both | yes – which way | a scanner to test | open |
| 12 | #227 | Tool windows for screen readers | accesskit for further windows (AT-SPI, NSAccessibility) | no | – | open |
| 13 | #220 | macOS: keyboard, menu bar, opening files from the Finder | menu from the command registry; open event of the system | yes – what winit offers | #216 | open |
| 14 | #219 | macOS: application bundle, signing and updating | `.app` in a `.dmg`, ad-hoc signature, no notarisation | no | #216, #217 | open |

- Decided by the owner (2026-12-24): no Mac is at hand, Apple silicon only, no paid Apple membership (the user allows the program by hand
  at the first start).
- Proposed by Claude: Linux first; macOS is built and tested in CI only and offered as a preview until somebody has tried it.
  Linux systems (x86-64): Ubuntu LTS is the main one, Linux Mint and Fedora are checked too, Debian and KDE without a promise.
- Windows only by their nature, so not here: #128 (setup) and #214 (winget).

## Small follow-ups (outside the phases)
Done next to the large issues of the phases, where they do not touch the same files.
A finished row moves to `docs/roadmap-done.md` once a release ships it, with the version.

| Issue | What | Status |
|-------|------|--------|

## Later / ideas
Issues put aside:

| Issue | What | Approach | Advisor | Status |
|-------|------|----------|---------|--------|
| #82 | Scan: document feeder (ADF) and duplex (from phase 11) | needs a scanner with a feeder to check | no | later → open when a scanner is available |

Ideas without an issue yet:

- Accessibility: document language, tag check, reading order; accessibility of the program itself.
- PDF/UA conversion and checks (PDF/A is #275), JavaScript in forms (a script engine is not planned, #78 covers the common cases).
- Mobile builds, cloud services, collaboration.

## To discuss with the advisor (before the first code of each)
1. **Phase 15 (Linux and macOS):** the choices in the *Advisor* column; first the libraries for network (#217) and signatures (#224).
