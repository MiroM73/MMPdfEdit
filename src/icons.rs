//! The SVG icons of the ribbon and the status bar: the Tabler icon set (MIT, `assets/icons/`,
//! licence in `assets/icons/LICENSE.txt`) embedded in the exe. The icons are drawn with
//! `stroke="currentColor"`; it is replaced by white and the image is tinted with the theme colour,
//! so one set serves the light and the dark theme.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use eframe::egui;

/// Command icon id (`Command::icon`) -> the SVG file.
const ICONS: &[(&str, &str)] = &[
    ("open", include_str!("../assets/icons/folder-open.svg")),
    ("replace_pages", include_str!("../assets/icons/replace.svg")),
    ("split", include_str!("../assets/icons/arrows-split.svg")),
    ("merge", include_str!("../assets/icons/arrows-join.svg")),
    (
        "duplicate_pages",
        include_str!("../assets/icons/copy-plus.svg"),
    ),
    (
        "number_pages",
        include_str!("../assets/icons/number-123.svg"),
    ),
    ("send_mail", include_str!("../assets/icons/mail.svg")),
    (
        "open_default",
        include_str!("../assets/icons/external-link.svg"),
    ),
    ("open_with", include_str!("../assets/icons/app-window.svg")),
    ("show_in_folder", include_str!("../assets/icons/folder.svg")),
    ("print", include_str!("../assets/icons/printer.svg")),
    ("save", include_str!("../assets/icons/device-floppy.svg")),
    (
        "save_as",
        include_str!("../assets/icons/device-floppy-pencil.svg"),
    ),
    ("undo", include_str!("../assets/icons/arrow-back-up.svg")),
    ("redo", include_str!("../assets/icons/arrow-forward-up.svg")),
    ("typewriter", include_str!("../assets/icons/typography.svg")),
    ("highlight", include_str!("../assets/icons/highlight.svg")),
    ("underline", include_str!("../assets/icons/underline.svg")),
    (
        "strikeout",
        include_str!("../assets/icons/strikethrough.svg"),
    ),
    ("sticky_note", include_str!("../assets/icons/note.svg")),
    ("callout", include_str!("../assets/icons/callout.svg")),
    ("attach", include_str!("../assets/icons/paperclip.svg")),
    (
        "import_comments",
        include_str!("../assets/icons/file-import.svg"),
    ),
    (
        "export_comments",
        include_str!("../assets/icons/file-export.svg"),
    ),
    ("summary", include_str!("../assets/icons/file-text.svg")),
    ("flatten", include_str!("../assets/icons/file-check.svg")),
    ("rectangle", include_str!("../assets/icons/rectangle.svg")),
    ("oval", include_str!("../assets/icons/oval-vertical.svg")),
    ("line", include_str!("../assets/icons/line.svg")),
    ("distance", include_str!("../assets/icons/distance.svg")),
    ("perimeter", include_str!("../assets/icons/perimeter.svg")),
    ("area", include_str!("../assets/icons/area.svg")),
    ("calibrate", include_str!("../assets/icons/calibrate.svg")),
    ("arrow", include_str!("../assets/icons/arrow-up-right.svg")),
    ("pencil", include_str!("../assets/icons/pencil.svg")),
    ("eraser", include_str!("../assets/icons/eraser.svg")),
    ("stamp", include_str!("../assets/icons/rubber-stamp.svg")),
    ("handwriting", include_str!("../assets/icons/writing.svg")),
    ("photo", include_str!("../assets/icons/photo.svg")),
    ("close", include_str!("../assets/icons/x.svg")),
    ("cut", include_str!("../assets/icons/cut.svg")),
    ("copy", include_str!("../assets/icons/copy.svg")),
    ("paste", include_str!("../assets/icons/paste.svg")),
    ("trash", include_str!("../assets/icons/trash.svg")),
    ("exit", include_str!("../assets/icons/power.svg")),
    ("zoom_in", include_str!("../assets/icons/zoom-in.svg")),
    ("snapshot", include_str!("../assets/icons/snapshot.svg")),
    ("zoom_area", include_str!("../assets/icons/zoom-area.svg")),
    ("loupe", include_str!("../assets/icons/loupe.svg")),
    ("zoom_out", include_str!("../assets/icons/zoom-out.svg")),
    (
        "actual_size",
        include_str!("../assets/icons/zoom-reset.svg"),
    ),
    (
        "fit_page",
        include_str!("../assets/icons/arrows-maximize.svg"),
    ),
    (
        "fit_width",
        include_str!("../assets/icons/arrows-horizontal.svg"),
    ),
    (
        "presentation",
        include_str!("../assets/icons/presentation.svg"),
    ),
    ("single_page", include_str!("../assets/icons/file.svg")),
    (
        "continuous",
        include_str!("../assets/icons/layout-rows.svg"),
    ),
    ("two_pages", include_str!("../assets/icons/two-pages.svg")),
    (
        "two_pages_continuous",
        include_str!("../assets/icons/two-pages-continuous.svg"),
    ),
    ("cover_page", include_str!("../assets/icons/book.svg")),
    (
        "right_to_left",
        include_str!("../assets/icons/arrow-left.svg"),
    ),
    (
        "rotate_view_cw",
        include_str!("../assets/icons/rotate-view-cw.svg"),
    ),
    (
        "rotate_view_ccw",
        include_str!("../assets/icons/rotate-view-ccw.svg"),
    ),
    (
        "rotate_view_reset",
        include_str!("../assets/icons/rotate-view-reset.svg"),
    ),
    (
        "split_horizontal",
        include_str!("../assets/icons/split-horizontal.svg"),
    ),
    (
        "split_vertical",
        include_str!("../assets/icons/split-vertical.svg"),
    ),
    (
        "remove_split",
        include_str!("../assets/icons/split-remove.svg"),
    ),
    (
        "next_page",
        include_str!("../assets/icons/chevron-down.svg"),
    ),
    ("prev_page", include_str!("../assets/icons/chevron-up.svg")),
    (
        "first_page",
        include_str!("../assets/icons/chevrons-up.svg"),
    ),
    (
        "last_page",
        include_str!("../assets/icons/chevrons-down.svg"),
    ),
    ("prev_tab", include_str!("../assets/icons/chevron-left.svg")),
    ("nav_back", include_str!("../assets/icons/arrow-left.svg")),
    ("link", include_str!("../assets/icons/link.svg")),
    ("link_urls", include_str!("../assets/icons/world-www.svg")),
    (
        "nav_forward",
        include_str!("../assets/icons/arrow-right.svg"),
    ),
    (
        "next_tab",
        include_str!("../assets/icons/chevron-right.svg"),
    ),
    ("settings", include_str!("../assets/icons/settings.svg")),
    ("recent", include_str!("../assets/icons/history.svg")),
    ("info", include_str!("../assets/icons/info-circle.svg")),
    (
        "side_pane",
        include_str!("../assets/icons/layout-sidebar.svg"),
    ),
    ("bookmarks", include_str!("../assets/icons/bookmark.svg")),
    (
        "thumbnails",
        include_str!("../assets/icons/layout-grid.svg"),
    ),
    ("comments", include_str!("../assets/icons/message.svg")),
    ("search", include_str!("../assets/icons/search.svg")),
    (
        "select_text",
        include_str!("../assets/icons/cursor-text.svg"),
    ),
    ("hand", include_str!("../assets/icons/hand.svg")),
    ("select_all", include_str!("../assets/icons/select-all.svg")),
    ("select_page", include_str!("../assets/icons/file-text.svg")),
    ("rotate_left", include_str!("../assets/icons/rotate-2.svg")),
    (
        "rotate_right",
        include_str!("../assets/icons/rotate-clockwise-2.svg"),
    ),
    ("delete_pages", include_str!("../assets/icons/trash.svg")),
    (
        "insert_pages",
        include_str!("../assets/icons/file-import.svg"),
    ),
    ("blank_page", include_str!("../assets/icons/file-plus.svg")),
    ("create_pdf", include_str!("../assets/icons/file-plus.svg")),
    ("crop_pages", include_str!("../assets/icons/crop.svg")),
    (
        "header_footer",
        include_str!("../assets/icons/header-footer.svg"),
    ),
    ("watermark", include_str!("../assets/icons/droplet.svg")),
    ("bates", include_str!("../assets/icons/hash.svg")),
    (
        "extract_pages",
        include_str!("../assets/icons/file-export.svg"),
    ),
    ("clean_copy", include_str!("../assets/icons/file-check.svg")),
    ("security", include_str!("../assets/icons/lock.svg")),
    ("sanitize", include_str!("../assets/icons/eraser.svg")),
    ("optimise", include_str!("../assets/icons/file-check.svg")),
    ("compare", include_str!("../assets/icons/compare.svg")),
    ("word", include_str!("../assets/icons/file-text.svg")),
    ("tables", include_str!("../assets/icons/table-export.svg")),
    ("unlock", include_str!("../assets/icons/lock-open.svg")),
    ("signatures", include_str!("../assets/icons/file-check.svg")),
    ("signature", include_str!("../assets/icons/signature.svg")),
    (
        "redact_area",
        include_str!("../assets/icons/redact-area.svg"),
    ),
    (
        "redact_text",
        include_str!("../assets/icons/redact-text.svg"),
    ),
    (
        "redact_search",
        include_str!("../assets/icons/redact-search.svg"),
    ),
    (
        "redact_apply",
        include_str!("../assets/icons/redact-apply.svg"),
    ),
    (
        "redact_remove",
        include_str!("../assets/icons/redact-remove.svg"),
    ),
    ("export_images", include_str!("../assets/icons/photo.svg")),
    ("ocr", include_str!("../assets/icons/typography.svg")),
    ("scan", include_str!("../assets/icons/scan.svg")),
    ("dark_pages", include_str!("../assets/icons/moon.svg")),
    ("keep_images", include_str!("../assets/icons/photo.svg")),
    ("forms", include_str!("../assets/icons/forms.svg")),
    ("form_edit", include_str!("../assets/icons/form-edit.svg")),
    ("form_text", include_str!("../assets/icons/form-text.svg")),
    ("form_check", include_str!("../assets/icons/form-check.svg")),
    ("form_radio", include_str!("../assets/icons/form-radio.svg")),
    ("form_combo", include_str!("../assets/icons/form-combo.svg")),
    ("form_list", include_str!("../assets/icons/form-list.svg")),
    (
        "form_button",
        include_str!("../assets/icons/form-button.svg"),
    ),
    ("form_props", include_str!("../assets/icons/form-props.svg")),
    (
        "form_align_left",
        include_str!("../assets/icons/form-align-left.svg"),
    ),
    (
        "form_align_right",
        include_str!("../assets/icons/form-align-right.svg"),
    ),
    (
        "form_align_top",
        include_str!("../assets/icons/form-align-top.svg"),
    ),
    (
        "form_align_bottom",
        include_str!("../assets/icons/form-align-bottom.svg"),
    ),
    (
        "form_centre_h",
        include_str!("../assets/icons/form-centre-h.svg"),
    ),
    (
        "form_centre_v",
        include_str!("../assets/icons/form-centre-v.svg"),
    ),
    (
        "form_distribute_h",
        include_str!("../assets/icons/form-distribute-h.svg"),
    ),
    (
        "form_distribute_v",
        include_str!("../assets/icons/form-distribute-v.svg"),
    ),
    (
        "form_same_width",
        include_str!("../assets/icons/form-same-width.svg"),
    ),
    (
        "form_same_height",
        include_str!("../assets/icons/form-same-height.svg"),
    ),
    (
        "form_same_size",
        include_str!("../assets/icons/form-same-size.svg"),
    ),
    ("form_order", include_str!("../assets/icons/form-order.svg")),
];

