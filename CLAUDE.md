# MM PdfEdit – project memory for Claude

## Working with the owner
- The owner (Miroslav, GitHub `MiroM73`) talks to Claude in **Slovak, informal "ty" form**. Answer in Slovak.
- Everything inside the repository is in **English**: code, comments, README, docs, commit messages,
  GitHub issues (with detailed descriptions) – except the translations in `lang/`.
- After every finished change: run the tests, verify the behaviour (in the running program when it
  is UI), update the documentation (`README.md` is a short overview; feature details go into the
  documents in `docs/` it links, internals into `docs/architecture.md`, a line per issue / release
  into `docs/history.md`), and make a commit with a **detailed English commit message**
  (what changed, why, how it was verified).
- **Close issues from the commit:** the commit message of a change that finishes an issue ends with a
  line `Closes #N` (one per issue: `Closes #12`, `Closes #13`) – GitHub then closes the issue by itself
  when the commit reaches `master` (after the owner's push). `(#N)` in the subject line is only a
  link and does **not** close anything. Use `Refs #N` for a commit that only partly solves an issue.
  Never close issues by hand with `gh issue close` for work that is committed.
- When Claude runs into something broken, a performance problem or an improvement idea while
  working on the project, it creates a new GitHub issue for it. **Not for a security problem** – see
  *Security problems stay private*.
- The **first block of the README** states that everything (code, logic, architecture, UI design,
  translations, tests, scripts, docs) was created by Claude (Claude Sonnet and Claude Opus,
  Anthropic) and the owner only specified requirements. Keep it at the top when editing the README.
- **Models:** always use the newest versions of Sonnet and Opus, and do not write their version into the README, the
  About window or the docs (owner's decision, 2026-12-24). Only the `Co-Authored-By` line of a commit names the version used.
- License: **the Unlicense** (public domain, `LICENSE`, `license = "Unlicense"` in Cargo.toml).
  `LICENSE` is also shipped in the release archive.
- This file (`CLAUDE.md`) and `docs/` are committed in the repository.
- **Pushing and releases are allowed** (owner's decision, 2026-12-17): push `master` after a verified,
  committed batch; release when a phase is finished (`0.<minor+1>.0`) or when issues outside a phase
  were closed (`0.<minor>.<patch+1>`) – details in `docs/parallel-agents.md` → Releases. Never
  force-push or rewrite published history without asking.

## Security problems stay private
Owner's decision, 2026-12-26. The repositories are public, so until a security problem is solved nothing about it goes
into GitHub issues, commits that are pushed, docs, release notes or any other public place. It holds for the program
itself and for everything it uses (crates, bundled libraries, tools, services). A security problem is anything a
prepared file or input can misuse: a crash, running out of memory or time, a way around a protection, signature or
password, a leak of data, running foreign code. **When in doubt, treat it as one** and ask the owner.
- **Notes** (description, reproduction, attack files, plan) go only into `.security/` in the main checkout. The folder is in
  `.gitignore`; never add it with `git add -f`. Tell the owner about the problem in the conversation.
- **The problem is in something external:** check first that the vendor's newest version and main branch still have it and that
  it is not reported yet. Then report it to the vendor **privately** (GitHub: *Security → Report a vulnerability*,
  otherwise the contact in its `SECURITY.md`), never as a public issue or pull request. Claude prepares the text and sends it
  only after the owner approved it. Publish nothing about it before the vendor released a fix or published it.
- **The problem is only ours:** it stays local until it is fixed. Work on a local branch that is not pushed; push the fix only
  together with its release.
- **A fix or workaround of ours while the vendor has none yet** gives the problem away too (code, tests, commit message):
  ask the owner before pushing it. The commit and the release notes then say neutrally what changed ("stricter checks of damaged
  files"), without the way to misuse it, and the attack tests stay in `.security/` until then.
- **After the fix is released** (and the vendor's one is public) the details may go into `docs/history.md`, the tests and the
  release notes.
- Workers and reviewers get this section in their brief: they report a security problem only to the main session.

## Parallel agents
- Issues are solved by Sonnet workers in git worktrees, coordinated, reviewed, merged, verified and
  released by the Opus main session; the 5-hour window (90 %) is enforced by a hook, the weekly
  limit (70 %) is switched off since 2026-12-20. The whole procedure, the worker brief and the release rules:
  **`docs/parallel-agents.md`** – read it before starting such a run.

## Naming
- All programs of the owner start with **MM**: display name with a space (**MM PdfEdit**),
  technical name without (`MMPdfEdit` repository and settings folder, `mmpdfedit` crate / exe).
  Avoid names that collide with existing projects or carry unwanted associations.

## What the application is
A PDF reader and editor modelled on **PDF-XChange Editor** (ribbon with Home / View / Comment /
Protect / Form / Organize / Convert / Share / Review / Accessibility / Bookmarks / Help tabs, document
tabs, left panes for Bookmarks / Thumbnails / Comments, status bar with page navigation and zoom).
Visual style: the MM family (RusTrace, MM PortLens). Main target is Windows; the code should keep
building on Linux, CI checks it. Linux and macOS with all features are phase 15 of `docs/roadmap.md`.

**Features are added step by step, so the application is modular from the start**: PDF engine behind a
trait, commands registered in one registry (the ribbon and menus are built from it), tools and side
panes as pluggable parts. Requirements and open decisions: `docs/requirements-questions.md`.

Siblings with the same structure and conventions: **RusTrace** (`MiroM73/Rustrace`, a CMTrace-style
log viewer) and **MM PortLens** (`MiroM73/MMPortLens`, a TCPView-style connection viewer). When a
feature exists there (i18n extras, column filters, auto refresh, table export, highlight rules,
updates, command line, splash, file association, …), take its code and adapt it instead of writing
it again – `docs/reuse.md` says where each feature lives.

- **`docs/architecture.md`** – how every part works inside. Read the section of a feature before
  changing it, and update it with the change.
- **`docs/history.md`** – what was done when (a line per issue / release), open ideas of the owner.
- **`docs/source-layout.md`** – the files of `src/` and the conventions of the code.

## Code layout
- `src/main.rs` – window start-up, renderer choice (OpenGL, wgpu fallback).
- `src/app/` – the whole UI (`App`), split by area: `mod.rs` holds the `App` struct, its helper
  types / consts, `App::new` and the frame loop; every other file is an `impl App` block for one
  area. Each submodule starts with `use crate::app::*;` (gets the parent's imports, private types
  and consts – child modules may use private items of their ancestors); methods used outside their
  own file are `pub(in crate::app) fn`; shared free helpers are `pub(in crate::app)` and glob-imported
  in `mod.rs`. A new window → `dialogs/<name>.rs` + `mod <name>;` in `dialogs/mod.rs`; keep files
  under ~800 lines.
- `src/config.rs` – `Config`, serde defaults / migration, atomic write.
- `src/i18n.rs` – `t!()`, language files; `lang/*.lang` – built-in translations (embedded with
  `include_str!`, shipped next to the exe).
- `src/icon.rs` – the icon drawn in code; `build.rs` embeds it and the version information into
  the exe (Windows, `winresource`).

## Conventions
- **Every user-visible string goes through `t!("key")`** (placeholders `t!("key", name = value)`).
  A new key must be added to **both** `lang/*.lang` (en, sk) files with the same placeholders –
  the test `i18n::tests::builtin_languages_are_complete` enforces this.
- Keep heavy work (file reading, network, export writing) off the UI thread.
- New settings: add to `Config` with a default (`#[serde(default)]` keeps old config files loading).
- Prefer pure, unit-tested functions in modules, thin UI code in `src/app/`.
- egui 0.37 API notes: `eframe::App::ui(&mut self, ui, frame)`, `on_exit(&mut self, gl)`,
  `egui::Panel::top/bottom(..).show(ui, ..)`, `egui::CentralPanel::default().show(ui, ..)`,
  `egui::MenuBar::new().ui(..)`, `ui.close()`, `egui::Id::unique(..)` (not `Id::new`).
- Win32 calls are declared directly (`unsafe extern "system"` + `#[link(name = "...")]`) with a
  `// SAFETY:` comment; no binding crate unless the project really needs one. **Exception in this
  project:** the `windows` crate is allowed for the COM / WinRT parts only (WIA scanning, Windows.Media.Ocr).
- **PDFium runs in a helper process per open document** (#27, `docs/architecture.md` → PDFium in helper
  processes) and is not thread-safe: only `LocalEngine` calls it, on one thread. A new engine function goes
  through `RawEngine`, `remote/wire.rs` (call + reply), `remote/server.rs` and `RemoteEngine`; edit sessions stay
  in the program (`Backend`). The UI sends jobs and never touches the library.
- Idle CPU matters: repaint only when something changes (`request_repaint_after`), never every frame.
- **Separately opened windows (tool windows, dialogs, lists, statistics …) are movable outside the
  main window by default** – every new window of this kind is built like MM PortLens'
  `src/app/native_window.rs` (`ToolWindow` / `ToolSpec`): an OS window (egui immediate viewport)
  when `Config::separate_windows` is on (default on, View → *Open windows separately*) and the
  backend supports it (`!ctx.embed_viewports()`), otherwise an `egui::Window` inside the main
  window. Keep position / size (and zoom) in a `ToolWindowState` in `Config`. Do **not** add a plain
  `egui::Window` that is stuck inside the main window. Reference: MM PortLens issue #42,
  `docs/architecture.md` → Zoomable tool windows; RusTrace issues of the same kind: see
  `docs/reuse.md`.

## Commands
- `cargo build --release` → `target\release\mmpdfedit.exe`; `cargo test`.
- `cargo fmt` + `cargo clippy --all-targets --locked -- -D warnings` – the code is rustfmt-clean and
  clippy-clean; CI (`.github/workflows/ci.yml`) fails otherwise and also runs clippy + tests on
  **Linux** – keep the non-Windows build working. Formatting-only commits go into `.git-blame-ignore-revs`.
- Do not leave test runs touching `%APPDATA%\MMPdfEdit\config.json`: back it up and restore it
  (or delete it if it did not exist before).
- `cargo` is in `%USERPROFILE%\.cargo\bin` – add it to PATH in shells started before the Rust installation.
- Releases: `scripts\release.ps1 <version> [-Publish] [-DryRun] [-NoWatch] [-Yes] [-SkipTests]`;
  Claude runs it with `-Publish -Yes` when a release is due (`docs/parallel-agents.md` → Releases).
  Details: `docs/releasing.md`.
- **Every release gets written release notes** on GitHub (the workflow only creates a draft with
  generated notes): `## What's new`, `## What's changed`, `## What's fixed`, `## Removed`
  ("Nothing." when empty), one item per issue with its number, user-facing (menu paths, short
  examples), then the `**Full Changelog**` compare link; source = `docs/history.md` and
  `git log v<prev>..v<new>`. Set them with `gh release edit v<ver> --notes-file <file>`.
- Line endings: `.gitattributes` forces LF for all text files (`* text=auto eol=lf`); write new
  files with LF.
- **Heredocs in the Bash tool break often**: a longer `python - <<'EOF' … EOF` (or `cat <<'EOF'`)
  with many quotes / triple quotes / backticks fails with `unexpected EOF while looking for
  matching '`. Do not retry the heredoc – write the script (or commit message) to a file in the
  scratchpad with the Write tool and run it (`python "<scratchpad>/x.py"`, `git commit -F
  "<scratchpad>/msg.txt"`). Short heredocs without quotes are fine.
- Windows PowerShell 5.1 drops double quotes inside native arguments (a `gh --jq '... "x" ...'`
  filter breaks): filter the JSON in PowerShell instead. Scripts must run under `pwsh` and 5.1.

## Patched libraries (never forget them when a version is raised)
- **`vendor/lopdf`** (0.48.0, #240): our patch keeps a small file from taking gigabytes of memory and ending the program. **For every new
  version of lopdf** follow *Upgrading lopdf* in `vendor/lopdf/PATCHES.md`: copy the new source, apply the patch again, look for new
  places that read object streams, run the whole suite. The version is pinned (`=0.48.0`) and the program does not compile without the patch.
- **`vendor/pdfium-render`** (0.9.7): changes in its `PATCHES.md`, the same applies.

## Before starting an issue
- Read its draft `docs/issues/NN-*.md` (file `NN` = issue `#NN+1`). When it has an
  **Implementation plan**, follow it step by step – it names traps in the existing code. Where it
  lists an advisor checkpoint, see *Advisor and independent review* below.

## Advisor and independent review
- **The main session runs on Opus → the advisor stays off** (owner's decision, 2026-12-18): it would be
  the same model advising itself. Opus writes the plan of a harder part (more than one module, worker
  protocol, `unsafe`, a design choice) itself before the code and asks the owner about the
  fundamental choices.
- **Risky changes** (redaction #108, signatures #109 / #110, process model, `unsafe` beyond a simple
  call) get a review of the finished code by a **separate Opus agent with a clean context**: it gets the
  issue, the diff and the acceptance criteria, not the reasoning behind the code. Where possible the
  result is also compared with another program (PDF-XChange Editor).
- **The main session runs on a weaker model (Sonnet) → the advisor (Opus) is on:** consult it before
  finalizing a plan that touches more than one module or any `unsafe` Win32 code, at every checkpoint
  a plan lists, when the same compile or test error appears a second time, and before the final
  commit of such a change.

## Working economically
- `docs/architecture.md` and `docs/history.md` grow large – never read them whole. Grep for the
  section heading and read that section. For the new `docs/history.md` line read only the place
  where it goes.
- Large sources (over ~800 lines): find the function with grep and read its range.
- When taking a feature from a sibling project, read only the files of that feature there (see the
  feature index in its `CLAUDE.md`), not the whole project.
- While iterating use `cargo check -q --message-format=short`. Run the full set once, when the
  change is finished: `cargo test -q`, `cargo fmt`,
  `cargo clippy -q --all-targets --locked -- -D warnings` (and the Linux clippy when platform code changed).
- When a test fails, rerun only that test (`cargo test -q <name>`) until it passes, then run the
  whole suite once.
