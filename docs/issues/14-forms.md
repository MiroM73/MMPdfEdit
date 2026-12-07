# Fill existing forms

Text fields, check boxes, radio buttons, dropdowns and lists; Tab order; Highlight Fields toggle;
values are saved with the document.

> **One write path (planned in #12, `11-typewriter.md`):** PDFium only displays an edited document; changes go
> through the edit session on the worker (lopdf, an incremental update on the base bytes), never through the
> PDFium editing API – a PDFium change would be lost at the next reopen.
