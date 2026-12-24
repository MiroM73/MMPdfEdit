# Requirements and open questions

Status: **answered by the owner (see the end); turned into the roadmap and issue drafts.** Each question has lettered options; the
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

Proposed (revised after the design review): **PDFium as the single engine** for rendering, text, annotations,
forms and page operations (import / delete / move / rotate pages are all in PDFium), behind a `PdfBackend`
trait so the engine can be swapped later. Two libraries holding the same open document would mean
save-and-reload cycles that break incremental save and undo, so **`lopdf` is used only for gaps confirmed by
the spike** – currently: writing password encryption (lopdf 0.4x can encrypt, AES-256).

### Modularity (how "add features step by step" will work)

- `pdf/` – `PdfBackend` trait (open, render page, text, annotations, save); engine is one impl.
- **Command registry** – every feature is a command (id, `t!` label, icon, ribbon tab + group,
  shortcut, enabled-state, handler). Ribbon, menus, shortcuts window and the command palette are
  generated from the registry → a new feature = register a command.
- **Tools** – `Tool` trait (Hand, Select Text, Highlight, Typewriter, …) receiving page-canvas
  pointer events and drawing overlays.
- **Side panes** – pluggable panels (Bookmarks, Thumbnails, Comments, …).
- **Undo/redo** from day one. PDFium mutates the document in place, so plain do/undo actions do not work
  for e.g. page delete: the strategy (snapshot before destructive operations, or an app-side edit model
  applied on save) is decided in issue 01.
- **Threading:** PDFium is not thread-safe. All documents live on **one worker thread**; render, thumbnails,
  search, text extraction and print rendering are queued jobs with priority and cancellation of stale jobs.
  The UI talks to it through messages.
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

Decisions of the owner (numbers refer to the questions above):

1. Main use: **read, write (onto scanned worksheets) and print.**
2. Phase 1 scope in the owner's wish: viewer, annotations, page organisation, printing, forms –
   split into phases in `roadmap.md` (the viewer + printing first, because everything builds on it).
3. Most used features: reading, search, several open files, **scanning and reordering scanned pages**,
   **Typewriter** (inserting text into a document), **OCR and extracting text** from a document.
4. **PDFium DLL next to the exe: yes.**
5. Platforms: Windows is the target; Linux must keep building. (Owner asked what Linux/macOS support
   would mean – see "Clarifications".)
6. Annotations first: Highlight, Underline, Strikeout, Sticky Note, Typewriter / Text Box.
7. Annotations are saved as **standard PDF annotations.**
8. Save: **incremental.**
9. Page modes first: **continuous and single** (facing / split / rotate view later).
10. **Dark mode: yes** – both the UI theme (already in the template) and *dark pages* (see below).
11. Password-protected PDFs: open with password **and** change / remove security.
12. Page operations first: **insert, delete, extract, move, rotate.**
13. Forms: **fill existing forms.**
14. Convert / OCR: see "Clarifications" (owner asked for details).
15. **Printing in phase 1.**
16. **Full ribbon** like PDF-XChange.
17. Icons: owner asked for a recommendation – see "Clarifications".
18. Reopen the last session: **yes**; recent files: **yes.**
19. Single instance, files open as tabs: **yes.**
20. `.pdf` file association: **yes.**
21. Command line, for a start: `--page`, `--print`, `--convert`.
22. Languages for now: **English and Slovenčina** (the other two language files of the template stay,
    but are not maintained for the new strings until requested).
23. Typical files up to ~150 MB; **optimise for larger** (lazy page loading, tile cache, memory-mapped
    file, rendering off the UI thread, never rasterise the whole document).
24. Updates / GitHub / releases: **same flow as the siblings.**

### Clarifications

**5 – what Linux / macOS support would mean.** The Rust / egui part runs there as it is. Extra work:
a PDFium binary for each OS; replacing every Win32 part (printing, single instance, file association,
splash, in-place update, scanner access); packaging (AppImage / .deb, a signed and notarised `.app`);
and testing on those systems. Decision: not now; CI keeps the Linux build green so the door stays open.

**10 – dark mode.** Two separate things. (a) The *UI theme* (dark / light / system) – already in the
template. (b) *Dark pages* – the PDF page itself is rendered with inverted lightness (white paper →
dark grey, black text → light), hue kept, so reading at night does not blind you; images can be
excluded. It is a post-process of the rendered page bitmap, switchable in View, per document.

