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
