//! One file per window (`impl App`).

mod about;
mod assoc;
mod find_results;
mod insert;
mod preferences;
mod print;
mod recovery;
mod unsaved;

pub(in crate::app) use insert::InsertDialog;
pub(in crate::app) use preferences::PrefCategory;
mod update;
pub(in crate::app) use update::UpdateState;
