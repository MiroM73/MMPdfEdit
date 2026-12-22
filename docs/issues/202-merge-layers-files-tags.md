# Merge Files: carry layers, attachments and the structure tree

## What

Since #145 *Merge Files* carries links, form fields, page labels and web bookmarks. Still lost: optional content (layers), so
the content of a hidden layer may become visible; the files attached to the document; the structure tree (tags) of tagged PDFs. Scripts,
calculations and XFA stay out on purpose.

## Acceptance criteria

- A page with a hidden layer looks the same after the merge (PDFium render), also when it is a form field, a comment, a link or a form XObject that is hidden.
- Attachments of all sources are listed in the merged file, equal names are told apart, the data is the same.
- A tagged source stays tagged: every marked content of its pages leads through the parent tree to its element and back.
- *Insert Pages*, *Replace Pages* and *Duplicate Pages* do exactly what they did.

## Implementation plan

Three new files next to `merge_form.rs`: `merge_layers.rs`, `merge_files.rs`, `merge_tags.rs`, each with a half that reads the source (numbers of the set) and a
half that grows in `Merger`, like `Linker` / `FormMerge`. Tests in `edit_merge_carry_tests.rs` (the existing test file has 1000 lines). Three
steps, each working on its own: layers → attachments → tags.

### Where it hooks in (`edit/import.rs`, `merge.rs`)

- `Source::take_inner(pages, linker)` copies through `Copy` (`map`: old → new number of the set). `Copy::finish` may run again after
  something was added to the queue. Order with a linker: pages → `linker.finish` → `copy.finish` → **tags** (they need `map` to know which form XObjects and annotations came along) →
  `copy.finish` → **layers** (which `/OCG`s have a number in `map`). `LinkedSet` gets the new parts. Without a `Linker` nothing changes.
- `Merger::add` cuts `pages` into *runs* (a page taken twice); each run is a set of its own, moved up by `offset`.
- `Copy::number` writes null for every reference to `Page`, `Pages`, `Catalog`.
- `keep_reachable` at the end drops what the catalog does not lead to.

### 1. Layers

- The content names a layer through the `/Properties` of the resources (`/OC /Name BDC`), and XObjects and annotations have `/OC`; these references
  are copied already (`OCG`, `OCMD` with `/OCGs`, `/VE`). **But** `merge_form.rs` takes `OC` from links and fields (`LINK_ONLY_HERE`, `FIELD_ONLY_HERE`): with layers carried it
  must stay, or a hidden field becomes visible.
- Layers of a run: the entries of the source's `/OCProperties /OCGs` that have a number in `copy.map`. Read with limits (entries, depth, cycles), references may lead anywhere.
- State of a source = its default configuration `/D`: `BaseState` (`OFF` → all but `/ON` are hidden; `Unchanged` counts as `ON`), `/ON`, `/OFF`.
  **The new file has `BaseState ON` and one `/OFF` list** with the hidden layers of all sources, so a source with `BaseState OFF` does not hide the layers of the others.
- Carried from `/D`, reduced to the layers that came along: `/Order` (nested arrays, a text label as first item stays, empty branches go), `/RBGroups`, `/Locked`, `/AS`
  (`Event`, `Category`, `OCGs` – it hides layers for View / Print / Export, PDFium obeys it). Not carried: `/Configs`, `/Name`, `/Creator`.
  A layer that is not in the source's `/Order` is not put there (its author hid it from the list).
- When more than one source has an `/Order`, each goes under a label with the name of its file (`name` of `Merger::add`): `[(name) …]` as one nested array.
- Layers of the same name in two sources stay two layers.
- A page taken twice must not double its layers: the layers of a later run of the **same** `add` are replaced by those of the first run (rewrite the references
  in the objects of the run while they are moved, then `keep_reachable` drops the copies).

### 2. Attachments

- `/Names /EmbeddedFiles` of the source: a name tree (`/Kids`, `/Names`; limits and cycles, as `labels::collect` does it). Every source that gives at least one page brings
  **all** its document attachments, once per `add` (not per run).
- Write a **clean** file specification: `Type`, `F`, `UF`, `Desc`, `AFRelationship`, `EF` with one stream (the entry `F`, else `UF`); of the stream `Type`, `Subtype`, `Params`
  (`Size`, `CreationDate`, `ModDate`, `CheckSum`), `Filter`, `DecodeParms` and the data as stored. No external file (`/F` in the stream dictionary, `/FS /URL`), nothing else.
  A specification without an embedded stream is left out.
- Equal names: identical data (compare the decoded sizes and the stored bytes, streams with the same content) → one entry; else the later one becomes `name (2).ext`, in the key **and** in `F` / `UF`
  (viewers list these). Compare without regard to case (they are saved on Windows).
