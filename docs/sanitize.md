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
| Hidden layers | the content of layers that are switched off on the screen, comments (with the replies to them), links and form fields that belong to them, and the names of these layers | yes |
| Hidden text | invisible text on the pages, such as the search layer of a recognised scan | no |

What only makes the document less interactive (form fields, links, bookmarks) is your own choice, so it is not checked at the
start. An item that the file has nothing of is greyed out. *Save as…* asks for the file; the new file is not opened in a tab.

## Hidden layers and hidden text

**Hidden layers.** A layer counts as hidden when a viewer does not show it on the screen when the file is opened: it is switched off
in the default configuration, or by its usage rule for viewing. A layer that is off on the screen but **printed** counts as hidden too, so
a copy without it no longer prints it. Rules for zoom, language or printing never make a layer hidden, and other configurations stored in
the file do not count. Content that depends on several layers is worked out from the rule in the file.

The content is really taken out of the pages, forms, patterns, glyphs that are drawings, soft masks and the appearances of comments, with
the pictures and fonts that only it used, and with the texts that repeat it for screen readers – also where they stand around a drawing
that lost only a part. The moves between hidden letters go too, because they tell how wide each letter was; where visible text goes on after
them, a single move to its place is left. The same goes for moves of the whole drawing (operator `cm`): of many steps between hidden
parts a single one remains, and only where something visible follows. A clip path under which only hidden content was drawn goes, also when
it was set outside of the hidden part. A comment, link or field whose whole appearance is on a hidden layer goes with its text or value, and
so do the replies to a removed comment (when such a reply has a look of its own on the page, the item is refused). A page that lost something loses its small picture (thumbnail). The pages look the same: what is
visible stays in its place. Layers that are on stay as they are. Private data of other programs (`/PieceInfo`), which may hold the whole
drawing once more, go as well, and so do fonts and pictures that no page uses.

**Hidden text.** Text that is written in the "invisible" mode is removed. A recognised scan keeps its picture, but it **cannot be
searched and its text cannot be copied** any more; recognise it again (OCR) if you need that. That is why the item is not checked at the start.
Text in the colour of the background or under a picture is not "hidden text" – it is visible content, use [redaction](redaction.md).

**When it cannot be done safely**, the item is greyed out and the window says why and on which pages; the other items still work. It happens

- when the content of a page cannot be read to its end, or is written in a way programs read differently;
- when it is not certain whether a layer is shown – also when an action that runs by itself when the document or a page is opened switches
  the layer, and when a layer that is switched off says it is made for another purpose than viewing;
- when visible text follows hidden text of unknown length;
- when one drawing is hidden in one place and seen in another;
- when a hidden shape cuts something visible (a plain rectangle, or a shape of a few level and upright lines, stays as it is);
- when only a part of the appearance of a comment or a field is hidden, and it has a text or a value that may say the same;
- when invisible text is set in a font whose letters are drawings (Type 3): by the PDF specification it is visible, many programs show nothing.

A new file is read once more before it is saved, and nothing is saved if anything hidden is found in it. This second look uses the same rules
as the removal: it is a safety net, not a proof.

What stays:

- A font that both visible and hidden text use stays whole, with the letters only the hidden text needed.
- Names of colours (spot colours) that only a hidden layer used.
- The **name** of a hidden layer that a rule for visible content still names (*show this when layer A or layer B is on*).
- The author of a comment and the name and tooltip of a field, when only a part of its appearance was hidden.
- Moves of the whole drawing (operator `cm`) between two visible things, as one total: it can tell how much room the hidden content took.
  Single steps remain where they cannot be joined: something visible is drawn between them, or a clip path or a soft mask that visible
  content needs is set between them. Steps between drawings that are used as a whole (forms) also remain when all of their own content
  was hidden. The last digits of a total can carry tiny rounding differences, never a step. In rare cases such a difference
  (far below a thousandth of a point) draws a letter one screen pixel beside its old place.
- The outline of a cut (clip path) that something visible is drawn under, also when it was made around hidden content – for instance
  boxes around words that are not ended before visible content follows; of a cut that is painted as well; and of a cut around a drawing
  that is used as a whole (a form) whose own content was all hidden.
- Colours, line widths and empty groups of operators in the content, which tell that something was there, not what.
- How far visible text on the same line was moved by the hidden text before it, as one number.
- Bookmarks, names of destinations, attachments and other texts elsewhere in the document that say the same as the hidden content: nobody can tell
  that they do.

A script that switches layers when the document is opened is not run, so it does not count for what is hidden.

Some programs, PDFium (which draws the pages here) among them, do not follow every rule for layers. When they take a layer for on
that is off by the rules, or the other way round (its own viewing state that the file does not ask for, another configuration made for
viewing), nobody can say what you see, and the item is refused if content depends on it. They also show
the hidden parts of soft masks and of some patterns and annotations; those go, as the PDF specification hides them.

## Older revisions

**Older revisions are never in the copy.** A normal Save appends the changes to the file, so a changed or deleted text can
still be in the older part. The copy is written again from what the pages show (the same as *Save a Cleaned Copy*), so
nothing older is in it. A digital signature does not survive that, and the program asks before it writes.

A copy of a file that declares **PDF/A-1** has a plain cross-reference table and no object streams. Removing the *Metadata* takes the PDF/A declaration
away with it: that copy is an ordinary PDF.

## What it does not do

- Text that only cuts what is drawn after it (outside of a hidden layer), white text and text under a picture stay.
- The same text *on a page* stays. To remove a word from a page for good use [redaction](redaction.md).
- Text in the content of the pages, in fonts or in names of destinations is not looked at.
- Private data of other programs is removed where it hangs on the standard entry for it (`/PieceInfo`); a search index of another program that is kept elsewhere is not looked for.
- An open action that is not a plain jump to a place (a web address, a program to launch …) goes with *JavaScript and actions that run by themselves*.

Internals: `docs/architecture.md` → *Sanitize Document*.
