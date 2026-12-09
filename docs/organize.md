# Organizing pages

[← Back to README](../README.md)

Organize tab and the Thumbnails pane (issue #16). Every change can be undone (Ctrl+Z / Ctrl+Y) until it is
saved, and a document with such a change is marked with `*` like any unsaved one.

| What | How |
|------|-----|
| **Rotate** the page in view, or the pages picked in Thumbnails, a quarter turn | Organize → *Rotate Left* / *Rotate Right*, or right click a thumbnail |
| **Move** pages | drag the thumbnail (or the picked ones, as a block) to the line that shows where they go; right click → *Move to Start* / *Move to End* |
| **Delete** pages | Organize → *Delete Pages*, the *Delete* key over the Thumbnails pane (the page in view when none is picked), or right click a thumbnail → *Delete* |

## Picking pages

In the Thumbnails pane a click shows the page, **Ctrl+click** adds or takes away a page, **Shift+click** picks
the pages from the last one clicked. A right click on a thumbnail that is not picked picks only it. Without a
pick the commands of the Organize tab work on the page in view. The last page of a document cannot be deleted.

## What is good to know

- Nothing is written before Save: the changes are appended to the file like annotations (see
  [saving](saving.md)). Deleted pages are not shown any more, but **the file still holds them** until a
  cleaned copy is made (issue #60).
- A **bookmark or link to a page that was deleted** stops working; those to pages that were only moved or
  turned follow them.
- Page labels (`/PageLabels`, "i, ii, 1, 2 …") are not renumbered (#71).
- A page turned here can be looked at but its **comments made before the turn cannot be changed** until the
  page is turned back; comments typed after the turn belong to the turned page and can. (Their position is
  that of the page as it was turned when they were made.)
- An encrypted file whose permissions do not allow changing the document (*assemble*) refuses the commands.
- While a print job of the document runs, the pages cannot be changed.
