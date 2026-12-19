# Changes to pdfium-render 0.9.7

Upstream: https://github.com/ajrcarey/pdfium-render (MIT / Apache-2.0, see `LICENSE.md`).
Only `src/`, `Cargo.toml`, `build.rs` and the licence were copied (no `include/`, no tests).

- `src/pdf/document/page.rs`: `PdfPage::page_handle()` is `pub` instead of `pub(crate)`. Needed to hand
  the `FPDF_PAGE` to `FPDF_RenderPage` for printing into a device context (issue #10).
- `src/pdf/document/permissions.rs`: `PdfPermissions::annotation_bit()` added. The existing
  `can_add_or_modify_text_annotations()` returns an error for AES-256 files (security handler revision 5 / 6),
  and the typewriter must know whether it may annotate them (issue #12).
- `src/lib.rs`: `#![allow(warnings)]`, so the build output only shows our own warnings.
- `src/pdf/document/permissions.rs`: `PdfPermissions::form_fill_bit()` added: filling form fields is allowed by
  "fill in forms" (bit 9) or by the annotation bit (issue #15).
- `src/pdf/document.rs`: `PdfDocument::page_label(index)` added (`FPDF_GetPageLabel`), so the page box and the
  thumbnails can show the labels of `/PageLabels` (issue #80).
- `src/pdf/action/launch.rs`, `src/pdf/action/remote_destination.rs`: `file_path()` added (`FPDFAction_GetFilePath`), so a
  link to another file can name the file (issue #93).
- `src/pdf/document/page/object.rs`: `is_active()`, `set_active()`, `set_inactive()`, `is_inactive()` are also built for
  the `pdfium_8179` feature (`pdfium_latest`); upstream's `cfg` list stops at `pdfium_8125`. Dark pages draw a picture alone
  by switching the other objects off (issue #177).
