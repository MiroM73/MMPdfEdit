# Spike: prove PDFium (pdfium-render) on the risky parts before building on it

Throw-away prototype (separate `examples/` or branch, not part of the app) that must answer, with a
written result in `docs/architecture.md`:

1. Open a 150 MB+ scanned PDF and render a page: time and memory.
2. Create a **FreeText** annotation containing Slovak diacritics (č ť ľ ň ĺ ŕ ô ž š ď) – these are outside
   WinAnsi, so the appearance stream needs an embedded Unicode font. Save it and open the result in
   PDF-XChange Editor and Edge: is the text visible and the annotation still editable?
   Fallback if it fails: text page objects with an embedded TrueType / CID font (less editable).
3. **Incremental save** to the same path (check the flag really is exposed by pdfium-render 0.9 and that
   annotations survive – see crbug.com/pdfium/1518). Fallback: full rewrite (changes the owner's answer 8).
   Saving over the open file: temp file, replace, reload.
4. Move and delete a page; import pages from another PDF.
5. Print one page (HDC rendering exposed? otherwise banded bitmap).
6. Open an encrypted PDF with a password; check that `lopdf` can write AES-256 encryption (set / change password).
7. Threading: all PDFium calls on one worker thread.

Outcome decides the details of issues 01, 09, 11, 13, 15 and 18. Do this before issues 01-10.
