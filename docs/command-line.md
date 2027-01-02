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
| `--output FILE` | with `--print` and one FILE: print into this file instead of to a printer (what the tests use; a "print to file" driver then asks nothing). With `--convert`: the **folder** of the pictures (made when missing; default: the folder of the file) or the `.txt` file; for `docx`, `rtf`, `html`, `xlsx`, `csv` the file to write |
| `--convert FORMAT` | (cannot be combined with `--print`) write the pages of the FILEs **without a window**: `png` or `jpg` = a picture per page, `txt` = the text of the pages (a form feed between pages), `ocr` = a copy `<name> (searchable).pdf` (or the `--output` file) with the text of the pages recognised by the OCR of Windows as an invisible layer, `docx` / `rtf` / `html` = the text with its flow (paragraphs, headings, lists, columns in reading order, [details](convert-to-word.md)) as `<name>.docx` (or the `--output` file); with `--page N` only that page |
| `--convert xlsx` / `csv` | write the tables of each FILE as `<name>.xlsx` (a sheet per table) or `<name>.csv` (all tables below each other with an empty line between them, separator `;`, decimal comma), or into the `--output` file (one input); `--page N` for one page. A document without a table is an error (exit code 1) and no file is written ([details](export-tables.md)) |
| `--convert formdata` | (cannot be combined with `--page` or `--dpi`) write the values of the form fields of each FILE next to it as `<name>.xfdf`, or into `--output FILE` (one input) whose extension decides the format: `.xfdf`, `.fdf` or `.csv` ([details](forms.md)). A document without fields, a file whose permissions forbid copying, or an `--output` of another type is an error (exit code 1) |
| `--convert fillform` | (one PDF; needs `--form-data FILE`; cannot be combined with `--page` or `--dpi`) fill in the form of the FILE **once per row** of a CSV file (a header row of field names, then a row of values; an XFDF or FDF file is one record) and write a copy of the PDF for each row into the folder `--output` (made when missing; default: the folder of the file). **Existing files are never replaced**: when a target exists or is the PDF or the data file itself, the run stops with an error naming it and nothing is written. The rules are those of Form → Import… ([details](forms.md)); a field that was not filled (unknown, read-only, the value does not fit) is not an error: the report lists the names per row. An error at a row ends the run and says how many files were written. A document that needs a password, does not allow filling in forms or has no fields, a CSV file without a row of values, and a row with more cells than the header are errors (exit code 1) |
| `--form-data FILE` | with `--convert fillform`: the CSV (comma, semicolon or tab), XFDF or FDF file with the values |
| `--fill-name TEMPLATE` | with `--convert fillform`: the names of the copies; `{n}` = the number of the row from 1 (zero-padded to the digits of the row count), `{file}` = the name of the PDF, `{column}` = the value of that column in the row (exact name first, then ignoring case; `{n}` and `{file}` win over columns of that name). An unknown placeholder is an error. Names are made safe for Windows (no path, no reserved names) and different regardless of case (` (2)`); an empty result becomes the default; `.pdf` is added. Default `{file} - {n}` |
| `--flatten` | with `--convert fillform`: draw the fields into the pages of each copy (the copies have no fields any more; a signed form is refused, its signature would break) |
| `--convert split` | (cannot be combined with `--page` or `--dpi`) write each FILE as several files; give one of `--split-every N`, `--split-ranges "1-3; 4-"` (groups separated by `;`, one file each), `--split-bookmarks` or `--split-size MB`. `--output` is the folder (default: that of the file). Existing files are replaced without a question, an input file never. Signatures are lost |
| `--split-name TEMPLATE` | with `--convert split`: the file names, `{name}`, `{n}`, `{title}` (default `{name} - {n}`) |
| `--convert merge` | write one file of all FILEs, in the order given, into `--output` (default `<first name> (merged).pdf`). `--no-bookmarks` leaves their bookmarks out, `--file-bookmarks` adds one per file |
| `--convert images` | make one PDF of pictures (the FILEs: JPEG, PNG, BMP, TIFF), in the order given, into `--output` (default `<first name>.pdf`); a picture that cannot be read ends the run and nothing is written |
| `--keep-headers` | with `--convert docx|rtf|html`: keep running headers, footers and page numbers in the text; by default they are left out ([details](convert-to-word.md)) |
| `--no-pictures` | with `--convert docx|rtf|html`: leave out the pictures of the pages; by default they are written between the paragraphs ([details](convert-to-word.md)) |
| `--page-size SIZE` | with `--convert images`: `own` (the size of each picture, default), `a4` or `letter` |
| `--ocr-lang TAG` | with `--convert ocr`: the language (tag of an installed OCR language, e.g. `sk`, `en-US`; default: the language of the system, else the first installed) |
| `--dpi N` | with `--convert png|jpg`: the resolution, 36–1200 (default 150); a page that would have more than 150 megapixels is refused. The resolution is written into the files (PNG `pHYs`, JPEG density), so `--convert images` with the `own` page size gives pages of the original size |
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
mmpdfedit scan.pdf --convert png --dpi 200 --output pictures     # pictures\scan-01.png, scan-02.png, ...
mmpdfedit report.pdf --convert txt --page 3 --output page3.txt
mmpdfedit article.pdf --convert docx --output article.docx
mmpdfedit invoice.pdf --convert xlsx                              # invoice.xlsx, a sheet per table
mmpdfedit page1.jpg page2.png --convert images --page-size a4 --output scan.pdf
mmpdfedit order.pdf --convert formdata --output order.csv
mmpdfedit form.pdf --convert fillform --form-data people.csv --fill-name "{Surname} {n}" --output copies --flatten
mmpdfedit book.pdf --convert split --split-bookmarks --split-name "{n} {title}" --output chapters
mmpdfedit cover.pdf text.pdf --convert merge --output book.pdf --file-bookmarks
```

A page the PDF engine works on for more than 5 minutes ends the run of `--print` and `--convert` with an error.

`--convert` ends the run like `--print`: no message box, exit code 0 / 1 (error: the file cannot be opened – also a
password-protected one –, no such page, page too large for the dpi; for `split` and `merge` a file whose permissions forbid it) / 2 (invalid command line).

## Default app for PDF files (Windows)

Help → **Default app for PDF files** registers MM PdfEdit for `.pdf` under `HKEY_CURRENT_USER` (no administrator
rights): the file type, *Open with*, the entry in Windows Settings → Default apps, and the Explorer verb **Print**
(`mmpdfedit.exe --print "%1"`). It shows who opens PDFs now. Windows does not let a program replace a choice the user
made himself (`UserChoice`), so then the window explains how to pick MM PdfEdit in the Windows settings and has a button
that opens them. The registration is removed with *Remove the registration*; an extension that another program has
taken over is left alone.

How it works inside: [architecture.md → Command line](architecture.md#command-line-and-file-association-issue-11).
