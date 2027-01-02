# Printing

[← Back to README](../README.md)

Home → **Print…** (Ctrl+P) prints the active document. Windows only (the command is disabled elsewhere).

## The Print window

- **Printer** – every installed printer; the last one used is remembered (otherwise the Windows default).
  **Properties…** opens the driver's own box (paper size, orientation, quality, tray …); its settings
  belong to the chosen printer and are used for this print.
- **Pages** – all pages, the current page, or a range such as `1-3, 5, 8-` (an open end means "to the last
  page"; the pages print in the order typed, so `5, 1-2` prints page 5 first). A wrong range is explained in the
  window and nothing is sent.
- **Preview** (on the right) – what will be printed; it follows every change. With one page per sheet it shows the
  chosen pages in the order they will be printed. It shows the pages themselves, not the sheet: copies, blank sides,
  scaling, turning and black and white are not part of it, and annotations are shown also when *Print annotations* is off.
  With several pages per sheet or a booklet it shows the **finished sides of the sheets**, named for example
  *Sheet 1, front*: the pages in their places, the border, empty places and the fold of a booklet. The sheet has the paper
  size and orientation of the printer settings (A4 when the driver does not say) and is shown the way it is read, so it can
  be wider than high although the paper in the printer stands upright. Go through pages or sides with the arrows, or
  click the left or the right half of the picture.
- **Copies** and **Collate** (1 2 3, 1 2 3 – otherwise 1 1, 2 2, 3 3). The copies are made by the program, not by
  the driver, so they work with every printer.
- **Layout** – *One page per sheet* (the default), *2*, *4*, *6*, *9* or *16 pages per sheet*, or *Booklet*; see
  [below](#several-pages-per-sheet). It is not remembered for the next time.
- **Sides** – *Duplex* prints on both sides of the sheet, turned over its **long edge** (like a book, the default) or its
  **short edge** (like a notepad). With more copies every copy starts on a new sheet: a side that has to stay empty is
  left blank and is not counted as a printed page.
- **Color** – *Color*, or *Black and white* (shades of grey). Black and white also works with a driver that would print in
  colour anyway, because the program itself draws in grey then.
- Sides and color show the same values as *Properties…*: a change in one is visible in the other. What the printer
  cannot do is disabled, with the reason in the tooltip; the printer is asked again when another one is selected. The choices
  are not remembered for the next time.
- **Page scaling** (one page per sheet only) – *Fit to the printable area* (enlarges or shrinks), *Shrink large pages only* (never
  enlarges) or *Actual size (100 %)*. A page at 100 % is centred on the **sheet**, not on the printable area, so a
  worksheet keeps its margins (what the printer cannot reach is cut off).
- **Print annotations** – only annotations that have the Print flag are drawn (PDFium rule; annotations the program
  creates will carry it).
- **Turn pages to the paper orientation** – a landscape page on portrait paper (and the other way) is turned.

## Several pages per sheet

"Per sheet" means per **side** of a sheet: with *Duplex*, 4 pages per sheet put 8 pages on a sheet of paper.

- **Order** – *Across* (row by row, the default) or *Down* (column by column).
- **Border** – a thin line around every page.
- Every page is fitted and centred in its place, whatever its size; *Page scaling* does not apply. With *Turn pages to the
  paper orientation* a page is turned by 90° in its place when it comes out clearly larger that way.
- The whole layout is turned on the sheet when the pages come out larger so, for example 2 or 6 portrait pages on upright
  paper: turn the printed sheet to read it. The first chosen page decides, for the whole job. The orientation set in the
  printer is not changed.

Order and border are remembered.

## Booklet

The pages are ordered so that the sheets, printed on both sides, stacked and folded in the middle, form a book: 8 pages
print as **8 and 1**, **2 and 7**, **6 and 3**, **4 and 5**. The number of pages is filled up to a multiple of four, so the
last places can stay empty. The chosen pages are used, so a range such as `5-12` makes a booklet of those.

*Sides* is chosen by the booklet itself. *Print* says which sides are sent:

- **Both sides** – for a printer with duplex, which is set to turn the sheets over their short edge. (If the job really
  prints over the long edge, the back sides are turned so that they still come out right.)
- **Front sides only**, then **Back sides only** – two print jobs for a printer without duplex. Print the front sides,
  put the sheets back into the tray so that the empty side is printed, **turned over the short edge**, and print the back
  sides with the same pages chosen. How the sheets have to lie (face up or down, which end first, and whether their order
  has to be changed) depends on the printer: try it first with 8 pages.

The fold is in the middle of the paper, so the two sides of a sheet match also when the printer cannot reach the same
distance from all edges.

**Comment → Print Summary…** (#136) opens this window for the list of the comments of the document (made in
memory, never written to a file; see [Comments](comments.md#summary-export-import-flatten)). The window says so in
its title and its first line; the *Current page* choice and *Print annotations* are not offered for it, and the page
count is that of the summary.

`--print` on the command line always prints one page per sheet.

While the job runs the status bar shows *Printing page n of N* (with several pages per sheet or a booklet *Printing side
n of N*, which counts sides of sheets) with **Cancel printing**; the document stays usable
and cancelling removes the job from the print queue.

## Known limits

- Form fields are printed like annotations (their appearance streams), so they disappear when *Print annotations* is
  off. The live form-fill layer the view draws separately (`FPDF_FFLDraw`) is not drawn on paper; not checked yet, to
  be verified with the forms issue (#41).
- Several pages per sheet or a number of copies set in the driver's own box (Properties…) are not known to the program:
  with duplex a copy can then start on the back of the one before. Use *Layout* in the Print window instead of the
  driver's setting, and do not use both.
- A driver that cannot keep *Black and white* answers *Color* from its box whatever was chosen there, so the window keeps
  black and white until *Color* is clicked in the window.
- Printing to a PDF driver ("Microsoft Print to PDF") asks for a file name – that dialog belongs to the driver.

How it works inside: [architecture.md → Printing](architecture.md#printing-issue-10).
