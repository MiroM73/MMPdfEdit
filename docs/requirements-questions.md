# Requirements and open questions

Status: **draft, waiting for the owner's answers.** Each question has lettered options; the
recommended one is marked **(rec.)**. Answers are recorded here (`Answer:`) and then turned into
issues in `docs/issues/` and phases in `docs/roadmap.md`.

[← Back to README](../README.md)

## Starting points (proposed, not final)

- **Language / UI:** Rust + eframe/egui 0.37, like RusTrace and MM PortLens (template `MMTemplate`).
  Rust is the right choice for the application; the only real decision is the *PDF engine*.
- **Model:** PDF-XChange Editor – ribbon tabs Home, View, Comment, Protect, Form, Organize, Convert,
  Share, Review, Accessibility, Bookmarks, Help; document tabs; left panes (Bookmarks, Thumbnails,
  Comments …); status bar with page navigation and zoom.
- **Visual:** the MM family look (dark/light/system theme, same palette and spacing as RusTrace),
  with the PDF-XChange *layout*. egui has no ribbon widget, so the ribbon is a custom top panel.

### PDF engine – the key technical decision

| Engine | Renders | Edits | License | Notes |
|--------|---------|-------|---------|-------|
| **PDFium** via `pdfium-render` 0.9 | yes, high quality | annotations, forms, pages, save | BSD/Apache (compatible with Unlicense) | needs `pdfium.dll` next to the exe (prebuilt binaries exist) |
| `lopdf` 0.48 (pure Rust) | no | structure: merge, split, reorder, metadata, low-level objects | MIT | good for page organisation, not a renderer |
| `hayro` 0.9 (pure Rust) | yes, young | no | MIT/Apache | single exe, but less proven on scans / odd fonts |
| `mupdf` 0.8 | yes, excellent | yes | **AGPL** | not compatible with an Unlicense release – avoid |

Proposed: **PDFium for rendering / text / annotations + `lopdf` for structural operations**, both
behind a `PdfBackend` trait so the engine can be swapped later.

### Modularity (how "add features step by step" will work)

- `pdf/` – `PdfBackend` trait (open, render page, text, annotations, save); engine is one impl.
- **Command registry** – every feature is a command (id, `t!` label, icon, ribbon tab + group,
  shortcut, enabled-state, handler). Ribbon, menus, shortcuts window and the command palette are
  generated from the registry → a new feature = register a command.
- **Tools** – `Tool` trait (Hand, Select Text, Highlight, Typewriter, …) receiving page-canvas
  pointer events and drawing overlays.
- **Side panes** – pluggable panels (Bookmarks, Thumbnails, Comments, …).
- **Undo/redo** stack from day one; rendering on a background thread with a tile cache
  (page × zoom) so the UI never blocks.
- Honest expectation: viewing, annotating and page organisation are moderate work; real
  **Edit Text / Edit Objects** (rewriting content streams) and **OCR** are very large and come last.

## Questions

### A. Purpose and scope
1. **Main use case?** (the open files in the screenshots are scanned vocabulary worksheets)
   a) read + annotate + write onto scanned worksheets (Typewriter / Text Box) and print **(rec. if true)**
   b) general viewer first, annotations later
   c) full editor from the start (edit existing text)
2. **Phase 1 scope** (multi-select): a) viewer: open, tabs, zoom, page modes, thumbnails, bookmarks,
   search, select + copy text **(rec.)** b) annotations (see C) c) page organisation (see E)
   d) printing e) forms
3. **Which PDF-XChange features do you actually use?** List the 5–10 most important ones
   (everything else gets lower priority).

### B. Engine and distribution
4. **Is shipping `pdfium.dll` next to the exe OK?**
   a) yes **(rec.)** b) must be one single exe → pure-Rust renderer (`hayro`), lower quality
   c) embed the DLL in the exe and unpack at start
5. **Platform:** a) Windows only, Linux must just build **(rec.)** b) full Linux/macOS support

### C. Annotations and saving
6. **Annotation types first** (multi-select): Highlight, Underline, Strikeout, Sticky Note,
   Typewriter / Text Box, Callout, Free-hand (Pencil), Rectangle / Oval / Arrow / Line, Stamp,
   Measure (Distance / Area), Attach file.
7. **Saving annotations:** a) standard PDF annotations, editable later in any viewer **(rec.)**
   b) flatten into page content on export only c) both (Save / Save flattened copy)
8. **Save mode:** a) incremental save (fast, keeps signatures) **(rec.)** b) full rewrite (smaller file)
   c) both with an option

### D. Viewing
9. **Page display modes:** single, continuous, facing, facing continuous, split view, rotate view –
   all of them or just continuous + single first?
10. **Dark pages / override colours** (PDF-XChange "Dark Pages"): needed? a) yes **(rec.)** b) later
11. **Password-protected PDFs:** a) open with password prompt **(rec.)** b) also change / remove security

### E. Organise, forms, convert
12. **Page operations first:** insert, delete, extract, move, duplicate, rotate, crop, merge, split,
    replace, number pages, watermark, header / footer – which ones?
13. **Forms:** a) fill existing forms **(rec. first)** b) create form fields c) later
14. **Convert / OCR / export:** export page as image, PDF → Word / Excel, OCR, scan enhance (deskew,
    clean scans) – which ones, if any, and when? (OCR needs an extra engine, e.g. Tesseract)
15. **Printing:** a) needed in Phase 1 (Win32 print API) b) later c) not needed

### F. Application behaviour
16. **Ribbon:** a) full ribbon like PDF-XChange (custom panel, ~60 commands over time) **(rec.)**
    b) the MM family menu bar + toolbar
17. **Icons:** a) drawn in code like `icon.rs` (no files) b) an icon set (SVG/PNG) embedded in the exe
    c) emoji / text glyphs for now
18. **Document tabs and sessions:** one window with tabs; reopen last session; recent files list?
19. **Single instance:** opening a PDF from Explorer adds a tab to the running window? **(rec.)**
20. **`.pdf` file association / default viewer:** needed (like RusTrace `.log`)?
21. **Command line:** `file.pdf [page]`, `--page`, `--zoom`, `--print` – which are useful?
22. **Languages:** same four as the siblings (English, Slovenčina, Čeština, Deutsch)? **(rec.)**
23. **Performance target:** typical size of your PDFs (pages / MB)? Scans of hundreds of MB?
24. **Updates / GitHub / releases:** same flow as the siblings (update check, release script)?

## Answers

_(to be filled in)_
