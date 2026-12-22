# Compare Documents: what changed between two versions

**Review → Compare Documents…** compares two open documents (a contract and its copy, two issues of a
worksheet), lists the differences and shows them in colour on the pages of both. Nothing in the documents is changed.
The **Text** mode compares the words; the **Visual** mode compares what the pages look like, so it also works for
scans without a text layer and sees a changed picture, stamp or line of a table (see *Visual mode* below).

## Using it

1. Open both documents. The active document is preset as the **Newer** one, the tab next to it as the **Older** one;
   change them in the two lists, *Swap* exchanges them, *Open file…* opens another file (it becomes the older one).
   The command is available with at least two tabs open.
   Two files of the same name are told apart by their folder.
2. Choose the mode (*Compare: Text | Visual (scans, pictures)*, remembered) and press *Compare*. The window waits until the changes made in both documents are settled, then reads the text of
   every page on a thread of its own (a progress bar counts the pages, *Cancel* stops it) and compares.
3. The result shows a summary (`Changed: 3 · Pages added: 1`), notes and the list of the differences, one line each:
   the pages, a sign, the older text struck through in red, the newer text in green. *Previous* / *Next* or a click on
   a line selects a difference and takes **both** documents to it; *Show: Older | Newer* chooses which of the two
   tabs is brought forward, and switching it flips between the versions at the same place. *Back* (Previous View)
   returns from the place. The long lists (thousands of differences) stay quick.
4. On the pages the differences are painted over the text of **both** documents (also in Split View, and in a turned
   view): removed text red on the older, added text green on the newer, changed text amber on both. The selected
   difference has an outline. Where one side has no text of its own (a word was only added), a thin mark shows the
   place on that side.
5. When one of the documents is edited or closed after the comparison, the colours go and the list is greyed with
   *The document has changed, compare again*.
6. *Save report…* writes the table of differences as one **HTML** file (own style, no script, everything escaped) or
   as a **text** file (by the extension of the name). The report has the names of both files, the summary, the notes,
   the options, and for every difference its pages, kind, older and newer text with a few equal words around.
   It is switched off (with a hint) when one of the documents does not allow copying its text.
7. *Save marked copy…* writes a **copy of the newer document** (with its unsaved changes) in which every entry of the
   list is a comment, so the differences can be handed to somebody who has only a PDF viewer. The number of comments
   equals the number of entries, in the order of the list:
   - *Added* and *Changed* text: a **highlight** (green for added, amber for changed text) over the new words (one box per line of text, also
     for turned and sideways text); the note of a change holds the older text.
   - *Removed* text: a red **sticky note** at the place where the text was, with the removed text.
   - *Pages added*: one note in the top left corner of the first new page ("Pages added: 4–6").
   - *Pages removed*: one note at the place of the pages (at the end of the previous text) with the page numbers and the
     beginning of the removed text.
   A comment is on one page: a change that runs over several pages is highlighted on its first page and its note says
   where it ends. Quoted text is cut after 2000 letters (`…`). Notes at the same place are moved a little so none hides
   another, and every icon stays inside its page.
   The author of all these comments is *Compare Documents* and their subject *Document comparison*, so they can be
   filtered in the Comments pane and deleted together. The copy is the file of the newer document followed by one
   incremental update: nothing else is rewritten, signatures are kept and an encrypted document stays encrypted with
   the same passwords; comments the document already has stay. The open documents are not changed, the copy is
   not written over an open file. The button is switched off (with a hint) while the result is out of date, when there
   are no differences, when the newer document does not allow commenting, and when one of the documents does not allow
   copying its text (the notes contain the older text).

## What counts as a difference

| Kind | Meaning |
|------|---------|
| Changed | words of the older document were replaced by other words |
| Added / Removed | words only the newer / only the older document has |
| Pages added / removed | one or more whole pages only one document has (one entry for the whole run) |

- The words of the **whole document** are compared as one sequence, pages are not aligned first. Text that moved to the
  next page only because something was inserted before it is *not* a difference; an inserted page is one entry.
- Case and punctuation count (a contract!): `5-3` and `53` differ, `Pay` and `pay` differ.
- A word divided at the end of a line (`well-` / `known`) equals the whole word `well-known` and `wellknown`.
  Ligatures (`ﬁ`) equal their letters, a no-break space equals a space, a soft hyphen is ignored.
