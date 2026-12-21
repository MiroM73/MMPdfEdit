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
- **Scans:** the text layer made by **Convert → OCR…** is read like any other text. Pages without any text are left out and
  the program says how many; a scan that was not recognised gives the message to run OCR first.

## What is not

Pictures, tables (the cells of a row become one line with a double space), underline and strike-through, running
headers and footers (they are paragraphs like the others), text that is rotated (it is left out). These are the ideas
for later versions.

Documents whose permissions forbid copying text cannot be exported (the owner password allows it: Protect → Enter Owner
Password…).
