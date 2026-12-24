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
  font of the field where the program can (see *Which font draws a value* below), else with the font of the
  Typewriter style bar (Comment → Typewriter); the font is embedded in the file.
- **Check box / radio button:** click. Radio buttons of one field turn each other off; one that the file marks
  *no toggle to off* stays on.
- **Combo box / list box:** click opens its choices. A list box that allows **several choices** keeps the menu open:
  each click on a choice selects it or lets it go (checked rows are the selection). Every combo box shows a **drop-down button** on its right end; on an *editable* combo box (which takes typing) the
  button opens the choices, a click elsewhere in the field types (the right-click menu has the choices too).

**Fields that a signature locks** (#188, [signatures](signatures.md)) can only be looked at, like read-only ones: the
pointer shows it, a tip says why (which signature locks the field), and a click says the same in the status bar. Reset
Form and Clear Field leave them, Import and `--convert fillform` count them as skipped. All fields are locked after a
signature or certification that allows no changes of the document, and when it cannot be worked out what a signature
locks.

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
  the status bar says that only the first was used (many copies from many rows: `--convert fillform`, below). The status bar
  tells how many fields were filled and how many skipped. **Skipped** are: names the form does not have, read-only
  fields, fields a signature locks, password fields, a text longer than the field's length limit, a value that is not among the choices of a
  combo or list box (an *editable* combo box takes any text), and a check box / radio button state that does not exist
  (a check box also takes `Yes` / `No`, `true` / `false`, `1` / `0`). A check box or radio button is named by its
  export value (`/Opt`, what files of other programs carry) or by the name of its on-state (what older files of this
  program carry); when both exist the export value wins. A check box or radio group is **set** to the
  state of the file (not toggled). A text being typed into a field is accepted first. Import also works on a document that is not
  prepared for editing yet (the file is read first), and needs the permission to fill in forms. The text is drawn with
  the font a typed value gets (see *Which font draws a value*). Names with a dot in a partial name (`/T`) are ambiguous in the
  file formats: `a.b` is read as field `b` of group `a`. Fields with only hidden widgets cannot be filled.
- **One copy per row (command line, #197):** `mmpdfedit form.pdf --convert fillform --form-data people.csv --output copies`
  fills the form once for every row of the CSV file (header row = field names) and writes `copies\form - 1.pdf`,
  `form - 2.pdf`, ... Every copy starts from the original file and gets its values by the rules of Import above (so the
  same values are skipped); the names come from `--fill-name "{Surname} {n}"` (`{n}`, `{file}`, any column), `--flatten`
  draws the fields into the pages. Files that exist are never replaced (the run stops before it writes anything). The
  report names, per row, the fields that were skipped. The values are drawn with the first usual installed font, not with
  the font chosen in Preferences and not with the font of each field. See [command-line.md](command-line.md).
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

## Creating and editing fields (#122)

**Form → Edit Form** switches to the mode that makes and arranges the fields; choosing it again goes back to the Hand
tool. A document without any form is the usual case: the first field makes the form (`/AcroForm`, its fonts and
default appearance are written, without `/NeedAppearances`, so every program shows the same). The Form tab has a
group **Edit Form** with a tool for each kind: **Text Field, Check Box, Radio Button, Combo Box, List Box, Button**, and
**Field Properties…**. While a form tool is on, the fields are not filled: every field is outlined with its name.

- **Drawing.** Drag a rectangle on the page; a plain click (or a drag smaller than 4 points) makes a field of the usual
  size with its top left corner at the point, moved in if it would leave the page: text and combo 150 × 20 points, list
  150 × 60, button 80 × 24, check box and radio button 14 × 14. The new field is selected and the tool is
  **Select Fields** (`form_edit`); with **Shift** held when the button goes up the tool stays, to draw more fields.
- **Names.** Automatic and not translated, like other PDF programs: `Text1`, `Check1`, `Group1` (radio buttons),
  `Combo1`, `List1`, `Button1`; the number is one more than the highest in use, and no name is used twice. A new radio
  button **joins the group of the selected radio button** (with the next free export value `1`, `2` …); with nothing
  selected (Escape) it makes a group of its own. A check box has the on-state `Yes`.
- **New fields look** like this: a thin (1 point) black border, a white background for text, combo and list fields,
  light grey for a button with the caption *Button*; black mark for check box and radio button.
- **Select Fields.** Click selects the smallest field under the pointer, **Ctrl+click** adds it to the selection or
  takes it out, a drag on empty paper is a **rubber band**, a drag on a selected field **moves all selected fields of
  the page** (kept on the page as one block), eight **handles** resize it when exactly one is selected. **Delete** or
  **Backspace** (also *Delete* in the Home tab and the menu) deletes the selected fields, **Escape** lets go of the
  selection (or drops the gesture being made), **Enter** or a **double click** opens the properties, the right-click
  menu has *Properties…* and *Delete*. Every finished gesture is **one step** of Undo / Redo.
- **Arrow keys** move the selected fields (those on the page of the primary one, see below) by **1 point**, with
  **Shift** by **10**; two arrows move diagonally, a turned view (*Rotate View*) keeps the directions of the screen. The
  block stops at the edge of the page. The fields move on the screen while a key is held and the whole movement is
  **one Undo step** when it is let go; **Escape** during it drops it. With nothing selected the arrows scroll the pages
  as usual.
- **Field Properties** (a window of its own, it follows the selection while it is open). *General*: name (for a field of
  another program only its last part; a dot is not allowed, the name must be unused), tooltip, read-only, required.
  *Look*: font (Helvetica, Times, Courier; a font of the file stays as it is), size (or *Auto*), text colour,
  background and border colour (or *none*), border width, alignment. *Options* by kind:
  text (multi-line, password, limit of characters, comb, default value), check box (export value, mark: tick, dot,
  cross, square, diamond), radio button (export value of this button, may be switched off, mark; the name is the name
  of the group), combo and list box (a table of choices with label and export value, add, remove, up, down; editable;
  several choices; default), button (caption; when clicked: nothing, open a web page, reset the form; an action of
  the file that the program cannot change is shown as *another action, kept*). **Apply** (and Enter in the name field,
  **OK**) sends every change as **one Undo step**, for every widget of the field (the widgets that share a name,
  also the buttons of a radio group, change together). A value that cannot be used is not sent; the window says why
  (empty name, a dot, a name already used, an export value used twice in a group, a wrong limit, a value longer than
  the new limit, a choice without a label, a web address that is empty, not ASCII or not allowed). When choices or the
  limit change, the values stay valid: a value that is no longer a choice becomes empty, the selection of a list
  follows the choices by their export value. A new default value also fills the field when it was empty.
  With several fields selected only what they have in common is shown (look, required, read-only) and only what was
  changed is applied.
- **Which font draws a value** (filling, copying, calculating, resetting, importing data and changing properties all
  use the same rule; only installed fonts are used, never a font embedded in the document):
  - Times and Courier fields: *Times New Roman* and *Courier New*.
  - Helvetica fields (`/Helv`, also the fields made here by default): the font of the Typewriter style.
  - A **font of the file** (another name in `/DA`): the program looks at the `/BaseFont` of that font in the form's
    resources. The standard fonts Helvetica, Times and Courier (also Arial, Times New Roman and Courier New) become
    *Arial*, *Times New Roman* and *Courier New* with their bold and italic; another font is used when one of the same
    name is installed (the prefix of an embedded subset, `ABCDEF+`, does not count). Otherwise, and for symbol fonts,
    the font of the Typewriter style is used.
  - When the chosen font is not installed, or has no letter for a character of the value that the Typewriter font has,
    the Typewriter font is used.
- **Filling** a field made here works like any other. A read-only field and a push button are not filled.
  A **push button** clicked with the Hand or Select Text tool opens its web page (through the same checks and the
  same question as a link, *Preferences → Web links*) or resets the form; a tooltip shows when the pointer rests on it.
- **When it is refused.** Nothing is created or changed in a document that is **signed or certified** (the signature
  would stop being valid), that has an **XFA** form or a form the program cannot read (the status bar says why), or whose
  permissions forbid changing it (annotations and modifying the contents; the owner password allows it). A field of
  another program is changed only where it is simple (one page, one place in the field tree); the status bar says when a
  field cannot be.
- **Several fields at once (step 3).** The field clicked **last** among the selected ones is the **primary** one: it is
  drawn with a thicker, darker outline, and the commands below take it as the reference. They work on the selected
  fields **on the page of the primary one**, keep the results on the page and are **one step** of Undo.
  - **Form → Arrange** (small buttons; also *Arrange* in the right-click menu of a field when two or more are
    selected): *Align Left / Right / Top / Bottom* (the edge of the primary field), *Centre Horizontally* (the centres
    of the fields get the x of the centre of the primary one, so they form a column) and *Centre Vertically* (the y,
    a row), *Same Width / Height / Size* (the size of the primary field, the top left corner stays), and **Distribute
    Horizontally / Vertically** (three or more fields: equal gaps between them, the outer two stay where they are;
    fields that overlap are spread by equal distances of their centres instead).
  - **Copy, Cut, Paste, Duplicate.** Ctrl+C / Ctrl+X / Ctrl+V (also the Home tab and the menu) work on the selected
    fields while a form tool is on; **Duplicate** is in the group *Edit Form* of the Form tab, in the right-click menu of
    a field and **Ctrl+D** (a command like any other: the shortcut can be changed in *Keyboard Shortcuts*). The copied fields
    are kept by the program, not on the system clipboard, so they can be pasted into **another open document** and
    page; the comment clipboard and the field clipboard never mix (what was copied last is pasted). **Paste** of the
    right-click menu of a page (also of the Tab Order tool) puts the fields where the menu was opened: the middle of the
    block of fields is at the click, the block is kept on the page and the fields keep their places in it. **Paste** by
    Ctrl+V or the ribbon goes to the
    page in view at the place the fields were copied from, 10 points further (down and right, or up and left at the
    edge) while an equal field (same place, same kind) is there; **Duplicate** puts the copy 10 points away. The new
    fields are selected; one Undo step.
    Copy, Cut and Duplicate take the selected fields **on the page of the primary one** (a selected field of another
    page is neither kept nor deleted by Cut). Ctrl+V needs something on the system clipboard (the program does not put
    the fields there): with it empty the key does nothing, the Paste button of the ribbon works either way.
  - **Names of copies:** the last part of the name with its number raised – `Text1` gives `Text2`, `Name` gives `Name2` –
    to the first one that is free (the part above a dot is dropped). **Radio buttons:** duplicating **one** radio button
    adds the copy to its own group with the next free export value; otherwise the copies of the buttons of one group
    form a **new group** with a new name (their export values stay).
  - **Copies are empty:** the value goes back to the default value, a check box or radio button is not checked, and
    what cannot be copied is left out (the action of a script on a button, a picture on a button, a value the program
    cannot show). A **font of the file** is kept when the copy stays in the document it was copied from (and the form
    lists that font in its resources); otherwise it becomes Helvetica. The program draws such a field as when it is
    filled (see *Which font draws a value*). If the engine refuses a copy, its
    message is shown.
- **Tab order.** Tab goes through the fields of a page in the order the file gives them: the order of the widgets in the
  page's `/Annots`, when the page says `/Tabs /W` (or `/A`); a page without that, or with `/Tabs /S`, goes from top to
  bottom and left to right, and a field without a number comes last. **Form → Tab Order** shows the number of every
  field (in the order Tab would take); clicking the fields one after the other gives them 1, 2, 3 …: the first click
  starts with 1 and the field is moved to that place, the others keep their order (numbers in blue have their place in
  this round). Every click is one Undo step. **Escape** or choosing the tool again starts from 1; **Shift+click**
  continues after the clicked field without moving it. Right-click: *Order by rows*, *Order by columns* (numbers the
  page; fields that overlap by half in height / width are one row / column), *Start again*. Saved, the widgets are
  written in that order **among the places the widgets have in `/Annots`** (other annotations, popups and widgets the
  program does not list – hidden ones, signatures – stay where they are), the widgets themselves are not rewritten, and
  the page gets `/Tabs /W` (a page that says `/A` keeps it). A new field on a page with an order gets the next number.
  Changing the order is changing the form: the permission and the lock of a signed document apply, but a page turned in
  the program can be numbered.
- Not done here: writing scripts (a field made here has no format and no calculation, and a copy of a field does not
  take them), the actions of push buttons beyond a web page and Reset Form.

## Form scripts (#78)

Forms of other programs carry JavaScript. The program runs none of it, but it recognises these calls of Acrobat and
does itself what they ask for. A script counts only when it is **exactly one such call** with literal arguments
(an optional `;` after it); with a comment, a second statement, a variable or anything else it is not guessed.

| Action of the field | Call | What the program does |
| --- | --- | --- |
| Format | `AFNumber_Format(decimals, separators, negative, style, currency, prepend)` | shows the number so |
| Format | `AFDate_FormatEx("dd.mm.yyyy")` | shows the date so |
| Keystroke | `AFNumber_Keystroke(...)` | accepts only a number |
| Keystroke | `AFDate_KeystrokeEx("dd.mm.yyyy")` | accepts only such a date |
| Calculate | `AFSimple_Calculate("SUM" / "PRD" / "AVG" / "MIN" / "MAX", fields)` | calculates the field |

- **What is shown and what is stored.** The file keeps the value as it was typed or calculated (`/V`, unformatted);
  only the picture of the field shows the format. The editor on the page starts with the stored value, and Export
  (XFDF, FDF, CSV) writes it. Flatten shows what the picture shows.
- **Numbers.** `.` or `,` may be the decimal mark (the comma only where the field's format uses it for typing), no
  thousands separators are typed. Separators: `1,234.56`, `1234.56`, `1.234,56`, `1234,56`, `1'234.56`; a negative
  number with a minus, in red, in parentheses or in red parentheses; halves are rounded away from zero.
- **Dates** are read by the order of the parts of the format with any separators; names of months and days are
  English. A two-digit year below 50 is 20xx.
- **Refused input.** A typed value that the keystroke call does not take leaves the old value, and the status bar says
  what the field takes. Imported data (Import, `--convert fillform`) is not refused; a value that cannot be read by
  the format is shown as it is.
- **Calculation.** After a change of a value (typing, a click, Clear, Import, Reset Form, `--convert fillform`) the
  calculated fields that depend on it get new values, once each and in the calculation order of the form. The new
  values belong to the same step: one Undo takes back the change and the totals. A source that is empty, not checked
  or not a number counts as 0; a check box or radio group counts with its export value; a name of a group of fields
  (`total` for `total.a`, `total.b`) takes all of them; results have at most 6 decimals. A calculated field that is
  read-only is still calculated; one that is not can be typed over, until a source changes again.
- **When a field is not calculated** it keeps its value, and so does every field that depends on it: it is not a text
  field, one of its format, keystroke, validate or calculate scripts is not recognised, it is not in the calculation
  order, a signature locks it, the permissions forbid filling, a source name finds no field, a source (or a field of a
  named group) is one the program does not list (hidden, without a widget, on no page, unreadable) or whose value it
  cannot read, or the result does not fit (the length limit). Push buttons and signature fields of a group have no
  value and do not stop it. `--convert fillform` calculates nothing when no font is installed (a copy that fills only
  check boxes is still made).
- **The file.** The scripts and the calculation order are never changed, so Acrobat goes on running them. A new field
  or a copy of a field made here has none.
- **The notice.** The status bar shows **⚠ Scripts are not run** only when the form has something the program does not
  carry out: a script that is not recognised, a validate script, other actions of fields, pages or the document,
  JavaScript of a button or a link, or a calculation order with a field that is not calculated.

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

- Read-only fields, signature fields and push buttons are shown, not filled (a push button can be clicked).
- Creating, copying, aligning and numbering fields (#122) works in documents that are not signed; the tab order of fields on a page with `/Tabs /S` (structure order) is not read: such a page is numbered by the program from top to bottom until the user numbers it, which writes `/Tabs /W`.
- There is no JavaScript engine (size and safety): only the calls of [Form scripts](#form-scripts-78) are carried out.
- A document whose permissions forbid *filling in forms* (and annotations) is shown read-only.
- XFA forms (Adobe LiveCycle) are not supported: PDFium does not support XFA, so such a document shows what its AcroForm
  fallback says (often "please open this file in Adobe Reader"). Documented limit; the program recognises such a document and says so: the status bar shows **⚠ XFA form** (hover: what it means) and the
  same is told once when the document is opened (#79). Rendering the XFA layout is not planned.
