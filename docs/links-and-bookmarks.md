# Links and bookmarks

[← Back to README](../README.md)

## Following links (issue #93)

Tables of contents, cross references and web addresses of most documents are links. With the **Hand**
and the **Select Text** tool the pointer becomes a pointing hand over a link and a small tip says where
it leads ("Go to page 12", the web address, the file). A **click** follows it; a drag that starts on a
link still scrolls (Hand) or selects text (Select Text). The other tools (Typewriter, Highlight …)
do not follow links.

| The link leads to | What happens |
|-------------------|--------------|
| a page of the document | the page is shown; when the link names a place on the page, that place is put at the top of the view (and its zoom is taken when it asks for one) |
| a web address (`http`, `https`) or an e-mail (`mailto`) | the program asks first and shows the full address, then opens it in the default browser / mail program. Preferences → Documents → *Links* can open them without asking or never |
| any other kind of address (`file:`, `javascript:`, a program's own scheme …) | never opened; the status bar says so |
| another PDF file | opened as a tab when it is in the folder of the document (or below it); a file elsewhere (another drive, a network share, `..`) only after a question that shows the path. A missing file is reported by the tab |
| any other file | **never started**; the program offers to show it in its folder |
| a script, a form action, anything else | nothing happens; the status bar says the program does not do it |

### Back and forward

Previous View leads back to the places you were at (#175). Remembered are:

- the place left by a **jump**: a link, a bookmark, a thumbnail, First / Last Page, a typed page number, a found text
  on another page, a long move with the scroll bar;
- the places reached by **reading**: where the view rested for two seconds, at least about a page from the last
  remembered place. Scrolling slowly does not fill the list.

A presentation, zooming, resizing the window and changing the view mode remember nothing.

| Command | Keys |
|---------|------|
| View → *Previous View* | Alt+Left, the "back" button of the mouse |
| View → *Next View* | Alt+Right, the "forward" button of the mouse |

Both buttons are also in the status bar beside the page number, and can be put into the quick access toolbar.

Each document has its own list of at most 20 places (Preferences → Documents → *Positions remembered per document*,
1 – 100). It starts empty when pages are deleted, moved or inserted (the places would point at other pages).

The places and the **zoom** of a document are kept after it is closed and after the program is restarted
(`%APPDATA%\MMPdfEdit\places.json`, the last 200 documents). A document opened again has the zoom it was closed with,
starts at its first page, and Previous View goes to where you stopped. *Clear list* of the recent files clears them too.

## Editing bookmarks (issue #94)

The Bookmarks pane (F4) edits the outline of the document. Every change is one step of Undo / Redo
(Ctrl+Z / Ctrl+Y) and is written into the file with the next Save, like any other change.

| What | How |
|------|-----|
| **Add** a bookmark for the place in view | Bookmarks → *Add Bookmark* (Ctrl+Shift+B), the `+` button of the pane, the page menu (right click on a page) or *Add Bookmark* in the empty pane. It comes after the selected bookmark (at the end when none is selected) and its title is ready to be typed |
| a bookmark from **selected text** (#140) | right click the selected text → *Add Bookmark*. The title is the text (lines and repeated blanks become one space, a long text is cut at a word), it leads to the top of the first selected line, and it is put **among the existing bookmarks by that place**: it follows the last bookmark (in the order of the list) that leads to the selection or before it, as its first child when that bookmark has children, else as its next sibling; before every bookmark it becomes the first one. The Bookmarks pane is shown, the new bookmark selected and its title ready to be changed. The selection stays; one Undo step removes the bookmark. Grayed while the document is printed or its pages must not be changed; not offered when copying is forbidden |
| a **child** bookmark | right click a bookmark → *Add Child Bookmark* |
| **Rename** | double click, F2 or right click → *Rename*; Enter or a click elsewhere keeps the title, Esc cancels |
| **Delete** | Delete key (pointer over the pane) or right click → *Delete* (its children go with it) |
| **Move** | drag it onto another bookmark: the upper edge of a row puts it before, the lower edge after, the middle makes it the last child; or right click → *Move Up* / *Move Down* / *Indent* / *Outdent* |
| **Set the destination** | go to the place, right click the bookmark → *Set Destination to the Current View* |

A click on a bookmark selects it and shows its place (with its zoom, when the bookmark has one);
Previous View (Alt+Left) returns to the exact place; the page number is that of the page that fills the view.

Good to know:

- A new bookmark points at the top of the view on its page and keeps the zoom the reader has.
- Bookmarks that do something other than going to a page (a web address, another file, a script)
  can be renamed, moved and deleted; their action stays as it is.
- Moving or turning pages keeps every bookmark on its page; a bookmark of a **deleted page stays
  without a target** (it can be given a new one with *Set Destination*), and Undo of the delete gives
  it its page back.
- Colour, style and other properties a bookmark has in the file are kept.
- The permissions of a protected document must allow changing it (as for organizing pages).

## Bookmarks as text (issue #95)

The outline can be written out as text and read back, so it can be prepared in a text editor or
taken from a table of contents.

| What | How |
|------|-----|
| **Copy** the bookmarks as text | Bookmarks → *Copy Bookmarks as Text*, or the right-click menu of the pane |
| **Export** them into a `.txt` file | Bookmarks → *Export Bookmarks…* |
| **Import** bookmarks | Bookmarks → *Import Bookmarks…* (also in the empty pane and its menu): type or paste the text, or *Load from a file…*; the window shows how many bookmarks it found and which lines it leaves out and why, before *Import*. With *Add after the existing bookmarks* they are added, else they replace the bookmarks of the document. One Undo step |
| **Delete all** bookmarks | Bookmarks → *Delete All Bookmarks* (asks first; Undo brings them back) |
| Expand / collapse all | the buttons of the pane, or its right-click menu |

The format is one bookmark per line: the title, a **Tab** and the page number (as the pages are
numbered 1, 2, 3 …, not their labels). A line indented more than the one above it is its child; the
indentation can be tabs or spaces.

```
Introduction	1
	Why	2
		Details	2
Chapter 2	5
```

Lines copied from a table of contents work too: `Chapter 3 ........ 45` (dots, or at least two spaces
before the number; `Windows 11` and `COVID-19` stay titles). A line without a page number becomes a
bookmark without a target. Lines with a page the document does not have, or with something that is not
a number after the Tab, are listed and left out. An imported bookmark goes to the top of its page.
Exported bookmarks that do something else (a web address, another file) come back without that action.

## Generating bookmarks (issue #85)

Bookmarks → *Generate Bookmarks…* (also in the empty Bookmarks pane) reads the pages and proposes
bookmarks in a window, where they can be checked before anything changes:

| From | What is found |
|------|---------------|
| **Headings** | lines in text larger than the body text, or bold lines of body size that stand on their own; the sizes make the levels (the largest is level 1). Left out: the title of the document (the largest text, once, on the first page, and the title pages before the table of contents – an option), running headers and footers that repeat at the top or bottom of several pages (an option), page numbers, text running sideways in the margin, the table of contents and bold paragraphs |
| **Table of contents** | the lines of the contents pages that end in a page number (after dots or a wide gap); a title that wraps to a second line is one entry, the indentation gives the level. The page is taken from a link over the line when the contents are linked, else from the page labels, else from the offset between printed and real page numbers that most entries agree on (found by looking for the titles on the pages) |
| **Every page** | "Page 1", "Page 2" … (with the page labels when the document has them). A scan without text offers only this; recognise the text first (Convert → OCR) to find headings |

In the window: the number of levels and the shortest title, the options above; every bookmark has a
check box (unchecked ones are left out, their children move up), an editable title, its page, and
↑ ↓ (move), ← → (level) and ✕ (delete). A row can also be dragged by its grip `≡` (#131): onto the upper
quarter of another row it goes before it, onto the lower quarter after it (and its sub-rows), onto the
middle it becomes its last child; its own sub-rows move with it, and a drop into its own sub-rows is refused. A `?` marks a page that was not confirmed (its title was not
found on it). *Add Bookmarks* replaces the bookmarks of the document, or adds them after the existing
ones; it is one Undo step. A bookmark from a heading goes to the heading itself, not only to its page.
When pages are deleted or moved while the window is open, it asks to generate again.

## Making and changing links (issue #96)

| What | How |
|------|-----|
| **Draw a link** | Comment → *Link*, then drag a rectangle on the page; a window asks where it leads: a page (a chosen page, or the place in view now), a web or e-mail address (only `http`, `https`, `www.`, `mailto:`), or a PDF file (*Browse…*; kept relative to the document's folder when it is in it) |
| **Change a link** | with the Link tool: click selects it (all links of the page are outlined), drag moves it, drag a corner resizes it, double click opens its window, Delete removes it |
| **Link the web addresses of the text** | Comment → *Link Web Addresses*: every `http://`, `https://` and `www.` address of every page gets a link, unless a link is already there – running it again adds nothing. Dots, commas and brackets after an address are not part of it |
| **See where the links are** | View → *Link Borders* outlines every link |

Every change is one Undo step and is saved with the document. A link drawn here has no visible
frame in other programs. Links that do something the program does not change (a script, starting a
program) can be moved, resized and deleted, but their action stays. A link marked with quad points
(some programs make them over several lines of text) can only be deleted.