- The new tree: one leaf `/Names` array sorted by the bytes of the keys (binary order is required), keys encoded as text strings (`info::encode_text`).
- The catalog's `/AF`, `/Collection` (portfolio view) are not carried.

### 3. Tags

A run is one part. Everything is rebuilt from a walk of the source's tree; the source's `/ParentTree` is not read.

**Reading** (`/StructTreeRoot /K` down; iterative or depth ≤ 200; at most 1 million elements; an element reached twice counts once; past a limit the source comes along without tags):

- Items of `/K`: a number (MCID on the element's `/Pg`, else on that of the nearest element above), `/MCR` (`Pg`, `MCID`, `Stm`), `/OBJR` (`Obj`, `Pg`), an element (reference or a direct dictionary).
- An item stays when its page is in the run; for `Stm` also when the form XObject has a number in `copy.map`; for `OBJR` when the annotation came along. Links get a
  synthetic number in `Linker::link` and only the dictionary is passed there: pass the object too and remember *old annotation → new number*. Widgets and comments are in `copy.map`.
- An element stays when at least one item below it stays (an element with an empty `/K` never does).
- Written new: `Type`, `S`, `P`, `K`, `Pg` (new number, only when an item needs it), `ID`, `A`, `C`, `R`, `T`, `Lang`, `Alt`, `E`, `ActualText`, `NS`, `Ref` (only elements that stay). `A`, `NS` go through
  `Copy::rewrite`; an attribute that leads to an element or a page must not pull the old tree in (the old numbers of elements must never reach `Copy::number`: map those that stay, replace the others by null).
  Not carried: `AF`, `Phoneme` files, `AA`.
- An element that **lost** something below it (pages not taken) loses `ActualText`, `Alt`, `E`: they may tell the text of the pages that stayed behind.
- `StructParents` / `StructParent`: `PAGE_ONLY_HERE` and the lists of annotations take them off, but the copied **form and image XObjects still have the numbers of the old
  file** (a fault today). Take them off all copied objects of the set, then number anew.

**Joining** (`Merger`):

- A counter over the whole file gives each page, form XObject (`Stm`) with marked content and annotation (`OBJR`) its key: `StructParents` → an array of elements by MCID (null for holes; MCIDs over 100 000 → the item is dropped), `StructParent` → the element. One
  `/ParentTree` (a leaf with `/Nums`, or `/Kids` of 500 pairs when large) and `/ParentTreeNextKey`.
- `/StructTreeRoot /K` = one `/Document` element. Each part goes below it: a part whose single top element is `/Document` keeps it with `S` changed to `/Part`; any other part gets a new `/Part` around its top elements.
  With a single part in the whole file its tree stays as it is (a top `/Document` stays `/Document`).
- `/Lang`: that of the source's catalog goes onto the `/Part` when the element has none; into the new catalog when all tagged parts have the same one.
- `/RoleMap`: joined; when a source maps a role otherwise than an earlier one, its role gets a new name (`Name_2`) in its map (also as a target of other entries) and in `S` of its elements. A role used by an element without an entry while an earlier source maps that name also conflicts. `/ClassMap` the same way with `C`.
- `/Namespaces`: the namespace dictionaries (copied) of all parts in one array.
- `/IDTree`: the `/ID`s of a part. When one of them is taken already, all of the part get a prefix (`m2-`), in `/ID` and in the `/Headers` of the attributes (an array of byte strings that name table headers). Write the tree new, sorted.
- `/MarkInfo`: `Marked true` as soon as one source is tagged; `Suspects true` when a part had it or when the file has pages of a source without tags.
- `/ViewerPreferences /DisplayDocTitle` and the metadata are not part of this issue.

### Tests

Sources made with lopdf as in `edit_merge_tests.rs` (its helpers may be made `pub(super)`):

- layers: hidden by `/OFF`, by `BaseState OFF`, through `OCMD`, in a form XObject, on a widget, a link and a stamp; rendered with PDFium before and after (`look`), one source with and one without layers, page taken twice (one layer, not two), damaged `/OCProperties`;
- attachments: two sources with the same name (same data, other data), a tree with `/Kids`, a non-ASCII name, an external file, a damaged tree;
- tags: a function `assert_tagged(bytes)` that checks the whole merged file in both directions: every MCID of every page's content (parse the operators) and of every tagged form leads through `StructParents` → `ParentTree` to an element whose `/K` has that MCID on
  that page, every `/P` / `/K` pair agrees, no key is used twice, no reference to nothing, no element of a page not taken; roles, classes and IDs in conflict; part of the pages; a page taken twice; links and widgets with `OBJR`; cycles, a missing `/Pg`, direct elements;
- all sources encrypted; the merged file merged again;
- the merge of a file with none of the three gives the same bytes as before (no empty `/OCProperties`, `/Names`, `/MarkInfo`).

Documentation: `docs/organize.md` → *Merge Files* (*Not carried*), the head comment of `merge.rs`.
