//! Operating system services that know nothing about devices.

pub mod activity;
pub mod controls;
pub mod daytime;
pub mod foreground;
pub mod keycodes;
pub mod launcher;
#[cfg(target_os = "linux")]
pub mod local;
pub mod meter;
pub mod pointer;
pub mod power_events;
pub mod programs;
pub mod storage;
pub mod wake;
