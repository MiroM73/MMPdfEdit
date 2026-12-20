# Redaction (Protect → Redact)

Redaction **removes** text, pictures and drawings from a document for good. A black rectangle drawn over a text is not a
redaction: the text stays in the file and can be copied.

[← Back to README](../README.md)

## Marking

| To | do this |
|----|---------|
| mark a place | **Mark Area**, then drag a rectangle; drag it or its handles to change it, `Delete` removes it |
| mark text | select it (Select Text), then **Mark Selected Text**, or *Mark for Redaction* in the right-click menu |
| mark a word everywhere | **Search and Mark…**: search all pages, choose the hits, *Mark* |
| start again | **Remove All Marks** |

**Marks alone remove nothing.** They are comments: they can be saved, changed and undone, and other PDF programs show them.

## Applying

**Apply Redactions…** changes nothing yet. It shows

- what will be removed: characters, pictures, drawings, comments, form fields with their values, links,
- which pages become pictures and why: when something under a mark cannot be cut out with certainty, the whole page is
  replaced by a picture of itself (300 dpi). Its text can then not be selected or searched any more,
- where the marked words also occur: other pages, bookmarks, document properties, names of attachments, comments, form fields,
- the digital signatures that will no longer be valid.

*Redact and Save As…* writes a **new file** and opens it. The original is never changed or overwritten. Before anything is
written the result is read again in two ways; if something were left under a mark, no file is written.

## What it does not cover

- The same text in other places stays, unless you mark it too: other pages, bookmarks, link targets, scripts, the document
  properties (the window can clear them) and attached files.
- The width of a black box can hint at the length of a word.
- An embedded font that other text still uses lists the characters it has.
- An area that reaches into the next line also takes the characters it touches there.
- The original file still contains everything.

A document whose permissions forbid changes needs its owner password first (Protect → *Enter Owner Password…*). A
password-protected document stays protected in the new file. Damaged files are refused.
