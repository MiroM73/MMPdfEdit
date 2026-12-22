# Measuring: distance, perimeter, area (#125)

Comment tab → **Measure**: Distance, Perimeter, Area and Calibrate. A measurement is an ordinary
shape annotation (picked, moved, restyled, listed in the Comments pane, undone like a rectangle)
that also writes its value on the page.

## The tools

- **Distance** – drag like the Line tool (Shift: 45°). The line has open arrows at both ends and
  the length in the middle.
- **Perimeter** – click the corners one by one. The next segment follows the pointer. A double
  click or Enter finishes, Backspace takes the last vertex back, Esc drops the whole thing, Shift
  turns the segment to a multiple of 45°. Clicks on another page are ignored; a vertex closer
  than about 3 screen points to the last one is not added. The total length is shown while placing.
- **Area** – the same, closed polygon, at least three vertices; the area is shown from the third
  vertex on. The fill of the style bar applies.
- **Calibrate** – draw a line over something of known length; a small window asks for the real
  length (a comma or a point as the decimal mark), the unit, and whether it is for **This page**
  or the **Whole document**. OK sets the scale and switches to Distance. A line of (almost) no
  length opens nothing.

### Entering a scale (#200)

The Calibrate window has two choices: **Length of the drawn line** (above) and **Scale of the
drawing**, a field `1 : [100]`. The ratio is the real length of one unit of the paper: `100`,
`1:100`, `1 : 2,5`, `2:1` (the drawing is twice the size of the thing) all work, with a decimal
comma or point; zero, negative and nonsense are refused (red message, OK disabled). The unit and
*This page / Whole document* apply to both choices. The field starts with the scale that applies
now when that is a number somebody would have typed (three significant digits, 100 but not 100.3).
Enter accepts.

The button **Scale…** in the style bar of Distance, Perimeter, Area and Calibrate opens the same
window without a line, for the page in view: only the ratio is offered. After OK the tool stays
what it was (with a line the program switches to Distance, as before); Cancel clears a line only
if there is one. The window belongs to its document.

### Snapping (#200)

While measuring and calibrating the pointer jumps to the ends of lines and the corners of what is
drawn on the page, when one is within 8 screen points. A small square marker (dark outside, yellow
inside, so it shows on white and on black) shows the point a click would take, also before the
first click. It applies to Distance (both ends), Perimeter and Area (vertices and the live
segment), Calibrate (both ends) and to dragging a vertex or an end handle of a measurement; not to
moving a whole shape and not to the plain Line and other shape tools. Holding **Shift** (45°) or
**Alt** switches it off for the moment. The setting **Snap to lines** in the style bar (and
`measure_snap` in the settings, default on) switches it off for good.

The points come from the PDF engine (`page_snap_points`, in the helper process like the other page
calls): every vertex of visible path objects (stroked, or filled and not white), also inside forms;
the end points of curves (not their control points); the four corners of a rectangle; for a thin
filled rectangle (a drawn rule, at most 3 points thick) the two ends of its centre line; the corners
of pictures. They are in the space of the page as shown (turn and crop included), each place once,
none off the page, at most 100 000 per page. They are asked for once per page when a measuring tool
is active and the pointer is over the page; a turn, crop, move, undo or redo drops them (an answer
for the old pages is thrown away), and a page that could not be read is not asked again. The
measurements themselves are annotations, not page content, so they are no targets of their own.

While no perimeter or area is being placed, a press on a measurement of the same tool drags it:
a vertex handle changes one corner, the outline moves the whole shape. The unit and the scale
that applies (`1 mm = 100 mm`) are shown in the style bar of the three tools; the unit choice is
kept in the settings (`measure_unit`).

## Where the scale comes from

At the first point of a new measurement, in this order:

1. the calibration the user made for **this page**;
2. the calibration of **the document**;
3. the page's own `/VP` viewport (the last one that holds the point);
4. the scale of the newest measurement on that page, then in the document;
5. 1:1 (the paper), in the unit last chosen.

Calibrations are kept with the document in the program (not in the file) and are keyed by page
slot, so moving pages keeps them with their page. Changing the scale never changes measurements
that exist: each carries the scale it was made with.

The box of a `/VP` is kept in the user space of the page and shown in the page as it is now: a page
turned or cropped in the session, and undo / redo of that, keep the right area. Pages inserted from
another file bring their viewports.

