# Saving

[← Back to README](../README.md)

> New and not part of a release yet.

| Command | What it does |
|---------|--------------|
| Home → **Save** (Ctrl+S) | writes the changes into the opened file; available while there is something to save |
| Home → **Save As…** (Ctrl+Shift+S) | writes the document under another name; the tab goes on with the new file. A document without changes is copied as it is |

A document with unsaved changes has a `*` before its name, on its tab and in the window title. Undoing every
change since the last save removes it.

Closing such a tab (×, middle click, Ctrl+W), closing the window (also Home → Exit) or restarting after an
update asks first: **Save**, **Don't Save** or **Cancel**, one document after another.

## What Save does

- The changes are **appended** to the file as it was opened. The original bytes stay as they are, so an
  existing signature still covers what was signed.
- For the same reason **deleted or replaced text of other programs, and everything the file held before it was
  opened, can still be recovered**. Saving does not remove secrets (a cleaned copy is planned, issue #60).
- The new file is written next to the old one first and only then takes its place. When saving fails, the old
  file stays as it was and the document stays unsaved; the status bar says why.

## When Save is refused

- another program changed the file since it was opened or saved here,
- the file is read-only, held open by another program, its drive or share is gone, or the disk is full.

Use **Save As** then. A file that is open in another tab cannot be chosen.

## What is not covered

Unsaved changes are lost when the program crashes or is killed, and when Windows ends the session (shutdown,
logoff) without waiting for an answer (issue #62).