- Two changes with at most two equal words between them are one entry, so an edited sentence is one line.
- **Ignore headers, footers and page numbers** (on by default, remembered) leaves out the running lines that the
  Word export recognises (#196): the same text at the same distance from the edge on at least three pages, and page
  numbers that follow the pages. A document with fewer than three pages keeps only the unmistakable page numbers.
  Without this option a shifted page number is a difference on every page.
- Pages **without text** (scans) are not compared in the Text mode; the result says how many there were on each side.
  Two documents without any text give an error that says to use the Visual mode (or OCR first), never "no
  differences".

## Visual mode

*Compare: Visual (scans, pictures)* compares the pages as pictures, so two scans of one document (scanned separately:
shifted, turned by a degree or two, a percent larger, another brightness, noise, dust) report no differences, and a scan with
a changed paragraph and an inserted page reports exactly those two places. Everything after the comparison works as in
the Text mode: *Previous* / *Next*, the overlay on both documents, *Save report…*, *Save marked copy…*. *Ignore
headers, footers…* does not apply and is switched off.

1. **Which page is which.** The lines of text of every page are made level, then it gets a fingerprint (a 64 x 64 map of its darkness with the large structure of the
   page, the structure all pages of the documents share, and the brightness taken out) and the two documents are aligned
   page by page (dynamic programming, not a search for equal pages: nothing is exactly equal in two scans). A page that
   matches no page of the other document is *Pages added* / *Pages removed*; a blank page matches a blank page.
2. **Laying one page over the other.** Both pages are drawn at 100 dpi (less for a large sheet), the paper is made white
   and the ink black whatever the scanner did, the turn is taken from the lines of text, the shift from a correlation of
   the ink, and a refinement fits an affine map (shift, turn, scale) to the shifts of about a hundred blocks of ink;
   blocks over a changed place are left out as outliers. A map that is not plausible (more than 5° or 3 %; the tests use up to 2° and 1 %) or that does
   not improve the match is not used. Pages of different size are laid over each other by this map, not by the paper.
3. **The differences.** Ink that only one page has (nothing of the other within 0.5 mm); **other letters in the same place**
   (a tile about two letters wide has no similar shape within 3 pixels of its place on the other page: that is how a line
   with other words is seen); blocks of 2 mm whose mean darkness differs much (a photo that changed without edges).
   Specks smaller than 1 mm² do not count. Differences closer
   than 6 mm across the lines of text (40 mm along them, about two equal words) are one box, so a changed paragraph is
   one entry and two changed paragraphs with unchanged lines between them are two. Boxes that overlap are one box; many
   boxes, or most of the ink of both pages differing, is one box over the whole page. A dark border of a scan (the lid
   of the scanner) and 2 % of the page beside it are not looked at.
4. **The list.** *Changed area* (ink on both), *Added* (only on the newer page), *Removed* (only on the older page),
   *Pages added* / *Pages removed*; each with its page. The place is painted on **both** documents at the same place of
   the paper (the box of the older page is mapped onto the newer one), whole pages over every page of the side that has
   them. *No visible differences.* means only what could be seen at this resolution.
5. **Report and marked copy.** The report gives the kind and the place of every entry (`x, y, width, height` in mm from
   the top left corner, for both pages) and holds no text of the documents, so a document that forbids copying text can be
   reported; the marked copy (the newer document with a comment per entry) gets a **rectangle** (no fill, in the colour of its kind, the comment
   *Changed area* / *Added…* / *Removed…*) over every area and a note for whole pages.

A page that cannot be drawn counts as blank and is told in a note. The pages are compared as they are shown, with their
comments and unsaved changes, like the text.

## Speed

The difference is computed with anchors (words that occur once on both sides) and a bounded search between them, so
unrelated documents of 500 pages finish in seconds (about one second in a debug build for 2 x 250 000 words, plus the
time of reading the pages from the engine) and the work can be cancelled at any moment.

## Known limits

- A moved paragraph is reported as removed and added.
- In the Text mode changes of formatting, pictures and the lines of tables are not seen; scans need OCR first or the
  Visual mode.
- The Visual mode sees ink, not colour: a change of colour of the same darkness is not a difference. It works at 100 dpi:
  a comma, a changed accent or a letter replaced by a similar one can be missed, and nothing smaller than 1 mm² is
  reported. A moved block is a removal and an addition. A page
  bent at the spine or distorted by the scanner more than a pixel or two after the best fit may show false areas. A
  page of nothing but a number or a stamp matches any other such page. Pages that look alike (a form with other
  entries) are matched to each other, so a replaced page of such a document is a changed page.
- A change that replaces words *and* adds whole pages is one *Changed* entry, not split into pages.
- Running headers inside text that runs sideways or diagonally (watermarks) are not recognised.
- A certified document (that allows no new annotations) is copied like an ordinary one: the program only warns about it when it
  is opened.
