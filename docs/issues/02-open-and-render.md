# Open a PDF, render pages, single and continuous view, zoom

Open a file (dialog, drag and drop, argument), render pages on a background thread with a tile cache
keyed by page x zoom x tile. Single page and continuous scroll modes, zoom (Fit Page / Fit Width /
percent / mouse wheel with Ctrl), rotate view not needed yet.

Large files (up to ~150 MB and beyond): let PDFium load pages lazily (no own memory mapping, PDFium reads the file itself), render only visible
tiles plus a margin, cancel stale render jobs, bounded cache. Never rasterise the whole document.

Verify with a 150 MB+ scan: opens in well under a second, scrolling stays smooth, memory stays bounded.
