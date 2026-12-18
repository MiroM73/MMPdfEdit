# Log file and reporting a problem

[← Back to README](../README.md)

The program keeps a small log (issue #126) in `%APPDATA%\MMPdfEdit\log` (`mmpdfedit.log` and one older file, about 1 MB
at most): start and end, versions, opened files (pages, size, time), errors and crashes.

- **Never in the log:** text or titles of documents, comments, search terms, passwords, folders, the user name.
  Documents are named `doc 1`, `doc 2`. *Preferences → Diagnostics → Write file names to the log* (off) adds the file
  name, never the folder.
- *Help → Open Log Folder* opens the folder.
- *Help → Report a Problem…* shows a text with the versions, facts about the active document (PDF version, producer,
  number of pages) and the last lines of the log. Read it, then *Copy* or *Copy and Open GitHub* and paste it into the new
  issue. **The program sends nothing by itself.**
