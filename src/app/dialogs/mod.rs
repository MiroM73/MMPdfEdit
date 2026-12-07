//! One file per window (`impl App`).

mod about;
mod assoc;
mod find_results;
mod preferences;
mod print;

pub(in crate::app) use preferences::PrefCategory;
mod update;
pub(in crate::app) use update::UpdateState;
