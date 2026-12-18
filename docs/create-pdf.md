# Create a PDF from pictures

[← Back to README](../README.md)

*Convert → Create PDF…* makes a PDF of pictures (issue #119): JPEG, PNG, BMP and TIFF (every page of a TIFF is a page).
The kind is found from the content, not from the name.

- *Add files…*, *From clipboard*, *From scanner…* (opens the Scan window), or drop pictures on the window. Pictures
  dropped on the main window open it too.
- The list shows the size in pixels; order the pictures with the arrows or *Sort by name* (`img2` before `img10`). A
  file that cannot be read says why and is left out.
- Page size: the size of the picture at its resolution (96 dpi when it states none), A4 or Letter with the
  orientation chosen by the picture; margins. On A4 / Letter a small picture is enlarged to fill the page.
- A JPEG is embedded **as it is**, without another loss of quality. Without *Keep JPEG pictures as they are* it is
  compressed again with the chosen quality. Everything else is stored lossless; transparent parts become white.
- *Create PDF…* asks where to save and opens the result.
- Text and Office files are not converted.

Without a window: `mmpdfedit a.jpg b.png --convert images --page-size a4 --output out.pdf`
([command line](command-line.md)).