**14 – convert / OCR / scans in detail** (ordered by how well they fit the owner's use):
- *Scanner acquisition* – scan straight into a PDF page (Windows WIA API; many scanners also support
  it through the system "Scan" driver). Needed for "scan and reorder pages".
- *Enhance scans* – deskew, crop the dark scan edges (visible on the worksheet screenshots),
  contrast / brightness, despeckle, B/W threshold. Pure Rust (`image` crate); moderate effort.
- *OCR* – recognise text on scanned pages and (a) add an **invisible text layer** so the scan becomes
  searchable / copyable, (b) **extract the text** to the clipboard / a `.txt` file. Engine options:
  **Tesseract** (best quality, languages `eng`, `slk`; a native library + language data shipped with
  the program), **Windows.Media.Ocr** (built into Windows 10/11, no extra files, languages depend on
  the installed Windows language packs), or the pure-Rust `ocrs` (smaller, Latin scripts, weaker on
  diacritics). Recommended: Windows OCR first (zero dependencies), Tesseract as an optional engine
  behind an `OcrEngine` trait.
- *Export page as image* – PNG / JPEG at a chosen DPI. Easy.
- *PDF → Word / Excel* – needs layout reconstruction (paragraphs, tables); text-only `.docx` is easy,
  faithful Word / Excel is a very large effort. Deferred.
- *`--convert`* (command line) – proposal: `--convert png|txt|ocr <file> [--page N] [--out path]`;
  to be fixed when the feature is implemented.

**17 – icons: recommendation.** An **embedded SVG icon set, tinted by the theme**. Reason: a ribbon needs
60+ icons and they must look right in both dark and light themes; icons drawn in code (like the app
icon) do not scale to that many and are slow to author; PNG sets do not follow the theme colour. Use
an MIT-licensed set (Tabler Icons or Fluent UI System Icons), rendered by `egui_extras` SVG support,
monochrome with an accent colour – clean, consistent, and in the spirit of the MM family look.
The application icon itself stays drawn in code.

### Confirmed after the clarifications
- Platform: **Windows only for now** (Linux build kept green in CI). *Changed by the owner on 2026-12-24: Linux and macOS
  with all features, phase 15 of `roadmap.md`.*
- Dark mode: **both** the UI theme and dark pages.
- Convert / OCR / scans plan (clarification 14): **agreed.**
- Icons: **embedded SVG set tinted by the theme** (recommendation accepted).
- GitHub issues are **not created yet** and phase 1 is **not started** – waiting for the owner's go-ahead.

### Still open (to settle when the feature comes)
- Typewriter details: fonts, font size, colour, default style, keeping the text editable.
- ~~Which scanners the owner has (WIA vs. TWAIN)~~ – settled with #17: Canon MG6150 over WSD, WIA only.
- Exact `--convert` formats.

## Design review (Opus, 2026-12-06) – outcome

Applied to the drafts:
- **Spike first (issue 00).** The riskiest feature is the main use case (Typewriter), and it sits in
  phase 2. Before building on PDFium, prove it: open a 150 MB scan and render; create a FreeText annotation
  with Slovak diacritics (č ť ľ ň ĺ ŕ ô are outside WinAnsi, so the appearance stream needs an embedded
  Unicode font) and check it in PDF-XChange and Edge; incremental save to the same path; move and delete a
  page; print one page. Check the `pdfium-render` 0.9 API for the incremental-save flag, FreeText
  creation and HDC rendering – do not assume them. A Pdfium mailing-list thread cites crbug.com/pdfium/1518
  (incremental save of annotations possibly broken) – the spike must settle it. Fallbacks: text page objects
  with an embedded TrueType/CID font (less editable); full rewrite instead of incremental save (this would
  change answer 8).
- **One engine**, see above. Issue 15 uses PDFium for page operations.
- **Passwords:** PDFium opens encrypted files and can drop security on save, but cannot encrypt. Set / change
  uses `lopdf` (encryption write confirmed in its API; to be proven in the spike).
- **Threading and saving:** single PDFium worker thread (above). "Memory-map the file" is dropped – PDFium
  reads the file itself. Saving over the open path needs temp file → replace → reload (Windows file locking).
- **Windows OCR and Slovak:** verified on Microsoft Learn – the Windows OCR engine supports Slovak and
  English, but only when the language's OCR pack is installed (`Language.OCR~~~sk-SK~...` capability, an
  administrator action, several minutes). The program must detect a missing pack (`OcrEngine.AvailableRecognizerLanguages`)
  and tell the user how to install it – or fall back to Tesseract (issue 21). The "Windows OCR first" plan holds.
- **Binding crate exception:** WIA is COM and Windows.Media.Ocr is WinRT; hand-declaring them is not
  reasonable, so the `windows` crate is used for those (and only those) parts. Recorded in `CLAUDE.md`.
- **Distribution:** `package.ps1` and `release.yml` ship `pdfium.dll` (version matched to the
  `pdfium-render` API feature) and a `THIRD-PARTY-NOTICES` file (PDFium BSD plus its bundled FreeType,
  libjpeg-turbo, OpenJPEG, lcms, zlib; the SVG icon set MIT – the Unlicense covers only our own code).
  The sibling updater replaces only the exe, so it must also update the DLL. CI tests that render need
  the DLL on the runner or are gated.
- **Printing:** if HDC rendering is not exposed, a 600 dpi A4 bitmap is ~140 MB → render in bands.
  `--print` = default printer, no dialog, exit code 0 / non-zero.

Decisions asked from the owner (see the chat): languages (EN + SK only vs. the template's four),
moving page organisation to phase 2, and how to handle the case that set / change password cannot be proven.

### Owner's decisions after the review
- **Languages:** only English and Slovenčina are built in; `cs.lang` / `de.lang`, their embed entries and docs were removed
  (they can be re-added later as files).
- **Page organisation (issue 15)** moved to phase 2.
- **Password:** if setting / changing cannot be proven in the spike, only removal is delivered (owner informed).
