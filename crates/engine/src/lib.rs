//! Device protocols, profiles, lighting and the simulator used by tests.
//! Nothing here depends on the interface, the importer or the device worker.

use unsynapsed_base::{
    activity, controls, daytime, foreground, keycodes, launcher, pointer, programs, storage, wake,
};

/// True when tests hold the engine back from this computer's hardware.
pub const TEST_SUPPORT: bool = cfg!(any(test, feature = "test-support"));

pub mod bindings;
pub mod brightness;
pub mod catalog;
pub mod chroma;
#[cfg(target_os = "linux")]
mod dbus;
pub mod desktop;
pub mod device;
pub mod equalizer;
pub mod game_keys;
pub mod games;
pub mod hotkeys;
pub mod input_mode;
pub mod lighting;
pub mod link;
pub mod live_effects;
#[cfg(target_os = "macos")]
pub mod mac;
pub mod matching;
pub mod meter;
pub mod model;
pub mod pairing;
pub mod panels;
#[cfg(any(windows, target_os = "macos"))]
pub mod power_events;
pub mod product;
pub mod routes;
#[cfg(target_os = "linux")]
mod screencast;
#[cfg(any(test, feature = "test-support"))]
pub mod simulation;
pub mod studio;
pub mod thumbnail;
pub mod tracking;
#[cfg(target_os = "linux")]
mod wayland;
pub mod wheel;
