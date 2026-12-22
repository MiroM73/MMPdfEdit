//! The About window (a tool window, see `native_window.rs`).

use crate::app::native_window::{ToolSpec, ToolWindow};
use crate::app::*;

/// The author's page.
const AUTHOR_URL: &str = "https://github.com/MiroM73";

/// Target system, architecture and profile of this build, e.g. `windows x86_64, release`.
pub(in crate::app) fn build_info() -> String {
    let profile = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };
    format!(
        "{} {}, {profile}",
        std::env::consts::OS,
        std::env::consts::ARCH
    )
}

/// The text of *Copy version information*: program name, version and build.
pub(in crate::app) fn version_text(title: &str, build: &str) -> String {
    format!("{title} ({build})")
}

impl App {
    pub(in crate::app) fn about_window(&mut self, ctx: &egui::Context) {
        let native = self.cfg.separate_windows && !ctx.embed_viewports();
        // A size saved by an older version is only clamped to the minimum, so the minimum must
        // already show every row (an old 420 x 160 becomes the minimum).
        let spec = ToolSpec {
            title: t!("about.title"),
            default_size: [560.0, 460.0],
            min_size: [460.0, 400.0],
            on_top: false,
        };
        let mut window = std::mem::replace(&mut self.about, ToolWindow::new("about"));
        let mut state = std::mem::take(&mut self.cfg.about_window);
        let before = state.clone();
        let lang = self.lang_code.clone();
        let mut copy = false;
        window.show(ctx, native, &spec, &mut state, |ui| {
            let repository = env!("CARGO_PKG_REPOSITORY");
            ui.vertical_centered(|ui| {
                ui.heading(egui::RichText::new(base_title()).size(26.0).strong());
                ui.add_space(4.0);
                ui.label(t!("about.description"));
            });
            ui.add_space(8.0);
            egui::Grid::new("about_grid")
                .num_columns(2)
                .spacing([16.0, 6.0])
                .show(ui, |ui| {
                    ui.label(t!("about.author"));
                    ui.hyperlink_to("Miroslav Mišík (MiroM73)", AUTHOR_URL);
                    ui.end_row();
                    ui.label(t!("about.project"));
                    ui.hyperlink(repository);
                    ui.end_row();
                    ui.label(t!("about.releases"));
                    ui.hyperlink(format!("{repository}/releases"));
                    ui.end_row();
                    ui.label(t!("about.issues"));
                    ui.hyperlink(format!("{repository}/issues"));
                    ui.end_row();
                    ui.label(t!("about.created_by"));
                    ui.add(egui::Label::new(t!("about.created_by.text")).wrap());
                    ui.end_row();
                    ui.label(t!("about.license"));
                    ui.label(t!("about.license.text"));
                    ui.end_row();
                    ui.label(t!("about.cmdline"));
                    ui.add(egui::Label::new(t!("about.cmdline.text")).wrap());
                    ui.end_row();
                    ui.label(t!("about.build"));
                    ui.label(build_info());
                    ui.end_row();
                    if let Some(p) = Config::path() {
                        ui.label(t!("about.settings"));
                        ui.add(egui::Label::new(p.display().to_string()).wrap());
                        ui.end_row();
                        if crate::portable::is_on() {
                            ui.label("");
                            ui.add(egui::Label::new(t!("about.portable")).wrap());
                            ui.end_row();
                        }
                    }
                });
            ui.add_space(8.0);
            ui.vertical_centered(|ui| {
                if ui.button(t!("about.copy")).clicked() {
                    ui.ctx()
                        .copy_text(version_text(&base_title(), &build_info()));
                    copy = true;
                }
                ui.add_space(4.0);
                ui.label(t!("about.language", code = &lang));
            });
        });
        self.about = window;
        if state != before {
            self.cfg_dirty = true;
        }
        self.cfg.about_window = state;
        if copy {
            self.info(t!("about.copied"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_info_names_system_arch_and_profile() {
        let b = build_info();
        assert!(b.starts_with(std::env::consts::OS));
        assert!(b.contains(std::env::consts::ARCH));
        assert!(b.ends_with("debug") || b.ends_with("release"));
    }

    #[test]
    fn version_text_joins_title_and_build() {
        assert_eq!(
            version_text("MM PdfEdit v1.2.3", "windows x86_64, release"),
            "MM PdfEdit v1.2.3 (windows x86_64, release)"
        );
    }
}
