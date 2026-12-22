# Export to Word: keep the pictures of the pages

## What

*Convert → Export to Word* (#121) writes only text. The pictures should be in the file, between the paragraphs where they are
on the page.

## Acceptance criteria

- A document with a figure between two paragraphs exports to a DOCX where the figure sits between the same paragraphs; the
  same for RTF and HTML.
- A scan with an OCR layer exports the text only.
- A logo in the header of every page is left out together with the running lines.

## Design

### 1. The worker: `Request::PagePictures { doc, page }`

- New request, answer `Response::PagePictures { doc, page, result: Result<Vec<PagePicture>, PdfError> }`,
  `PdfBackend::page_pictures` with a default of none. **All the places of `StyledText`** need the twin: `page_bound`,
  `failure`, the service method, the worker's dispatch, `opening.rs`. Priority as `page_text_styled`.
- `PagePicture { rect: TextRect, width, height, rgba, opaque }`: the box in the space of `PageText` (top left, after the
  page rotation, points), the pixels as they are seen.
- Use what `pdf/pictures.rs` has: the `Walk` finds images also inside forms, cut to their clip, `group_boxes` joins the
  strips of one picture, `picture_render::render_kept` draws the given objects **alone** on a transparent
  background (so soft masks, clips, rotation and colour spaces are right). A group is one picture. When the objects cannot be
  isolated, the picture is skipped; what lies around it must not be exported.
- Do not go through `pictures_of` (it classifies for the dark pages, which costs a drawing per picture); share the walk.
- Resolution: the pixels of the image over its box, never more than 220 dpi, never enlarged, at most 4 million pixels.
  `RenderSpec` = the whole page at that scale with `tile` = the box, no dark mode, `Turn::R0`.
- At most 64 pictures per page, the largest first.

### 2. Which pictures (pure, `src/textflow_pictures.rs`)

`wanted(boxes, text, page_size) -> Vec<usize>` is called in the backend before anything is drawn (it reads the plain text of
the page only when there is a picture):

- out: a side under 4 pt or both under 14 pt (rules, bullets), or outside the page;
- out: at least 80 % of the page (a scan or a background, with or without an OCR layer);
- out: letters over it cover 10 % or more of its area, or at least 40 letters have their centre in it (a scan in
  parts, a coloured box behind text). The words are exported as text anyway.

### 3. Encoding (`textflow_pictures.rs`)

- PNG (`png` crate); for an opaque picture also JPEG quality 85 (`jpeg-encoder`), taken when under two thirds of the PNG.
- Not on the UI thread: the window hands the pixels of a page to a thread and goes on when the answer has come (the
  job already is a small state machine: text → links → **pictures** → encoding → next page). The command line
  encodes in place. Raw pixels of more than one page are never held.
- Total 50 MB; what does not fit is left out and **counted**, and the final message says so.

### 4. Into the flow (`textflow.rs`)

- `Kind::Picture(usize)`, an index into `Flow::pictures: Vec<FlowPicture>` (`Arc<[u8]>`, `PictureFormat::{Png, Jpeg}`,
  size on the page as whole EMU so `Eq` stays). The block has no text; every `match` on `Kind` and every place that
  looks at `blocks` (`is_empty`, `continue_paragraph`, normalising) has to be checked.
- `FlowBuilder::add_pictures(...)` belongs to the page added last. Identical bytes are stored once.
- With *leave out headers* on: a picture that is the same, at the same place (2 pt), in the outer 12 % of the height and on
  three pages or more is dropped (the rule of `textflow_edges.rs` for lines).
- `finish()`: the regions come from `reading_order(lines)` as today. For a picture, look at the regions its box
  overlaps in x:
  - text columns side by side (two or more) above or below it and nothing beside it → the lines of the page are divided at the
    centre of the picture and both halves ordered on their own, the picture between;
  - otherwise the one region it overlaps most: it is cut at the picture (lines whose centre is above / below its centre), the
    picture between as an `Item` of its own;
  - none → after the last region that starts above it (as `Item::Turned`).
- A paragraph that goes on below the picture stays **one** paragraph (`last_flow` is not moved by a picture, as for turned
  text); the picture follows it.
- A page without pictures must give the same flow as before, byte for byte: all existing tests stay unchanged.
- A page with a picture only still counts as a page without text; a document with pictures only is written.

### 5. Writers (`textflow_write.rs`)

- Size as on the page, made smaller in proportion to fit the text area (451 × 680 pt).
- **DOCX:** `word/media/imageN.png|jpeg` once per picture, a relationship per picture, `<Default Extension>` for the
  types that occur, an inline `w:drawing` (`wp:inline`, `a:graphic`, `pic:pic`; unique `wp:docPr id`, namespaces
  declared) in a paragraph of its own. Links already use `rId…` numbers: no collisions. PNG and JPEG are stored in the
  ZIP without a second compression only if the writer supports it simply; otherwise deflated is fine.
- **RTF:** `{\pict\pngblip|\jpegblip\picwN\pichN\picwgoalN\pichgoalN <hex>}`, lines of 128 digits.
- **HTML:** `<p><img src="data:image/…;base64,…" width height alt=""></p>`; look for an existing Base64 function first.

### 6. Setting

`Config::word_pictures` (default on), a check box *Keep pictures* in the Layout row of the window, `--no-pictures` for the
command line (`cli.rs`, its help text). Correct the strings that say pictures are not carried over (`word.note`), en and sk.

### Tests

Pure: every rule of *Which pictures*; the place of a picture (between paragraphs, in the left of two columns, across both
columns, beside text, at the top and the end of a page, a paragraph going on below it); header logo; one stored copy; the
size cap; the writers (read the DOCX back with `update::unzip`, parse every XML part, relationships match the media files).
With PDFium (`edit_textflow_tests.rs` shows how): a page with a figure between two paragraphs, a full-page picture with
an invisible text layer, a rotated page, a picture with a soft mask, a picture inside a form, strips.
