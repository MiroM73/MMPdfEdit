//! The parts of the Sign Document window the user fills in: the certificate, the place of the
//! signature, its texts and the preview.

use super::*;
use crate::pdf::edit::sign::Unseen;

pub(super) fn certificate_list(
    ui: &mut egui::Ui,
    certs: &[CertEntry],
    settings: &mut SignSettings,
    now: i64,
) {
    ui.strong(t!("sign.certificate"));
    if certs.is_empty() {
        ui.add(egui::Label::new(t!("sign.no_certificate")).wrap());
    }
    for cert in certs {
        let id = signing::hex(&cert.thumbprint);
        let mut label = t!(
            "sign.cert",
            subject = &cert.subject,
            issuer = &cert.issuer,
            date = day(cert.not_after)
        );
        if cert.smart_card {
            label.push_str(&t!("sign.smart_card"));
        }
        ui.add_enabled_ui(cert.usable(now), |ui| {
            ui.radio_value(&mut settings.thumbprint, id.clone(), label);
        });
        if !cert.usable(now) {
            let why = if cert.fits {
                t!("sign.cert.expired")
            } else {
                t!("sign.cert.unfit")
            };
            ui.weak(why);
        } else if !cert.trusted && settings.thumbprint == id {
            ui.colored_label(ui.visuals().warn_fg_color, t!("sign.cert.untrusted"));
        }
    }
}

pub(super) fn place_ui(
    ui: &mut egui::Ui,
    subject: &Subject,
    found: &Found,
    settings: &mut SignSettings,
    field: &mut Option<usize>,
    request: &mut Option<Request>,
) {
    ui.strong(t!("sign.place"));
    if !found.fields.is_empty() {
        let name = |i: Option<usize>| match i.and_then(|i| found.fields.get(i)) {
            Some(f) => t!("sign.field", name = &f.name),
            None => t!("sign.new_signature"),
        };
        egui::ComboBox::from_id_salt("sign_field")
            .selected_text(name(*field))
            .show_ui(ui, |ui| {
                ui.selectable_value(field, None, name(None));
                for i in 0..found.fields.len() {
                    ui.selectable_value(field, Some(i), name(Some(i)));
                }
            });
        if field.is_some()
            && ui
                .add_enabled(subject.removable, egui::Button::new(t!("sign.remove")))
                .on_hover_text(t!("sign.remove.hint"))
                .on_disabled_hover_text(t!("sign.remove.unavailable"))
                .clicked()
        {
            *request = Some(Request::RemoveField);
        }
        // What signing this field does to the others (#188).
        if let Some(chosen) = field
            .and_then(|i| found.fields.get(i))
            .filter(|_| found.refused(*field).is_none())
            && !chosen.lock.is_empty()
        {
            let text = format!("{}\n{}", t!("sign.field_locks"), lock_text(&chosen.lock));
            ui.add(egui::Label::new(text).wrap());
        }
    }
    ui.radio_value(&mut settings.visible, false, t!("sign.invisible"));
    ui.radio_value(&mut settings.visible, true, t!("sign.visible"));
    if settings.visible
        && let Some(why) = field.and_then(|i| found.fields.get(i)?.unseen)
    {
        let text = match why {
            Unseen::NoPage => t!("sign.unseen.no_page"),
            Unseen::Hidden => t!("sign.unseen.hidden"),
            Unseen::NoSize => t!("sign.unseen.no_size"),
        };
        let warning = egui::RichText::new(text).color(ui.visuals().warn_fg_color);
        ui.add(egui::Label::new(warning).wrap());
    }
    if settings.visible && field.is_none() {
        ui.horizontal(|ui| {
            let allowed = found.refused(None).is_none();
            let draw = egui::Button::new(t!("sign.draw"));
            if ui.add_enabled(allowed, draw).clicked() {
                *request = Some(Request::Draw);
            }
            match subject.area {
                Some((page, w, h)) => ui.label(t!(
                    "sign.area",
                    page = page + 1,
                    width = format!("{w:.0}"),
                    height = format!("{h:.0}")
                )),
                None if subject.drawing => ui.label(t!("sign.draw_hint")),
                None => ui.label(t!("sign.no_area")),
            };
        });
    }
}

/// Reason, location, contact, the picture, the preview and the certification.
pub(super) fn texts_ui(
    ui: &mut egui::Ui,
    found: &Found,
    settings: &mut SignSettings,
    request: &mut Option<Request>,
) {
    egui::Grid::new("sign_texts").num_columns(2).show(ui, |ui| {
        for (label, value) in [
            (t!("sign.reason"), &mut settings.reason),
            (t!("sign.location"), &mut settings.location),
            (t!("sign.contact"), &mut settings.contact),
        ] {
            ui.label(label);
            ui.add(egui::TextEdit::singleline(value).desired_width(300.0));
            ui.end_row();
        }
    });
    if settings.visible {
        ui.horizontal(|ui| {
            ui.label(t!("sign.picture"));
            if ui.button(t!("sign.browse")).clicked() {
                *request = Some(Request::Browse);
            }
            if !settings.picture.is_empty() && ui.button(t!("sign.picture_clear")).clicked() {
                settings.picture.clear();
            }
        });
        if !settings.picture.is_empty() {
            ui.add(egui::Label::new(&settings.picture).truncate());
        }
        preview(ui, &found.certs, settings);
    }
    ui.separator();
    ui.add_enabled_ui(found.certifiable(), |ui| {
        ui.label(t!("sign.certify"));
        for (level, label) in [
            (0, t!("sign.certify.none")),
            (1, t!("sign.certify.no_changes")),
            (2, t!("sign.certify.forms")),
            (3, t!("sign.certify.comments")),
        ] {
            ui.radio_value(&mut settings.certify, level, label);
        }
    });
    if found.signed {
        ui.weak(t!("sign.certify.signed"));
    } else if !found.rights.certify {
        let why = egui::RichText::new(forbidden_text(Forbidden::Certify)).weak();
        ui.add(egui::Label::new(why).wrap());
    }
}

/// The time stamp server: nothing is sent before the user ticks it and enters an address.
pub(super) fn time_stamp_ui(ui: &mut egui::Ui, settings: &mut SignSettings) {
    ui.checkbox(&mut settings.time_stamp, t!("sign.stamp"))
        .on_hover_text(t!("sign.stamp.hint"));
    ui.add_enabled_ui(settings.time_stamp, |ui| {
        ui.horizontal(|ui| {
            let label = ui.label(t!("sign.stamp.address"));
            let field = egui::TextEdit::singleline(&mut settings.time_stamp_url)
                .hint_text("https://")
                .desired_width(300.0);
            ui.add(field).labelled_by(label.id);
        });
    });
}

/// The lines as they will be drawn, in a frame.
fn preview(ui: &mut egui::Ui, certs: &[CertEntry], settings: &SignSettings) {
    let Some(cert) = certs
        .iter()
        .find(|c| signing::hex(&c.thumbprint) == settings.thumbprint)
    else {
        return;
    };
    ui.weak(t!("sign.preview"));
    egui::Frame::group(ui.style()).show(ui, |ui| {
        for line in signing::lines(
            &cert.subject,
            SystemTime::now(),
            &settings.reason,
            &settings.location,
        ) {
            ui.label(line);
        }
    });
}
