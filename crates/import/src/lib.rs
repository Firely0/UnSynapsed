//! Synapse databases, exported macros and portable profile files.

#[cfg(not(windows))]
use unsynapsed_base::pointer;
use unsynapsed_engine::{bindings, catalog, equalizer, game_keys, model, panels, product, wheel};

mod local;
pub mod profile_file;
pub mod synapse;
