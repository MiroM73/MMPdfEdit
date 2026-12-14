//! Callouts and attached files in the file (#100), looked at with PDFium.

use std::sync::Arc;

use super::*;
use crate::pdf::annot::Border;
use crate::pdf::attach::{AttachedFile, Attachment, Icon};
use crate::pdf::callout::Callout;
use crate::pdf::edit::extract_file;

fn callout(rotate: i64) -> FreeText {
    let (width, height) = geometry(rotate).view_size();
    let area = rect(width - 130.0, 20.0, width - 20.0, 50.0);
    FreeText {
        page: 0,
        rect: area,
        text: "Look".into(),
        font: font().name().to_owned(),
        size: 14.0,
        color: [230, 0, 0],
        fill: None,
        border: Some(Border {
            width: 1.0,
            color: [230, 0, 0],
        }),
        callout: Some(Callout {
            end: (20.0, height - 20.0),
            knee: (area.x0 - 30.0, height - 20.0),
        }),
    }
}

fn close(a: (f32, f32), b: (f32, f32)) -> bool {
    (a.0 - b.0).abs() < 0.1 && (a.1 - b.1).abs() < 0.1
}

#[test]
fn a_callout_is_drawn_to_its_point_and_read_back_on_turned_pages() {
    for rotate in [0, 90, 180, 270] {
        let (width, _) = geometry(rotate).view_size();
        let note = callout(rotate);
        let line = note.callout.unwrap();
        let Some((_, after)) = write_and_look(rotate, Annot::Text(note.clone())) else {
            return;
        };
        let drawn = Pixels::new(&after.drawn, width);
        // The line runs along the knee to the point.
        for x in [line.end.0 + 2.0, (line.end.0 + line.knee.0) / 2.0] {
            let found = drawn.bounds(|px, py, p| {
                (px - x).abs() < 1.0 && (py - line.end.1).abs() < 1.5 && red(px, py, p)
            });
            assert!(found.is_some(), "{rotate}: no line at {x}");
        }

        let base = saved(document(1, rotate));
        let mut first = session(&base, None);
        first.apply(None, Some(Annot::Text(note.clone()))).unwrap();
        let mut bytes = whole(&mut first);
        // Saved, moved, saved: the box does not grow to hold the line.
        for _ in 0..2 {
            let mut again = session(&bytes, None);
            let listed = again.annotations().remove(0);
            assert_eq!(listed.access, Access::Full, "{rotate}");
            let Annot::Text(mut back) = listed.annot else {
                panic!("not a text box");
            };
            let found = back.callout.expect("a callout");
            assert!(
                close(found.end, line.end) && close(found.knee, line.knee),
                "{found:?}"
            );
            let r = back.rect;
            assert!(
                close((r.x0, r.y0), (note.rect.x0, note.rect.y0))
                    && close((r.x1, r.y1), (note.rect.x1, note.rect.y1)),
                "{rotate}: {r:?} is not {:?}",
                note.rect
            );
            back.text.push('!');
            again
                .apply(Some(listed.key), Some(Annot::Text(back)))
                .unwrap();
            bytes = whole(&mut again);
        }
    }
}

#[test]
fn an_attached_file_is_saved_moved_and_taken_out_unchanged() {
    // Every byte value, more than a block.
    let data: Arc<Vec<u8>> = Arc::new((0..90_000).map(|i| (i * 11 % 256) as u8).collect());
    for rotate in [0, 90] {
        let area = rect(40.0, 40.0, 60.0, 60.0);
        let attachment = Attachment {
            page: 0,
            rect: area,
            icon: Icon::Paperclip,
            color: [230, 0, 0],
            comment: "the data".into(),
            file: AttachedFile::New {
                name: "Údaje č. 1.bin".into(),
                data: data.clone(),
            },
        };
        let placed = Annot::Attachment(attachment);
        let width = geometry(rotate).view_size().0;
        let Some((_, after)) = write_and_look(rotate, placed.clone()) else {
            return;
        };
        let icon = Pixels::new(&after.drawn, width)
            .bounds(red)
            .expect("an icon");
        assert!((icon.x0 - area.x0).abs() < 3.0 && (icon.y1 - area.y1).abs() < 3.0);

        let mut first = session(&saved(document(1, rotate)), None);
        first.apply(None, Some(placed)).unwrap();
        let bytes = whole(&mut first);
        let mut again = session(&bytes, None);
        let listed = again.annotations().remove(0);
        let Annot::Attachment(mut moved) = listed.annot else {
            panic!("not an attachment");
        };
        let AttachedFile::Kept {
            ref name,
            size,
            stream,
        } = moved.file
        else {
            panic!("not kept");
        };
        assert_eq!((name.as_str(), size), ("Údaje č. 1.bin", Some(90_000)));
        assert_eq!(
            (moved.icon, moved.comment.as_str()),
            (Icon::Paperclip, "the data")
        );

        moved.rect = rect(80.0, 40.0, 100.0, 60.0);
        again
            .apply(Some(listed.key), Some(Annot::Attachment(moved.clone())))
            .unwrap();
        assert!(again.tail().unwrap().bytes.len() < 2048, "written again");
        // A copy shares the embedded file.
        moved.rect = rect(120.0, 40.0, 140.0, 60.0);
        again.apply(None, Some(Annot::Attachment(moved))).unwrap();
        assert!(again.tail().unwrap().bytes.len() < 4096);

        let path = std::env::temp_dir().join(format!(
            "mmpdfedit-attach-{}-{rotate}.pdf",
            std::process::id()
        ));
        std::fs::write(&path, whole(&mut again)).unwrap();
        let out = extract_file(&path, None, stream);
        let _ = std::fs::remove_file(path);
        assert_eq!(out.unwrap(), *data);
    }
}
