# Enhance scans: deskew, edge crop, contrast, threshold

Convert > Enhance Scans on selected pages: detect and fix skew, crop dark scan edges, brightness /
contrast, despeckle, black and white threshold. Pure Rust (`image` crate), background with preview.

> **Trap (#26):** `PdfiumBackend::trim_caches` reopens a document from its file to free the PDFium caches; it must skip documents with unsaved changes (add that check when the document becomes editable).
