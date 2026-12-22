# Compare Documents: visual mode for scans

## What

Compare Documents (#124) compares the text. Two scans without a text layer cannot be compared, and a changed picture, stamp or line of a table is
not seen. A mode **Visual** compares what the pages look like.

## Acceptance criteria

- Two scans of one document, scanned separately (shift, turn up to about 2°, scale up to about 1 %, noise, another brightness), report no or nearly no differences.
- A scan with one changed paragraph and one inserted page reports exactly those two places.
- Previous / Next, the overlay, the report and the marked copy work as for the text.
- The text mode does exactly what it did.

## Implementation plan

### 1. Model (`src/compare.rs`)

The result stays a `Comparison`, so the list, overlay, report and marked copy need few changes:

- `Comparison` gets `visual: Option<Visual>`; `Visual { boxes: Vec<[Option<TextRect>; 2]> }`, parallel to `changes` (older, newer; `None` for whole pages). In visual mode `older` / `newer` are `DocWords` without words
  and the word ranges of a `Change` are `0..0`; `a_pages` / `b_pages` hold the pages. Check every method that goes over the words: `place`, `marks`, `text_of`, `counts`, `pages_of`, and `DocWords::page_words`.
- `place`: the box of the side. `marks`: one mark per box (no caret). Whole pages (`PagesAdded` / `PagesRemoved`): **a mark over each whole page** on the side that has it (sizes are needed: give
  `boxes` for it or keep the page sizes in `Visual`), nothing on the other side, where `show_change` goes to the page of the place.
- `Kind` in visual mode: ink only in the newer page → `Added`, only in the older → `Removed`, both → `Changed`. The box is painted on **both** sides at the same place of the paper.
- Boxes are in the space of `PageText` (points, top left, after the page rotation), clamped to the page.

### 2. The comparison (new, pure: `src/compare_visual.rs`, with `compare_visual_align.rs` for the registration; tests in files of their own)

Input: a function that renders page `p` of a side to grey at a given scale, page sizes, `cancelled`, `progress`. Nothing about the engine or egui.

**a) Fingerprints and page alignment.** Render every page small (long side about 200 px), reduce to 32 × 32 mean *darkness* after normalising the paper to white, blur a little, subtract the mean, normalise. Similarity = correlation, the best over shifts of −1…1
cells. Blank against blank = 1, blank against ink = 0. Pages of running text look alike at 32 × 32; check with realistic pages whether 32 is enough, else use 64 × 64 (and say so). Global alignment by dynamic
programming (match = similarity minus a threshold, gap = a small cost), not a longest common subsequence of equal keys: nothing is exactly equal. A pair below the threshold is never a match. When a page is quite different at the same place,
the result is *removed + added* pages. Memory: 32² bytes per page, the table is `f32` with one byte of trace; more than about 3000 × 3000 pages → a band around the diagonal. Neighbouring unmatched pages
are one entry (`Pages added: 4–6`).

**b) Registration of a pair.** Render both at 100 dpi of the paper (cap 4 million pixels, lower the dpi for large sheets), two pages in memory at a time. Pages of different size: the newer is laid over the older by the registration, not by the paper.
1. Grey levels: paper → 255, ink → 0 by percentiles, so brightness does not matter.
2. Turn: the difference of `enhance::skew_angle` (`ScanImage`) of both pages; a digital page gives 0.
3. Shift: correlation of the ink on a pyramid (1/8 → 1/1), ± 5 % of the page.
4. Refinement: ink blocks (about 64 px with enough ink) are searched near (± 6 px), an affine transform is fitted to their shifts by least squares, outliers dropped (median distance), two or three rounds. The changed places are the outliers and must not pull the page.
5. Guard: the transform is used only when it improves the match and is small (turn ≤ 5°, scale within 3 %); else the identity.
The newer page is resampled onto the older (bilinear). The inverse transform gives the box on the newer page.

**c) Differences.** Ink of A with no ink of B within *r* pixels (r ≈ 2 at 100 dpi, a distance from a dilation), and the other way round; ink = darker than a level from Otsu with a least contrast, with a hysteresis so a line that is a bit lighter in one scan is no difference. Additionally the mean of
blurred grey over 8 × 8 blocks for pictures (a photo changed without edges). Specks: components under about 1 mm² of ink are dropped.
Edges: a margin of 2 % is ignored for dark borders of scans that touch the edge of the paper (not a digital page whose ink ends there on both).
Joining: components closer than about 6 mm vertically / 8 mm horizontally become one box, so **a changed paragraph is one entry**, while two changes in different paragraphs separated by unchanged lines stay two. Boxes that overlap are joined. More than 40 boxes or more than 60 % of the page → one box over the page.
Order: page, then top to bottom.

All constants named and explained at the top of the file.

### 3. The engine

`pdf/inmemory.rs`: `Engine::text(doc, …)` works on documents of the UI. Add `Engine::render(doc, page, (w, h), cancel)` (whole page as `tile`, `Dark::Off`, `Turn::R0`, `Priority::Background`; the code of `InMemory::render` shares it). It crosses
no new process message: `MemoryOp::Render` exists. A page that cannot be rendered counts as blank and is noted in the summary (the notes of the text mode use `empty_pages`; give the visual mode its own text).

### 4. The window (`src/app/dialogs/compare.rs` is 790 lines: move `Running`, `Finished`, `start_compare` to `compare/running.rs`)

- *Compare:* two radio buttons **Text** | **Visual (scans, pictures)**; remembered in `Config::compare_visual` (default off). *Ignore headers, footers…* is shown disabled in visual mode with a hint.
- Progress: pages of both documents for the fingerprints, then the pairs; one bar (`total` grows when the pairs are known, never a bar that goes back: weigh the two halves).
- The text error `compare.err.no_text` names the visual mode as the other way. The intro text names both.
- List row in visual mode: page, sign, the kind as a word (`Changed area`, `Added`, `Removed`, `Pages added`) – there is no text. For whole pages no number of words.
- *No differences* in visual mode is only what was seen at this resolution: say "No visible differences."
- Report: the kind and the place (`x, y, width, height` in mm from the top left corner), no text columns' context; the option line says that the look was compared. It holds no text of the documents, so `copy_denied` does not switch it off, nor the marked copy.
- Marked copy (`compare_comments.rs`): for a box a **rectangle** (`Annot::Shape`, `Geometry::Rectangle`, no fill, the colours of the kinds, comment *Changed area* …) on the newer page; whole pages as in text mode. Author and subject as there.
- A scan is compared as it is shown (with its comments and unsaved changes), as in text mode.

### 5. Tests

- Pure: pages drawn in memory (lines of blocks that look like words, pseudo-random but fixed); a function that makes "a second scan" of one (turn, shift, scale, noise, brightness, blur, specks). Turns of ± 0.3°, 1°, 2°; the same page → nothing; a changed paragraph → one box that covers it and is
  not much larger; an added stamp / removed line; ten pages with one inserted, one removed, two swapped; blank pages; pages of different size; the photo; cancel; 300 pages of fingerprints aligned in under a second (release).
- With PDFium: two PDFs made of pictures of such pages (`app` or `pdf` test helpers for a PDF of images exist: `pdfium_imagepdf_tests.rs`), one digital document against its changed copy, a turned page (`/Rotate 90`).
- Report and marked copy: exactly one comment per entry; every box inside its page.
- `lang/en.lang` and `lang/sk.lang`; `docs/compare.md` (a section *Visual mode*, the known limits: colour changes are not seen, resolution, moved blocks are removed + added).
