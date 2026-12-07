# Organize: insert, delete, extract, move, rotate pages

Organize ribbon tab and Thumbnails context menu: insert pages from another PDF or blank, delete,
extract to a new PDF, move (drag in Thumbnails), rotate. Everything through PDFium (import pages, delete, move, rotate, blank page) – one engine, no second library holding the document.
Undoable until saved.

> **Trap (#26):** `PdfiumBackend::trim_caches` reopens a document from its file to free the PDFium caches; it must skip documents with unsaved changes (add that check when the document becomes editable).

> **Plan first:** edited documents are written as an incremental update on the base bytes (#12, `11-typewriter.md`);
> page operations have to fit that write path (or save before / after them) – decide it in this issue's plan.
