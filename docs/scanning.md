# Scanning (Convert → Scan…)

Windows only (WIA 2.0, the scanner interface of Windows; WSD network and USB multifunction devices are
listed too). Only the **flatbed** is used (a scanner that has a document feeder only is reported as having
no flatbed); TWAIN is not used.

1. Switch the scanner on and open **Convert → Scan…**. The window lists the scanners (*Refresh* looks again) and the
   resolutions the chosen scanner accepts.
2. Pick the **resolution**, the **colour mode** (*Colour*, *Grey*, *Black and white*) and – for colour and grey – the
   **JPEG quality**. The scanner is always asked for a colour picture and the program makes grey or black and white
   itself (many scanners offer only colour); black and white uses the threshold of Otsu's method.
3. Put a page on the glass and press **Scan a page**. A progress bar and *Cancel* are shown, then the page appears
   in the list with a preview. Press the button again for the next page; *Remove* drops a page, *Clear all* all, the turn buttons ⟲ ⟳ turn a page by 90° (the page is shown turned, `/Rotate`; the picture is not changed).
4. Choose where the pages go:
   - **A new document** – *Create the document…* asks for the file (`Scan <date> <time>.pdf`, in the folder of
     the last scan) and opens it in a new tab. When the file dialog is cancelled the scanned pages stay in the window.
   - **Add to the end of the open document** / **Insert after the page in view** – *Add the pages* puts them into
     the open document like *Organize → Insert Pages*: undoable, saved with the document.

Every page is as large on paper as the scanned area is at the resolution the scanner reports. **Paper size**
(#83): *Whole glass* (a Canon MG6150 gives 2550 x 3504 px at 300 dpi = 612 x 841 pt, a little more than A4), *A4*,
*A5*, *Letter*, *Legal* or a *Custom size* in millimetres. The area starts in the top left corner of the glass
(where most flatbeds mark the paper) and is never larger than the glass; a page placed there is scanned
without the white margin of the glass. Colour and grey pages are stored as JPEG, black and white ones as 1 bit per pixel
(deflate). Settings (scanner, resolution, paper size, mode, quality, target, window position) are remembered.

Not in this version: document feeder (ADF) and duplex scanning, OCR of the new pages
(Convert → OCR…, issue #20), TWAIN. Internals: [architecture](architecture.md#scanning-issue-17).

## Enhance scans (Convert → Enhance Scans…)

Cleans up scanned pages of the open document (any document, not only the ones scanned here). Choose the pages
(*All*, *The page in view*, or a range such as `1-3, 7`) and the steps:

- **Crop the dark edges of the scan** – the dark border a scanner lid leaves is cut off; the page gets smaller.
  A picture that is dark all over is not touched.
- **Straighten a skewed page** – finds the tilt (up to ±7°) from the lines of text and turns the page; the
  corners are filled with white.
- **Automatic levels** – the paper becomes white and the ink black (a page without contrast is left alone).
- **Remove specks** – a 3 x 3 median; in black and white, black dots of a pixel or two.
- **Brightness / Contrast** – sliders, −100 … 100.
- **Colour mode** – *Colour*, *Grey* or *Black and white* (Otsu level, or a *Black and white level* of your own),
  the **JPEG quality** and the **resolution** the pages are drawn at (150, 200 or 300 dpi).

*Preview* draws the page in view (or the first chosen one) at 100 dpi and shows it before and after. *Enhance*
draws every chosen page, enhances it on a thread of its own (with progress and *Cancel*) and **replaces** the page
with the enhanced picture. The page becomes a picture: its text layer (OCR too – run OCR again afterwards), links,
form fields and comments are gone (what the view showed of them, comments and filled fields, is part of the
picture). Each run of consecutive pages is two steps of *Undo* (the new pages are inserted, then the old ones are
deleted). The document is marked as changed; nothing is written before *Save*. Settings are remembered.
Internals: [architecture](architecture.md#enhancing-scans-issue-18).
