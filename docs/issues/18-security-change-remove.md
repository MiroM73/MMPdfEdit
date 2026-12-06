# Change and remove password security

Protect > Security Properties: set, change and remove the open / permissions password (needs the
current password). Saved as a full rewrite where the format requires it.

Review additions: PDFium can open encrypted files and drop security on save but **cannot encrypt**, so
set / change uses `lopdf` (AES-256 write support, proven in the spike). If it cannot be proven, only
"remove" is delivered and the owner is told.

> **Trap (#26):** `PdfiumBackend::trim_caches` reopens a document from its file to free the PDFium caches; it must skip documents with unsaved changes (add that check when the document becomes editable).
