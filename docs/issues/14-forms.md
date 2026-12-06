# Fill existing forms

Text fields, check boxes, radio buttons, dropdowns and lists; Tab order; Highlight Fields toggle;
values are saved with the document.

> **Trap (#26):** `PdfiumBackend::trim_caches` reopens a document from its file to free the PDFium caches; it must skip documents with unsaved changes (add that check when the document becomes editable).
