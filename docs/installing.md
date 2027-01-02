# Installing, updating and uninstalling (Windows)

[← Back to README](../README.md)

Every release on GitHub has two downloads, each with a `.sha256` file:

| File | What it is |
|---|---|
| `MMPdfEdit-v<version>-windows-x64-setup.exe` | the setup: Start menu entry, *Installed apps* entry, uninstaller |
| `MMPdfEdit-v<version>-windows-x64.zip` | the program folder, to extract anywhere (also as a [portable copy](settings.md)) |

(Version 0.17.2 and older also have a self-extracting archive with the content of the ZIP, `…-windows-x64.exe`.)

## Installing

The setup needs no administrator rights: it installs for your user account only, by default into
`%LOCALAPPDATA%\Programs\MM PdfEdit`. It speaks English and Slovak. Two options are offered, both off:
a desktop icon, and *Open .pdf files with MM PdfEdit* (the same registration as Help → Default app for
PDF files; when you had chosen another program for PDF files before, Windows keeps that choice until
you change it in Settings → Default apps).

The setup is **not signed**, so Windows SmartScreen may warn about an unknown publisher: choose
*More info → Run anyway*. You can compare the file with its `.sha256` first
(`Get-FileHash <file>` in PowerShell).

The setup refuses a folder that holds a portable copy. Installing an older version over a newer one
asks first.

Silent installation: `...-setup.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART`; add
`/MERGETASKS=associate` or `desktopicon` for the options. While the program is running a silent setup
stops without changing anything.

## Updating

Help → Check for Updates works as in an extracted copy; *Installed apps* then shows the new version
(from the next start of the program). Running a newer setup over the installed program works too.

## Uninstalling

Settings → Apps → Installed apps → MM PdfEdit → Uninstall. Close the program first; the uninstaller
waits for it and never ends it by force. It removes the program, what updates added, the Start menu
and desktop icons, and the registration for `.pdf` files when it belongs to this copy. Files of your
own in the program folder stay.

It asks whether to remove your settings too (`%APPDATA%\MMPdfEdit`: settings, recent files, stamps,
saved signatures, logs, documents kept for recovery) and the temporary copies in `%TEMP%\MMPdfEdit`. The default is
**No**; a silent uninstall keeps them.
