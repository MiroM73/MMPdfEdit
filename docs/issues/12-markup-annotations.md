# Highlight, Underline, Strikeout, Sticky Note and Comments pane

Text markup tools on the selected text, Sticky Note, Comments pane listing all annotations with
jump-to, edit and delete. All are standard PDF annotations.

> **One write path (planned in #12, `11-typewriter.md`):** PDFium only displays an edited document; changes go
> through the edit session on the worker (lopdf, an incremental update on the base bytes), never through the
> PDFium editing API – a PDFium change would be lost at the next reopen.
