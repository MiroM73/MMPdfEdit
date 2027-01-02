//! User settings, stored as JSON in `<config dir>/MMPdfEdit/config.json`
//! (Windows: `%APPDATA%\MMPdfEdit\config.json`).
//!
//! Every field has a default and the struct is `#[serde(default)]`, so a settings file written by
//! an older version (with fewer fields) still loads. Add new settings here with a default.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::markset::{MarkPreset, MarkSettings};
use crate::pdf::shape::{ShapeKind, ShapeStyle};

/// What a tool window remembers: the position and inner size of the last one (logical pixels).
/// What Sign Document (#110) was last set to. No secret is kept: the certificate is named by its
/// thumbprint, a PIN is asked by Windows.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SignSettings {
    pub thumbprint: String,
    pub visible: bool,
    pub reason: String,
    pub location: String,
    pub contact: String,
    /// The picture of a visible signature (a PNG or JPEG file).
    pub picture: String,
    /// DocMDP level 1 to 3; 0 = an ordinary signature.
    pub certify: u8,
    /// Ask the server at `time_stamp_url` for a time stamp of the signature (#173). Off and empty until
    /// the user enters one: the program knows no server of its own.
    pub time_stamp: bool,
    pub time_stamp_url: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ToolWindowState {
    pub pos: Option<[f32; 2]>,
    pub size: Option<[f32; 2]>,
}

/// Where the first main window was (#130); without a size it was never noted.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MainWindowState {
    /// The upper left corner in physical pixels of the whole desktop.
    pub pos: Option<[f32; 2]>,
    /// The size inside the borders in logical pixels, when not maximized.
    pub size: Option<[f32; 2]>,
    pub maximized: bool,
}

/// What Convert → Enhance Scans… does (#18).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EnhanceSettings {
    pub crop_edges: bool,
    pub deskew: bool,
    pub auto_levels: bool,
    pub despeckle: bool,
    pub brightness: i32,
    pub contrast: i32,
    /// The colour mode of the result (0 colour, 1 grey, 2 black and white).
    pub mode: u8,
    /// The black and white level is found automatically (else `threshold`).
    pub auto_threshold: bool,
    pub threshold: u8,
    pub quality: u8,
    /// The resolution the pages are drawn at: 150, 200 or 300.
    pub dpi: u32,
}

impl Default for EnhanceSettings {
    fn default() -> Self {
        Self {
            crop_edges: true,
            deskew: true,
            auto_levels: true,
            despeckle: false,
            brightness: 0,
            contrast: 0,
            mode: 0,
            auto_threshold: true,
            threshold: 128,
            quality: 85,
            dpi: 200,
        }
    }
}

/// Where Find looks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FindScope {
    /// The active document.
    #[default]
    Document,
    /// All open documents (tabs).
    AllOpen,
    /// The PDF files of a folder.
    Folder,
}

/// What a click on a link to a web address does (#93).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WebLinks {
    /// Ask before every address (the address is shown).
    #[default]
    Ask,
    /// Open the address in the default browser at once.
    Open,
    /// Never open web addresses.
    Never,
}

/// How many recently opened files are remembered by default, and the most a setting may ask for.
pub const DEFAULT_MAX_RECENT_FILES: usize = 15;
pub const MAX_RECENT_FILES_LIMIT: usize = 100;

/// The range of `Config::view_history_max`.
pub const VIEW_HISTORY_RANGE: std::ops::RangeInclusive<usize> = 1..=100;

/// The style of each shape tool.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShapeStyles {
    pub rectangle: ShapeStyle,
    pub oval: ShapeStyle,
    pub line: ShapeStyle,
    pub arrow: ShapeStyle,
    pub pencil: ShapeStyle,
    /// The measuring tools (#125): thin lines.
    pub distance: ShapeStyle,
    pub perimeter: ShapeStyle,
    pub area: ShapeStyle,
}

impl Default for ShapeStyles {
    fn default() -> Self {
        // A measurement is a thin blue line, so the caption stays readable.
        let measure = ShapeStyle {
            color: [40, 90, 230],
            width: 1.0,
            ..ShapeStyle::default()
        };
        Self {
            rectangle: ShapeStyle::default(),
            oval: ShapeStyle::default(),
            line: ShapeStyle::default(),
            arrow: ShapeStyle::default(),
            pencil: ShapeStyle::default(),
            distance: measure,
            perimeter: measure,
            area: measure,
        }
    }
}

