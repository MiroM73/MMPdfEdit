# Compare Documents: what changed between two versions

**Review → Compare Documents…** compares the text of two open documents (a contract and its copy, two issues of a
worksheet), lists the differences and shows them in colour on the pages of both. Nothing in the documents is changed.

## Using it

1. Open both documents. The active document is preset as the **Newer** one, the tab next to it as the **Older** one;
   change them in the two lists, *Swap* exchanges them, *Open file…* opens another file (it becomes the older one).
   The command is available with at least two tabs open.
   Two files of the same name are told apart by their folder.
2. Press *Compare*. The window waits until the changes made in both documents are settled, then reads the text of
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
- Pages **without text** (scans) are not compared; the result says how many there were on each side. Two documents
  without any text give an error that says a scan needs OCR first, never "no differences".

## Speed

The difference is computed with anchors (words that occur once on both sides) and a bounded search between them, so
unrelated documents of 500 pages finish in seconds (about one second in a debug build for 2 x 250 000 words, plus the
time of reading the pages from the engine) and the work can be cancelled at any moment.

## Known limits

- A moved paragraph is reported as removed and added.
- Changes of formatting, pictures and the lines of tables are not seen; scans need OCR first.
- A change that replaces words *and* adds whole pages is one *Changed* entry, not split into pages.
- Running headers inside text that runs sideways or diagonally (watermarks) are not recognised.
- The visual mode (an overlay of the rendered pages, for scans) is a separate issue (#201).
- A certified document (that allows no new annotations) is copied like an ordinary one: the program only warns about it when it
  is opened.
