# Protect: Redaction (mark and permanently remove text and graphics)

## What

Black boxes drawn over text do not remove the text. A real redaction removes the content under the marked area.
PDF-XChange *Redact* (mark, review, apply) is a main reason people buy an editor.

## Acceptance criteria

- A marked name is gone from the text layer, from search, from the file bytes of the written copy (grep of the raw
  and decompressed streams) and from the page structure; the visible page differs only inside the boxes.
- Tests with text in several encodings, an image, a Form XObject and an annotation under the mark.

## Design (approved by the owner, 2026-12-20)

### Principles

1. **Fail closed.** Whatever the code does not fully understand is not guessed: the page is *rasterised* (replaced by a
   picture of itself with the areas painted over). If that is impossible too, no file is produced.
2. **Always a new file through the cleaned copy** (`src/pdf/edit/clean.rs`), never an incremental update: an appended
   revision keeps the old text in the bytes. The original is not changed.
3. **Own copies.** A content stream, form or picture used elsewhere is copied before it is changed, so other pages stay
   as they are – and the original leaves the file when nothing uses it any more.
4. **Verified by reading the result again**, with our interpreter (part A) and with PDFium (part B).

### Part A – the core (`src/pdf/edit/redact/`, pure: no engine, no UI)

Interface (names may change, the split may not):

- `Areas = BTreeMap<usize, Vec<UserRect>>`: page as shown (0-based) → rectangles in the **unrotated** user space of the page.
- `check(bytes, password, &areas) -> Result<Survey, EditError>`: changes nothing; the pages that have to be
  rasterised **with the reason** (an enum, translated by the UI), what will be removed (characters, pictures, comments,
  form fields, links) and the number of signatures that become invalid.
- `apply(bytes, password, &areas, &rasters) -> Result<Redacted, EditError>`: the new file and the report. `rasters`
  holds the pictures (RGB, width, height) of the pages that need one. A page that needs one and has none is an
  **error that names the pages**, never a silent pass. The core paints the areas black in the pixels itself.
  `apply_forced` also takes pages that have to become pictures although the core needs none (another program still
  finds something in an area).
- `verify(bytes, password, &areas) -> Result<Vec<Leftover>, EditError>`: what is still found in an area of a written file.

What happens with each kind of content:

- **Text:** a glyph whose cell (advance width × ascent..descent of the font, through text matrix, CTM, `Tz`, `Ts`, `Tc`,
  `Tw`) meets an area is removed whole; the rest stay in place – the removed advance becomes a `TJ` offset.
  Also in render mode 3 (the OCR layer) and in hidden optional content. `'` and `"` are split into their parts.
  Font encodings: simple fonts with `/Widths` (or a standard-14 font with known widths) and Type0 with `Identity-H`
  are rewritten; other CMaps, vertical writing, Type 3, text used as a clip (modes 4–7) → raster, unless no
  possible position of the text can meet the area. The same where programs place text differently: widths after
  `/LastChar`, two widths for one CID, a form that relies on the `Tz`, `Ts` or `TL` around it (PDFium starts without).
- **Fonts and patterns** that nothing that stays uses go too: the code map of a font made for one word names its letters.
- **`/ActualText`, `/Alt`, `/E`, `/T`:** dropped from a marked-content sequence (inline and through `/Properties`)
  that lost something, from the structure elements of its `MCID` and from their ancestors.
- **Pictures** (XObject and inline): a picture wholly inside goes; otherwise the pixels under the area (inverse of the
  CTM, grown by one pixel) are overwritten in the samples **and** in `/SMask` / `/Mask`. Decoded: Flate, LZW, DCT,
  raw, 1–8 bits, Gray / RGB / Indexed / ICC with 1 or 3 components; anything else (JBIG2, JPX, CCITT, CMYK, 16 bits …) →
  raster. `/Alternates`, `/OPI`, `/Metadata` of a changed picture are dropped. Pixels larger than 2.5 points are
  divided into smaller ones first, or a page drawn by a few of them would go black far around the area.
