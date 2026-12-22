//! Flatten Form with `/AcroForm /NeedAppearances true` (#198): the file says the appearance streams
//! of its fields may be older than their values, so the appearance of every visible text and choice
//! field is made new from the current value before the form is drawn into the pages. Buttons keep
//! their appearance (`/AS` picks it); a field whose value cannot be read keeps the one it has.

use lopdf::{Dictionary, Document, Object, ObjectId, dictionary};

use super::EditError;
use super::flatten_comments::appearance;
use crate::pdf::annot::{Access, Annot, Field, FieldKind, PageGeometry, Rotation, UserRect};
use crate::pdf::appearance::{Font, FontUse};
use crate::pdf::edit_parse as parse;
use crate::pdf::form::{self, Look};
use crate::pdf::form_ap;

/// Whether the form asks the program to make the appearances (`/NeedAppearances true`).
pub(super) fn needs_appearances(doc: &Document) -> bool {
    form::acro_form(doc)
        .and_then(|acro| parse::get(doc, acro, b"NeedAppearances"))
        .and_then(|o| o.as_bool().ok())
        .unwrap_or(false)
}

/// Where a widget is: an object of its own, or a dictionary written into the `/Annots` of a page.
#[derive(Clone, Copy)]
enum Place {
    Object(ObjectId),
    Direct(ObjectId, usize),
}

/// A widget whose appearance is made again.
struct Job {
    place: Place,
    field: Field,
    look: Look,
    size: (f32, f32),
    turn: u16,
    rect_size: (f32, f32),
}

/// The widgets of `pages` that get a new appearance.
fn jobs(doc: &Document, pages: &[ObjectId]) -> Vec<Job> {
    let geometry = PageGeometry {
        visible: UserRect {
            x0: 0.0,
            y0: 0.0,
            x1: 1.0,
            y1: 1.0,
        },
        rotate: Rotation::None,
    };
    let acro = form::acro_form(doc);
    let mut jobs = Vec::new();
    for &page in pages {
        let list = doc
            .get_dictionary(page)
            .ok()
            .and_then(|dict| parse::get(doc, dict, b"Annots"))
            .and_then(|o| o.as_array().ok());
        for (index, item) in list.into_iter().flatten().enumerate() {
            let Some(dict) = parse::resolve(doc, item).and_then(|o| o.as_dict().ok()) else {
                continue;
            };
            if dict.get(b"Subtype").and_then(Object::as_name).ok() != Some(b"Widget") {
                continue;
            }
            let id = item.as_reference().ok();
            // Hidden widgets and signatures give `None`.
            let Some((Annot::Field(field), access)) = form::widget(doc, dict, id, 0, 0, geometry)
            else {
                continue;
            };
            let chain = form::chain(doc, dict);
            let read_only = form::inherited(doc, &chain, b"Ff")
                .and_then(|o| parse::number(doc, o))
                .is_some_and(|ff| ff as i64 & form::READ_ONLY != 0);
            // A value that cannot be read (a stream, an array in a text field) keeps the old look.
            // A push button may show a picture of its own.
            if !field.draws_text()
                || matches!(field.kind, FieldKind::Button)
                || (access == Access::View && !read_only)
            {
                continue;
            }
            let Some(rect) = dict
                .get(b"Rect")
                .ok()
                .and_then(|r| parse::rectangle(doc, r))
            else {
                continue;
            };
            let rect_size = (rect.width(), rect.height());
            let turn = form::widget_turn(doc, dict);
            let size = if turn % 180 == 90 {
                (rect_size.1, rect_size.0)
            } else {
                rect_size
            };
            // An empty field without any picture has nothing to be old.
            if field.value.is_empty()
                && field.selected.is_empty()
                && appearance(doc, dict).is_none()
            {
                continue;
            }
            jobs.push(Job {
                place: id.map_or(Place::Direct(page, index), Place::Object),
                field,
                look: form::look(doc, dict, acro),
                size,
                turn,
                rect_size,
            });
        }
    }
    jobs
}

/// The dictionary of a widget to change.
fn widget_mut(doc: &mut Document, place: Place) -> Option<&mut Dictionary> {
    match place {
        Place::Object(id) => doc.get_object_mut(id).ok()?.as_dict_mut().ok(),
        Place::Direct(page, index) => {
            let annots = doc.get_dictionary(page).ok()?.get(b"Annots").ok()?.clone();
            let list = match annots {
                Object::Reference(id) => doc.get_object_mut(id).ok()?.as_array_mut().ok()?,
                _ => doc
                    .get_dictionary_mut(page)
                    .ok()?
                    .get_mut(b"Annots")
                    .ok()?
                    .as_array_mut()
                    .ok()?,
            };
            list.get_mut(index)?.as_dict_mut().ok()
        }
    }
}

/// Makes new appearances for the visible text and choice fields of `pages`. Refused with
/// [`EditError::NoRefresh`] (nothing is changed then) when the fields cannot be drawn: there is no
/// font, or it has no glyph for a value.
pub(super) fn refresh(
    doc: &mut Document,
    pages: &[ObjectId],
    font: Option<&Font>,
) -> Result<(), EditError> {
    let jobs = jobs(doc, pages);
    if jobs.is_empty() {
        return Ok(());
    }
    let Some(font) = font else {
        return Err(EditError::NoRefresh(jobs.len()));
    };
    let missing = jobs
        .iter()
        .filter(|job| !font.missing(&form_ap::drawn_text(&job.field)).is_empty())
        .count();
    if missing > 0 {
        return Err(EditError::NoRefresh(missing));
    }
    let mut used = FontUse::new(font);
    for job in &jobs {
        used.add(&form_ap::drawn_text(&job.field));
    }
    let embedded = used.embed(doc).map_err(EditError::Font)?;
    for job in jobs {
        let ap = form_ap::appearance(doc, &job.field, &job.look, job.size, font, &embedded);
        form_ap::turn_appearance(doc, ap, job.turn, job.rect_size);
        if let Some(dict) = widget_mut(doc, job.place) {
            dict.set("AP", dictionary! { "N" => ap });
            dict.remove(b"RV");
        }
    }
    Ok(())
}
