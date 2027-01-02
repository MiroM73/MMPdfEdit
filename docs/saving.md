# Saving

[← Back to README](../README.md)

| Command | What it does |
|---------|--------------|
| Home → **Save** (Ctrl+S) | writes the changes into the opened file; available while there is something to save |
| Home → **Save As…** (Ctrl+Shift+S) | writes the document under another name; the tab goes on with the new file. A document without changes is copied as it is |

The Save icon on the Home tab and in the quick access toolbar is a **split button**: a click on the icon saves at once,
the small arrow next to it opens a menu with *Save* and *Save As…*. Without unsaved changes the icon and *Save* are
disabled and *Save As…* stays available.

A document with unsaved changes has a `*` before its name, on its tab and in the window title. Undoing every
change since the last save removes it.

Closing such a tab (×, middle click, Ctrl+W), closing the window (also Home → Exit) or restarting after an
update asks first: **Save**, **Don't Save** or **Cancel**, one document after another.

## What Save does

- The changes are **appended** to the file as it was opened. The original bytes stay as they are, so an
  existing signature still covers what was signed.
- For the same reason **deleted or replaced text of other programs, and everything the file held before it was
  opened, can still be recovered**. Saving does not remove secrets: use **Home → Cleaned Copy…** (below).
- The new file is written next to the old one first and only then takes its place. When saving fails, the old
  file stays as it was and the document stays unsaved; the status bar says why.
- While a **large document (16 MB and more) has changes**, or had some since it was opened, the program reads its file
  from the disk instead of keeping it in memory. Until the tab is closed, other programs cannot write into that file
  (they can read, rename, replace or delete it). Files on network and removable drives are kept in memory instead.

## Cleaned copy

**Home → Cleaned Copy…** writes the document as it is now to a **new file** that holds only what the pages
shown reach: deleted pages, deleted or replaced comments and typed text, older revisions of the file and
everything nothing refers to any more are not in its bytes (not even inside compressed streams). The open
document is not changed and stays as it was (a document with unsaved changes is copied with them).

- A reference to a deleted page (a bookmark, a link, a form field of that page) is cut out, the rest of the
  bookmark stays; a reply to a deleted comment loses its parent.
- An **encrypted** file stays encrypted with the same passwords and permissions (written as a plain table:
  no object streams). A file that needs a password is copied while it is open.
- A file whose metadata declares **PDF/A-1** is written with a plain cross-reference table too, because that
  standard allows neither cross-reference nor object streams. This holds for every program function that writes
  the whole file again (Extract Pages, Split, Sanitize, Redaction, Optimise). It does not make the program a
  PDF/A converter: text added by another function (for example a recognised text layer) is not checked against the
  standard.
- **Signatures** cannot survive: the copy is written again, so the signed bytes are gone. The copy is made
  first and, when the file has signatures, the program **asks before it writes anything** (how many would be
  invalid); *No* leaves nothing behind. The original file is not touched either way.
- In a **tagged PDF** a structure element whose page is gone and that has no content or child element left on a
  kept page is removed with its own text (`/ActualText`, `/Alt`, `/E`, `/T`); an element that still describes
  something on a kept page stays with its text.
- The copy needs memory for the document about three times (the file, its objects, the copy): a very large
  scan takes a moment and is made on a thread of its own.
- A damaged file (its table had to be rebuilt) is refused: what was left behind cannot be told apart.
- The copy may not go over a file that is open in the program, nor over the document's own file.

## Passwords and permissions

**Protect → Security Properties…** writes the document as it is now (unsaved changes included) to a **new file**
with other security; the open document is not changed and **Save** does not do this (an appended update would leave
the old revisions readable with the old password, so the file is written again, like a cleaned copy: the signatures
of the file would be invalid and the program asks first). The file may not be a file that is open in the program.

- **Protect with passwords and permissions**: a *password to open* (empty: the file opens without one), a
  *permissions password* and the list of what readers may do (print, print in high quality, copy, change the content,
  comments, fill in forms, insert / rotate / delete pages). Every password is typed twice. The file is always
  **AES-256** (PDF 2.0, revision 6) with a random key; older RC4 / AES-128 files are converted. Passwords with
  diacritics work.
