//! One file per window (`impl App`).

mod about;
mod assoc;
mod bookmarks_gen;
mod bookmarks_import;
mod docprops;
mod enhance;
mod export;
mod find_results;
mod insert;
mod link_props;
mod number_pages;
mod ocr;
mod preferences;
mod print;
mod recovery;
mod replace;
mod scan;
mod security;
mod unsaved;

pub(in crate::app) use bookmarks_gen::GenDialog;
pub(in crate::app) use bookmarks_import::ImportDialog;
pub(in crate::app) use enhance::{ENHANCE_REVISION, EnhanceDialog};
pub(in crate::app) use export::{EXPORT_REVISION, ExportDialog};
pub(in crate::app) use insert::InsertDialog;
pub(in crate::app) use link_props::LinkDialog;
pub(in crate::app) use number_pages::NumberDialog;
pub(in crate::app) use ocr::{OCR_REVISION, OcrDialog};
pub(in crate::app) use preferences::PrefCategory;
pub(in crate::app) use replace::ReplaceDialog;
pub(in crate::app) use scan::ScanDialog;
pub(in crate::app) use security::SecurityDialog;
mod update;
pub(in crate::app) use update::UpdateState;
