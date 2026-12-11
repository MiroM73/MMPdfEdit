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
