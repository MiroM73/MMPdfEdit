# Filling forms

The user's view of #15 (fill existing forms) and #41 (printing the filled values). Internals: *Forms* in
[architecture](architecture.md).

## Using a form

A document with an AcroForm shows its fields on a tinted background (**View → Highlight Fields**, on by default,
remembered). With the **Hand** tool or **Select Text** (the default tool of PDF-XChange Editor works the same way; the other tools use the pointer
for themselves):

- **Text field:** click, type. Enter (or a click elsewhere) accepts, Esc throws the text away, **Tab** /
  **Shift+Tab** go to the next / previous field (by page, top to bottom, left to right): a field that takes typing opens its editor, a check box or radio button gets a focus frame and **Space** (or Enter) toggles it. A
  multi-line field takes Enter as a new line and is accepted by a click elsewhere or Tab. A password field shows
  dots, a field with a length limit stops at it. Any characters work, also `č ť ľ ň`: the value is drawn with the
  font of the Typewriter style bar (Comment → Typewriter; not the field's own font), embedded in the file.
- **Check box / radio button:** click. Radio buttons of one field turn each other off; one that the file marks
  *no toggle to off* stays on.
- **Combo box / list box:** click opens its choices. A list box that allows **several choices** keeps the menu open:
  each click on a choice selects it or lets it go (checked rows are the selection). Every combo box shows a **drop-down button** on its right end; on an *editable* combo box (which takes typing) the
  button opens the choices, a click elsewhere in the field types (the right-click menu has the choices too).

Everything is undoable (Ctrl+Z / Ctrl+Y) until saved, and saved with Ctrl+S like comments. The fields work on a
document that is not prepared for editing: the first change reads the file (a message in the status bar), the click
waits for it.

## Form data, Reset, Clear, Flatten, required fields (#123)

The **Form** tab has the commands (enabled when the document has form fields).

- **Export…** writes the values of the fields as a file; the file type of the dialog (the extension) decides the format:
  **XFDF** (default, XML, the names nested by their dots), **FDF** (Adobe's Forms Data Format) or **CSV** (UTF-8 with a
  byte order mark, a header row of the field names and one row of values, comma, quoted as RFC 4180 says). A text is
  the text, a combo box or list box has the export value(s) of its choice(s) (several values of a list box that allows
  them are separate values in XFDF / FDF and one cell joined by newlines in CSV), a check box or radio group has the
  **export value** of its shown widget from `/Opt` (Acrobat names the on-states `0`, `1`, … and keeps `Yes`, `No` in
  `/Opt`; the entry is picked by the position of the widget in the `/Kids` of the field, not by the number in the
  state's name), else the name of its on-state, or `Off`. One entry per field, not per widget. **Not exported:** push buttons, signature fields
  and **password fields**. The values are written as they are: nothing is changed to keep a spreadsheet from reading a
  cell that starts with `=` as a formula, because the data must come back unchanged (watch for it when a CSV comes from
  an untrusted form). Exporting follows the permission to copy (the command is disabled when it is forbidden); the
  command line has the same as `--convert formdata` ([command line](command-line.md)).
- **Import…** reads an XFDF, FDF or CSV file (the type is known by the extension, else by the content) into the fields
  as **one step** of the history (one Ctrl+Z takes it all back). A CSV file uses the first row of values; with more rows
  the status bar says that only the first was used (filling many documents from many rows is not done). The status bar
  tells how many fields were filled and how many skipped. **Skipped** are: names the form does not have, read-only
  fields, password fields, a text longer than the field's length limit, a value that is not among the choices of a
  combo or list box (an *editable* combo box takes any text), and a check box / radio button state that does not exist
  (a check box also takes `Yes` / `No`, `true` / `false`, `1` / `0`). A check box or radio button is named by its
  export value (`/Opt`, what files of other programs carry) or by the name of its on-state (what older files of this
  program carry); when both exist the export value wins. A check box or radio group is **set** to the
  state of the file (not toggled). A text being typed into a field is accepted first. Import also works on a document that is not
  prepared for editing yet (the file is read first), and needs the permission to fill in forms. The text is drawn with
  the font of the Typewriter style, like a typed value. Names with a dot in a partial name (`/T`) are ambiguous in the
  file formats: `a.b` is read as field `b` of group `a`. Fields with only hidden widgets cannot be filled.
- **Reset form** sets every field that can be changed to its default value (`/DV` of the field, also inherited), or
  empty / off / nothing selected when it has none; password fields are cleared; read-only fields stay. One step of the history.
- **Clear field** is in the **right-click menu** of a field: empties it, turns a check box or radio group off, selects nothing.
- **Flatten form…** saves a **copy** (like *Flattened copy* of the comments): every field is drawn into the page as it looks
  (push buttons and signature fields too, a check box or radio button as its state shows), and the fields and the
  `/AcroForm` (also `/XFA`) are removed. Comments stay comments. Signatures are lost by it: the same question as for
  every rewritten copy comes up first. A field that has a value but **no appearance** in the file would lose its text:
  then nothing is written and the message says how many fields it is (open the document, change a value of each, or
  use the document as it is).
  When the form says **`/NeedAppearances true`** (its appearances may be older than its values) the appearance of every
  visible text and choice field is **made new from its current value** first, with the font of the Typewriter style,
  so the copy shows what the field holds (read-only fields too; a password field as stars; a field whose value cannot
  be read keeps the look it has; buttons keep theirs; an empty field is flattened empty). If a field cannot be drawn
  again (no font is found, or the font has no glyph for a character of the value) nothing is written and the message
  says how many fields it is. Without the flag nothing changes.
- **Highlight required fields** (on by default, remembered) draws a thin **red outline** inside every field the form
  marks as *required*; it is never printed. (**View → Highlight Fields** is the tint of all fields.)

## Printing

File → Print prints the filled values (the copy is made from the document as shown, with the changes not saved yet). PDFium draws form fields only through
its form-fill layer, never with the page, so a document with a form is printed from a copy of itself whose pages are
flattened (the fields become page content). With *Print annotations* off the copy first loses everything but the
fields, so the fields print either way, the comments only with it on. The highlight of *Highlight Fields* is never
printed. Measured with "Microsoft Print to PDF" (test `form_fields_print_without_the_comments`).

## Turned pages and turned widgets

- **A page turned in the program** (Organize → Rotate) keeps its fields fillable: they are drawn and clicked where the
  turned page has them, the value is written for the page of the file.
- **A widget turned against its page** (`/MK /R` 90 / 180 / 270, typical of landscape forms whose page has `/Rotate`) is
  filled like any other; its appearance is written upright in a box with the sides swapped and turned by the `/Matrix`
  of the appearance stream, so PDFium draws the text along the widget (the sign convention is that of the PDF specification and checked by tests that render it for 90 / 180 / 270). On a page where the text lies
  upright on the screen (`/Rotate` equal to `/MK /R`) the editor matches; when the text lies on its side, the editor box
  of the typing and the drop-down button of a combo box stay screen-aligned over it (the text is drawn right once it is accepted).

## What is not done

- Read-only fields, signature fields and push buttons are shown, not changed.
- JavaScript of a form (format, keystroke, validate and calculate scripts) is not run: a calculated field keeps what
  the file says. A form that has such scripts (document-level JavaScript, a widget's `/AA`, a JavaScript action, a
  calculation order `/AcroForm /CO`) is marked: the status bar shows **⚠ Scripts are not run** as long as the
  document is shown (hover: what it means), and says so once when the document is opened. Recognising the common
  Acrobat patterns without a script engine is #78; an embedded engine is not planned (size and safety).
- A document whose permissions forbid *filling in forms* (and annotations) is shown read-only.
- XFA forms (Adobe LiveCycle) are not supported: PDFium does not support XFA, so such a document shows what its AcroForm
  fallback says (often "please open this file in Adobe Reader"). Documented limit; the program recognises such a document and says so: the status bar shows **⚠ XFA form** (hover: what it means) and the
  same is told once when the document is opened (#79). Rendering the XFA layout is not planned.