fn table() -> &'static HashMap<&'static str, Arc<[u8]>> {
    static TABLE: OnceLock<HashMap<&'static str, Arc<[u8]>>> = OnceLock::new();
    TABLE.get_or_init(|| {
        ICONS
            .iter()
            .map(|(id, svg)| {
                (
                    *id,
                    Arc::from(svg.replace("currentColor", "#ffffff").into_bytes()),
                )
            })
            .collect()
    })
}

/// The icon as an image of `size` x `size` points, tinted with `tint`; `None` for an unknown id.
pub fn image(id: &str, size: f32, tint: egui::Color32) -> Option<egui::Image<'static>> {
    let bytes = table().get(id)?.clone();
    Some(
        egui::Image::from_bytes(
            format!("bytes://icon/{id}.svg"),
            egui::load::Bytes::Shared(bytes),
        )
        .fit_to_exact_size(egui::vec2(size, size))
        .tint(tint),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every icon a command names is embedded, and every embedded file is an SVG.
    #[test]
    fn command_icons_exist() {
        for c in crate::commands::COMMANDS {
            if !c.icon.is_empty() {
                assert!(
                    table().contains_key(c.icon),
                    "no icon {} (command {})",
                    c.icon,
                    c.id
                );
            }
        }
        for (id, svg) in ICONS {
            assert!(
                svg.contains("<svg") && svg.contains("currentColor"),
                "{id} is not a Tabler SVG"
            );
        }
    }
}
