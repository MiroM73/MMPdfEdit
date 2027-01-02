# Comments: highlights, notes, shapes and the Comments pane

[← Back to README](../README.md)

The **Comment** tab marks text and adds sticky notes; the **Comments** pane (the speech bubble in the strip
left of the pages, F4 shows / hides the side area) lists every comment of the document. All of them are
ordinary PDF annotations, so other PDF programs show them and can change them, and this program shows and
changes theirs.

## Marking text

| To | do this |
|----|---------|
| highlight, underline or strike out selected text | select it (Select Text, Ctrl+A …) and choose Comment → **Highlight**, **Underline** or **Strikeout** |
| mark as you go | choose the tool without a selection, then drag over the text (a double click marks a word) |
| pick the colour | the bar under the tabs while the tool is chosen; it is remembered per tool |
| undo it | **Ctrl+Z**: a mark over several pages is one step |

A selection may span the whole document: the pages are read in the background ("Marking text: page n of
N"), and pages without text are left out.

## Sticky notes

| To | do this |
|----|---------|
| add a note | Comment → **Sticky Note**, click where it should be: the Comments pane opens with the note's field, type the comment |
| move it | drag it with the Sticky Note tool |
| pick a comment on the page | click it with the Hand tool, the Sticky Note tool or a marking tool (Escape lets it go) |
| delete it | pick it and press **Delete**, or right-click it → Delete |

A click on the page while a comment is being written only ends the writing; the next click adds a note.
With the Hand tool a drag still scrolls; the file is read for editing only when a comment is changed. On a
document whose comments were not listed yet, the first right click on a comment picks it and the next one
opens its menu.

## Shapes

Comment → **Rectangle**, **Oval**, **Line**, **Arrow** (group *Shapes*).

| To | do this |
|----|---------|
| draw one | drag on the page; with **Shift** a square, a circle, or a line at a multiple of 45° |
| move it | drag it (its outline or line; a filled shape anywhere) |
| resize it | pick it and drag a handle (the two ends of a line) |
| change its look | pick it and use the bar under the tabs: line colour, fill (rectangle, oval), width, dashed, opacity |
| drop a drag | **Escape** while the button is down |
| delete it | pick it and press **Delete** |

With nothing picked the bar sets the look of the next shape; each of the four tools remembers its own.
A shape of another program that has something this program cannot draw (a cloudy border, leader lines,
another line ending ...) keeps its look: only its comment can be changed and it can be deleted.

Distance, Perimeter and Area (group *Measure*) are shapes that show their value: see [measuring](measure.md).

## Free-hand drawing

Comment → **Pencil** and **Eraser** (group *Draw*).

| To | do this |
|----|---------|
| draw | drag on the page; each stroke is a drawing of its own (and one Ctrl+Z) |
| change the look | the bar under the tabs: colour, width, opacity |
| move or resize a stroke | click it, then drag it or one of its handles |
| wipe strokes away | choose the **Eraser** and click or drag over them; one Ctrl+Z brings all of one drag back |

The Eraser removes whole strokes, never a part of one, and only free-hand drawings. A drawing of another
program with several strokes is one comment and goes as a whole. Pen pressure is not used.

## Stamps and images

Comment → **Stamp** and **Add Image** (group *Stamps*).

| To | do this |
|----|---------|
| stamp a page | **Stamp**, choose one in the window, then click the page |
| put a picture on a page | **Add Image**, pick a PNG or JPEG file, then click the page |
| paste a picture | **Ctrl+V** with a picture on the clipboard: it goes to the middle of the current page |
| move or resize | with the Stamp tool drag it, or one of its four corners (the ratio stays) |
| turn it | set the **Rotation** in the bar (a value, a step from the list, or −15° / +15°) before placing it, or with the stamp picked |
| make it see-through | choose the opacity in the bar **before** placing it |

The text stamps (Approved, Rejected, Draft …) are in the language of the program; *With date and name*
adds a second line with the author of **Preferences → Comments** and today's date. Your own pictures:
*Add to your images…* or copy PNG / JPEG files into the `stamps` folder (*Open folder*; it is next to the
settings).

A large PNG, JPEG or pasted picture is made smaller before it goes into the document (**Preferences →
Comments**, 2000 pixels unless changed); a smaller JPEG goes in as it is, a larger one is encoded again
as a JPEG and keeps its turn from the camera (EXIF orientation). CMYK,
12-bit, arithmetic and lossless JPEGs cannot be used. A stamp of another program, or one of ours after
saving and opening the file again, keeps its look: it can be moved, resized and turned, not recoloured or made
see-through. The rotation (issue #132) is clockwise in degrees as the page is shown; the value in the bar is also used
for the next stamps, a pasted picture starts upright. There are no handles for a stamp with the other tools.

## Handwritten signature

Comment → **Handwritten Signature…** (group *Stamps*) puts **a picture of your signature** on a page. It is not a
digital signature with a certificate and proves nothing about the document; for that use
[**Protect → Sign Document…**](signatures.md) (the window has a link to it).

| To | do this |
|----|---------|
| draw one | **Draw…**, write in the white area with the mouse or a pen, **Save**. *Undo stroke*, *Clear* and the thickness of the line are above |
| take one from a photo or scan | **From a picture…**, pick a PNG or JPEG; set the **Strength** until the preview shows the signature and nothing else, **Save** |
| keep several | save each under its own name (the full one, initials); a name that exists gets a number |
| place one | choose the colour, click the signature, then click the page; every further click places it again |
| move, resize, turn, delete | as a stamp (see above), with the Stamp tool |
| remove a saved one | **Delete** beside it, and confirm. What is already in documents stays |

A placed signature is about 150 points wide (at most 60 high). It is an ordinary stamp annotation with a transparent
background and the print flag, so other programs show and print it. The **colour** (black or blue) is for the
signatures placed from then on; to change one that is on a page, delete it and place it again. The opacity of the
Stamp bar does not apply.

**Pictures:** sign on plain white paper and let the picture show only the paper: a table edge or lines printed on the
paper count as ink. Uneven light is allowed for. A PNG that already has a transparent background is used as it is.

Saved signatures are PNG files in the `handwriting` folder next to the settings. They are personal data: they are not
part of the settings export and their names are not logged ([privacy](privacy.md)).

## Callout

Comment → **Callout**, click the point the text speaks of and type. The box appears beside it with a
line and an arrow to the point. Pick the box (a click) to move or resize it, drag the round handles to
move the **knee** of the line and the **end** of the arrow. It is a standard `FreeText` callout, so other
programs show it the same way. A callout made by another program is listed and can be deleted, not changed.

## Attach File

Comment → **Attach File**, choose the icon (pushpin, paperclip, graph, tag) in the bar and click the page:
pick a file (at most 256 MB) and it is stored **inside the PDF**. Drag the icon with the tool to move it.
In the Comments pane, or with a right click on the icon:

- **Save attachment as…** writes the file out, unchanged.
- **Open** asks first, then writes the file into a temporary folder and opens it. Files that can run
  programs (`.exe`, `.bat`, `.ps1`, `.lnk`, documents with macros, …) are never opened from here.

The name of a file from a document is cleaned before it is used, and on Windows the written file is marked
as coming from elsewhere. Files attached to the document as a whole (not to a page) are not listed yet.

## Cut, copy, paste, duplicate

| To | do this |
|----|---------|
| copy or cut the picked comment | **Ctrl+C** / **Ctrl+X**, Home → **Clipboard**, or a right click on it |
| paste it | **Ctrl+V** (middle of the view), or right click on the page → **Paste** (there) |
| make a second one beside it | right click on it → **Duplicate** |
| make a text box of text from another program | **Ctrl+V** |
| let new ones look like this one | right click on it → **Use as default style** |

A copied comment can go to another page and another document; a reply becomes a comment of its own and
replies are not copied. A stamp that was read from a file can only be pasted into that document.
Comments the program cannot draw again (other programs' kinds or looks) are not copied. While text is
selected with a text tool, Ctrl+C copies the text. A short text of the comment goes to the system
clipboard too: the program recognises its own copy by it.

## The Comments pane

- **Reply** (picked comment) adds a reply and opens its text; **Set state** adds a reply that sets a review state
  (Accepted, Rejected, Cancelled, Completed). A comment shows the state of its last such reply in brackets after its
  name, the reply itself is named by its state. Replies are not drawn on the page (an empty appearance) and are
  written as other readers do: `/IRT`, `/RT /R`, and `/StateModel /Review` + `/State` for a state.
- Comments are grouped by page, top to bottom; **replies** stand under the comment they answer. Every row shows
  the colour, the kind, the author and the time (in local time).
- A click on a row shows the comment on its page and picks it (it is outlined on the page).
- The picked comment offers its **comment text** (it is saved as a change when you leave the field or pick
  another row), its **colours** (marked text and notes) and **Delete**. Deleting a comment deletes its replies
  too; one Ctrl+Z brings all of them back.
- A typewriter text box shows its text; **Edit text** switches to the Typewriter and puts the cursor into it.
- Comments of kinds this program does not draw (polygons, carets …) can get another comment text and
  can be deleted. Read-only and locked comments are only shown.
- Right-click a comment on the page (with a marking or the Sticky Note tool) for its colours, Edit comment and
  Delete.

## Filter and sort

The bar above the list of the Comments pane sorts **by page**, **by date** (oldest first, undated last) or
**by author**, and filters by **author**, **type**, **review state** and **colour**. A comment and its replies
stay together: the first comment of a thread decides whether the thread is shown (the state is the thread's
latest one). The picked comment stays visible. The choice lasts until the program is closed; **Clear** removes
the filter.

## Summary, export, import, flatten

Comment → **Manage**:

- **Summary…** saves the list of the comments (page, kind, author, text) as a `.txt` or, chosen by the file
  name, an `.html` page.
- **Print Summary…** prints the same list from the program (#136), in the same Print window as a document
  (Windows only, and only when the document may be printed). The list is made from the document with its changes
  that are not saved yet, as an A4 document of its own: the title and the name of the document, a *Page N*
  heading for every page that has comments, per comment its kind, author and text (replies set in, review
  states as words), and *page / pages* at the foot. A heading never stays alone at the end of a page, a comment's
  first line of text stays with its header, and a long comment goes on over the pages. The text is set in the
  font of *Typewriter* (else a font that comes with the program), so letters like `ť ľ č` print; a character the
  font lacks prints as `?`. The window shows that it is the summary: *Current page* and *Print annotations* are
  not offered. A document without comments says so and opens no window. The summary is independent of the
  tab: it can be closed or changed while the window is open.
- **Export…** saves the comments as **XFDF**, the exchange format of other PDF programs, with the changes not
  saved yet. Stamps, pictures and attached files carry their data: the appearance of a stamp (`<appearance>`,
  the form of the stamp described as Acrobat does) with the turn of a stamp of ours, and an attached file
  (`<data>`, compressed). A file with so much data that the XFDF would pass about 240 MB writes the comments that
  do not fit without their data and says how many there were when it is saved.
- **Import…** adds the comments of an XFDF file to the document as **one Undo step**. A comment with a name
  the document has already is not added again, so importing a file twice adds nothing. Text boxes, callouts,
  marked text, notes with replies and states, shapes, **stamps, pictures and attached files** are imported
  (#135): the stamp keeps its look and stays movable and turnable, the file comes out byte for byte the same.
  Files of other programs are read as well: `<imagedata>` with a data URL or plain base64 (PNG, JPEG), an
  `<appearance>` with a picture, `<data>` not compressed or already decoded. A stamp or file without its data
  and other programs' comments this program cannot draw are counted as *not supported*. The file is checked
  as strangers' data: an action, script, layer, link to another file or the structure of the document it comes
  from is left out of an appearance, a file name is made a plain name (no folders), and an appearance that is
  too deep, too large or has no box, a data stream that cannot be decoded within limits (a file of 256 MB, 512 MB
  all together) or one with a filter the program does not undo is refused; the rest of the file is imported.
  The picture of a stamp is drawn for the rotation of the page it was exported from.
- **Flattened copy…** saves a copy with the comments drawn into the pages: they look the same and can no
  longer be picked, changed or listed. Links and form fields stay. Hidden comments are left out, and an
  attached file is **not** in the flattened copy (only its icon is drawn). The open document is not changed.

The window of the Comment tab may be narrower than its groups; scroll it sideways (mouse wheel over it).

## Author

Preferences → Documents → Comments → **Author** is written into the comments you make from then on. It is empty
by default: no name is written into a file unless you enter one. Comments of other programs keep their author.

## What to know

- The list is read from the file without preparing the document for editing, so looking at the comments costs
  little memory. The first change (or Edit comment) prepares it; when the file was changed on disk meanwhile the
  change is not made.
- The opened file changes only when you save; saving appends the changes, see [saving](saving.md). A signed
  document keeps its signature (PDF-XChange Editor reports "subsequent changes").
- Comments are printed when *Annotations* is on in the Print window.
- A document cannot be changed while it is being printed.
- A damaged file, or one whose permissions forbid annotations, shows its comments read-only. For a file changed
  on disk since it was opened the pane says so: open it again.