- A file that **forbids something** needs a permissions password of its own (an empty one would be taken by every
  reader as the owner's). A file that has only a password to open takes it as the permissions password too.
- **Remove all security**: no passwords, no restrictions.
- **A file that is protected already** can be changed only with its **permissions (owner) password**, typed into the
  first field; the password that opens the file is not enough, also for a file that opens without a password (only
  restrictions): its owner password is still asked for. The window opens again with a message when it was wrong.
- The permissions are honoured by the readers that respect them. This program respects annotations, form filling and
  page operations, **printing** (File → Print and `--print` are refused) and **copying text and pictures** (Ctrl+C,
  Export Images, `--convert png|jpg|txt`) when it opens such a file; a document opened with its owner password is
  not restricted. Searching stays allowed, "print in high quality" is not told apart from "print", and the OCR
  (Convert → OCR…) and the searchable copy are not blocked. A password to open is what really keeps others out.
- **Entering the owner password of an open document** (#172): Protect → *Enter Owner Password…*, also in Document
  Properties. Everything the document forbids is allowed until it is closed; unsaved changes, undo and the view stay. The
  saved file keeps its passwords and restrictions. The password is kept only in memory.
- Nothing is stored: the passwords live in the window and in the thread that writes the file and are wiped when the
  window is closed or the copy starts.

## When Save is refused

- another program changed the file since it was opened or saved here,
- the file is read-only, held open by another program, its drive or share is gone, or the disk is full.

Use **Save As** then. A file that is open in another tab cannot be chosen.

## Recovery after a crash or a shutdown

A few seconds after you change a document (at the latest after 30 seconds of continuous work) the program writes a
**recovery copy** of the unsaved changes into its settings folder (`%APPDATA%\MMPdfEdit\recovery`). It holds only
what is not in the file yet: the comments and the page operations (rotated, moved, deleted, inserted and blank
pages, including the pages taken from another PDF), not the whole document. The copy is removed when you save,
choose *Don't Save*, close the tab, or undo everything; the program also removes its own copies when it ends
normally.

When the program starts and finds copies a previous run left behind (a crash, a killed process, a power failure,
Windows ending the session), the window **Recover unsaved changes** lists the documents; **Recover** opens them
in tabs of their own files, marked `*`, so **Save** keeps the changes. **Discard** deletes the copies, **Later**
keeps them for the next start.

- **The copy contains content of your documents** (the text you typed, inserted pages). It is not encrypted;
  a file that needs a password stays encrypted in it, but the settings folder is readable by your Windows account.
  Turn it off in **Preferences → Documents → Unsaved changes** (the existing copies are removed then).
- A document can only be recovered while its file is **exactly as it was** (size and time): when another program
  changed or removed it, the list says so and the changes cannot be recovered.
- The undo history is not recovered (what was done can only be undone by hand). A text box that was still being typed
  and not yet finished is not in the copy.
- When **Windows ends the session** (shutdown, logoff) while a copy is out of date, the program answers Windows
  at once, writes the copies without the delay and asks Windows to wait for it ("MM PdfEdit is saving unsaved
  changes", at most 10 seconds). The question "Save the changes?" is not shown then; the next start offers the
  recovery.
- A file that needs a password asks for it again when it is recovered (the password is never stored).

## Share tab (issue #118)

- **Send by E-mail…** opens a new message of the default mail program (Windows: Simple MAPI, e.g. classic
  Outlook or Thunderbird; Linux: `xdg-email`) with the document attached and its file name as the
  subject. When the document has unsaved changes it asks first: *Yes* attaches a copy with the changes
  (written to `%TEMP%\MMPdfEdit\mail\…`; such copies are deleted at the next start once they are a day
  old), *No* the file as it was last saved. Closing the message without sending shows a short note.
  The message opens in the mail program registered for Simple MAPI (e.g. classic Outlook, also when
  another mail app is used every day). If no message window opens, the default mail program may not
  support Simple MAPI: set one that does.
- **Copy File** puts the file on the clipboard (paste it into a folder in Explorer or into a mail). Disabled while the
  document has unsaved changes (#160): save first.
- **Open in Default Program** / **Open With…** open the saved file in another program.
- **Show in Folder** opens Explorer with the file selected.
