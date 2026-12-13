# Organizing pages

[← Back to README](../README.md)

Organize tab and the Thumbnails pane (issue #16). Every change can be undone (Ctrl+Z / Ctrl+Y) until it is
saved, and a document with such a change is marked with `*` like any unsaved one.

| What | How |
|------|-----|
| **Rotate** the page in view, or the pages picked in Thumbnails, a quarter turn | Organize → *Rotate Left* / *Rotate Right*, or right click a thumbnail |
| **Insert** pages of another PDF | Organize → *Insert Pages…*: choose the file, the pages (empty = all, or `1-3, 5, 8-`) and the place (after / before the page in view, at the start, at the end); the first inserted page is shown |
| A **blank** page | Organize → *Blank Page*: after the page in view, as large as the page it follows (as shown) |
| **Extract** pages | Organize → *Extract Pages…*: the picked pages (else the page in view) as a file of their own, in the order shown, with the changes made so far; the document stays as it is. The new file is a [cleaned copy](saving.md#cleaned-copy) |
| **Move** pages | drag the thumbnail (or the picked ones, as a block) to the line that shows where they go; right click → *Move to Start* / *Move to End* |
| **Delete** pages | Organize → *Delete Pages*, the *Delete* key over the Thumbnails pane (the page in view when none is picked), or right click a thumbnail → *Delete* |

## Picking pages

In the Thumbnails pane a click shows the page, **Ctrl+click** adds or takes away a page, **Shift+click** picks
the pages from the last one clicked. A right click on a thumbnail that is not picked picks only it. Without a
pick the commands of the Organize tab work on the page in view. The last page of a document cannot be deleted.

## What is good to know

- Nothing is written before Save: the changes are appended to the file like annotations (see
  [saving](saving.md)). Deleted pages are not shown any more, but **the file still holds them** until a
  [cleaned copy](saving.md#cleaned-copy) is made.
- A **bookmark or link to a page that was deleted** stops working; those to pages that were only moved or
  turned follow them. A bookmark of a deleted page stays in the Bookmarks pane without a target (Undo gives it
  back), see [bookmarks](links-and-bookmarks.md#editing-bookmarks-issue-94).
- **Page labels** (`/PageLabels`, "i, ii, 1, 2 …") travel with their pages: after a delete, move or extract every page keeps
  the label it had (deleting "ii" leaves "i, iii"). A page inserted from another file continues the label of the page
  before it. A file without labels gets none; a label tree that cannot be read is dropped. The **page box** of the status bar
  shows the label of the page with its number beside it (`iii (3 of 12)`), the **Thumbnails** pane writes it under each
  picture, and the page box takes a label too: type `iii` and press Enter (a label wins over a number; a text that is
  no label is a page number). The labels follow every page operation. A document without labels is shown as before.
- A page turned here can be looked at but its **comments made before the turn cannot be changed** until the
  page is turned back; comments typed after the turn belong to the turned page and can. (Their position is
  that of the page as it was turned when they were made.)
- Inserted pages bring their text, pictures, fonts and comments; links, form fields and bookmarks of the other
  file are not carried. The comments that came with a page are listed in the Comments pane and can be changed, replied to and deleted like those of the file, with their replies linked; the popup windows of the other file's comments are not carried (the text lives in the comment itself).
- A source file that needs a password (user password) is asked for in the Insert Pages window: after the first
  refusal a **Password** field appears; a wrong password says so. The password goes only to the reading thread, is not
  saved or logged, and is forgotten when the window is closed or another file is chosen.
- An encrypted file whose permissions do not allow changing the document (*assemble*) refuses the commands.
- While a print job of the document runs, the pages cannot be changed.
