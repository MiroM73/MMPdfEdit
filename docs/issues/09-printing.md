# Printing

Print dialog (printer, page range, copies, fit / actual size, annotations on / off), Win32 print API
declared directly with `// SAFETY:` comments as in the sibling projects. Render at the printer DPI in
the background. Needed for the main use case: write onto a scanned worksheet and print it.

Review additions: if the backend exposes HDC rendering use it; otherwise render in **bands** (a 600 dpi A4
bitmap is ~140 MB). `--print` (issue 10) = default printer, no dialog, exit code 0 / non-zero.
