# #122 Create form fields and edit their properties – plan

Written by the coordinator on 2026-12-22, before the first code. Three steps, each one committed and usable
on its own (`Refs #122`, the last one `Closes #122`).

## What exists and is used again

- A widget is `Annot::Field(Field)`, an entry of the edit session. `scan` numbers it, `apply` / `apply_group` change it,
  undo / redo / saved state / recovery / Save come from the ordinary annotation machinery.
- `edit/fields.rs` writes a filled value, `form_ap.rs` draws text and choice fields, `edit/sigfield.rs` takes a field out
  of `/AcroForm /Fields` and the `/Kids` of its parents (`Work`, `drop_from`, `holders`, `signed`).
- Until now a field is *filled*, never added, deleted or changed (`Field::same_widget`). That rule stays for filling;
  designing a field is a second kind of change with its own permission.

## Design

### Model
- `Field` gets `design: Arc<FieldDesign>`: tooltip (`/TU`), read-only, alignment (`/Q`), font family of `/DA` (Helvetica,
  Times, Courier), size (0 = auto), text colour, background and border (`/MK`), border width (`/BS`), caption of a push button
  (`/MK /CA`) and its action. An `Arc`, because the page overlay clones the fields every frame.
- `Field::designable`: set by the scan. The field may be redesigned or deleted.
- New `FieldKind::Button` for push buttons. Its access is always `View` (nothing to fill), so the filling code passes it by.
- `Field::same_widget` compares the design too: equal = filling, different = designing.

### When designing is allowed
- The permission that creates and modifies form fields: annotations (bit 6) **and** modifying the contents (bit 4), as for
  removing an empty signature field (#187).
- Never in a document with a signature or a certification (`sigfield::signed`), with `/XFA`, or with a field tree that is
  not understood (`holders` is `None`). Fail closed, with a message that says why.
- A field of the file is `designable` when it is an indirect object listed once by one page and once by the tree, in the
  place its `/Parent` says.
- A field of the file on a page turned or cropped in this session is not redesigned (its place is that of the file's page).

### Names
- A new name must not be empty and **has no dot** (the dot separates the levels). For a field of the file only the last part
  can be changed. Unique in the document; also not the name of a group of fields.
- **Radio buttons** are the exception: one with the name of an existing radio group joins it. The session gives the
  group number, never the UI. The on-state name is the export value, unique inside the group.
- The rules about several fields (unique names, equal properties inside a group) are checked at the **end** of `apply_group`,
  because the changes of one group pass through states that break them. A failure reverts the whole group.

### Writing
- Field keys (`/FT /T /TU /Ff /V /DV /Opt /MaxLen`) go to the field node, widget keys (`/Rect /F /P /MK /BS /DA /Q /AP /AS`) to the
  widget. Unknown bits of `/Ff` and unknown keys of the file stay.
- A new field is one merged field and widget. A radio group is always a node with `/Kids`, also with one button, so
  a button can be added after the file was saved and opened again.
- `/AcroForm` is made when there is none; `/DR` gets the standard fonts `Helv`, `TiRo`, `Cour`, `ZaDb` where missing, `/DA` a default.
  **No `/NeedAppearances`**: every appearance is written, so all programs show the same.
- Order inside `tail()`: widgets → nodes → pages → catalog → form (reads what the update already has, else the base, like
  `cut_signature_fields`). A new field on a page that is deleted now is in neither `/Annots` nor `/Fields`.
- A field on a page with `/Rotate` gets `/MK /R` of the same angle, so its text is upright on the screen.

## Steps

1. **Engine** (done) – model, reading, rules, writing, permissions; tests in `pdf/edit_design_tests.rs` and rendering by PDFium.
   No UI.
2. **Edit Form mode** (done: src/editing/form_design.rs, field_props.rs, src/tools/form_design.rs, dialogs/field_props.rs) – commands in the Form tab, a tool per field type (drag a rectangle, a click gives the usual size),
   select / move / resize / delete, the properties window (`ToolWindow`), Undo as one step per change, automatic names
   (*Text1*, *Text2* …), while the mode is on the fields are not filled. `docs/forms.md`.
3. **Arrangement** (done: `editing/form_design/{arrange,copies,tab_order}.rs`, `pdf/field_order.rs`, `pdf/edit/taborder.rs`, `tools/form_design.rs`) – several selected fields with a primary one, copy / cut / paste / duplicate (also into another document),
   align / distribute / same size, tab order (`Field::tab`, `/Annots` order with `/Tabs /W`, used by Tab when filling and by the
   Tab Order tool). The actions of push buttons (web page, Reset Form) were done in step 2.

Calculated fields and formats stay with #78. JavaScript is never written.

## Verification

- Every test file is read back with `lopdf` **and** opened by PDFium; the rendered field shows its border and text.
- Properties: a field created and undone gives an empty tail; delete + undo gives the bytes of the base; fill after design
  and design after fill keep both.
- At the end a form with every field type is opened and filled in PDF-XChange Editor, saved there, and read here again.
- Independent review of step 1 by a separate Opus agent (field tree surgery on foreign files).