- **Paths:** one with no edge in the area stays (it is outside, or an even background). Wholly inside: removed.
  Straight lines and axis-parallel rectangles are cut; everything else that has an edge in the area → raster. The
  same for clip paths: rectangles are cut (a code may be drawn as a clip of bars), one of another shape with an edge in
  the area → raster. Line width counts. A thick line (over 1.5 points) that only passes an area is not cut – the gap
  would be wider than the area – but drawn through a clip path without the area.
- **Form XObjects:** followed recursively with `/Matrix` and the inherited resources, rewritten as a copy for this use;
  a cycle or a depth over the limit → raster.
- **Shadings, tiling patterns, soft masks of a graphics state** that can paint in the area → raster.
- **Annotations:** any whose `/Rect` (or `/QuadPoints`) meets the area goes with its popup and replies. A widget takes its
  **whole field** (value, default, all widgets on every page, another field of the same name) with it, and `/XFA` of the
  form goes too. A value or an attached file goes also where something else names it (`/Perms`, the list of attachments).
- **The page:** a redacted page keeps only the known entries of its dictionary (no `/Thumb`, `/PieceInfo`, `/Metadata`,
  `/AF`, private keys). At the end a black rectangle is drawn over each area, outside every `q` of the old content.
- **Shared resources:** what was removed leaves the file unless a page, a form or an annotation still **draws** it; a
  name in a shared or inherited dictionary does not keep it. An appearance or a Type 3 glyph without resources of its own
  keeps what it takes from those of the page.
- **Rasterised page:** the content becomes one picture; annotations outside the areas stay; the structure elements
  of the page lose their texts.

Traps in the existing code:

- `lopdf::content::Content::decode` **silently ignores** an unreadable rest of a stream: text after it would stay. Use
  the strict decoding; failure → raster.
- The streams of a `/Contents` array are one stream: an operator or `BT … ET` may go over the border. Join them with a
  white space between, write one stream. Resources may be inherited (`pages::inherited_raw`).
- A damaged file is refused like in `rewrite` (`EditError::Damaged`); encrypted files stay encrypted. So is one whose
  page tree PDFium and `lopdf` count differently (a wrong `/Type`): the area would be taken for another page.
- `lopdf` gives back what a filter decoded before an error as if it were all: the filters are read by `decode.rs`, which
  wants the data to end properly (a wrong checksum after the end does not matter).
- Every loop over file data needs a limit (decoded size, depth, operations); a limit reached → raster.
- Objects replaced in the document leave the file only when nothing refers to them – check the bytes in the tests.

### Part B – marking and applying (after #132, UI)

- *Protect → Redact*: a rectangle, the selected text, *search and mark* with a list to review. Marks are `/Redact`
  annotations, can be saved and removed. Marks of text are a little lower than the line, so they do not take the next one.
- *Apply* asks for a new file, shows the survey first (pages that become pictures and why, signatures that end), renders
  those pages at 300 dpi without annotations on the PDFium worker and runs the core off the UI thread.
- After writing: `verify` + the text PDFium extracts from the areas. Something left → that page is rasterised and checked
  again; still something → **no file**, an error. The result opens in a new tab.
- Marked strings found in bookmarks, document properties or attachments are shown, with an offer to clean the
  properties. The rest is #111 (Sanitize).

### What the feature promises

Only what is verified: the content under the marks is not in the new file. The documentation says openly what it does **not**
cover: the width of a box can hint at the length of a word, the same text elsewhere in the document or in other
files stays (also in bookmarks, names of link targets, article titles, scripts, document properties and attachments that
are not a comment in an area), an embedded font that other text still uses lists the characters it was made for, a comment
that only talks about the text stays, and the original file is not changed. Next to an area an edge of a cut shape may
differ by a pixel in shade. A glyph goes when its cell – the height of the font, not its ink – meets an area, so an area
that reaches into the next line takes letters of it.

### Review

An independent Opus agent that knows the issue and the code but not this reasoning tries to get the text back: old
revisions, decompressed streams, encodings, nested forms, masks, shared objects.

_Roadmap: Phase 9 – Protect: redaction and signatures (`docs/roadmap.md`)._
