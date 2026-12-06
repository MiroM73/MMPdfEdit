# Highlight, Underline, Strikeout, Sticky Note and Comments pane

Text markup tools on the selected text, Sticky Note, Comments pane listing all annotations with
jump-to, edit and delete. All are standard PDF annotations.

> **Trap (#26):** `PdfiumBackend::trim_caches` reopens a document from its file to free the PDFium caches; it must skip documents with unsaved changes (add that check when the document becomes editable).
