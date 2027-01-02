# MM PdfEdit – A PDF reader and editor

> **This program was created entirely by AI.** Everything in this repository – the source code,
> program logic, architecture, user interface design, translations, tests, build and release
> scripts and the documentation – was created by **Claude Sonnet** and
> **Claude Opus**, large language models by [Anthropic](https://www.anthropic.com), always in their
> newest versions. Opus plans, coordinates and reviews the work and writes the harder parts. The
> project owner only specified the requirements and gave feedback; he did not write the code.
> The code was compiled and tested (unit tests and checks in the running application) during
> generation. Review it like any other third-party code before using it in production.

**MM PdfEdit is a free program for Windows that reads and edits PDF files.** Write into documents and comment on them, fill in and
create forms, move, add and remove pages, sign, protect and redact, scan and recognise text, export to Word. No account, no
advertising, no watermarks, and [your documents stay on your computer](docs/privacy.md).

![The main window with a report, its thumbnails and the Home tab](docs/images/main-window.png)

### [⬇ Download the latest version](https://github.com/MiroM73/MMPdfEdit/releases/latest)

Take the file that ends with `-setup.exe`. It installs for your user account, without administrator rights; there is also a ZIP that
needs no installation ([more about installing](docs/installing.md)).

| Comments | Pages, dark theme | Forms |
|---|---|---|
| [![Comments on a page and their list](docs/images/comments.png)](docs/images/comments.png) | [![Two pages side by side in the dark theme with the Organize tab](docs/images/organize.png)](docs/images/organize.png) | [![A form being filled in, with the Form tab](docs/images/form.png)](docs/images/form.png) |

**Good to know**

- Windows 10 and 11, 64-bit. Linux and macOS are [planned](docs/roadmap.md).
- The text that is already on a page cannot be rewritten. You can write over it, comment on it, redact it or export it to Word.
- The setup is not signed yet, so Windows SmartScreen may warn about an unknown publisher:
  [what to do and how to check the file](docs/installing.md#installing).
- The interface is in English and Slovak; [a translation](docs/languages.md) needs no programming.
- Something does not work, or you have an idea? [Open an issue](https://github.com/MiroM73/MMPdfEdit/issues/new/choose).

[![CI](https://github.com/MiroM73/MMPdfEdit/actions/workflows/ci.yml/badge.svg?branch=master)](https://github.com/MiroM73/MMPdfEdit/actions/workflows/ci.yml)

## All features

- open and read PDFs (Home → Open, drag and drop, `mmpdfedit file.pdf`): single page or continuous
  scrolling, zoom (fit page / width, 10–800 %, Ctrl + mouse wheel), pages rendered in the background
  in tiles, so even a 120 MB scan opens at once (the release archive ships `pdfium.dll`;
  for development see [development](docs/development.md))
- several documents in tabs (reorder, middle click closes, Ctrl+W / Ctrl+Tab), [several windows](docs/views.md#several-windows) (drag a tab out, or show one document in two windows), recent files (filter, optional full path, hiding of missing files), the last session is
  restored at start, and opening a PDF while the program runs adds a tab to the running window; a bad file
  only affects its own tab
- dark pages (View → Dark Pages, Ctrl+Shift+D): lightness inverted with the hue kept, photos optionally in their own colours ([details](docs/views.md#dark-pages)); per document, remembered
- text: Select Text tool (drag, also across pages, double click = word, Shift+click, Select All Ctrl+A / Select Page Ctrl+Shift+A, Ctrl+C, right-click menu), Find bar (Ctrl+F, Enter / F3, hits highlighted, "n of m"; *Match case*, *Whole words*, *Regular expression*; scope: this document, all open documents or the PDF files of a folder, with a results list; a file that hangs the PDF engine can be skipped; a search stops at 10 000 hits), Hand tool
- [typewriter](docs/typewriter.md) (Comment → Typewriter): text boxes anywhere on a page with an
  installed font, size and colour; move, resize, undo
- [comments](docs/comments.md) (Comment tab): Highlight, Underline, Strikeout on selected text, Sticky Notes,
  Rectangle, Oval, Line, Arrow, free-hand Pencil and Eraser, stamps and pictures (also pasted ones), a handwritten signature drawn or taken from a photo; cut, copy, paste and duplicate of comments; callouts and files attached to a page; filter and sort of the list, a summary as text or web page or printed, XFDF export and import, a flattened copy;
  the Comments pane lists every comment by page with its replies – jump to it, write its comment, change its
  colour, delete it; an optional author name (Preferences)
- [measuring](docs/measure.md) (Comment → Measure): distance, perimeter and area with a calibrated scale or `1 : 100` (mm, cm, m, in, ft), snapping to the lines of the drawing,
  saved as annotations other programs show
- [organize](docs/organize.md) (Organize tab, Thumbnails pane): header & footer, watermark, Bates numbering, rotate, delete, move (drag), insert pages of
  another PDF, replace pages, duplicate, number pages (page labels), crop (margins,
  drag a rectangle, remove white margins), blank page, extract pages, split a document, merge files; picking several in Thumbnails, undoable until saved
- [forms](docs/forms.md) (Hand tool): fill text fields, check boxes, radio buttons, combo and list boxes of
  AcroForms, Tab between fields, *Highlight Fields*, number and date formats and calculated totals; undoable and saved with the document; the *Form* tab exports and
  imports the data (XFDF, FDF, CSV; `--convert formdata`), resets the form and saves a flattened copy;
  `--convert fillform` fills one copy per row of a CSV file
- [creating forms](docs/forms.md) (Form → Edit Form): draw text fields, check boxes, radio buttons, combo and list boxes and buttons,
  change their properties, move, resize, copy and align them, set the tab order
- cleaned copy (Home → Cleaned Copy…): the document written again without deleted pages, comments, text and
  old revisions, see [saving](docs/saving.md)
- export pages as pictures (Convert → Export Images…: PNG / JPEG, any pages and resolution, which the files keep) and
  `--convert png|jpg|txt|ocr` on the command line, see [command line](docs/command-line.md)
- [scanning](docs/scanning.md) (Convert → Scan…, Windows WIA): scan page after page in colour, grey or black
  and white into a new PDF or into the open document (with a paper size), and Convert → Enhance Scans…:
  crop dark edges, deskew, levels, despeckle, black and white
- [redaction](docs/redaction.md) (Protect → Redact): mark areas, selected text or the hits of a search and remove them for good
  into a new file that is checked before it is written
- [sanitize](docs/sanitize.md) (Protect → Sanitize Document…): choose what to remove from a copy before sharing it –
  metadata, attachments, comments, scripts, thumbnails, form fields, links, bookmarks, the content of hidden layers, invisible
  text; old revisions never carry over
- [digital signatures](docs/signatures.md) (Protect → Signatures…): who signed, whether the signature is intact and
  trusted, what was added after signing; Protect → Sign Document… signs with a certificate of Windows (smart cards
  included), invisibly or visibly, with a time stamp from a server you choose; an empty signature field can be removed
- [optimise](docs/optimise.md) (Convert → Optimise…): a smaller copy of a scan or another document – presets, pictures
  made smaller and recompressed, a table of where the space goes
- [export to Word](docs/convert-to-word.md) (Convert → Export to Word…, `--convert docx|rtf|html`): the text with its flow –
  paragraphs, headings, lists, columns in reading order, bold, italic, fonts, colours, web links, pictures and tables – as a Word, RTF or HTML file; running headers, footers and page numbers are left out
- [compare documents](docs/compare.md) (Review → Compare Documents…): what changed between two versions – in the text, or in the look of scans and pictures –, as a list,
  in colour on the pages of both, as an HTML or text report and as a copy with a comment for every difference
- [create a PDF from pictures](docs/create-pdf.md) (Convert → Create PDF…: JPEG, PNG, BMP, TIFF, clipboard)
- [log file without document content, Help → Report a Problem…](docs/diagnostics.md)
- security (Protect → Security Properties…): set, change or remove the password to open and the permissions
  (AES-256) in a new file, see [saving](docs/saving.md)
- [saving](docs/saving.md): Save (Ctrl+S) and Save As (Ctrl+Shift+S); changes are appended to
  the file, unsaved ones are marked with `*` and asked about before anything is closed; a recovery copy of
  unsaved changes survives a crash or a shutdown (it holds document content, can be turned off)
- a damaged PDF does not take the program down: every document has its own process of the PDF engine; a page that
  crashes it is left out, the other pages, the other documents and unsaved changes stay, and an engine that does not
  answer can be stopped
- updates (Help → Check for Updates, Windows): the program asks GitHub for a new release at start (can be set to once a day or never) and installs it over itself
- export of tables to Excel or CSV (Convert → Export Tables…, `--convert xlsx|csv`), with amounts as numbers; see [export of tables](docs/export-tables.md)
- printing (Home → Print…, Ctrl+P, Windows): printer and its driver properties, page range with a preview, copies, duplex, color or black and white, fit / shrink / actual size, several pages per sheet, booklet, annotations; see [printing](docs/printing.md)
- [command line](docs/command-line.md): `mmpdfedit file.pdf --page N`, `--print` (silent printing), `--lang`; Help → Default app for PDF files (Windows)
- password-protected PDFs: the tab asks for the password (asks again when it is wrong); it is never stored
- [links](docs/links-and-bookmarks.md) (Hand / Select Text): click to follow a link to a page, a web address (asks first) or
  another PDF; View → Previous / Next View (Alt+Left / Alt+Right); Comment → Link draws and edits links,
  *Link Web Addresses* links the addresses of the text, View → Link Borders
- [bookmarks](docs/links-and-bookmarks.md#editing-bookmarks-issue-94): add (Ctrl+Shift+B), rename, delete, move (drag, indent / outdent),
  set the destination; undoable, saved with the document; import / export as indented text, delete all;
  generate them from headings, the table of contents or the pages, with a review before they are added
- side panes (F4): Thumbnails (rendered lazily, click to go to the page), Bookmarks (outline tree, expand /
  collapse all, find box) and Comments
- ribbon (Home, View, ... like PDF-XChange Editor) built from one command registry (no menu bar), status bar with page
  navigation and a zoom slider; icons: [Tabler](https://tabler.io/icons) (MIT); [customisable shortcuts, quick access
  toolbar, Quick Launch (Ctrl+., search box for commands), minimised ribbon, two-page view, snapshot / zoom tool / loupe](docs/views.md)
- [Share tab](docs/saving.md#share-tab-issue-118): send by e-mail (MAPI), copy the file, open in another program, show in folder
- Preferences window (Home → Settings, Ctrl+K): language, light / dark / system theme, windows, documents, page display
- [zoom of the document, the interface, the left pane or the windows](docs/views.md#zoom-of-the-interface-the-left-pane-and-the-windows-issue-176):
  Ctrl + wheel over the part; every document keeps its zoom and its [last positions](docs/links-and-bookmarks.md#back-and-forward)
- [translatable user interface](docs/languages.md) (English, Slovenčina) – no recompiling
- [private](docs/privacy.md): your documents stay on your computer, no account, no usage statistics
- [installer](docs/installing.md) for your user account, without administrator rights, or a ZIP to unpack
- settings in `%APPDATA%\MMPdfEdit\config.json`, or next to the program ([portable copy](docs/settings.md): put a file `portable.txt` beside the exe); export and import of the settings

## Documentation

- [Redaction](docs/redaction.md), [Digital signatures](docs/signatures.md), [Create a PDF from pictures](docs/create-pdf.md), [Optimise](docs/optimise.md), [Export to Word](docs/convert-to-word.md), [Export of tables](docs/export-tables.md), [Compare Documents](docs/compare.md), [Log file and reporting a problem](docs/diagnostics.md)
- [Languages and translations](docs/languages.md)
- [Printing](docs/printing.md)
- [Typewriter](docs/typewriter.md)
- [Comments](docs/comments.md), [Measuring](docs/measure.md)
- [Organizing pages](docs/organize.md)
- [Filling forms](docs/forms.md)
- [Links and bookmarks](docs/links-and-bookmarks.md)
- [Views and user interface](docs/views.md)
- [Command line and file association](docs/command-line.md)
- [Installing, updating and uninstalling](docs/installing.md)
- [Settings: portable copy, export and import](docs/settings.md)
- [Privacy: what leaves your computer](docs/privacy.md)
- [Development: tests, checks, CI](docs/development.md)
- [Code signing policy](docs/code-signing-policy.md)
- [Making a release](docs/releasing.md)
- [Requirements and decisions](docs/requirements-questions.md)
- [Contributing: bugs, ideas, pull requests](CONTRIBUTING.md)
- [Reporting a security problem](SECURITY.md)
- [Parallel agents](docs/parallel-agents.md) – how several Claude agents work on issues at once
- [Source layout and conventions](docs/source-layout.md)
- [Reusing code from the sibling projects](docs/reuse.md)
- [Architecture](docs/architecture.md) · [History](docs/history.md) · [Roadmap](docs/roadmap.md) ([finished phases](docs/roadmap-done.md))

## Build

A desktop application in Rust (egui/eframe) with the look of the MM family (RusTrace, MM PortLens), built modularly.

```
cargo build --release      # target\release\mmpdfedit.exe
cargo test
```

Needs the Rust toolchain and `pdfium.dll` (see [development](docs/development.md)); on Windows the Visual Studio C++ build tools and the Windows SDK
(`rc.exe` embeds the icon). The C runtime is linked statically, so the exe runs without the
Visual C++ Redistributable.

## License

[The Unlicense](LICENSE) – public domain.
