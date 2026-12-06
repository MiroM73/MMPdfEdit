# Architecture

How the program works inside. One `##` section per feature; update the section with every
change of the feature. Never read this file whole – grep the heading (see `CLAUDE.md`).

[← Back to README](../README.md)

## UI basics

`main.rs` loads the settings, sets the language and starts eframe. `app::App::ui` is the frame
loop: menu panel, status panel, central panel, then the windows (About), then a delayed write of
changed settings. The program repaints only on input or when a timer is pending
(`request_repaint_after`), so an idle window costs no CPU.

## Renderer and refresh frames

OpenGL (glow) is the default; when it cannot start (also a panic before the app exists) the
program starts again with wgpu, restricted to DX12 on Windows when a hardware DX12 adapter exists
(less memory). `MMPDFEDIT_RENDERER=wgpu` forces wgpu.
Why: with wgpu the AMD driver kept one CPU core busy while idle (RusTrace issue #6).

## Localization and settings

`i18n.rs`: language files `key = value`, built-in (embedded) + external (`lang\` next to the exe,
`%APPDATA%\MMPdfEdit\lang`) overriding key by key; fallback to English, then to the key.
`config.rs`: `Config` with `#[serde(default)]`, written through a temporary file (atomic rename).
The app marks `cfg_dirty` and `save_config` writes at most every 2 s and on exit.

## Tests

`cargo test`: `i18n` (file format, completeness of the built-in languages, language resolution),
`config` (defaults of a partial file), `icon` (pixels and `.ico` layout).

## PDF engine spike (issue #1)

Sources: `docs/spike/`. PDFium binaries: bblanchon/pdfium-binaries (`pdfium.dll`, x64), `pdfium-render` 0.9.7.

1. **Big file:** 126 MB, 467 pages: open 3.6 ms (lazy), first page at 1200 px wide 123 ms.
2. **Slovak diacritics in FreeText:** the appearance stream PDFium generates is wrong for ť ľ ň ĺ ŕ ď.
   Fix proven: build the `/AP` stream ourselves with `lopdf` and embed the chosen TrueType font as
   Type0 / CIDFontType2 (Identity-H, `CIDToGIDMap` Identity, `W` widths, `ToUnicode`; glyph ids and
   widths via `ttf-parser`). Checked by the owner in PDF-XChange Editor: correct text, still
   editable. Any installed font can be used (the user picks it, it is remembered). Real code: subset
   the font, honour the `fsType` embedding flag.
3. **Incremental save:** `pdfium-render` hard-codes save flags 0 and `handle()` is `pub(crate)`.
   Working route: a vendored patch exposing `handle()` / `bindings` and a raw
   `FPDF_SaveAsCopy(doc, writer, FPDF_INCREMENTAL)` with a `FPDF_FILEWRITE` callback – the original
   bytes stay as a prefix, annotations survive. Saving over the open file: temp file, replace, reload.
4. **Pages:** delete (`PdfPage::delete`) and import (`copy_pages_from_document`) work.
5. **Printing:** `FPDF_RenderPage` (HDC) is not compiled in `pdfium-render` (`cfg(doc)` only). Call it
   straight from `pdfium.dll` (`GetProcAddress`), flags `FPDF_PRINTING | FPDF_ANNOT`: works into a GDI
   DC (tested with a memory DC, no physical printer). With `FPDF_PRINTING` only annotations with the
   **Print flag (`/F 4`)** are drawn – set it when creating annotations.
6. **Encryption:** `lopdf` 0.48 writes AES-256 (`EncryptionVersion::V5`); PDFium opens the result
   with the user and the owner password and returns `PasswordError` without / with a wrong one.
   PDFium's own save keeps `/Encrypt` (no `FPDF_REMOVE_SECURITY` in `pdfium-render`), so set / change /
   remove password go through `lopdf` (`decrypt`, `encrypt`, `save`). The file key needs OS random bytes.
7. **Threading:** `pdfium-render` has the `thread_safe` feature on by default; all calls still go
   through the single backend worker.

Consequence: keep a small vendored / patched `pdfium-render` (or an own FFI layer for save flags,
HDC printing and page handles).
