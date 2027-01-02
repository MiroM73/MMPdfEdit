# Privacy: what leaves your computer

[← Back to README](../README.md)

**Your documents stay on your computer.** MM PdfEdit has no account, no advertising, no usage statistics and no automatic
crash reports, and it uploads no documents. It was written by an AI, but it contains none and contacts none.

This program will not transfer any information to other networked systems unless specifically requested by the user or the
person installing or operating it, with one exception that you can turn off: **the check for a new version at start**.

This page describes the program for Windows, as of version 0.17.2.

## When the program connects to the internet

| When | Where | What is sent | How to avoid it |
|---|---|---|---|
| Check for a new version: at every start (default), once a day, or with *Help → Check for Updates* | `api.github.com` | a plain request for the list of releases, with the name and version of the program | *Preferences → General → Updates → Check for a new version: never* |
| Update, only after you click *Download and install* | `github.com` and the download servers of GitHub | a request for the files of the release | do not click it |
| Signing **with a time stamp**, only when you tick it and enter a server ([details](signatures.md#signing-with-a-time-stamp)) | the server you entered | a SHA-256 digest of the signature, a random number, the name and version of the program; nothing of the document | leave the time stamp unticked (default) |

As with every connection, the server also sees your IP address. GitHub handles it according to the
[GitHub Privacy Statement](https://docs.github.com/en/site-policy/privacy-policies/github-general-privacy-statement).
The proxy settings of Windows are used.

Without the internet: opening, editing, searching, printing, converting and comparing documents, text recognition (OCR; it
is done by Windows on your computer) and **checking signatures** (it uses only what the file and Windows already have, so
revoked certificates may stay unnoticed; the window says so).

## What you hand to other programs

These things happen only after your click, and the other program then follows its own rules:

- **Web links and e-mail addresses** in a document open in your browser or mail program. The program asks first and shows
  the address; *Preferences → Documents → Links* can change that to *Open without asking* or *Never open*.
- **Links to other files**: only PDF files are opened, and the program asks before it leaves the folder of the document.
- **Send by E-mail**, **Open With…**, opening an attached file, printing, and the links in *About* and *Updates*.
- **Report a Problem** only prepares a text. You read it and paste it into GitHub yourself, where it is public.
- **Signing** uses the certificates in Windows. The software of a smart card or of a certificate in the cloud may connect
  to its provider.

Files on a network drive are read over your network. For recent files the program may also look whether they still exist.

A program that is already running takes over files opened from Explorer through a connection inside the computer (`127.0.0.1`).
Other computers cannot reach it. A firewall may show it.

## What is stored on your computer

In the settings folder `%APPDATA%\MMPdfEdit`, or `data\` next to the program in a [portable copy](settings.md):

| What | Contains | How to limit or delete it |
|---|---|---|
| `config.json` | settings, the paths of recent files, the last folders used, the author of comments and the signing details if you entered them | *Preferences → Documents → Clear the list of recent files*; number of remembered files 0 |
| `session.json` | the paths of the open documents, page and zoom | close the documents; *Restore the last session* only decides whether they are opened again |
| `places.json` | the paths of up to 200 documents with the last positions and zoom | is emptied with the list of recent files |
| `recovery\` | **content of your documents**: changes not saved yet, not encrypted | removed after saving, copies left by a crash after 30 days; *Preferences → Documents → Unsaved changes* turns it off ([details](saving.md#recovery-after-a-crash-or-a-shutdown)) |
| `log\` | start, versions, errors, sizes of documents; no texts and no folders, file names only when you allow it ([details](diagnostics.md)) | delete the folder |
| `stamps\` | pictures you added as stamps | delete them |
| `handwriting\` | **your handwritten signatures** (pictures, not encrypted), named as you called them. Not part of *Export settings*; neither names nor paths are written to the log or `config.json` | *Comment → Handwritten Signature… → Delete*, or delete the folder |

In `%TEMP%\MMPdfEdit`:

- `mail\`: copies of documents with unsaved changes sent by e-mail; removed at a start of the program after a day,
- `signed\`: a signed version opened from the *Signatures* window; removed when it is closed,
- `attachments\`: attached files you opened from a document. After 30 days a start of the program removes those that were
  **not changed**. One you changed and saved in the other program stays until you delete it, because it is the only copy with
  your changes. (Version 0.17.2 and older remove none, and copies made by them stay too.)

**Passwords are never stored.** Names in your documents: a comment carries an author only when you entered one in the
preferences, a signature carries the name in your certificate.

## Removing everything

Close the program, uninstall it and answer *Yes* to the question about the settings ([uninstalling](installing.md#uninstalling)),
or delete the two folders above. A portable copy: delete its folder and `%TEMP%\MMPdfEdit`.

## How this was checked

On 2026-12-29 the source code was searched for every use of the network, and the connections of the released version 0.17.2
were watched: with the check at start it contacted only GitHub; with the check turned off, also with signed documents
open, it contacted nothing. The checks of signatures and time stamps were watched in the tests: no connection.
You can see for yourself in *Resource Monitor → Network*. All code that connects to the internet is in
[`src/http.rs`](../src/http.rs).