impl ShapeStyles {
    pub fn of(&self, kind: ShapeKind) -> ShapeStyle {
        match kind {
            ShapeKind::Rectangle => self.rectangle,
            ShapeKind::Oval => self.oval,
            ShapeKind::Line => self.line,
            ShapeKind::Arrow => self.arrow,
            ShapeKind::Pencil => self.pencil,
            ShapeKind::Distance => self.distance,
            ShapeKind::Perimeter => self.perimeter,
            ShapeKind::Area => self.area,
        }
    }

    pub fn of_mut(&mut self, kind: ShapeKind) -> &mut ShapeStyle {
        match kind {
            ShapeKind::Rectangle => &mut self.rectangle,
            ShapeKind::Oval => &mut self.oval,
            ShapeKind::Line => &mut self.line,
            ShapeKind::Arrow => &mut self.arrow,
            ShapeKind::Pencil => &mut self.pencil,
            ShapeKind::Distance => &mut self.distance,
            ShapeKind::Perimeter => &mut self.perimeter,
            ShapeKind::Area => &mut self.area,
        }
    }
}

/// The commands of the quick access toolbar of a new configuration.
pub const DEFAULT_QUICK_ACCESS: [&str; 4] = ["file.open", "file.save", "edit.undo", "file.print"];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// "system", "light" or "dark".
    pub theme: String,
    /// Language code of the user interface; empty = the language of the operating system.
    pub language: String,
    /// The zoom the interface, the left pane and the separate windows start with (`None` =
    /// Default = 100 %), applied at every start; a zoom changed with the wheel or the keys is not
    /// saved (#176).
    pub zoom_interface: Option<f32>,
    pub zoom_pane: Option<f32>,
    pub zoom_windows: Option<f32>,
    /// The zoom of a document the program knows nothing about: "" = Default (the last zoom used),
    /// "fit_page", "fit_width" or "percent" (with `zoom_new_percent`).
    pub zoom_new_mode: String,
    pub zoom_new_percent: f32,
    /// Memory the undo history of the edits may use, in MB (oldest entries are dropped first).
    pub undo_budget_mb: u32,
    /// The view mode a new document starts with (the last one chosen): continuous scrolling (true)
    /// or one page / spread at a time (false), ...
    pub view_continuous: bool,
    /// ... and one page or two side by side (#112). Each open document keeps its own mode.
    pub view_two_pages: bool,
    /// The two-page modes show the first page alone, as a book cover.
    pub two_page_cover: bool,
    /// A presentation turns the page by itself every so many seconds (0 = off, #116).
    pub presentation_advance_secs: u32,
    /// "fit_page", "fit_width" or "percent" (then `zoom_percent` is used).
    pub zoom_mode: String,
    pub zoom_percent: f32,
    /// A newly opened document starts with dark pages as the last one was left (on / off) ...
    pub dark_start: bool,
    /// ... and the pictures keep their colours (the last choice, also while dark pages are off).
    pub dark_keep_images: bool,
    /// Form fields are drawn on a coloured background (View → Highlight Fields, #15).
    pub highlight_fields: bool,
    /// Required form fields get a red outline on the page (Form → Highlight Required Fields, #123).
    pub highlight_required: bool,
    /// Memory of the cache of rendered page tiles (textures), in MB.
    pub tile_cache_mb: u32,
    /// Size of the pointers the program draws itself (hand, cross, magnifier), in percent of the
    /// size of the Windows ones (#178); used clamped to 75 to 300.
    pub pointer_size_percent: u32,
    /// Memory of the cache of the thumbnails (textures) of one document, in MB.
    pub thumb_cache_mb: u32,
    /// The selected ribbon tab (`commands::Tab::id`) and whether the ribbon is collapsed.
    pub ribbon_tab: String,
    pub ribbon_collapsed: bool,
    /// Keyboard shortcuts the user changed (#117): command id -> shortcut text (`shortcuts::format`),
    /// `None` = the shortcut was removed. A command that is not listed keeps its built-in one.
    pub shortcuts: BTreeMap<String, Option<String>>,
    pub shortcuts_window: ToolWindowState,
    /// The resolution of the Snapshot tool in dpi, the magnification of the loupe and the geometry
    /// of its window (#115).
    pub snapshot_dpi: u32,
    pub loupe_zoom: f32,
    pub loupe_window: ToolWindowState,
    /// The commands (ids) of the quick access toolbar above the ribbon (#117).
    pub quick_access: Vec<String>,
    /// The side pane (Bookmarks / Thumbnails / ...): shown, which one (`SidePane::id`) and its width.
    pub side_pane_visible: bool,
    pub side_pane_active: String,
    pub side_pane_width: f32,
    /// The tool of the mouse on the page: "hand", "select_text", "typewriter", "highlight",
    /// "underline", "strikeout", "sticky_note", "rectangle", "oval", "line", "arrow", "pencil", "eraser" or "stamp"
    /// (`tools::Tool::id`).
    pub tool: String,
    /// What a tab shows: "file" (file name), "title" (document title) or "both" (#92).
    pub tab_title: String,
    /// Typewriter: the font (PostScript name; empty = Calibri, Arial or the first one), the size
    /// in points and the colour of new text boxes.
    pub type_font: String,
    pub type_size: f32,
    pub type_color: [u8; 3],
    /// The colours of new highlights, underlines and strikeouts (#13).
    pub highlight_color: [u8; 3],
    pub underline_color: [u8; 3],
    pub strikeout_color: [u8; 3],
    /// The colour of new sticky notes.
    pub note_color: [u8; 3],
    /// The icon of new attached files (#100), a `/Name` of `attach::Icon`.
    pub attach_icon: String,
    /// How the shape tools draw new shapes (#97), each its own way.
    pub shapes: ShapeStyles,
    /// Written as the author (`/T`) of new comments; empty: no author (the owner's choice: no
    /// personal data in files unless a name is entered).
    pub comment_author: String,
    /// Find: match the case.
    pub find_match_case: bool,
    /// Find: whole words only.
    pub find_whole_words: bool,
    /// The text of the find bar is a regular expression.
    pub find_regex: bool,
    /// Find: where to search (the document, all open documents, the PDF files of a folder).
    pub find_scope: FindScope,
    /// Find in a folder: the folder (last used) and whether its subfolders are searched too.
    pub find_folder: String,
    pub find_subfolders: bool,
    /// What a click on a link to a web address does (#93).
    pub web_links: WebLinks,
    /// Recently opened files, newest first.
    pub recent_files: Vec<String>,
    /// How many recent files are remembered (0 = none); Preferences → Documents.
    pub max_recent_files: usize,
    /// Recent Files shows the full path instead of the file name.
    pub recent_full_path: bool,
    /// Recent Files leaves out files that no longer exist (they stay remembered).
    pub recent_hide_missing: bool,
    /// How many places Previous / Next View remembers per document (#175); Preferences → Documents.
    pub view_history_max: usize,
    /// Open the documents of the last session at start.
    pub restore_session: bool,
    /// Opening a PDF while the program runs hands it to the running window as a new tab.
    pub single_instance: bool,
    /// Tool windows (settings, About, ...) are OS windows that can leave the main window; off = they
    /// stay inside it.
    pub separate_windows: bool,
    /// Animate the move of a tab and the like (#86); the Windows "reduce motion" setting wins.
    pub animations: bool,
    /// The place and the size of the first main window.
    pub main_window: MainWindowState,
    pub preferences_window: ToolWindowState,
    /// When to look for a new version, the time of the last check (Unix seconds) and the version
    /// the user does not want to be told about.
    pub update_when: UpdateCheck,
    pub update_last_check: i64,
    pub update_skipped: String,
    pub update_window: ToolWindowState,
    pub about_window: ToolWindowState,
    /// Help → Report a Problem (#126).
    pub report_window: ToolWindowState,
    /// The log names the documents it opens (the file name, never the folder); off = `doc 3` only.
    pub log_file_names: bool,
    /// The window with the stamps (#99).
    pub stamp_window: ToolWindowState,
    /// Text stamps get a line with the date and the name of the author.
    pub stamp_dated: bool,
    /// How opaque new stamps are (0 to 1).
    pub stamp_opacity: f32,
    /// How far new stamps are turned clockwise (degrees, #132).
    pub stamp_angle: f32,
    /// A PNG or a pasted picture with a longer side (pixels) is made smaller before it is put
    /// into a document; 0 = never. A JPEG goes in as it is.
    pub stamp_max_px: u32,
    /// The window of the handwritten signatures (#259). Only these settings are kept about them:
    /// the signatures themselves are files, never part of the settings.
    pub handwriting_window: ToolWindowState,
    /// Signatures are placed in blue ink instead of black.
    pub handwriting_blue: bool,
    /// The thickness of the drawn line, in points of the drawing area.
    pub handwriting_width: f32,
    pub print_window: ToolWindowState,
    pub insert_window: ToolWindowState,
    pub split_window: ToolWindowState,
    /// The Signatures window (#109).
    pub signatures_window: ToolWindowState,
    /// Sign Document (#110): the window and what was chosen last.
    pub sign_window: ToolWindowState,
    pub sign: SignSettings,
    pub merge_window: ToolWindowState,
    pub replace_window: ToolWindowState,
    pub number_window: ToolWindowState,
    /// The Delete Pages window (#252).
    pub delete_pages_window: ToolWindowState,
    /// The Calibrate window (#125).
    pub calibrate_window: ToolWindowState,
    /// The unit new measurements are shown in (#125).
    pub measure_unit: crate::pdf::measure::Unit,
    /// The measuring tools snap to the ends of lines and corners of the page content (#200).
    pub measure_snap: bool,
    pub crop_window: ToolWindowState,
    /// Header & Footer, Watermark, Bates Numbering (#106): the window, the last settings by
    /// kind and the named presets.
    pub marks_window: ToolWindowState,
    /// Search and Mark, Apply Redactions (#108).
    pub redact_search_window: ToolWindowState,
    pub redact_apply_window: ToolWindowState,
    pub mark_settings: BTreeMap<String, MarkSettings>,
    pub mark_presets: Vec<MarkPreset>,
    /// Replace Pages (#103): the new pages get the comments of the old ones.
    pub replace_keep_comments: bool,
    pub security_window: ToolWindowState,
    pub sanitize_window: ToolWindowState,
    /// Optimise (#120): its window and the choices last used.
    pub optimise_window: ToolWindowState,
    pub optimise_options: crate::pdf::edit::OptimiseOptions,
    /// Compare Documents (#124): its window and whether running headers, footers and page numbers
    /// are left out.
    pub compare_window: ToolWindowState,
    pub compare_leave_out_edges: bool,
    /// Compare Documents compares the look of the pages (scans, #201), not the text.
    pub compare_visual: bool,
    pub unlock_window: ToolWindowState,
    /// Export to Word (#121): its window and the format last used.
    pub word_window: ToolWindowState,
    pub word_format: crate::textflow_write::WordFormat,
    /// Export to Word: leave out running headers, footers and page numbers (#196).
    pub word_leave_out_edges: bool,
    /// Export to Word: keep the pictures of the pages (#193).
    pub word_pictures: bool,
    /// Export Tables (#258): its window, the format, one sheet or many and the CSV separator.
    pub tables_window: ToolWindowState,
    pub tables_format: crate::tables_sheet::TableFormat,
    pub tables_one_sheet: bool,
    pub tables_separator: crate::tables_sheet::Separator,
    pub export_window: ToolWindowState,
    /// Export Images (#21): PNG (else JPEG), the resolution and the JPEG quality.
    pub export_png: bool,
    pub export_dpi: u32,
    pub export_quality: u8,
    pub ocr_window: ToolWindowState,
    /// OCR (#20): the language tag and what is done with the text (0 searchable copy, 1 clipboard,
    /// 2 text file).
    pub ocr_language: String,
    pub ocr_output: u8,
    pub scan_window: ToolWindowState,
    /// Create PDF (#119): the window, the page size (0 own, 1 A4, 2 Letter), the orientation
    /// (0 automatic, 1 portrait, 2 landscape), the margins in mm, whether a JPEG is embedded as it
    /// is, the JPEG quality of a recompressed one, and the folder of the last result.
    pub create_pdf_window: ToolWindowState,
    pub create_pdf_size: u8,
    pub create_pdf_orientation: u8,
    pub create_pdf_margin: f32,
    pub create_pdf_keep_jpeg: bool,
    pub create_pdf_quality: u8,
    pub create_pdf_folder: String,
    /// Enhance Scans (#18): what is done and the window.
    pub enhance: EnhanceSettings,
    pub enhance_window: ToolWindowState,
    /// Scan (#17): the scanner (its WIA id), the resolution, the colour mode (0 colour, 1 grey,
    /// 2 black and white), the JPEG quality, where the pages go (0 a new document, 1 the end of the
    /// open one, 2 after the page in view) and the folder of the last new document.
    pub scan_device: String,
    pub scan_dpi: u32,
    pub scan_mode: u8,
    pub scan_quality: u8,
    pub scan_target: u8,
    pub scan_folder: String,
    /// Scan area (#83): the paper size (0 whole glass, 1 A4, 2 A5, 3 Letter, 4 Legal, 5 custom) and
    /// the custom size in millimetres.
    pub scan_paper: u8,
    pub scan_custom_w: f32,
    pub scan_custom_h: f32,
    pub assoc_window: ToolWindowState,
    pub rename_window: ToolWindowState,
    pub properties_window: ToolWindowState,
    /// Bookmarks → Import Bookmarks… (#95).
    pub bookmark_import_window: ToolWindowState,
    /// Bookmarks → Generate Bookmarks… (#85): the window and the last options.
    pub bookmark_gen_window: ToolWindowState,
    /// The window of a link (#96).
    pub link_window: ToolWindowState,
    /// The properties window of a form field (#122).
    pub field_window: ToolWindowState,
    /// View → Show Link Borders (#96).
    pub link_borders: bool,
    pub gen_method: crate::outline_gen::Method,
    pub gen_max_levels: u8,
    pub gen_min_len: u8,
    pub gen_skip_running: bool,
    pub gen_skip_title: bool,
    pub find_results_window: ToolWindowState,
    pub unsaved_window: ToolWindowState,
    /// Keep a recovery copy of unsaved changes (#62); it holds content of the documents.
    pub recovery: bool,
    pub recovery_window: ToolWindowState,
    /// Print dialog: the printer last used (empty = the default printer), the scaling, whether the
    /// annotations are printed, pages are turned to the paper and copies are collated.
    pub print_printer: String,
    pub print_scaling: crate::print::Scaling,
    pub print_annotations: bool,
    pub print_auto_rotate: bool,
    pub print_collate: bool,
    /// Several pages per sheet (#260): the order of the cells and the line around the pages.
    pub print_order: crate::print::layout::Order,
    pub print_border: bool,
}

