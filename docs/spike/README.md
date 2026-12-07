# PDFium spike (issue #1)

Throw-away programs that produced the results in `docs/architecture.md` → *PDF engine spike*.
They are **not compiled** (not in `examples/`): they need `pdfium.dll` in `target/spike/`, the
dev-dependencies `pdfium-render = "0.9"`, `lopdf = "0.48"`, `ttf-parser = "0.25"` and a patched copy
of `pdfium-render` 0.9.7 (`PdfDocument::handle()` and `PdfPage::page_handle()` made `pub`,
`mod bindings` made `pub mod bindings`) wired in with `[patch.crates-io]`. To run one, copy it to
`examples/` and add those to `Cargo.toml`.

- `spike.rs` – FreeText with diacritics, page delete / import, AES-256 + password, incremental save,
  open + render timing of a big file.
- `spike_font.rs` – FreeText appearance stream with an embedded TrueType font.
- `spike_print.rs` – vector rendering of a page into a GDI device context.
- `spike_incremental.rs` – planning of #12 / #14 (2026-12-07): FreeText with a subset font appended with
  `lopdf::IncrementalDocument`, opened and rendered by PDFium; encrypted files; the edit flow with a
  *original + update* reader. Dependencies: `lopdf = "0.48"`, `ttf-parser = "0.25"`, `subsetter = "0.2"`,
  `png = "0.17"`, the vendored `pdfium-render`. Arguments: `<pdfium.dll> <output folder> [list of PDF files]`.
  On a synthetic 155 MB file: setup 34 ms, +297 MB private bytes on top of the file
  already held in memory (about 3x the file in all); 2.5 ms per edit to the rendered page.
