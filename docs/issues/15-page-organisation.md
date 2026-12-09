# Organize: insert, delete, extract, move, rotate pages

Organize ribbon tab and Thumbnails context menu: insert pages from another PDF or blank, delete,
extract to a new PDF, move (drag in Thumbnails), rotate. Everything through PDFium (import pages, delete, move, rotate, blank page) – one engine, no second library holding the document.
Undoable until saved.

> **Trap (#26):** `PdfiumBackend::trim_caches` reopens a document from its file to free the PDFium caches; it must skip documents with unsaved changes (add that check when the document becomes editable).

> **Plan first:** edited documents are written as an incremental update on the base bytes (#12, `11-typewriter.md`);
> page operations have to fit that write path (or save before / after them) – decide it in this issue's plan.

## Implementation plan (v0.4.0, with #60)

Decided before any code. **Supersedes "everything through PDFium"** in the text above: PDFium never edits a
document in this program (see `docs/architecture.md` → Typewriter); page operations are written by `lopdf` into
the same one incremental update the annotations use, and PDFium only **reloads** the composite
(*base + tail*, as after every annotation change). Undo, dirty state, Save / Save As and the memory model stay
as they are.

### 1. How a page operation is written (decision)

- The session (`pdf/edit.rs`) gets a **page model** next to the annotation entries:
  - `slots: Vec<Slot>` – append-only. A slot is the *identity* of a page for the life of the session:
    `Base(ObjectId)` (a page of the file), `Blank { width, height }` or `Imported { set, local id }` (see 4).
  - `PageState { order: Vec<usize> (slots in view order), turn: BTreeMap<usize, u16> (extra clockwise turn
    of a slot, 0 / 90 / 180 / 270) }` – small, `Clone + Eq`. A deleted page is a slot that is not in `order`.
  - Every page operation is "compute a new `PageState`": rotate, delete, move, insert (appends slots and
    puts them into `order`). **Undo = set the old `PageState`** (the inverse of every operation is the same
    operation), so there is one code path for do / undo / redo.
- `tail()` writes the page state: 
  - `order` equals the base order: the tree is not touched; a changed `turn` rewrites only that page's
    dictionary with `/Rotate` = (own or inherited) + turn.
  - otherwise the **root `/Pages` object is rewritten flat** (same object id, so the catalog needs no
    change): `/Kids` = the pages in order, `/Count`; the other keys of the old root dictionary stay (they are
    inherited by the pages). Every page whose `/Parent` is not the root is rewritten with `/Parent` = root and
    the inheritable keys (`Resources`, `MediaBox`, `CropBox`, `Rotate`) **materialised** from its old parent
    chain (pages that already hang from the root are not rewritten). Intermediate `/Pages` nodes stay in the
    file, unreferenced.
  - `scan` takes pages with `doc.get_pages()` as now; the old tree is read once, from the base.
- What is *not* adjusted (documented as limits, issues created where worth it): `/PageLabels` (keyed by
  index), page-number based `/Dests` of other programs; outline items, links and named destinations name page
  **objects**, so they follow a moved page by themselves and a deleted page's destination just stops working
  (the file keeps the dead page object until #60).
- A **certified** document (`certified()`; DocMDP) is warned before any page operation, like annotations.
- Page operations need the edit session, so the first one prepares it exactly like the first typewriter
  click (`Phase::Preparing`, queued action `Queued::Pages(..)`). Refusals as for annotations (damaged file,
  encrypted without password, no permission: `/P` assemble bit for organise instead of the annotate bit).

### 2. Identity, renumbering, caches (decision)

- **Identity is the slot, not the index.** `AnnotKey` entries keep `page` = *slot*; the view index is
  `order.position(slot)`. `Listed` / `Annot::page()` towards the UI are **view indexes**, converted at the
  session boundary: `annotations()` lists only entries whose slot is in `order`; `apply(Some(key), annot)`
  takes the page from the entry (it ignores a stale `annot.page` and writes the current view index back into
  the returned `Applied`), `apply(None, annot)` converts the view index to a slot. So the old annotation
  steps of the undo history stay valid after a page was moved (they name keys, not pages).
- **One undo stack**: `Step` becomes `Annots { changes }` or `Pages { before: PageState, after: PageState }`;
  the history is linear, so a page step is always undone before the older annotation steps whose pages it
  deleted. `DocEdit::unsaved` also compares `PageState` with the one of the last save (`Saved` gets it; the
  snapshot carries it).
- The worker answers a page operation with `Edited::pages_changed: Option<Reorganised { sizes: Vec<PageSize>,
  from: Vec<Option<usize>> (new view index -> old view index, `None` = new or rotated page, so its pictures
  are dropped), annots: Vec<Listed> }>`. The UI applies it in one function, `DocView::reorganised`:
  - `pages` = `sizes`; `revisions`, `thumb_failed`, text cache (`TextState`), `previews`, **tile cache and
    thumbnail cache are re-keyed** through `from` (`TileCache::rekey`, keeps the LRU order; entries of `None`
    pages are dropped) – a moved page keeps its pictures, nothing is rendered again for it;
  - pending tile / thumbnail requests are cancelled (they name old indexes);
  - the current page follows the page object (`from` inverse), selection and caret are cleared, an active
    Find is run again, the Comments pane list is replaced by `annots`, the Bookmarks outline is asked for
    again (PDFium's page indexes of the destinations changed), `DocEdit.notes` are replaced by `annots`
    (keys unchanged), the box being typed (`Active`) is finished first (a page operation is a command, like
    any other that finishes the box);
  - in the worker: `Editing::checked` (pages whose size / annotation count were compared with PDFium) is
    **cleared**, `source.pages` is updated and `touched` cleared.
- After the reload the worker compares the page count and the size of the first, the last and every changed /
  inserted page with the session (not every page: each touched page costs PDFium ~0.5 MB, #26); a mismatch
  takes the operation back (`PageState` restored) and answers with an error, like `Mismatch` for annotations.

### 3. Undo and the #26 trap (decision)

- `trim_caches` already reopens a document **with a session** from memory (`reopen_edited`, base + current
  tail), skipping the "page count / stamp differs" test, so a document with unsaved page operations is never
  reopened from its file. What the page operations add: `source.pages` / `touched` (above) must follow the new
  page count, and a **test** (small `cache_limit`, `min_pages`) must show that after a delete the trim
  reopens the composite with the **new** page count and renders the right page. After a save the session is
  still the truth (no rebase), so nothing changes there.
- The file is not touched until Save; Save writes *base + tail* as now. Dirty = `PageState` differs from the
  last save or annotations differ (undoing everything makes it clean again).

### 4. Steps and the checkpoints (advisor at each)

1. **Rotate and delete** (checkpoint A after the plan: the page model, `tail()` writing, the unit tests of the
   written file; checkpoint B after the UI renumbering – `reorganised`, undo / redo, dirty). Organize tab
   (Rotate Left / Right 90°, Delete), Thumbnails context menu + Delete key, multi-select in Thumbnails
   (Ctrl / Shift click; the pane has none yet) and the page-range form for Delete. Delete of every page is
   refused; a confirmation is not asked (undoable).
2. **Move** (checkpoint C): drag in Thumbnails (drop line between thumbnails, drag of a multi-selection
   keeps its order) + Move to… in the menu. Pure function `move_pages(order, pages, to)` tested.
3. **Insert, blank page, extract** (checkpoint D): 
   - *Insert from PDF*: the other file is read on a thread of its own (like `prepare_edit`) into an
     **import set** (`ImportedSet`: its objects renumbered to a private 1..n range, one shared pool per
     insert operation so the fonts of 50 pages are stored once; Link annotations, form widgets, `/Parent`,
     `/StructParents`, `/B` dropped; other annotations and their popups copied). Their object ids are
     **reserved once** (see "Corrections after review", 3) so a page id never changes. Dialog (tool window):
     file, page range, before / after current page. Encrypted source: refused with a message (follow-up
     issue); damaged source: lopdf reconstruction accepted (read only).
   - *Blank page*: size of the page it follows (unrotated), `/Contents` omitted.
   - *Extract*: **not an edit** – a job on its own thread from a `Snapshot` (as Save), writes a **new file**
     of the selected pages (current order and rotation, unsaved annotation changes included) with the
     cleaned-copy writer of #60 (below), Save dialog, document stays as it is. Optional "delete the pages
     after extracting" is left out.
   - Imported annotations are drawn by PDFium but are not listed / editable (no keys); documented, issue.

### 5. #60 – cleaned copy (same release)

- `pdf/clean.rs`, pure and tested: `clean(bytes: &[u8], password, keep: Option<&[usize]>) -> Vec<u8>` loads the
  composite (*base + tail*, lopdf follows `/Prev`) into a `Document`, then
  1. if `keep` is given (extract), rebuild the flat tree from those pages;
  2. **neutralise references to dead pages**: every `Reference` to a `/Type /Page` object that is not in the
     final tree becomes `Null` (outline / link `/Dest`, annotation `/P`, `/Dests`): otherwise one bookmark
     would keep a deleted page and its text alive through `prune_objects`;
  3. `prune_objects()` (everything unreachable from the trailer – deleted pages, replaced `/Contents`, old
     annotations and appearance streams, old `/Info`), drop the trailer's `/Prev` and `/XRefStm`,
     `/Metadata` stays (it is current): only unreferenced objects go;
  4. `renumber_objects()`, save with object streams + compressed xref when lopdf offers it (smaller file),
     one cross-reference table, no previous revision.
- **Encrypted files** (opened with a password): lopdf decrypts on load and keeps the `EncryptionState`; the
  copy is written with `doc.encrypt(&state)` – same keys, passwords and permissions. A test round-trips
  AES-128 and AES-256 files from `edit_tests`' helpers and opens the result with the password.
- **Signatures**: a rewrite invalidates them. Detect `/Sig` fields with `/ByteRange` (and DocMDP) before the
  command writes anything and ask first (Continue / Cancel); the copy is written *without* the signature
  value being kept valid – documented.
- UI: Home → **Save a Cleaned Copy…** (File-level command next to Save As), runs on its own thread with a
  progress / cancel status like Save; the memory is the composite plus lopdf's objects (document ×~3 –
  measured on the synthetic 150 MB scan of #63, noted in `docs/saving.md`). The open document is not changed.
- **Test (required):** build a file, type a Typewriter text and delete it, delete a page that has its own
  unique text and a bookmark pointing to it, save; the cleaned copy must **not contain** the strings in the
  bytes **nor in any decompressed stream** (walk every stream with lopdf's decompression), while the
  normal Save of the same document still contains them (proves the test can fail); the copy opens in
  PDFium with the right page count and renders.

### 6. Documentation, release

README overview line, `docs/organize.md` (user's view), `docs/saving.md` (cleaned copy; the sentence that
saving does not remove secrets), `docs/architecture.md` (Page organisation, Clean copy), `docs/history.md`,
`docs/roadmap.md`, `docs/reuse.md` only if something moved. Lang keys in en + sk. Release v0.4.0 per
`docs/releasing.md` (the owner runs the script; Claude prepares notes and the version bump on request).

### Corrections after review (these override the text above)

1. **Rotation and the annotation frame.** Annotation values are kept in the *base-slot* frame (as
   `scan` reads them, `/Rotate` of the file); that frame never turns. A page with `turn != 0` is **read-only
   for annotations**: its entries are listed with `Access::View` (comments are shown, the Comments pane jumps
   to the page, the typewriter does not select them), and new annotations are refused on it (status message
   "turn the page back to comment"). Because the history is linear, a page step is always undone / redone
   before the older annotation steps of that page, so **an annotation step is always applied at the turn it
   was made at** – no value ever crosses a frame, nothing needs converting, `current == original` compares
   exactly (no float drift). `tail()` writes annotations with the **base** geometry and the page with
   `/Rotate` = base + turn (a box made before the turn is drawn turned with the page, which is what PDFium
   shows and what "text turned against the page" already means). Required test: rotate a page that has a new
   typewriter box, undo the box (the rotation first), redo, rotate back, undo everything: not dirty, empty
   tail.
2. **Pages in flight.** (a) `apply_edit` derives the pages to check and report from `session.page_of(key)`
   mapped to the *view index*, never from `change.after.page()`. (b) Render, thumbnail and `page_text` jobs
   sent before a page operation can finish after it: `RenderSpec` and the text requests carry a per-document
   **`layout` generation** (bumped by every page operation, re-keyed pictures get the new one); a response
   whose generation is not the document's is dropped. (c) A page operation goes through the same outbox as
   the annotation changes (ordered); it is refused while anything is `waiting`, and while one is in flight
   the UI starts no annotation change (status "busy"; the round trip is milliseconds).
3. **Inserted and blank pages.** They are written with **all four inheritable keys explicit**
   (`Resources`, `MediaBox`, `CropBox` when needed, `Rotate`); a blank page gets `/Resources << >>` and
   `/Rotate 0`; an imported page gets them materialised from the source's parent chain before it is copied.
   **Object ids of an import set are reserved when it is made**: first free id after everything reserved so
   far (base `/Size`, earlier sets), kept for the session (an undone insert leaves a gap that is simply not
   written). `tail()` sets `update.max_id` past the reserved ranges before it allocates annotation objects.
   So `pages[slot]` of an imported slot has its id, geometry and `/Annots` like a base page, and **typing on
   an inserted page is allowed** (its dictionary is written with the new `/Annots`).
4. **#60: dead references.** Live set = the pages of the tree and the annotations in their `/Annots`.
   Dead = page objects outside the tree, annotation-shaped objects (a dictionary with `/Subtype` and `/Rect`)
   outside the live set, struct-tree `/OBJR` / `/Pg` of dead things. **Every reference to a dead object is
   removed** (replaced by `Null`; `Null`s are filtered out of arrays – `/Annots`, `/Fields`, `/Kids`, `/K`; a
   field whose widgets are all dead is dropped from `/AcroForm /Fields`): `/IRT` replies, `/Popup`, `/P`,
   outline and link destinations, field values. Then `prune_objects`. The required test also has a form
   field and a reply (`/IRT`) on the deleted page and a bookmark to it.
5. **#60: encryption.** The trailer `/ID` is kept unchanged (the key of R<=4 depends on it). An encrypted copy
   is written **without object streams** (no double-encrypted strings). Proof by test: an annotation
   `/Contents` string and the page text are read back through PDFium with the password. A first small test
   proves that lopdf loads *base + tail* following `/Prev` (the plan relies on it).
6. **Process.** The plan is committed first (`Refs #16`); step commits use `Refs #16`; `Closes #16` /
   `Closes #60` only on the finishing commits. Follow-up issues (PageLabels not adjusted, annotations of
   inserted pages not listed, encrypted insert source, turned pages read-only for annotations) are created
   when the step that causes them is done.