## What is in the file

| Tool | Annotation |
| --- | --- |
| Distance | `/Line`, `/IT /LineDimension`, `/LE [/OpenArrow /OpenArrow]`, `/Cap true`, `/CP /Inline` |
| Perimeter | `/PolyLine` with `/Vertices`, `/IT /PolyLineDimension` |
| Area | `/Polygon` with `/Vertices`, `/IT /PolygonDimension`, `/IC` for the fill |

All three carry `/Measure` (`/Subtype /RL`; `/R` the ratio text; `/X`, `/D`, `/A` number formats
with the unit labels `mm`, `cm`, `m`, `in`, `ft` and `mm²` …), the private key `/MMMeasure 1`
and `/Subj` Distance / Perimeter / Area. `/Contents` is the read-out. We never write `/VP`.

The appearance stream draws the outline and a caption (Helvetica, not embedded, WinAnsi, the
superscript two as byte `0xB2`) on a white box. The caption is always horizontal as the page is
shown, also on pages with `/Rotate`; its size is `max(10, 4 × line width)`. It sits in the middle
of the line, on the middle of the longest segment of a perimeter, in the centroid of an area, and
beside a segment shorter than about 1.5 caption widths. The same function gives the caption for the
bounds, the appearance and the overlay, so they agree.

Comment text: `/Contents` starts as the value. When the geometry changes and the comment still equals
the old value it follows the new one; text the user wrote stays. The caption on the page is always
computed from the geometry and the scale, never from the comment.

### Reading other programs' files

A `/Measure` is read when it is rectilinear (`/RL`), its distance format has a unit we know and a
positive, finite number (factor = `X[0].C × D[0].C`; the unit comes from `D`, else from `X`), and
`/Y` agrees with `/X`. Anything else is not understood and never panics. Measurements with
`/MMMeasure` are fully editable; foreign ones are listed and can get comments but not be changed
(`Access::Comment`); polylines and polygons without a readable measure stay unsupported.

### Read-out

A value of five or more digits before the decimal mark is grouped by thousands with a no-break
space (U+00A0, byte `0xA0` in WinAnsi, the width of a space): `12 433 862.0 mm²`; `1234.0 mm` is
not. The number formats of `/Measure` also carry `/RT` with that space, so other programs group the
same way instead of with commas. The comment follows a changed geometry while it equals the old
read-out; a file written by an older version has the ungrouped text, which counts as equal.

## XFDF

Comments export / import writes and reads `<vertices>x,y;x,y…</vertices>` (the standard form) for
polylines and polygons. The scale travels in two attributes of our own on the `line`, `polyline`
or `polygon` element, like `mm-font` of text boxes:

- `mm-measure="35.27777777777778 mm"` – millimetres per point of the page (all digits) and the
  unit label; taken from the `/Measure` of the annotation.
- `mm-measure-own="1"` – only when the annotation has the private `/MMMeasure` key, i.e. this
  program made it; it decides whether the imported shape is fully editable.

On import the value must be a finite number within the limits (1e-6 … 1e9 mm per point) and a
known unit, else it is ignored; the `/Measure` dictionary is built as for a new measurement (the
coordinate system of an import is PDF user space, so mm per point is right), and with
`mm-measure-own` a distance also gets `/Cap true` and `/CP /Inline` (what the program writes).
The shape comes back as the same measurement: value, unit, editable (tested for all three kinds on
pages turned by 0, 90 and 270°). A measurement of another program carries `mm-measure` but not the
flag, so it is imported like any foreign shape that cannot be drawn again: counted as unsupported.

The standard `<measure>` element of ISO 19444-1 (XFDF 3.0) is **not** written or read: its exact
content model could not be confirmed (three searches found no text of it), and guessing names
would produce files other programs reject.

## Known limits

- Rectilinear scales only; no geospatial (`/GEO`), no different scale in the two directions.
- Snapping knows vectors and pictures of the page, not the letters of text, and not what is hidden
  under other objects (all visible objects count); a page with more than 200 000 objects gives the
  points found until then. A self-crossing area counts the signed surfaces (shoelace).
- XFDF does not use the standard `<measure>` element (see above); measurements of other programs are
  not imported through it.
- Other programs may show the values differently (rounding, the position of the caption).
