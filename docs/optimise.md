# Optimise: a smaller copy of a document

**Convert → Optimise…** makes a smaller copy of the open document, mostly for scans. The open file is not changed.

The window first shows **where the space goes** (pictures, fonts, page content, metadata, thumbnails, other data, and
structure with older versions). Then pick a preset or set the options, and *Save a smaller copy…*. A progress bar
counts the pictures and *Cancel* stops the run; at the end the size before and after is shown.

| Preset | Colour / grey pictures | Black and white | JPEG quality | Removed |
|--------|------------------------|-----------------|--------------|---------|
| Screen | above 96 dpi | above 200 dpi | 60 | thumbnails, metadata |
| E-book | above 150 dpi | above 300 dpi | 70 | thumbnails |
| Print | above 300 dpi | above 600 dpi | 85 | thumbnails |
| Archive | kept | kept | lossless only | nothing |

- A picture is made smaller only when it has clearly more dpi (over 1.2 times) than asked for. The dpi is measured
  where the page draws it, so a small logo on a large page keeps its pixels.
- A recompressed picture replaces the old one only when it is clearly smaller.
- Black and white pictures are stored as CCITT Group 4 (fax) when that is smaller than Flate.
- Repeated data are stored once, unused objects and older versions of the file are left out.
- Text, fonts, annotations and form fields are not changed. An encrypted file stays encrypted.
- Signatures become invalid (the program asks first). When the result is not smaller, nothing is written.
- A file that declares **PDF/A-1** is written without object streams, which that standard does not allow, so its
  copy is a little larger than it would otherwise be. The **Screen** preset (and *remove metadata* in general)
  takes the PDF/A declaration away with the metadata: its copy is an ordinary PDF.

## What stays as it is

CMYK, palette and other special colour spaces, 16 bit pictures, JBIG2, JPEG 2000 and pictures that are already
fax-compressed; pictures with a colour key or a matte soft mask; pictures used by annotations, patterns or Type 3 fonts.
There is no JBIG2 encoder. A picture without resolution information can look like 96 dpi (see #191).
