# Command line and file association

```
mmpdfedit [OPTIONS] [FILE]...
```

| Option | Meaning |
|---|---|
| `FILE...` | open the files in tabs (in the running window when there is one – single instance) |
| `--page N` | show page `N` (the first page is 1, clamped to the page count) of the **first** FILE; also when that file is already open in a tab, and when the file is handed to a running window |
| `--print` | (cannot be combined with `--page`) print the FILEs **without a window** on the default printer (all pages, 1 copy, with the print options saved in Preferences) and exit |
| `--printer NAME` | with `--print`: print on this printer |
| `--output FILE` | with `--print` and one FILE: print into this file instead of to a printer (what the tests use; a "print to file" driver then asks nothing) |
| `--lang CODE` | UI language for this run only (not saved) |
| `--help`, `-h`, `-?`, `/?` | the help |
| `--version`, `-V` | the version |
| `--` | everything after it is a FILE |

Values can be written `--page 3` or `--page=3`; options may stand before or after the files. A repeated option:
the last one counts.

**Messages:** `--help`, `--version` and an invalid command line show a message box (the release exe has no console)
and write the same text to the console it was started from. `--print` never shows a message box – an unattended task
must not wait for a click: it writes to the console and ends with the **exit code** 0 (printed), 1 (error: no
printer, file cannot be opened – also a password-protected one –, the printer failed) or 2 (invalid command line,
missing file).

Examples:

```
mmpdfedit report.pdf --page 12
mmpdfedit invoice.pdf --print
mmpdfedit invoice.pdf --print --printer "HP LaserJet"
mmpdfedit invoice.pdf --print --printer "Microsoft Print to PDF" --output invoice-copy.pdf
```

## Default app for PDF files (Windows)

Help → **Default app for PDF files** registers MM PdfEdit for `.pdf` under `HKEY_CURRENT_USER` (no administrator
rights): the file type, *Open with*, the entry in Windows Settings → Default apps, and the Explorer verb **Print**
(`mmpdfedit.exe --print "%1"`). It shows who opens PDFs now. Windows does not let a program replace a choice the user
made himself (`UserChoice`), so then the window explains how to pick MM PdfEdit in the Windows settings and has a button
that opens them. The registration is removed with *Remove the registration*; an extension that another program has
taken over is left alone.

How it works inside: [architecture.md → Command line](architecture.md#command-line-and-file-association-issue-11).
