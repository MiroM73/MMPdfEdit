# Typewriter / Text Box annotation

Click on the page and type; the text stays an editable FreeText annotation (move, resize, edit, delete).
Font, size, colour, default style remembered; works on scanned pages. Part of the owner's main use case
(filling in worksheets).

Review additions: Slovak diacritics are outside WinAnsi – the appearance stream needs an embedded Unicode
font (proven in the spike, issue 00). Check the result in PDF-XChange Editor and Edge.

Owner requirement (font): the user **picks the font from a list of the installed fonts** (Windows
fonts folder), the choice is **remembered** (`Config`) and can be **changed** at any time, also per
annotation. The spike proved that any chosen TrueType font works: the font is embedded in the
appearance stream as Type0 / CIDFontType2 (Identity-H, ToUnicode), all Slovak diacritics render
correctly (checked with Calibri). Embed only the used glyphs (subset) in the real implementation;
check the font licence flag (fsType) and warn for fonts that forbid embedding.

> **Trap (#26):** `PdfiumBackend::trim_caches` reopens a document from its file to free the PDFium caches; it must skip documents with unsaved changes (add that check when the document becomes editable).
