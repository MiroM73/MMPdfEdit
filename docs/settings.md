# Settings: portable mode, export and import (#127)

## Where the settings live

| Installed (default) | Portable copy |
| --- | --- |
| `%APPDATA%\MMPdfEdit` | `data\` next to `mmpdfedit.exe` |

The folder holds `config.json`, `session.json`, `places.json`, the recovery folder, the stamps, the
saved handwritten signatures (`handwriting\`, not part of the settings export), the
log folder, the single-instance lock and the user `lang\` folder. `Config::dir()` is the only place
that decides (`src/config.rs`, a test checks that no other source file derives the per-user folder).

### Portable mode

The program is portable when `portable.txt` (a file) lies next to the exe, or when
`data\config.json` exists there. A mere folder called `data` is not enough (the exe may lie in
Downloads). The decision is made once per process (`src/portable.rs`).

- Nothing is written under `%APPDATA%`; there is no fallback when `data\` cannot be written. The
  program starts and says in the status line that the settings will not be kept.
- Temporary files (`%TEMP%`: mail attachments, print jobs, ...) stay in the Windows temp folder.
- The default-app registration (Help -> Default app for PDF files) is stored in the registry for the Windows
  user and starts the exe at its present place. In portable mode its window says so; when the drive
  letter or folder changes, register again.
- The single-instance lock is per settings folder: a portable copy and an installed one do not
  hand files to each other, and two portable copies in different folders are independent.
- An update (Help -> Check for updates) replaces the exe and `pdfium.dll` and adds the archive's
  other files; `portable.txt` and `data\` are never touched.
- About shows that this is a portable copy; Help -> Report a problem lists `Portable: yes/no`.

## Export and import

Preferences -> General -> Settings file: *Export settings...*, *Import settings...* and the
checkbox *Include recent files and folders* (off, not remembered).

The file `MMPdfEdit-settings.json` is pretty JSON:
`{ "program": "MMPdfEdit", "kind": "settings", "version": "...", "settings": { ... } }`.

Never exported and never taken from a file (they belong to this machine or moment): the position and
size of every window (all `*_window` fields), `update_last_check`, `update_skipped`, the signing
certificate thumbprint (`sign.thumbprint`), the time stamp server (`sign.time_stamp`,
`sign.time_stamp_url`; the program contacts one only when it was entered here), `print_printer`,
`scan_device`. A test fails when a new window geometry field is not named `*_window`.

Only with the checkbox: `recent_files`, `find_folder`, `scan_folder`, `create_pdf_folder` and the
signature picture path `sign.picture`.

Import merges over the present settings field by field: a missing field keeps its value, an unknown
one is ignored, one of a wrong type is skipped and counted (it never resets the rest). Numbers used
as they are (cache sizes, dpi, zoom, ...) are brought into a sane range. A file over 1 MB, not JSON
or of another program / kind is refused. A bare `config.json` (also from another machine) is
accepted too, without the paths. Before the change the present settings are saved as
`config.before-import.json` in the settings folder (no backup, no import). Language, theme, zoom,
shortcuts, log option, history limit and recovery apply at once; the rest at the next start.
