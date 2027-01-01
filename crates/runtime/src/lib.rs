//! The thread that owns device access, and live game key handling.

// A dependency does not inherit cfg(test) from its callers.
#[cfg(test)]
const _: () = assert!(unsynapsed_engine::TEST_SUPPORT);

#[cfg(windows)]
use unsynapsed_base::controls;
use unsynapsed_base::{activity, foreground, keycodes, programs, wake};
#[cfg(target_os = "macos")]
use unsynapsed_engine::mac;
#[cfg(test)]
use unsynapsed_engine::simulation;
use unsynapsed_engine::{
    bindings, brightness, catalog, chroma, device, game_keys, games, input_mode, lighting, link,
    live_effects, meter, model, pairing, panels, product, routes, studio, wheel,
};

pub mod game_input;
pub mod worker;
