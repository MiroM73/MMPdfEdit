# Save and Save As with incremental update

Save writes standard annotations as an incremental update (fast, keeps signatures); Save As makes a
copy; unsaved-changes prompt on close; title shows modified state.

## Implementation plan

Builds on #12 (`docs/issues/11-typewriter.md`, *The write path*): the edit session on the worker holds the
base bytes and the tail; the file to write is *base + tail*. #12 already writes a copy to a new path. The
PDFium save API is not used.

### Steps

1. **Dirty state** = the annotation model differs from the saved one (so undoing everything is clean again,
   and undoing after a save is dirty). The worker reports it with every edit; mark the tab and the window
   title with `*`. Command *Save* (Ctrl+S, enabled when dirty), *Save As* (Ctrl+Shift+S).
2. **Writing the file** (pure part in its own module, tested), on the worker:
   - compare the file stamp (length, time) with the one of the base: changed by another program -> do not
     write, offer Save As;
   - write a temporary file in the same folder, flush it to disk, then replace the target. On Windows use
     `ReplaceFileW` (keeps ACL, attributes, alternate streams; declare it directly, `// SAFETY:`), elsewhere
     `rename`;
   - any failure (read-only, locked by another program, share gone, disk full): the old file stays, the
     temporary file is removed, the document stays dirty, the message offers Save As.
   An edited document is read by PDFium from memory, so our own handle does not block the replace.
3. **After a save** the written bytes are the new base: new edit session, the annotation keys keep pointing
   to their (now existing) objects, the undo history stays, the stamp of #26 is updated.
4. **Save As** over a file that is open in another tab is refused. Afterwards the tab has the new path:
   title, recent files, session, and **both keys of the tab** (`DocTab::lexical` and `DocTab::canonical`,
   #57 – they are derived from `path` and are not refreshed by themselves; `canonical` may be computed on the
   UI thread right after the write, the target folder has just answered). "Open in another tab" is decided
   with `DocTab::matches`, never with a new `path_key` of every tab. A document without changes is copied as
   it is.
5. **Unsaved-changes prompt** (Save / Discard / Cancel), built as a tool window (`native_window.rs`):
   - closing a tab (x, middle click, Ctrl+W);
   - closing the window and *Exit*: cancel the viewport close request, ask for every dirty document, close
     after the saves are **answered** (a save must not be overtaken by `Close`);
   - the updater, which closes the window by itself after installing (`app/dialogs/update.rs`): ask first;
   - *Open again* and anything else that drops a `DocView`.
6. **Documentation:** what Save does (appends, so the file grows and old text stays in it), what is not
   covered: unsaved changes are lost after a crash or when Windows ends the session – create an issue for
   recovery.

### Traps

- **Unreachable files (#58):** checking the stamp, writing the temporary file, flushing and replacing the
  target need no PDFium. Do them on their own thread, never on the worker: on a share that stopped answering
  each call waits ~20 s and the worker would stop the tiles of every tab (the bug #58 fixed for opening).
  The worker only hands over *base + tail* (or the thread already has the bytes) and takes the answer; a
  save stays "pending" in the UI until it is answered (step 5 waits for it before closing).
- The old file is still opened by PDFium (`load_pdf_from_file`) for a document without edits; an edited
  document is read from memory. *Save As* of an unchanged document copies the file and needs no replace of
  the open one.

### Checks

- Tests: replace keeps the old file on failure; stamp mismatch refuses; save, edit, save gives two updates
  and the first saved file is a prefix of the second; undo across a save; encrypted file stays encrypted
  with the same password.
- In the program: every close path with a dirty document, a read-only file, a file changed meanwhile, a
  file held open by another program.
- **Owner check:** a signed file still validates its signature in PDF-XChange after adding text and saving.
- Then release v0.2.0 (the owner runs `scripts\release.ps1`; write the release notes).

*Advisor checkpoints:* before step 2 (`unsafe`, replacing the user's file) and before the final commit.

### Result (2026-12-08)

Steps 1-6 are implemented. One change of the plan: step 3 (the saved bytes become the new base) was dropped –
the session keeps the first read file and every save writes it with one update of all changes (see
`docs/architecture.md` → Saving). The signature check passed (2026-12-08). The restart after a real update was not
run with unsaved changes (it needs a release newer than v0.2.0).

