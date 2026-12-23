# Export to Word, RTF and HTML

**Convert → Export to Word…** writes the **text flow** of the open document as a file you can edit in Word: paragraphs,
headings and lists in reading order, columns one after the other. The layout of the pages is **not** kept – this is a way
to get the text out in a usable shape, not a replica. The open file is not changed.

Pick the pages (all, the page in view or a range), the format – **Word (.docx)**, **RTF** or **HTML** – and *Export*; the
program asks for the file name. A progress bar counts the pages and *Cancel* stops the run.

From the command line: `mmpdfedit report.pdf --convert docx` (also `rtf`, `html`; `--page N` for one page, `--output FILE`).
See [command-line.md](command-line.md).

## What is recognised

- **Lines → paragraphs:** a paragraph ends at a larger gap between lines, at an indented first line, at a clearly short
  last line, at a bullet or number, and when the size of the letters changes to a heading size.
- **Columns:** a vertical gutter free of text over a stretch of lines (two lines at least on each side) makes columns; they
  are read one after the other, left to right. A line over most of the page width (a title, a wide heading) ends the stretch,
  so a title above two columns comes first.
- **Headings:** a line whose letters are at least 1.18 / 1.35 / 1.6 times the body text of the document (the median over all
  pages) is a heading of level 3 / 2 / 1; Word shows them with its *Heading 1–3* styles (and the navigation pane).
- **Bold headings:** a line that is bold throughout, at about the size of the body text, is a heading of level 3 when it is
  clearly shorter than the column, does not end with a full stop or comma, is not a list item and stands apart from other
  bold lines (a bold paragraph is no heading, nor is a bold word at the start of a paragraph). When most of the text of the
  document is bold, bold says nothing and no such headings are made.
- **Bold, italic, fonts and colours:** the words keep their bold and italic, a font that differs from the one most of the
  text is set in is written with its family (`Helvetica` as `Arial`, `Times` as `Times New Roman`, `Courier` as
  `Courier New`), a colour is written unless it is black or so light that it would vanish on the white page. The most common
  family of the document becomes the font of the file.
- **Links:** the text of a link to a web address or a mail address (`http`, `https`, `mailto`, `www.`) becomes a hyperlink
  (blue, underlined) in Word, RTF and HTML. Links to a page of the document, to files and anything else are not kept.
- **Lists:** a line that starts with a bullet (`•`, `–`, `-`, `*` …), a number (`1.`, `2)`) or a letter with a bracket
  (`a)`) is an item; the marker is kept and the lines of the item hang under the text.
- **Paragraphs over a column or a page:** a paragraph that is not finished at the end of a column or page (no full stop,
  question or exclamation mark, colon …, or a divided word) and goes on with a lower-case letter is joined.
- **Hyphenation:** a word divided at the end of a line is joined again (`divid-` / `ed` → `divided`); a hyphen before a
  capital letter or a digit stays.
- **Running headers, footers and page numbers:** a line in the top or bottom margin (the outer 12 % of the page) that
  is the outermost text there is left out when it has the **same text** on at least three pages
  at the same distance from the edge (a chapter title that changes every ten pages is one), or when it is a **page
  number that follows the pages** (`5`, `- 5 -`, `Page 5 of 20`, `Strana 5`, roman numerals `iv`, or a title with the
  number at its very start or end such as `Annual report 2026  5`; a few pages without a number do not matter, and
  numbering that restarts in every section is fine). A header of
  several lines is peeled from the edge inwards, a header with a title on the left and a number on the right goes
  as a whole. Letters as big as a heading, numbered text such as `Question 1`, `Question 2` or `Chapter 1`, `Chapter 2` (one word and a
  number is never a page number) or `Note 7 …`, the figures of a table, a year
  repeated in a table, footnotes and the last line of the body stay. With one or two pages only an unmistakable page
  number goes (`- 5 -`, `5 / 20`, `Page 5`), never a bare number. The window has the option **Leave out headers, footers
  and page numbers** (on by default); `--keep-headers` brings them back on the command line. A document that would be
  left without any text keeps its lines.
- **Text that runs another way** (rotated labels, text down the margin): written as a paragraph of its own, in the
  direction it reads, after the text that starts above it; it never joins the text around it, and a paragraph that
  goes on over it is still joined. A rotated line in the margin with the same text on three or more pages is a running
  line, like a header.
- **Diagonal watermarks** (a long slanted run of single letters such as `CONFIDENTIAL` across the page) are always left
  out, whatever the option says.
