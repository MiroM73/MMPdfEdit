# Review: Compare Documents (text differences and a visual overlay)

## What

Two versions of a contract or a worksheet: what changed? *Review → Compare Documents…* compares the text of two open
documents, lists the changes and shows them in colour on the pages of both.

## Acceptance criteria

- A document and its copy with three edited sentences and one inserted page report exactly those differences (four
  entries: three *changed*, one *added page*), also when every page has a running header and a page number that shifted.
- Text that moved to the next page only because something was inserted before it is **not** a difference.
- Two unrelated documents of 500 pages finish in seconds and can be cancelled.

## Scope of the first version

In: text comparison, list, overlay on both documents, report as HTML or text. **Not in** (issues of their own): the
visual mode for scans, comments added to a copy.

## Design

### Why no page alignment

Pages are not compared one by one. The words of the whole document are **one sequence**, and the two sequences are
compared. Text that reflows over a page break then stays equal, and an inserted page is simply one long run of added words;
nothing has to be aligned first. What would spoil it are headers, footers and page numbers standing in the middle of
the text, so they are left out by default (the recognition of #196).

### Modules

| File | Content |
|---|---|
| `src/compare.rs` | words of a page, the model (`Side`, `Change`, `Comparison`), what happens to the raw diff. Pure |
| `src/compare_diff.rs` | the sequence diff over `&[u32]`. Pure, knows nothing of PDF |
| `src/compare_report.rs` | HTML and text report. Pure |
| `src/app/dialogs/compare.rs` | window, thread, list, overlay |
| `src/compare_tests.rs`, `src/compare_diff_tests.rs` | tests |

The engine is reached with `pdf::inmemory::Engine::text(doc, page, cancel)` from a thread (as Optimise and Redact do), so
the **worker protocol does not change**.

### 1. Words (`compare.rs`)

- `words(page: &PageText) -> Vec<Word>`; `Word { text, key, page, rects }`. A word ends at white space (also the
  generated line breaks). `rects`: `PageText`'s line rectangles of its characters (two for a word divided over a line).
- `key` is what is compared: `LINE_HYPHEN` and U+00AD dropped, the ligatures U+FB00–FB06 written out, no-break space =
  space. Case and punctuation count (a contract!).
- A word divided at the end of a line is ambiguous (`well-` + `known` is *well-known* or *wellknown*). The key drops
  the hyphen; after the diff a one-to-one changed pair is **equal** when one of them had a `LINE_HYPHEN` and the texts
  match with it read as `-`. Never drop real hyphens from the key: `5-3` and `53` are different.
- Only the words are kept, not the `PageText` (500 pages).

### 2. Headers and footers

`textflow_edges::find_edges` marks running lines (`PageData`, `Marks`). Add a helper **in `textflow_edges.rs`** that
gives the rectangles of the marked lines of every page (upright lines only) from the page texts and sizes; making
`textflow::lines_of_dir` `pub(crate)` is the only change allowed in `textflow.rs` (another issue changes that file). Words
whose centre is in such a rectangle are left out. The lines have to be collected page by page while reading.
The option is *Ignore headers, footers and page numbers*, on by default, kept in `Config`.

### 3. The diff (`compare_diff.rs`)

`diff(a: &[u32], b: &[u32], cancelled: &dyn Fn() -> bool) -> Option<Vec<Edit>>` with
`Edit { a: Range<usize>, b: Range<usize> }` (what is not equal, ascending, not touching).

1. Take off the common start and end.
2. **Anchors:** runs of 4 words that are unique in both; the longest increasing subsequence of the pairs (patience);
   extend each as far as it is equal; recurse into the gaps, then with runs of 1 word.
3. A gap without anchors: Myers O(ND) with the trace kept, at most D = 1000 edits; beyond that the gap is one edit
   (replaced as a whole). So the cost is bounded for unrelated documents. No recursion as deep as the input: use a
   stack of ranges.

Property tests with a small generator of its own (no new dependency): applying the edits to `a` gives `b`; an equal input
gives none; the time for 2 × 250 000 unrelated and for nearly equal words is bounded (generous, not flaky).

### 4. From edits to changes (`compare.rs`)

1. **Slide** a pure insertion or deletion to its best place: `x [a x] y` and `[x a] x y` are the same edit. Prefer an edge
   at a page start, then a line start, then after `.`/`!`/`?`/`:`. Without this an inserted page takes the first word of
   the next one.
2. **Whole pages:** an insertion (deletion) that covers all words of a page is cut at the page edges: a run of whole
   pages becomes one `Kind::PagesAdded` (`PagesRemoved`) with the page range; what is left over stays `Added`.
3. **Join** neighbours with at most 2 equal words between them (not over whole-page changes), so an edited sentence is one
   entry.
4. `Change { kind, a: Range<usize>, b: Range<usize> }` with `Added`, `Removed`, `Changed`, `PagesAdded`,
   `PagesRemoved`. For an empty side the place is the word before (or after) it.
5. `Comparison` also has the number of pages **without text** on each side: they were not compared, and the result must say
   so. Two documents without any text: an error that says a scan needs OCR, never "no differences".

### 5. Window (`dialogs/compare.rs`)

- A `ToolWindow` like the Find results. Two combo boxes, *Older* and *Newer*, over the open tabs (by `DocId`, not by
  index); *Swap*; *Open file…* runs the normal open. The active tab is the newer one by default, the tab next to it the
  older one. The two must differ.
- *Compare* waits until both documents are settled (`optimise_step` shows how), remembers `edit.revision` of both and
  starts the thread. Progress in pages, *Cancel*; dropping the job cancels its token. Password-protected documents are open
  already, so nothing is asked.
- The result belongs to two (`DocId`, revision) pairs. When one was edited or closed since: the overlay goes, the list
  is greyed with *The document has changed, compare again*. Check the revision also when the thread answers.
- Above the list: the summary (`3 changed, 1 page added`), the note about pages without text, *Previous* / *Next* and *Show:
  Older | Newer*. A click on a row selects the change, scrolls **both** documents to it and activates the tab
  chosen by *Show*; switching *Show* flips between the versions at the same place. Use `record_jump` and the way links jump to
  a point, so Back works.
- Rows of equal height with `show_rows` (thousands of changes): page numbers, sign, shortened text (removed text red
  and struck through, added green).
- **Overlay** (`viewport.rs`, right after `search::text_layer`, not in a presentation): removed = red on the older,
  added = green on the newer, changed = amber on both, the selected one with an outline; an empty side gets a thin
  caret mark. Rectangles go through `PageOnScreen::to_screen` (Rotate View!). Index them by page once, not every
  frame. Only while the window is open.
- Command `review.compare`, `Tab::Review`, a new group `group.compare`, enabled with at least two tabs; a new icon
  drawn in the style of `assets/icons`. `commands/tests.rs` has lists that need the new id.
- *Save report…*: HTML or text, off when one of the documents forbids copying text (the report contains it), with a
  hint why. Written on a thread or at once through `save::write`.

### 6. Report (`compare_report.rs`)

Names of both files, summary, notes, options used, a table of the changes (pages, kind, older text, newer text) with a few
equal words around. HTML in one file with its own style, everything escaped (`textflow_write::xml_escape`), no
script. Text: the same as plain lines, UTF-8.

## Known limits (for the documentation)

- A moved paragraph is reported as removed and added.
- Changes of formatting, pictures and tables' lines are not seen; scans need OCR.
