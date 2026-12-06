# Organize: insert, delete, extract, move, rotate pages

Organize ribbon tab and Thumbnails context menu: insert pages from another PDF or blank, delete,
extract to a new PDF, move (drag in Thumbnails), rotate. Everything through PDFium (import pages, delete, move, rotate, blank page) – one engine, no second library holding the document.
Undoable until saved.

> **Trap (#26):** `PdfiumBackend::trim_caches` reopens a document from its file to free the PDFium caches; it must skip documents with unsaved changes (add that check when the document becomes editable).