/// When the program looks for a new version by itself.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum UpdateCheck {
    /// At every start.
    #[default]
    Start,
    /// At most once a day.
    Daily,
    Never,
}

impl UpdateCheck {
    pub const ALL: [UpdateCheck; 3] = [UpdateCheck::Start, UpdateCheck::Daily, UpdateCheck::Never];

    /// The automatic check runs now (`last` / `now` in Unix seconds).
    pub fn due(self, last: i64, now: i64) -> bool {
        match self {
            UpdateCheck::Start => true,
            UpdateCheck::Daily => now - last >= 24 * 3600,
            UpdateCheck::Never => false,
        }
    }

    pub fn label_key(self) -> &'static str {
        match self {
            UpdateCheck::Start => "update.when.start",
            UpdateCheck::Daily => "update.when.daily",
            UpdateCheck::Never => "update.when.never",
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            theme: "system".into(),
            language: String::new(),
            zoom_interface: None,
            zoom_pane: None,
            zoom_windows: None,
            zoom_new_mode: String::new(),
            zoom_new_percent: 100.0,
            undo_budget_mb: 256,
            view_continuous: true,
            view_two_pages: false,
            two_page_cover: false,
            presentation_advance_secs: 0,
            zoom_mode: "fit_width".into(),
            zoom_percent: 100.0,
            dark_start: false,
            dark_keep_images: false,
            highlight_fields: true,
            highlight_required: true,
            tile_cache_mb: 128,
            pointer_size_percent: 100,
            thumb_cache_mb: 32,
            ribbon_tab: "home".into(),
            ribbon_collapsed: false,
            shortcuts: BTreeMap::new(),
            shortcuts_window: ToolWindowState::default(),
            snapshot_dpi: crate::tools::snapshot::DEFAULT_DPI,
            loupe_zoom: 3.0,
            loupe_window: ToolWindowState::default(),
            quick_access: DEFAULT_QUICK_ACCESS
                .iter()
                .map(|s| (*s).to_owned())
                .collect(),
            side_pane_visible: true,
            side_pane_active: "thumbnails".into(),
            side_pane_width: 190.0,
            tool: "hand".into(),
            tab_title: "file".into(),
            type_font: String::new(),
            type_size: 12.0,
            type_color: [0, 0, 0],
            highlight_color: [255, 238, 88],
            underline_color: [40, 90, 230],
            strikeout_color: [230, 40, 40],
            note_color: [255, 238, 88],
            attach_icon: "PushPin".into(),
            shapes: ShapeStyles::default(),
            comment_author: String::new(),
            find_match_case: false,
            find_whole_words: false,
            find_regex: false,
            find_scope: FindScope::Document,
            find_folder: String::new(),
            find_subfolders: true,
            web_links: WebLinks::Ask,
            recent_files: Vec::new(),
            max_recent_files: DEFAULT_MAX_RECENT_FILES,
            recent_full_path: false,
            recent_hide_missing: false,
            view_history_max: crate::pdf::links::DEFAULT_HISTORY,
            restore_session: true,
            single_instance: true,
            separate_windows: true,
            animations: true,
            main_window: MainWindowState::default(),
            preferences_window: ToolWindowState::default(),
            update_when: UpdateCheck::Start,
            update_last_check: 0,
            update_skipped: String::new(),
            update_window: ToolWindowState::default(),
            about_window: ToolWindowState::default(),
            report_window: ToolWindowState::default(),
            log_file_names: false,
            stamp_window: ToolWindowState::default(),
            stamp_dated: true,
            stamp_opacity: 1.0,
            stamp_angle: 0.0,
            stamp_max_px: 2000,
            handwriting_window: ToolWindowState::default(),
            handwriting_blue: false,
            handwriting_width: 3.0,
            print_window: ToolWindowState::default(),
            insert_window: ToolWindowState::default(),
            split_window: ToolWindowState::default(),
            signatures_window: ToolWindowState::default(),
            sign_window: ToolWindowState::default(),
            sign: SignSettings::default(),
            merge_window: ToolWindowState::default(),
            replace_window: ToolWindowState::default(),
            number_window: ToolWindowState::default(),
            delete_pages_window: ToolWindowState::default(),
            calibrate_window: ToolWindowState::default(),
            measure_unit: crate::pdf::measure::Unit::default(),
            measure_snap: true,
            crop_window: ToolWindowState::default(),
            marks_window: ToolWindowState::default(),
            redact_search_window: ToolWindowState::default(),
            redact_apply_window: ToolWindowState::default(),
            mark_settings: BTreeMap::new(),
            mark_presets: Vec::new(),
            replace_keep_comments: true,
            security_window: ToolWindowState::default(),
            sanitize_window: ToolWindowState::default(),
            optimise_window: ToolWindowState::default(),
            optimise_options: Default::default(),
            compare_window: ToolWindowState::default(),
            compare_leave_out_edges: true,
            compare_visual: false,
            unlock_window: ToolWindowState::default(),
            word_window: ToolWindowState::default(),
            word_format: Default::default(),
            word_leave_out_edges: true,
            word_pictures: true,
            tables_window: ToolWindowState::default(),
            tables_format: Default::default(),
            tables_one_sheet: false,
            tables_separator: Default::default(),
            export_window: ToolWindowState::default(),
            export_png: true,
            export_dpi: 150,
            export_quality: 90,
            ocr_window: ToolWindowState::default(),
            ocr_language: String::new(),
            ocr_output: 0,
            scan_window: ToolWindowState::default(),
            create_pdf_window: ToolWindowState::default(),
            create_pdf_size: 0,
            create_pdf_orientation: 0,
            create_pdf_margin: 0.0,
            create_pdf_keep_jpeg: true,
            create_pdf_quality: 85,
            create_pdf_folder: String::new(),
            enhance: EnhanceSettings::default(),
            enhance_window: ToolWindowState::default(),
            scan_device: String::new(),
            scan_dpi: 300,
            scan_mode: 0,
            scan_quality: 85,
            scan_target: 0,
            scan_folder: String::new(),
            scan_paper: 0,
            scan_custom_w: 100.0,
            scan_custom_h: 150.0,
            assoc_window: ToolWindowState::default(),
            rename_window: ToolWindowState::default(),
            properties_window: ToolWindowState::default(),
            bookmark_import_window: ToolWindowState::default(),
            bookmark_gen_window: ToolWindowState::default(),
            link_window: ToolWindowState::default(),
            field_window: ToolWindowState::default(),
            link_borders: false,
            gen_method: crate::outline_gen::Method::Headings,
            gen_max_levels: 3,
            gen_min_len: 2,
            gen_skip_running: true,
            gen_skip_title: true,
            find_results_window: ToolWindowState::default(),
            unsaved_window: ToolWindowState::default(),
            recovery: true,
            recovery_window: ToolWindowState::default(),
            print_printer: String::new(),
            print_scaling: crate::print::Scaling::default(),
            print_annotations: true,
            print_auto_rotate: true,
            print_collate: true,
            print_order: Default::default(),
            print_border: false,
        }
    }
}

