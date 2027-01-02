# Organizing pages

[← Back to README](../README.md)

Organize tab and the Thumbnails pane (issue #16). Every change can be undone (Ctrl+Z / Ctrl+Y) until it is
saved, and a document with such a change is marked with `*` like any unsaved one.

| What | How |
|------|-----|
| **Rotate** the page in view, or the pages picked in Thumbnails, a quarter turn | Organize → *Rotate Left* / *Rotate Right*, or right click a thumbnail |
| **Insert** pages of another PDF | Organize → *Insert Pages…*: choose the file, the pages (empty = all, or `1-3, 5, 8-`) and the place (after / before the page in view, at the start, at the end); the first inserted page is shown. Layers of the pages come along: one that is hidden in the other file stays hidden |
| **Replace** pages with those of another PDF | Organize → *Replace Pages…*, or right click a thumbnail → *Replace…*: the pages to replace (filled in from the pick, e.g. `2` or `3-5`), the file, its pages (empty = its first ones, as many as are replaced) and *Keep the comments of the old pages* (on). One page takes the place of one page, so the two numbers must agree |
| **Duplicate** pages | Organize → *Duplicate Pages*, or right click a thumbnail → *Duplicate*: copies of the picked pages (else the page in view), comments included, as they are shown now; the copies stand together behind the last picked page |
| A **blank** page | Organize → *Blank Page*: after the page in view, as large as the page it follows (as shown) |
| **Number** pages (page labels) | Organize → *Number Pages…*, see [below](#number-pages) |
| **Crop** pages | Organize → *Crop Pages…*, or right click a thumbnail → *Crop…*, see [below](#crop-pages) |
| **Header & footer, watermark, Bates numbers** | Organize → *Header & Footer*, *Watermark*, *Bates Numbering*, see [below](#header-footer-watermark-and-bates-numbering) |
| **Extract** pages | Organize → *Extract Pages…*: the picked pages (else the page in view) as a file of their own, in the order shown, with the changes made so far; the document stays as it is. The new file is a [cleaned copy](saving.md#cleaned-copy) |
| **Split** the document into several files | Organize → *Split Document*, see [below](#split-document) |
| **Merge** several files into one | Organize (or Convert) → *Merge Files*, see [below](#merge-files) |
| **Move** pages | drag the thumbnail (or the picked ones, as a block) to the line that shows where they go; right click → *Move to Start* / *Move to End* |
| **Delete** pages | Organize → *Delete Pages…* opens a window with a preview, see [below](#delete-pages); at once: the *Delete* key over the Thumbnails pane (the page in view when none is picked), right click a thumbnail → *Delete*, or right click a page of the document → *Delete Page* |

## Header, footer, watermark and Bates numbering

One window with three tabs; the three commands of Organize → *Page marks* open it on theirs.

- **Header & Footer:** text in any of six places (top / bottom, left / centre / right). Macros: `{page}`, `{pages}`
  (the number of the last page), `{date}`, `{name}` (the file name). *Number of page 1* starts the numbering
  elsewhere.
- **Watermark:** a text (e.g. *Kópia*) or a PNG / JPEG picture in the middle of the page, turned by an angle, with
  an opacity, over the content or *behind* it (a scanned page is one picture and hides what is behind it).
- **Bates Numbering:** prefix, number with a fixed count of digits, suffix, in one of the six places. The numbers
  count the pages that are marked, in their order.
- Font (any installed TrueType font; only the used glyphs go into the file), size, colour, opacity, margins.
  Pages: all, this page, those picked in Thumbnails, odd, even or a range.
- **Presets:** type a name and *Save*; the last used values of each tab are remembered too.
- **Replace marks of this kind** (on) takes off what the chosen pages already have of that kind before adding the
  new marks. Switched off, the marks add up.
- **Remove** takes the marks of the tab's kind off the chosen pages, also from a file saved earlier. Only marks
  made by MM PdfEdit are found; header, footer or watermark of another program are part of the page and stay.
- One *Apply* or *Remove* is one Undo step. The text of a page is fixed when it is applied: moving or deleting
  pages later does not renumber them (apply again for that). Until the file is saved, a page that is turned or
  cropped keeps its marks at the edges of what is shown.
- The permissions of an encrypted file must allow *changing* it (the *assemble pages* permission is not enough).

## Picking pages

In the Thumbnails pane a click shows the page, **Ctrl+click** adds or takes away a page, **Shift+click** picks
the pages from the last one clicked. A right click on a thumbnail that is not picked picks only it. Without a
pick the commands of the Organize tab work on the page in view. The last page of a document cannot be deleted.

## Delete pages

Organize → *Delete Pages…* (#252) opens a window with the pages to delete: a page or a range such as `3`, `2-5` or
`1-3, 7`. It starts with the picked pages, else with the page in view.

- The **preview** shows exactly the pages that will be deleted. Go through them with the arrows, or click the left or the
  right half of the picture.
- *Delete* or Enter deletes them as one Undo step; *Cancel* or Esc changes nothing.
- A wrong range is explained in the window. All pages cannot be deleted.
- A right click on a page of the document (#255) offers *Delete Page*, which deletes the clicked page at once (one Undo
  step), and *Delete Pages…*, which opens the window with the clicked page filled in. Neither looks at the current page or
  the pages picked in Thumbnails. They are disabled when the document has one page or does not allow changing its pages, and
  while it is printed. *Delete* in the same menu removes the selected object.
- When the pages of the document change while the window is open, it says so and waits until the new preview is shown.

## Number pages

Organize → *Number Pages…* (#107) says what the pages are called: "i, ii, iii" for a preface, then "1, 2, 3",
"A-1, A-2" for an appendix. The window lists the **ranges**; each one has the page it starts at, a style
(`1, 2, 3`, `i, ii, iii`, `I, II, III`, `a, b, c`, `A, B, C` – after `z` come `aa, bb` … – or *No number*),
a prefix and the number it starts at. The first range always starts at page 1. *Add range* starts one at the
page in view, else after the last one; *Remove* takes one away. The list below shows the label of every page
before *Apply*. One range of `1, 2, 3` from 1 without a prefix takes the labels away.

*Apply* is one undo step; the labels are written into the file with Save. Afterwards they stay with their pages
like those of the file: a page that is deleted or moved keeps the others' labels, a new page continues the label
before it. The page box and the Thumbnails show them at once.

## Crop Pages

Organize → *Crop Pages…* (#104) cuts the edges off pages (the crop box). While its window is open the *Crop*
tool is active and the part that would be cut off is shaded on the pages.

| Way | What is kept |
|-----|--------------|
| *Cut off these margins* | the page without the margins left / top / right / bottom, in mm, % of the page or points. **Dragging a rectangle** on a page fills them in |
| *Remove white margins* | what is on each page, found on a picture of it (comments included; grey paper, dust and the dark edge of a scanner do not count), with *Space to leave* around it. A white page is left as it is |

*Pages*: this page, the pages picked in Thumbnails, all, odd, even, or a range (`1-3, 5, 8-`). *Crop* (or
Enter) applies it as one undo step. Margins are cut off the page **as it is shown**, so cropping twice adds up.
*Show whole pages* shows the whole paper (media box) of the chosen pages again, also of pages that were already
cropped in the file.

Cropping only changes what is shown and printed: **the cut-off content stays in the file** and can be shown
again, so it is no way to remove confidential text. Comments, links and form fields stay on the content they
were on.

## Split Document

Organize → *Split Document* (#105) makes several files of the document **as it is shown** (with changes that are
not saved yet). The document and its file stay as they are.

| Way | What each file holds |
|-----|----------------------|
| *Every N pages* | N pages, the last file the rest |
| *Page ranges* | one group of the list: groups are separated by `;`, pages inside a group by `,`, e.g. `1-3; 4, 6; 7-` makes three files |
| *At the top-level bookmarks* | the pages from one top-level bookmark to the next (pages before the first one make a file of their own) |
| *Files of about at most N MB* | as many following pages as fit. The size is **estimated** from the stored contents, pictures and fonts a file needs; a page larger than the limit makes a file of its own |

*File names* is a template: `{name}` = the name of the document, `{n}` = the number of the file (with leading
zeros so the files sort), `{title}` = the bookmark the file starts at. Characters a file name cannot hold are
replaced by `_`, and equal names get ` (2)`, ` (3)` …. The files go into the *Folder* (default: that of the
document). Before existing files are replaced, and before signatures of a signed document are lost, the program
asks; a file that is open in a tab is never replaced. *Cancel* stops after the file being written: the files
written so far stay.

Each file is written like [Extract Pages](saving.md#cleaned-copy): only what its pages use, with their comments,
links, form fields and page labels; a link or bookmark to a page of another file has no target there, and
bookmarks that lead nowhere in a file are left out of it (one with a bookmark below it stays). A protected
document gives protected files with the same passwords. A document whose permissions do not allow changing its
pages cannot be split.

## Merge Files

Organize → *Merge Files* (also on the Convert tab) lists the files to put together. *Add files…* or drag and drop
adds them, `↑` `↓` `✕` order and remove them, and each has its pages (empty = all, or `1-3, 5, 8-`). A file that
needs a password asks for it in its row; passwords are not saved and the list is forgotten when the window is
closed. While the window is shown inside the main window (*Open windows separately* off), PDF files dropped on
the program go into the list.

*Keep bookmarks* (on) carries the bookmarks that lead to the pages taken; *Add a bookmark per file* puts each
file's under a bookmark with its name. *Merge…* asks where the new file goes and opens it. The files are read
from the disk, so changes of an open document that are not saved are not included (the row says so).

The merged file has the pages with their text, pictures, fonts and comments, as *Insert Pages* brings them, and
(#145) also:

- **Links.** A link to a page that is taken still leads to that page (in the merged file, whatever way the source
  gave it: a page, a page number, a name), a link to a page that is not taken is left out, a web link stays. A page
  taken twice (`1, 1`) has links of its own in each copy; one that leads to a page taken twice goes to the copy in
  the same run of pages, else to the first. Links that open a file, run a script or do anything else are left out.
- **Form fields** of the pages taken, with their values, and a field that was spread over several pages is
  whole again (only the widgets of the pages taken come along). Fields of different files are independent:
  when a file has a field whose name an earlier file already has, its field is renamed `name_2`, `name_3` …
  (only the top name; `address.street` becomes `address_2.street`), so two copies of one filled-in form can be
  filled in on their own. The default resources and default text style of the forms are put together
  (a font with the same name but another font gets a new name). A **signed** signature field is not carried (the
  signature could not be valid in the new file); an empty signature field is. No scripts, calculation order or XFA.
- **Page labels** (`i, ii, 1, 2 …`) stay with their pages; a file without labels is numbered by the place of its
  pages in the new file. If no file has labels, the new file has none.
- **Web-address bookmarks**, with their colour and style (not when *Keep bookmarks* is off).
- **Layers** (optional content, #203): a page with a hidden layer looks the same after the merge, also when a
  form field, comment, link or form XObject is hidden. The new file has one list of layers; what a source hides
  stays hidden and does not hide the layers of other sources. Layers of the same name in two sources stay two
  layers; a page taken twice shares its layers. The layer list (`/Order`, radio groups, locks, automatic states)
  is carried; with more than one source each lists under the name of its file.
- **Attached files** of every source that gives a page, in one list. The same file twice is listed once; another
  file with a name that is taken becomes `name (2).ext` (case does not count, as on Windows). Only the plain
  file (name, description, data) is carried, not links to files outside.
- **Tags**: a tagged source stays tagged for the pages taken. With several sources the new tree has one
  `/Document` and a `/Part` for each source (or each repeated copy of a page); roles, classes and IDs that two
  sources use differently are renamed in the later one. The new file is marked as having suspects when a source
  has no tags.

**Not carried:** the name tree itself (named destinations), JavaScript, calculations, XFA forms, signatures,
the portfolio view and the other configurations of layers. The text of `/Alt`, `/E` and `/ActualText` is dropped
from tag elements that lost some of their pages. The new file has **no password**, also when a
source has one. A file whose permissions do not allow changing its pages can be merged only after its **owner
password** was entered in its row (*Unlock*, #166).

## What is good to know

- **Replace Pages** keeps the place, the order and the page label of every replaced page, and a bookmark of it
  leads to the new page. **Links** in the document that lead to a replaced page stop working, like those to a
  deleted one. The new page is shown as its own file has it (a turn made here does not carry over). Kept
  comments stay at the same place on the paper, so on a page of another size or direction they may sit
  elsewhere (a text box or stamp made on a page turned here keeps its direction); links and form fields of
  the old page go away with it.
- **Duplicate** carries the comments (with their replies), not the links and form fields of the page. A copy
  **shares the content and the resources** (text, fonts, pictures) of its page, so duplicating a large scanned
  page adds only a few kilobytes to the saved file (#143); its comments are its own, and so are its turn, crop
  box and marks as they are now. A page turned here shows its comments, it does not change them, and so
  does its copy. In a document with page labels a copy is labelled like an inserted page: it continues the
  label before it.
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
- A **source file** whose permissions do not allow it (*assemble*) is refused by Insert Pages, Replace Pages and
  Merge Files with a message (#146), and the **Password** field appears: the file's **owner password** allows it (#166).
  A wrong password is reported. A file that allows it is taken without a question.
- While a print job of the document runs, the pages cannot be changed.