- **Pictures** (#193): the pictures of a page are written between the paragraphs where they are on the page, as inline
  pictures in Word, `\pict` pictures in RTF and `data:` images in HTML, at the size they have on the page (made smaller
  in proportion when wider than the text area, 451 x 680 pt). Each picture is drawn on its own, so a soft mask, a clip, a
  rotated page and a picture made of strips come out right, and nothing of the text or the drawings around it is in it;
  the resolution is that of the picture, at most 220 dpi and never enlarged. Opaque pictures are stored as JPEG
  (quality 85) when that is clearly smaller than PNG, the others as PNG with their transparency; the same picture
  is stored once in the Word file. Left out: **rules and bullets** (a side under 4 pt, or both under 14 pt), a picture that
  fills **80 % of the page or more** (a scan, a background) and a picture with **text over it** (letters over a tenth
  of its area, or 40 letters or more in it: a scan in parts, a coloured box behind text; the words are exported as text), so
  a scan with an OCR layer gives the text only. A **logo in the header or footer** that is the same on three pages or more
  goes with the running lines (with *Leave out headers, footers and page numbers* on). A picture between two columns
  that run on both sides of it divides the page there (the columns above, the picture, the columns below); a picture in
  one column cuts that column; a picture beside the text follows the text that starts above it. At most 64 pictures a page,
  the largest first, and 50 MB for the whole file: what does not fit is left out and the program says how many. The window
  has the option **Keep pictures** (on by default); `--no-pictures` turns it off on the command line.
- **Tables** (#195): a grid of thin rules (lines or thin filled rectangles, also inside forms) with at least two columns
  and two rows and text in at least two cells becomes a real table (Word `w:tbl`, RTF `\trowd`, HTML `<table>`): same
  rows and cells, merged cells where inner rules are missing (`gridSpan` / `vMerge`, `colspan` / `rowspan`), borders as
  drawn, a header row (repeated on every page in Word) when the first row is bold throughout and the others are not,
  widths fitted to the text width. A single box around text is no table. Tables **without rules** are recognised only
  when it is safe: at least three rows of two or more short cells whose columns line up at the left,
  the right or the centre. Body text in columns, lists with bullets, and contents pages (dot leaders, or titles with
  ascending page numbers) stay as they were. Multi-line cells are joined like paragraphs. There is no option: tables are
  always looked for.
  - **Horizontal rules only** (#204): two or more rules of the same length (at least 100 pt), such as a line under the
    header and one at the end, or top, header and bottom line. The header stands between the first two rules (at most
    three lines) or just above the first one, its cells are at most 40 letters; at least two rows follow. The other
    cells may be long or have several lines. Two or more columns of running text are only accepted when a rule parts
    every row, so an article between the rules under a page header and above a footer stays an article.
  - **Cells of several lines without any rule** (#204): three columns or more, the rows parted by a larger gap or each
    starting in the first column; with two columns a larger gap between all rows and a bold header row are needed.
    The first column must hold short text, and at least three rows are needed.
  - **Over a page break** (#204): a table that ends a page and one that begins the next page (after running headers,
    footers and page numbers are left out) with the same columns become one table, also over more pages. A header row
    repeated on the next page is left out when every cell has the same text; a part that starts with another header
    stays a table of its own. A row divided by the page break stays two rows. With the running lines kept
    (`--keep-headers`) they stand between the parts, which then stay apart.
  - **Turned text** (#204): a table written sideways (a landscape table on a portrait page, a rotated page) is found
    in the same way and written upright.
- **Scans:** the text layer made by **Convert → OCR…** is read like any other text. Pages without any text are left out and
  the program says how many; a scan that was not recognised gives the message to run OCR first.

## What is not

Text wrapped around a picture, underline and strike-through; cells with several columns of text inside; a table with
horizontal rules only that has no header or a heading over several columns; a table without any rule whose first
column wraps or holds long text; a part of a table on the next page that is too short to be recognised by itself (one
row of a ruled table, two rows of a table without rules), and a header repeated there that is neither bold nor marked
by a rule (it stays as a row); headers
and footers are left out, not written into the header and footer parts of Word. These are the ideas for later
versions. Pages are told by their text only: a header that differs on every page (a changing chapter title next to a
fixed text on the same row) stays.

Documents whose permissions forbid copying text cannot be exported (the owner password allows it: Protect → Enter Owner
Password…).