impl Config {
    /// The folder of the settings and the other state files: `data` next to the exe in portable
    /// mode (#127), else `%APPDATA%\MMPdfEdit`.
    pub fn dir() -> Option<PathBuf> {
        if let Some(d) = crate::portable::dir() {
            return Some(d.to_owned());
        }
        dirs::config_dir().map(|d| d.join("MMPdfEdit"))
    }

    pub fn path() -> Option<PathBuf> {
        Self::dir().map(|d| d.join("config.json"))
    }

    /// Puts a file at the top of the recent files list.
    pub fn push_recent(&mut self, path: &str) {
        self.recent_files.retain(|p| p != path);
        self.recent_files.insert(0, path.to_owned());
        self.trim_recent();
    }

    /// Drops the oldest recent files above the limit (also a hand-edited one: at most
    /// How many places each document remembers, within `VIEW_HISTORY_RANGE` (a hand-edited
    /// file may hold anything).
    pub fn view_history_limit(&self) -> usize {
        self.view_history_max
            .clamp(*VIEW_HISTORY_RANGE.start(), *VIEW_HISTORY_RANGE.end())
    }

    /// [`MAX_RECENT_FILES_LIMIT`]).
    pub fn trim_recent(&mut self) {
        self.recent_files
            .truncate(self.max_recent_files.min(MAX_RECENT_FILES_LIMIT));
    }

