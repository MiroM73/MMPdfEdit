# Fill existing forms

Text fields, check boxes, radio buttons, dropdowns and lists; Tab order; Highlight Fields toggle;
values are saved with the document.

> **One write path (planned in #12, `11-typewriter.md`):** PDFium only displays an edited document; changes go
> through the edit session on the worker (lopdf, an incremental update on the base bytes), never through the
> PDFium editing API – a PDFium change would be lost at the next reopen.

## Implementation plan (decided with the advisor, 2026-12-10)

**Decision:** values live in the **edit session** (lopdf), never in PDFium's form-fill layer. The session
reopens the document after every change (and for cache trim, recovery), so state held only by PDFium's
form-fill environment would be lost; undo, unsaved state, save, recovery and print then come for free.
Input is done in egui; PDFium only renders the result (`/V` + a generated `/AP`).

1. **Model** (`pdf/annot.rs`): `Annot::Field(Field)` – one entry per *widget* (key from the same numbering
   as annotations, `scan` numbers them), `Field { name, group, kind, value, checked, font }`. `group` is the
   object number of the terminal field node: widgets of one field share it (radio buttons, a text field shown
   twice). Kinds: text (multiline, password, comb, max length), check box, radio button, combo box, list box.
   Not handled (skipped by the scan): push buttons, signatures; multi-select lists and rotated widgets
   (`/MK /R`) are `Access::View`. Read-only (`Ff` bit 1) = `Access::View`. No JavaScript (`/AA`) – no format,
   keystroke, validate or calculate scripts.
2. **Parse** (`pdf/form.rs`): `/FT /Ff /V /DA /Q /Opt /MaxLen` inherited up `/Parent`, `/AcroForm /DA` and `/DR`
   as the fallback; check box / radio on-state from `/AP /N` (never assume `/Yes`).
3. **Write** (`pdf/edit.rs` `tail()`, `pdf/form_ap.rs`): `/V` on the field node, `/AS` on every widget of a
   check box / radio group, `/AP /N` generated for text and choice fields with the embedded font of the
   session (so Slovak characters work: PDFium's `Helv` is WinAnsi only). `/MK` colours, `/BS` border width,
   `/DA` size (0 = auto), `/Q`, multiline, comb, password. Radio: the group's `/V` follows the checked widget;
   widgets with the same on-state turn on together (RadiosInUnison).
4. **Permissions:** the gate is the document's *fill forms* permission, not the annotations one.
5. **UI** (`app/forms.rs`): fields are read from the file (the listing of the Comments pane) before a session
   exists; the first edit starts the session (queued like the comment actions). Overlay editors drawn by egui
   on the page; Tab / Shift+Tab move between fields (page order, then `/Rect` top to bottom); View →
   *Highlight fields* toggle (render of the view only).
6. **Printing (#41):** fields print from the document in memory (appearance streams); check
   `FPDF_FFLDraw` need with Microsoft Print to PDF.
