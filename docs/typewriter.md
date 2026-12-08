# Typewriter

[← Back to README](../README.md)

Comment → **Typewriter** writes text anywhere on a page, also on a scanned one. The text stays an
ordinary *text box* (a PDF FreeText annotation), so it can be changed later, here or in another PDF
program. The font is embedded in the file (only the characters used, when the font allows that), so
accented letters look the same everywhere.

> Typing is new and not part of a release yet. There is no **Save** over the opened file so far, only
> **Save As**, and closing a tab does not ask about unsaved text (issue #14).

## Using it

| To | do this |
|----|---------|
| write a new text | click an empty place and type; **Esc** or a click elsewhere finishes |
| select a text | click it |
| move it / change its size | drag it / drag one of its eight handles |
| change the words | double-click it |
| delete it | select it and press **Delete** |
| undo / redo | **Ctrl+Z** / **Ctrl+Y** (while typing they work inside the text) |
| save the result | Home → **Save As…** (Ctrl+Shift+S), under another name than the opened files |

The bar above the page sets the **font** (installed TrueType fonts, with a search box), **size** and
**colour**. A choice changes the text being typed or selected, and is remembered for new ones.

## What to know

- The file you opened is never changed. *Save As* appends the changes to a copy of the original bytes,
  so **deleted or replaced text can still be recovered** from the saved file. Do not use it to remove
  secrets (a cleaned copy is planned, issue #60).
- Typed text is not part of the page text: **Find** and **Select Text** do not see it.
- Only TrueType fonts with fixed shapes can be used: no OpenType/CFF (`.otf`), no variable fonts, no
  fonts that forbid embedding. Characters a font lacks are named in the bar.
- Text boxes of other programs keep their font when a font of that name is installed, otherwise the font
  of the bar is used from the first change on.
- Text boxes of other programs that use effects this program cannot draw (callouts, cloudy or dashed
  borders, centred or right-aligned text, mixed styles, transparency) can only be deleted.
- Some documents cannot be edited: damaged files, files whose permissions forbid annotations, files
  changed on disk since they were opened. A certified document may be invalidated by new annotations
  (the program warns).
- A document cannot be changed while it is being printed.
- An edited document takes about three times its file size in memory.