    /// Loads the settings. The second value is `false` on first run (no settings file yet).
    pub fn load() -> (Self, bool) {
        let text = Self::path().and_then(|p| std::fs::read_to_string(p).ok());
        let existed = text.is_some();
        let cfg = text.and_then(|s| Self::parse(&s)).unwrap_or_default();
        (cfg, existed)
    }

    fn parse(text: &str) -> Option<Self> {
        serde_json::from_str(text).ok()
    }

    /// Writes the settings through a temporary file, so a second running instance never reads a
    /// half-written file.
    pub fn save(&self) -> std::io::Result<()> {
        let Some(p) = Self::path() else { return Ok(()) };
        if let Some(dir) = p.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let json = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        let tmp = p.with_extension(format!("json.{}.tmp", std::process::id()));
        std::fs::write(&tmp, &json)?;
        if std::fs::rename(&tmp, &p).is_err() {
            let _ = std::fs::remove_file(&tmp);
            std::fs::write(&p, json)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An old / partial settings file loads, missing fields get their defaults.
    #[test]
    fn partial_file_gets_defaults() {
        let cfg = Config::parse(r#"{ "theme": "dark" }"#).unwrap();
        assert_eq!(cfg.theme, "dark");
        assert_eq!(cfg.zoom_interface, None);
        assert_eq!(cfg.zoom_new_mode, "");
        assert_eq!(cfg.undo_budget_mb, 256);
        // An old file without the pointer size gets 100 %, not 0 (#178).
        assert_eq!(cfg.pointer_size_percent, 100);
        assert_eq!(Config::parse("{}").unwrap(), Config::default());
    }

    /// The zoom of the interface used to be one value that carried over (#176): an old file with
    /// it still loads, and the value is not used.
    #[test]
    fn an_old_file_with_ui_zoom_loads() {
        let cfg = Config::parse(r#"{ "ui_zoom": 1.5, "zoom_pane": 1.25 }"#).unwrap();
        assert_eq!(cfg.zoom_interface, None);
        assert_eq!(cfg.zoom_pane, Some(1.25));
    }

    #[test]
    fn recent_files_are_unique_newest_first_and_limited() {
        let mut c = Config::default();
        for i in 0..20 {
            c.push_recent(&format!("f{i}.pdf"));
        }
        c.push_recent("f10.pdf");
        assert_eq!(c.recent_files.len(), DEFAULT_MAX_RECENT_FILES);
        assert_eq!(c.recent_files[0], "f10.pdf");
        assert_eq!(c.recent_files.iter().filter(|p| *p == "f10.pdf").count(), 1);
        assert_eq!(c.recent_files[1], "f19.pdf");
    }

    #[test]
    fn the_automatic_update_check() {
        let c = Config::parse("{}").unwrap();
        assert_eq!(c.update_when, UpdateCheck::Start);
        assert!(UpdateCheck::Start.due(100, 101));
        assert!(!UpdateCheck::Daily.due(100, 100 + 3600));
        assert!(UpdateCheck::Daily.due(100, 100 + 24 * 3600));
        assert!(!UpdateCheck::Never.due(0, i64::MAX));
    }

    #[test]
    fn recent_files_limit_is_a_setting() {
        // An old file without the field keeps the default (a plain usize default would be 0 =
        // remember nothing and would wipe the list).
        let mut c = Config::parse(r#"{ "recent_files": ["a.pdf", "b.pdf", "c.pdf"] }"#).unwrap();
        assert_eq!(c.max_recent_files, DEFAULT_MAX_RECENT_FILES);
        assert_eq!(c.recent_files.len(), 3);
        assert!(!c.recent_full_path && !c.recent_hide_missing);
        c.max_recent_files = 2;
        c.trim_recent();
        assert_eq!(c.recent_files, ["a.pdf", "b.pdf"]);
        c.push_recent("d.pdf");
        assert_eq!(c.recent_files, ["d.pdf", "a.pdf"]);
        c.max_recent_files = 0;
        c.trim_recent();
        assert!(c.recent_files.is_empty());
        c.push_recent("e.pdf");
        assert!(c.recent_files.is_empty());
        c.max_recent_files = 5000; // hand-edited
        for i in 0..200 {
            c.push_recent(&format!("f{i}.pdf"));
        }
        assert_eq!(c.recent_files.len(), MAX_RECENT_FILES_LIMIT);
    }

    #[test]
    fn the_number_of_remembered_views_is_kept_in_range() {
        let c = Config::parse("{}").unwrap();
        assert_eq!(c.view_history_limit(), 20);
        let c = Config::parse(r#"{ "view_history_max": 0 }"#).unwrap();
        assert_eq!(c.view_history_limit(), 1);
        let c = Config::parse(r#"{ "view_history_max": 99999 }"#).unwrap();
        assert_eq!(c.view_history_limit(), 100);
    }

    #[test]
    fn new_settings_have_defaults_in_an_old_file() {
        let c = Config::parse(r#"{ "theme": "dark" }"#).unwrap();
        assert_eq!(c.stamp_angle, 0.0);
        assert_eq!(
            Config::parse(r#"{ "stamp_angle": 45 }"#)
                .unwrap()
                .stamp_angle,
            45.0
        );
        assert!(c.restore_session && c.single_instance && c.recent_files.is_empty());
        assert!(c.recovery);
    }

    /// A file from before the two-page modes (#112) keeps its single / continuous choice.
    #[test]
    fn old_view_setting_keeps_its_meaning() {
        let c = Config::parse(r#"{ "view_continuous": false }"#).unwrap();
        assert!(!c.view_continuous && !c.view_two_pages && !c.two_page_cover);
        let c = Config::parse("{}").unwrap();
        assert!(c.view_continuous && !c.view_two_pages);
        // The presentation timer (#116) is off in a file from before it.
        assert_eq!(c.presentation_advance_secs, 0);
        let c = Config::parse(r#"{ "presentation_advance_secs": 7 }"#).unwrap();
        assert_eq!(c.presentation_advance_secs, 7);
    }

    #[test]
    fn broken_file_is_rejected() {
        assert!(Config::parse("not json").is_none());
    }
}
