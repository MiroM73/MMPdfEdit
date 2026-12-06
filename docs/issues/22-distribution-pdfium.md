# Ship pdfium.dll, third-party notices and update the DLL with the program

- `scripts/package.ps1` and `.github/workflows/release.yml` include `pdfium.dll` (the build matching the
  `pdfium-render` API feature in use) and `THIRD-PARTY-NOTICES` (PDFium BSD plus FreeType, libjpeg-turbo,
  OpenJPEG, lcms, zlib; icon set MIT). The Unlicense covers only our own code.
- The in-place updater (sibling `src/update.rs`) must replace the DLL as well as the exe.
- CI: tests that render need the DLL on the Windows and Linux runners, or are gated / skipped without it.
