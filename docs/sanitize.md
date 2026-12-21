# Sanitize Document (Protect → Sanitize Document…)

Removes what you may not want to share before a file leaves your hands. The result is a **new file**; the document that is
open is not changed.

[← Back to README](../README.md)

The window reads the document as it is now (with the changes not saved yet) and lists what it holds of each item:

| Item | What goes | Checked at the start |
|------|-----------|:--:|
| Metadata | document information (title, author, dates …), the XMP packet, the private data of other programs (`/PieceInfo`) | yes |
| Attached files | files attached to the document and attachment annotations | yes |
| Comments and markup | notes, highlights, shapes, stamps, text boxes – **also the text typed with the Typewriter**, which is a comment in the file (links, form fields and redaction marks stay) | yes |
| JavaScript and actions that run by themselves | JavaScript, the open action, the additional actions of pages, fields and the document | yes |
| Page thumbnails | the small pictures of the pages | yes |
| Form fields and their data | the whole interactive form: fields and what was typed into them disappear from the pages | no |
| Links | links on the pages, the web addresses in them as well | no |
| Bookmarks | the outline | no |

What only makes the document less interactive (form fields, links, bookmarks) is your own choice, so it is not checked at the
start. An item that the file has nothing of is greyed out. *Save as…* asks for the file; the new file is not opened in a tab.

**Older revisions are never in the copy.** A normal Save appends the changes to the file, so a changed or deleted text can
still be in the older part. The copy is written again from what the pages show (the same as *Save a Cleaned Copy*), so
nothing older is in it. A digital signature does not survive that, and the program asks before it writes.

A copy of a file that declares **PDF/A-1** has a plain cross-reference table and no object streams. Removing the *Metadata* takes the PDF/A declaration
away with it: that copy is an ordinary PDF.

## What it does not do

- Content in **layers that are switched off** stays, and so does invisible text (the text layer of a recognised scan): see #184.
- The same text *on a page* stays. To remove a word from a page for good use [redaction](redaction.md).
- Text in the content of the pages, in fonts or in names of destinations is not looked at.
- Private data of other programs is removed where it hangs on the standard entry for it (`/PieceInfo`); a search index of another program that is kept elsewhere is not looked for.
- An open action that is not a plain jump to a place (a web address, a program to launch …) goes with *JavaScript and actions that run by themselves*.

Internals: `docs/architecture.md` → *Sanitize Document*.
