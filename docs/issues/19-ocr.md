# OCR: searchable text layer and text extraction

`OcrEngine` trait; first engine Windows.Media.Ocr (languages from installed Windows language packs,
English and Slovak). Recognise selected pages, add an invisible text layer (the scan becomes searchable
and copyable) and extract the text to clipboard / `.txt`. Progress, cancel, background thread.

Review additions: Windows OCR supports Slovak and English **only when the OCR language pack is installed**
(administrator action, several minutes). Detect it with `OcrEngine.AvailableRecognizerLanguages`, show the
exact install command / Settings path, or offer the Tesseract engine (issue 21). WinRT through the
`windows` crate (exception recorded in `CLAUDE.md`).

> **Trap (#26):** `PdfiumBackend::trim_caches` reopens a document from its file to free the PDFium caches; it must skip documents with unsaved changes (add that check when the document becomes editable).
