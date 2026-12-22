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

Limits of the viewport source: the box of a `/VP` is read when the file is opened; a page turned,
cropped or moved later keeps the old box, and pages inserted later have none.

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

## XFDF

Comments export / import writes and reads `<vertices>x,y;x,y…</vertices>` (the standard form) for
polylines and polygons. `/Measure` and the private key are **not** copied, so an exported
measurement comes back without its scale (the shape itself is not verified to come back as a
measurement; do not rely on XFDF to move measurements).

## Known limits

- Rectilinear scales only; no geospatial (`/GEO`), no different scale in the two directions.
- No snapping to the page content; a self-crossing area counts the signed surfaces (shoelace).
- Other programs may show the values differently (rounding, the position of the caption).
