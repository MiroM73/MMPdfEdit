# Recover unsaved changes after a crash or when Windows ends the session

Found while implementing #14.

Unsaved changes live only in memory. #14 asks before a tab, the window or an update restart would lose them,
but nothing protects against a crash or a killed process, a power failure, or Windows ending the session
(shutdown, logoff: the program does not handle `WM_QUERYENDSESSION`, so the question may never be seen).

## Design

**What is kept.** The edit session always writes *base + one update with every change* (`EditSession::tail`, see
*Saving* in `docs/architecture.md`). So the whole state of an edited document - comments, and since #16 also
rotated, moved, deleted, inserted and blank pages - is `base` + `tail`, and the tail is the only part that is
not on disk already (usually a few hundred kB, more after pages were inserted from another file).

**Record** (`src/recovery.rs`, one file per document in `<settings folder>\recovery\`, named by a hash of the
path): a magic line, a JSON header (version, path, stamp of the file, `prefix_len`, process id, time) and the
bytes that follow the prefix. The file on disk is `base` only until the first save; after a save it is
`base + tail`, so in both cases **the first `prefix_len` bytes of the file on disk are a prefix of the session's
base**. A document that was recovered and not yet saved has a base that is *longer* than the file on disk (the
file + the old tail): the record keeps `base[prefix_len..] + tail`, so it can be recovered again and again.

**Restore.** `disk[..prefix_len] + appended` is the bytes of the document as it was. They go into a file
`recovery\opened\open-<pid>-<n>.pdf` that is opened as an ordinary document, while the **tab keeps the original
path**: Save writes the session base + the new tail over the original, with the usual stamp check against the file
that was recorded. A recovered document is unsaved until Save (`DocEdit::restored`), the history of Undo is not
recovered. This also avoids the trap in `install_session` (the PDFium document must have as many pages as the
session): both are made from the same bytes.

**When it is written.** `DocEdit::revision` counts the answers of the worker that changed the document. A few
seconds after the last one (`WRITE_DELAY`) and never while a save of that document is on its way, the UI asks for
a snapshot (the request Save uses; recovery and Save never ask at the same time), and a thread writes the record
(temporary file + rename). The record is removed when the document is saved, when Don't Save was chosen, when the
tab closes, and when Undo makes the document clean again.

**At start** a thread reads the headers and checks the stamp of the files; the window *Recover unsaved changes*
lists the documents (checkboxes, Recover / Discard / Later). A document whose file was changed or removed in
the meantime cannot be recovered (the base is gone) and is only listed as such. A record of a process that is still
alive (`single_instance` off) is not offered.

**Windows ends the session.** A subclass of the main window answers `WM_QUERYENDSESSION`: when something is
unsaved it creates a shutdown block reason (`ShutdownBlockReasonCreate`), wakes the UI loop, which writes the
records at once (no delay) and then destroys the block reason. `WM_ENDSESSION` with `FALSE` (shutdown cancelled)
clears the state. A text box that is still being typed (not yet in the worker) is not in any record.

**Settings.** `Config::recovery` (default on; Preferences → *Keep a recovery copy of unsaved changes*). Turning it
off removes the existing records. The documentation says the records hold document content.

## Implementation plan

1. `src/recovery.rs`, pure, takes its folder as a parameter: `Header`, `write`, `read`, `list`, `remove`,
   `bytes_of` (prefix + appended, checks the stamp), `pid_alive`. Unit tests (round trip, stamp with nanoseconds,
   broken / truncated files, changed file).
2. Test with real sessions (`edit_page_tests`-style): rotate, move, delete, insert from another file, blank page,
   comment; take the tail, restore, compare page state and annotations; also an encrypted file and a second
   round (restored, edited again, restored again).
3. `DocEdit::revision`, `DocEdit::restored`; `app/recovery.rs` (delayed writing, deleting, the offer);
   `dialogs/recovery.rs`; `DocTab::read_from` / `restored`.
4. Windows: window subclass in `src/endsession.rs`. **Advisor checkpoint before the `unsafe` code.**
5. Preferences, i18n (en, sk), `docs/saving.md`, `docs/architecture.md`, `docs/history.md`.
6. Verify in the program: edit, kill the process, start again, recover; send `WM_QUERYENDSESSION` / `WM_ENDSESSION`
   to the window from a script.

Closes the "What is not covered" section of `docs/saving.md`.
