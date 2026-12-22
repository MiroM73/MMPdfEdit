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
- **Copies** and **Collate** (1 2 3, 1 2 3 – otherwise 1 1, 2 2, 3 3). The copies are made by the program, not by
  the driver, so they work with every printer.
- **Page scaling** – *Fit to the printable area* (enlarges or shrinks), *Shrink large pages only* (never
  enlarges) or *Actual size (100 %)*. A page at 100 % is centred on the **sheet**, not on the printable area, so a
  worksheet keeps its margins (what the printer cannot reach is cut off).
- **Print annotations** – only annotations that have the Print flag are drawn (PDFium rule; annotations the program
  creates will carry it).
- **Turn pages to the paper orientation** – a landscape page on portrait paper (and the other way) is turned.

**Comment → Print Summary…** (#136) opens this window for the list of the comments of the document (made in
memory, never written to a file; see [Comments](comments.md#summary-export-import-flatten)). The window says so in
its title and its first line; the *Current page* choice and *Print annotations* are not offered for it, and the page
count is that of the summary.

While the job runs the status bar shows *Printing page n of N* with **Cancel printing**; the document stays usable
and cancelling removes the job from the print queue.

## Known limits

- Form fields are printed like annotations (their appearance streams), so they disappear when *Print annotations* is
  off. The live form-fill layer the view draws separately (`FPDF_FFLDraw`) is not drawn on paper; not checked yet, to
  be verified with the forms issue (#41).
- The print dialog of a driver (Properties…) runs on the UI thread and blocks the window until it is closed
  (#40), and the Save box of a "print to file" driver stops the page rendering meanwhile (#40).
- Printing to a PDF driver ("Microsoft Print to PDF") asks for a file name – that dialog belongs to the driver.

How it works inside: [architecture.md → Printing](architecture.md#printing-issue-10).
