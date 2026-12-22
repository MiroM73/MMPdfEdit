# Merge Files: carry links, form fields and page labels

## What

*Merge Files* takes pages with `Source::take`, the way of *Insert Pages*, so links, form fields, page labels and web-address
bookmarks are lost. They should come along.

## Acceptance criteria

- A link from page 1 to page 3 of a source still leads to that page in the merged file (explicit destination, `/A` GoTo,
  page number instead of a page object, named destination from both `/Names /Dests` and the old `/Dests`).
- A web link still works. A source with page labels keeps them on its pages.
- Two copies of one filled-in form merge into a form where every field keeps its value and can be filled on its own.
- *Insert Pages*, *Replace* and *Duplicate* behave **exactly** as before.

Not carried, stays documented: structure tree, attachments, the name tree itself, scripts, XFA, optional content.

## Design

Everything is in `src/pdf/edit/`: `import.rs` (the copying), `merge.rs`, new files `merge_form.rs` (fields) and
`edit_merge_tests.rs`. No UI, no new option. `Source::take` keeps its signature and result; the merge uses a second
entry (`take_linked` or a parameter object) that shares the code.

### Traps in the existing code

- `Copy::number` writes `Null` for every reference to a `Page`, `Pages` or `Catalog` (or the whole source would come
  along). So a copied `/Dest [page …]` or `/P` is broken **silently**: targets must be resolved before copying and set afterwards.
- `Copy::finish` strips `ANNOTATION_ONLY_HERE` (with `/Parent`) from carried annotations. Widgets need their `/Parent`.
- `Copy::map` gives an object **one** new number. A page taken twice (`1, 1`) would share one annotation object between
  two pages. `Merger::add` therefore cuts `pages` into runs without a repeated page and handles every run like a source of
  its own (the fields of the second run are renamed like those of another file).
- `/Kids` of a field lists widgets of pages that were not taken; following it would pull them in.
- Any other object may point at a field or a page (`/IRT`, `/OC`, structure). Check with a test that no object of a page
  that was not taken is in the result.

### 1. Links

For a `/Link` on a taken page:

- `/Dest`, or `/A` with `/S /GoTo`: `outline_io::resolve_dest` (it knows names and numbers; `slot_of` as in
  `merge.rs::bookmarks`). Target page not taken → the link is dropped. Otherwise the annotation is carried as an object
  of its own without `/A` and `/Dest`, and (annotation id, page of the source, `DestView`) is noted in the `ImportSet`. The
  `Merger` sets `/Dest [page view]` (`outline_io::view_objects`) when it knows where the pages are: the copy in the same run
  first, else the first one of this source.
- `/A` with `/S /URI`: a new action with only `/S` and `/URI` (no `/Next`, no `/IsMap`).
- Anything else (Launch, GoToR, JavaScript, named actions) is dropped.
- `/P`, `/PA`, `/AA`, `/StructParent`, `/Popup` go; border, colour, `/QuadPoints`, `/H`, `/F` stay.

### 2. Bookmarks

`outline_io::write` keeps an item's own entries when `origin` is set and `prev` has the object. So the merger builds a small
`Document` `prev` with a **cleaned** dictionary per carried bookmark (`/Title` as in the file, `/C`, `/F`, and for web addresses `/A`
with `/S /URI`), numbered in the new file, sets `origin` to it and fills `base` (`BaseItem`). `OutlineTarget::Kept` stays only
for a URI action, otherwise it becomes `None` before `prune`. `outline_io.rs` itself does not change.

### 3. Page labels

- `labels::read` per source. A tree that cannot be read counts as none.
- `labels::relabel(old, order)` for the taken pages, the starts moved up by the first page of the run.
- A source without labels numbers its pages by their **position in the new file** (decimal), which is what a viewer
  showed without labels.
- No source has labels, or the whole is `labels::is_plain` → no `/PageLabels`.

### 4. Form fields (`merge_form.rs`)

1. For every widget of the taken pages that is an indirect object: walk `/Parent` up (`form::parent_node`, cycle
   guard, depth cap) and collect the **needed** nodes. The top one is a root field, whether `/Fields` lists it or not.
2. Copy the needed nodes: `/Kids` only the needed ones, `/Parent` only when needed, `/P` = the new page, `/AA` and
   `/StructParent` go, `/A` stays only as a clean URI action. Values, flags, options, `/MK`, `/AP`, `/AS` stay byte for
   byte.
3. **Signature fields** (`/FT /Sig`, inherited): one with a value is not carried (the signature cannot be valid in a
   merged file and must not look as if it were); an empty one is.
4. **Names:** the `/T` of a root field that an *earlier* run already uses becomes `name_2`, `name_3` … (compared as
   decoded text, `info::decode_text` / `encode_text`; free in this source, too). Only root names change. Fields that share
   a name within one source stay as they are.
5. **`/DR` and `/DA`:** the merged AcroForm has one `/DR`. Per category (`Font`, `Encoding` …) an entry with a new
   name is added; the same name with an **equal** object (compared through references, with a depth cap) is shared; the same name with
   another object gets a free name, and the fields of that source have the name replaced in `/DA` (as a name
   token, not by text search: `/Helv` is a start of `/Helvetica`). A source's document-level `/DA` and `/Q` are written
   onto its root fields that have none, because the sources may differ. The appearance streams have resources of their own
   and are not touched.
6. `/AcroForm` = `/Fields`, `/DR`, `/NeedAppearances` when a source had it. No `/XFA`, `/CO`, `/SigFlags`. No fields →
   no `/AcroForm`.

### Tests

Build the sources with lopdf as `edit_split_tests.rs` does. One test per bullet above; additionally: read the merged form back
with the program's own reader (`pdf/form.rs`) and with **PDFium** (`edit_split_tests.rs` shows how; links through
`page_links`), a source encrypted with a user password, damaged input (a `/Parent` cycle, `/Kids` that is no array, a direct
widget, a link without a target), split and merge again keeps links and labels, no unreachable or dangling references
in the result.
