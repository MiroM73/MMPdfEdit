//! The tables of one page (#195, #204), in the order the kinds of evidence are trusted: grids of
//! rules, horizontal rules only, cells of several lines, rows whose columns line up. Text that
//! runs another way is searched in the frame turned to it, with the rules turned too.

use crate::pdf::text::{PageText, TextDir, TextRect};
use crate::textflow::{Line, WebLink, lines_of_dir};
use crate::textflow_edges::{from_frame, to_frame};
use crate::textflow_tables::{RawTable, barriers, ruled_grids, ruled_tables};
use crate::textflow_tables_aligned::aligned_tables;
use crate::textflow_tables_hrules::hrule_tables;
use crate::textflow_tables_multiline::multiline_tables;

/// The lines of the text of `page` that runs in `dir` and are in no table, and the tables. The
/// lines are in the frame of `dir`; the area of a table is on the page.
pub(crate) fn tables_of_dir(
    page: &PageText,
    links: &[WebLink],
    dir: TextDir,
    rules: &[TextRect],
) -> (Vec<Line>, Vec<RawTable>) {
    let turned: Vec<TextRect> = rules.iter().map(|r| to_frame(dir, *r)).collect();
    let grids = ruled_grids(&turned);
    let lines = lines_of_dir(page, links, dir, &barriers(&grids));
    // A grid with upright text in it is a table of the upright text: its turned labels (column
    // headings written from below) are no table of their own.
    let own: Vec<_> = if dir == TextDir::Right {
        grids.clone()
    } else {
        grids
            .iter()
            .filter(|g| !has_upright_text(page, from_frame(dir, g.rect)))
            .cloned()
            .collect()
    };
    let (lines, mut tables) = ruled_tables(&own, lines);
    let (lines, found) = hrule_tables(&turned, &grids, lines);
    tables.extend(found);
    let (lines, found) = multiline_tables(lines);
    tables.extend(found);
    let (lines, found) = aligned_tables(lines);
    tables.extend(found);
    if dir != TextDir::Right {
        for t in &mut tables {
            t.rect = from_frame(dir, t.rect);
            t.turned = true;
        }
    }
    (lines, tables)
}

/// A letter that runs to the right lies in the area.
fn has_upright_text(page: &PageText, area: TextRect) -> bool {
    page.chars.iter().any(|c| {
        let (x, y) = ((c.rect.x0 + c.rect.x1) / 2.0, (c.rect.y0 + c.rect.y1) / 2.0);
        c.dir == TextDir::Right
            && !c.rect.is_empty()
            && !c.ch.is_whitespace()
            && x > area.x0
            && x < area.x1
            && y > area.y0
            && y < area.y1
    })
}
