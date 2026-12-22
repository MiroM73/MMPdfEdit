# XFDF: exchange the data of stamps, pictures and attached files

## What

XFDF export and import (#102) carry text boxes, callouts, markup, notes with replies and states, and shapes. Stamps,
pictures and attached files are written with their page, place, icon and comment only, **without** the picture or file
data, and are counted as *not supported* on import.

## Acceptance criteria

- A document with an attached file, a picture (PNG with transparency, JPEG with an EXIF turn), a text stamp and a turned
  stamp: exported, imported into the clean document, it looks the same (PDFium render) and the attached file comes out
  byte for byte the same.
- The same file imported again adds nothing.
- A hostile file (huge data, decompression bomb, deep or endless nesting, a file name with a path, a form with an action)
  does no harm: the comment is refused or cleaned, the rest of the file is imported.
- Files of other programs (`<imagedata>` with a data URL, `<appearance>` with an image, `<data>` not compressed) import.

## Implementation plan

### 1. The format (ISO 19444-1 and what Acrobat writes)

- Attached file: attributes `file` (name), `mimetype`, `size`, and the child
  `<data MODE="raw" encoding="hex" length="N" filter="FlateDecode">…hex…</data>`. **raw = the bytes as stored in the PDF
  stream** (the filter is still to be undone), *filtered* = already decoded. `length` is the number of stored bytes.
  Encoding `ascii` exists too.
- Stamp: `<appearance>` holds **base64 of an XML text** that describes the `/AP` dictionary:
  `<DICT KEY="AP"><STREAM KEY="N">…</STREAM></DICT>` with the elements `DICT`, `STREAM`, `ARRAY`, `NAME VAL`, `INT VAL`,
  `FIXED VAL`, `BOOL VAL` (`true`/`false`), `STRING VAL`, and in a stream
  `<DATA MODE="RAW" ENCODING="HEX">…</DATA>`. The entries of a `STREAM` are its dictionary, `KEY` names an entry (elements in an `ARRAY` have
  none). Compare names of elements, attributes and MODE / ENCODING values without regard to case. Look at
  `FDFAnnotationStamp` and `FDFAnnotationFileAttachment` of Apache PDFBox for how another reader takes them (read for the
  format, do not copy code).
- Some programs write `<imagedata>data:image/png;base64,…</imagedata>` (or bare base64) in a stamp.

### 2. The item

- `xfdf::Item` gets `data: Option<ItemData>`:
  `File { name, bytes: Arc<Vec<u8>> }` (decoded), `Image(Arc<EncodedImage>)`, `Form(Arc<StampForm>)`. The derives of `Item` stay
  (`Clone, Debug, Default, PartialEq`).
- `collect` is also what the summaries and Print Summary use: it must stay cheap. `comments_of` stays without data; a new
  `comments_with_data(bytes, password)` (used **only** by the export, `comment_file` with `CopyOutput::Xfdf`) fills `data`.
- New module `src/pdf/xfdf_data.rs` (pure, tests in a file of its own; `xfdf.rs` is over 800 lines, add no more than the
  calls to it): `<data>`, `<appearance>`, `<imagedata>` in both directions. `textflow_write_pictures::base64` encodes;
  write a small strict decoder (ignores white space).

### 3. `StampForm`: an appearance outside of a document

- A tree of `lopdf::Object` whose streams stand in place instead of references: wrap it in our own type, e.g.
  `enum Node { Plain(Object), Array(Vec<Node>), Dict(BTreeMap<Vec<u8>, Node>), Stream(BTreeMap<Vec<u8>, Node>, Arc<Vec<u8>>) }`.
- `StampForm::take(doc, id) -> Option<StampForm>`: follows references; limits: depth 16, 50 000 nodes, a byte budget; a
  reference that leads back into its own chain (a cycle) or to a `/Page`, `/Pages`, `/Catalog` ends as null.
- **One list of what is allowed, applied on export and on import** (allow list, not a list of bad keys). Form
  XObject: `Type Subtype FormType BBox Matrix Resources Group Filter DecodeParms`; image: `Type Subtype Width Height ColorSpace
  BitsPerComponent Decode Interpolate ImageMask Mask SMask Matte Intent Filter DecodeParms`; `Resources`: `ExtGState ColorSpace Pattern
  Shading XObject Font ProcSet` (no `Properties`: a layer refers to its document). Below fonts, colour spaces, patterns, shadings and graphic states everything
  passes except the keys `AA A JS Metadata PieceInfo LastModified OC StructParent StructParents Parent OPI Ref PS F FFilter FDecodeParms AF`
  (careful: `F` and `A` mean something else in no allowed place, `F` in a stream dictionary is an **external file** and must go).
  `XObject` only of the subtypes `Form` and `Image`. The root has to be a form with a valid `BBox`. Our own `MMWrap` holds a reference and is
  rebuilt, see turned stamps.
- `Length` is written as others expect and never trusted on import. Data goes as stored (`RAW`), with its `Filter`.
- `add_to(&self, doc) -> ObjectId`: every stream becomes an object of its own; identical nested streams are written once.

### 4. A stamp with a form

- `StampLook::Form(Arc<StampForm>)`: a new look, treated like `Image`: `stamp_ap::subject` gives `Stamp`, the clipboard may copy it, `can_turn` is true, the
  comments pane shows a stamp, `editing.rs` counts its bytes for Undo. Find every place with `grep "StampLook::"`.
- `stamp_ap::appearance` (`draw_upright`): the form is written once per `Arc` (like `Images`) and drawn upright in the box. It already
  has its own `Matrix` for the turn of the page it came from, so **do not** wrap it in another form for an unturned stamp: its object is the `/AP /N` itself, readers
  fit it to the `Rect`. Only a turned stamp goes through `wrap`.
- **Opacity:** a stamp of ours has `/CA` *and* the opacity in the graphic state of its form. The import takes the `opacity` attribute into
  `Stamp::opacity` (written as `/CA`) and does not put it in the form again.
- **Turned stamps (#132):** `/MMStamp` (angle, size) is what makes it turnable after import. Another program must see the turned look too.
  So `<appearance>`
  is the whole (outer) form as it is, `mm-angle` / `mm-size` are written beside it, and on import, when they are valid (as `read_turn`
  checks) and the outer form has the structure `wrap` makes (exactly one XObject `Orig`), the inner form becomes the `StampForm`
  and `angle` / `rect` are set as `read_turn` gives them. Otherwise the outer form is imported with angle 0.
- `rotation` is a standard attribute: other programs use it for their own turns. Leave it as it is handled today.

### 5. Import (`edit/xfdf_import.rs`)

- `import_one`: `parse::annotation` cannot read a stamp without `/AP` or a file without `/FS` as `Full` (it gives `Other`), so items with `data` get a branch of their own **before** it:
  build `Annot::Stamp` / `Annot::Attachment { file: AttachedFile::New }` with `parse::…` helpers for the box (`shown_at` with the flags),
  comment, colour, icon. Then the same end as the others (`apply`, author, date, name).
- An element without data stays *not supported*, as before.
- Attached files: name through `attach::safe_name`, size at most `attach::MAX_FILE`, nothing is opened or run. The declared
  `length` / `size` are not trusted. FlateDecode with a limit (`flate2` read `take(limit + 1)`); other filters → not supported.
  When the data says `filter="FlateDecode"` but MODE is `filtered`, it is already plain.
- `<imagedata>`: PNG or JPEG through `EncodedImage::from_file` (`max_side` 0 – its pixel limit applies). When a stamp has both, `<appearance>`
  wins if it can be read, else `<imagedata>`.
- Data is decoded in `xfdf::read` (it runs on the thread `xfdf-read`, not on the UI thread and not on the worker).

### 6. Limits

- `xfdf::MAX_BYTES` is 20 MB and is also what form data uses (`formdata::MAX_BYTES = xfdf::MAX_BYTES`): give form data its own 20 MB and raise the
  limit for comments to **256 MB**. Decoded data of all items together: at most 512 MB (`MAX_FILE` = 256 MB for one), more → the items after it are without data.
- Export: the file must be importable again. The stored bytes of all items may make at most about 240 MB of text (hex doubles a file; hex in base64 makes 2.67×); what does not fit is written without data.
  **The user has to be told**: the export reports how many comments were written without their data, in the message at the end (find how `CopyFailure` /
  the *saved* message of `saving/copies.rs` works; `Ok(n)` is used for skipped OCR pages there, do not mix the two up).

### 7. Texts and tests

- `lang/en.lang` + `lang/sk.lang` for the new message. Update `docs/comments.md` (*Export…*, *Import…*) – the sentence that says stamps have no data goes.
- Tests: the acceptance criteria above in `exchange_tests.rs` style (page turned by 0 and 90, `look()` of both files equal), a stamp of the program saved
  and exported (`Kept`), a round trip through our own writer and through hand-written files of other programs, the hostile cases, the limits, Undo of
  the import is one step, `essence` of the existing tests stays right.
