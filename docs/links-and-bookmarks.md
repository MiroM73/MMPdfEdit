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

Every jump of a link (and every click in the Bookmarks or Thumbnails pane) remembers the place it left.

| Command | Keys |
|---------|------|
| View → *Previous View* | Alt+Left, the "back" button of the mouse |
| View → *Next View* | Alt+Right, the "forward" button of the mouse |

The list holds the last 100 places of each document and starts empty when pages are deleted, moved or
inserted (the remembered places would point at other pages).

## Editing bookmarks (issue #94)

The Bookmarks pane (F4) edits the outline of the document. Every change is one step of Undo / Redo
(Ctrl+Z / Ctrl+Y) and is written into the file with the next Save, like any other change.

| What | How |
|------|-----|
| **Add** a bookmark for the place in view | Bookmarks → *Add Bookmark* (Ctrl+Shift+B), the `+` button of the pane, the page menu (right click on a page) or *Add Bookmark* in the empty pane. It comes after the selected bookmark (at the end when none is selected) and its title is ready to be typed |
| a **child** bookmark | right click a bookmark → *Add Child Bookmark* |
| **Rename** | double click, F2 or right click → *Rename*; Enter or a click elsewhere keeps the title, Esc cancels |
| **Delete** | Delete key (pointer over the pane) or right click → *Delete* (its children go with it) |
| **Move** | drag it onto another bookmark: the upper edge of a row puts it before, the lower edge after, the middle makes it the last child; or right click → *Move Up* / *Move Down* / *Indent* / *Outdent* |
| **Set the destination** | go to the place, right click the bookmark → *Set Destination to the Current View* |

A click on a bookmark selects it and shows its place (with its zoom, when the bookmark has one);
Previous View (Alt+Left) returns.

Good to know:

- A new bookmark points at the top of the view on its page and keeps the zoom the reader has.
- Bookmarks that do something other than going to a page (a web address, another file, a script)
  can be renamed, moved and deleted; their action stays as it is.
- Moving or turning pages keeps every bookmark on its page; a bookmark of a **deleted page stays
  without a target** (it can be given a new one with *Set Destination*), and Undo of the delete gives
  it its page back.
- Colour, style and other properties a bookmark has in the file are kept.
- The permissions of a protected document must allow changing it (as for organizing pages).
