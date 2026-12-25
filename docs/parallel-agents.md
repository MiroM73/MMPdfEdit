# Parallel agents

How issues are solved by several Claude agents at the same time, how the usage limits stop them and
when a release is made. Agreed with the owner on 2026-12-17 after a pilot (#133 and #138).

[← Back to README](../README.md)

## Roles

- **Coordinator:** the main Claude Code session, model **Opus** (the newest version). It picks the
  issues, writes the briefs, starts the workers, reviews and merges their work, verifies the UI,
  writes the documentation, pushes and makes the releases. It is the only one that launches the
  program, touches `%APPDATA%\MMPdfEdit` or edits `docs/history.md`, `docs/architecture.md`, `README.md`.
- **Workers:** subagents started with the `Agent` tool, `model: sonnet` (the newest version) and
  `isolation: worktree` (own git worktree and branch under `.claude/worktrees/`, ignored by git).
  Each one implements one issue, runs fmt / clippy / tests and makes one commit ending with
  `Closes #N`. No push, no GUI.
- **Advisor: off.** The coordinator is Opus itself, so an Opus advisor would only repeat its own
  view (`/advisor off`; rules in `CLAUDE.md` → Advisor and independent review).
- **Independent reviewer:** for risky issues (redaction, signatures, process model, larger `unsafe`
  parts) a fresh `Agent` with `model: opus`, started after the worker finished. It gets the issue, the
  acceptance criteria and the commit, not the plan's reasoning, looks for faults and changes nothing.

## Starting a run

The owner says for example: *"Spusti paralelných agentov podľa docs/parallel-agents.md na fázu 9"*
(or on a list of issues). The coordinator then:

1. Reads `.claude/usage.json` (see *Usage limits*). The weekly limit is off at the moment; when it is on and reached → does not start.
2. Lists the open issues of the phase (`docs/roadmap.md`, `gh issue list`) and the drafts in
   `docs/issues/`.
3. Puts them into **batches of at most 3** issues that do not touch the same files. Typical
   collisions: `src/commands/` + `src/app/ribbon.rs` (ribbon), `src/app/mod.rs`, the worker protocol
   (`src/pdf/service*.rs`), `Cargo.toml` (two new dependencies). `lang/*.lang` is fine in parallel
   (the coordinator resolves the appended keys).
4. Issues marked *advisor: yes* in `docs/roadmap.md`, with `unsafe` / COM code or a worker-protocol change:
   the coordinator writes the plan itself first (reading the code it touches), asks the owner about
   fundamental choices and puts the plan into the brief; if the issue is too risky
   for Sonnet, the worker gets `model: opus` or the coordinator does it alone, serially.
5. Shows the owner nothing more and starts the batch (the owner already said go).

## Worker brief (template)

Every brief is complete on its own (the worker starts cold):

- Issue number, title and the full text of the issue (and the draft / plan if there is one), the
  files and functions where the change belongs, traps the coordinator found.
- Rules: read `CLAUDE.md`; copy `D:\Rust\MMPdfEdit\target\spike\pdfium.dll` into the worktree's
  `target\spike\` first (tests look next to the test exe in `target\debug\deps`, in the cwd and in
  `target\spike`; without it the PDFium tests are silently skipped); do not launch the GUI or
  touch `%APPDATA%\MMPdfEdit`; use only test files of the repository or generated ones and never search the disk
  or the user profile (a linked phone shows up there as `CrossDevice`); do not edit README / `docs/history.md` / `docs/architecture.md`;
  `cargo check -q --message-format=short` while iterating, at the end `cargo fmt`,
  `cargo clippy -q --all-targets --locked -- -D warnings`, `cargo test -q`; one commit, message
  written to a file and `git commit -F`, ending with `Closes #N` and
  `Co-Authored-By: Claude Sonnet <version> <noreply@anthropic.com>` (the version that did the work); no push; on a design question the
  brief does not answer, stop and report instead of guessing.
- Report: branch and commit, files changed, what the tests cover, results, what the coordinator
  should check in the running UI, doubts.
- A security problem the worker comes across goes only into its report to the main session, never into an issue, commit or
  document (`CLAUDE.md` → *Security problems stay private*).
- A test that fails only under load (e.g. #154) is rerun alone; it is not "fixed" by the worker.

## Merging a batch

1. Review each diff (`git diff <base> <branch>`). Small, non-UI issues: a short read of the diff.
   Bigger ones: a careful review; findings go back to the worker (`SendMessage`) or are fixed by the
   coordinator.
   The worktrees branch off **`origin/master`**, not the local `master`: review with
   `git show <commit>` (or `git diff <merge-base> <branch>`), a diff against `master` shows unpushed
   commits as reverted. Push before a run when possible.
2. `git cherry-pick` the commits onto `master` (linear history), then once for the whole batch:
   `cargo fmt --check`, clippy, `cargo test -q`.
3. **UI verification once per batch**, not per issue: one build, one backup of
   `%APPDATA%\MMPdfEdit\config.json` / `session.json`, all UI changes of the batch checked in the
   running program (UI Automation, screenshots, see the memory note on verifying the UI), then restore.
4. Documentation of the batch in one commit (history lines, `docs/architecture.md`, feature docs);
   `Refs #N`.
5. `git worktree remove` and `git branch -D` for every worker (each worktree has its own `target\`
   of several GB).
6. Independent review of the risky issues done and its findings fixed, then `git push origin master` – the `Closes #N` lines close the issues.

## Usage limits

- `scripts/claude/statusline.ps1` (the status line of this project) shows
  `model · ctx % · 5h % · week %` and writes the rate limits Claude Code passes to it
  (`rate_limits.five_hour` / `seven_day`) to `.claude/usage.json` (ignored by git).
- `scripts/claude/agent-gate.ps1` is a `PreToolUse` hook on `Agent` (`.claude/settings.json`). It
  refuses a new agent when
  - the **weekly** usage is **≥ 70 %** (**off since 2026-12-20**, the owner bought extra usage credit;
    `$WeeklyStop = 70` switches it on again): the run ends – running workers finish, the batch is merged,
    verified, pushed (and released if a phase is complete), the coordinator reports and stops;
  - the **5-hour window** is **≥ 90 %**: the coordinator waits for the reset (time in the message,
    `ScheduleWakeup` until then) and goes on.
- The coordinator also reads `.claude/usage.json` before each batch, so it does not plan a batch it
  cannot start. Workers that are already running are not stopped; a run can end a few percent above
  the limit.
- The thresholds are `$WeeklyStop` and `$WindowWait` at the top of `agent-gate.ps1`.

## Releases

Claude pushes and releases on its own (decided by the owner on 2026-12-17):

- **A phase is finished** (all its issues closed or moved): `0.<minor+1>.0`, e.g. v0.12.1 → v0.13.0.
  The phase heading in `docs/roadmap.md` gets *(done, released in v0.13.0)* and its section moves to
  `docs/roadmap-done.md`.
- **Issues closed outside a phase** (bugs, follow-ups): `0.<minor>.<patch+1>`, e.g. v0.13.0 → v0.13.1;
  made at the end of a run when such issues were merged and no phase release follows.
- `scripts\release.ps1 <version> -Publish -Yes`, then the release notes (`## What's new`,
  `## What's changed`, `## What's fixed`, `## Removed`, `**Full Changelog**`) with
  `gh release edit v<version> --notes-file <file>`, and a history line *release vX.Y.Z*.
- Never force-push or rewrite published history; ask when a release script fails in a way that needs
  more than a rerun.

## Saving tokens

- The coordinator's own work costs most (pilot: Opus $3.40, both Sonnet workers $0.59). So: UI
  verification once per batch; short diff reviews for small non-UI issues; deep reviews and the
  independent reviewer only for the hard ones; no re-reading of large files (grep the function, read its range).
- Context of the coordinator: start a **fresh session (`/clear`) after each phase or release**, not
  in the middle of a batch. This file, `CLAUDE.md` and the memory carry everything needed to go on.

## Pilot (2026-12-17)

Two Sonnet workers, #133 (large JPEG stamps) and #138 (About window): 15:44 start → 15:58 merged;
workers 9.7 and 7 min, ~65k and ~69k tokens; weekly usage 10 % → 11 %, the 5-hour window 3 % → 10 %;
session cost $0.98 → $4.00 (Opus $3.40, Sonnet $0.59). Both workers' code was merged unchanged; the
coordinator added a PDFium render test for #133. Findings: two parallel `cargo test` runs made a timing
test fail (#154); the status line overwrites `.claude/usage.json` within seconds, so a test of the
hook must change the thresholds, not the file.
