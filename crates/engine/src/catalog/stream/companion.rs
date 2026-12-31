//! Optional Windows handoff. A single action talks to the installed
//! Loupedeck service on loopback. Application following always belongs to
//! that service. Never launch it, poll it, or serialize its profile list.
use super::{ACTIVITY, known};
use crate::catalog::units::Unit;
use std::{
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};
mod protocol;
#[cfg(test)]
mod tests;
mod windows;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    Missing,
    NotRunning,
    Service,
    Controller,
    Busy,
    Unreadable,
    Changed,
    Unconfirmed,
}
impl Problem {
    pub fn message(self) -> &'static str {
        match self {
            Self::Missing => "Loupedeck was not found in Program Files.",
            Self::NotRunning => "Open Loupedeck first, then check again.",
            Self::Service => "Could not verify a local Loupedeck connection.",
            Self::Controller => "Connect one Stream Controller of this model and refresh.",
            Self::Busy => "The Stream Controller is busy. Try again.",
            Self::Unreadable => "Could not verify the Loupedeck profile list.",
            Self::Changed => "The controller or its profiles changed. Refresh Loupedeck profiles.",
            Self::Unconfirmed => "Profile change unconfirmed. Check Loupedeck before trying again.",
        }
    }
}
type Result<T> = std::result::Result<T, Problem>;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Endpoint {
    process: u32,
    started: u64,
    port: u16,
}
#[derive(Clone)]
pub struct Review {
    unit: Unit,
    endpoint: Endpoint,
    profiles: protocol::Profiles,
    at: Instant,
}
impl Review {
    pub fn labels(&self) -> &[String] {
        &self.profiles.labels
    }
    pub fn active(&self) -> usize {
        self.profiles.current
    }
    pub fn dynamic(&self) -> bool {
        self.profiles.dynamic
    }
    pub fn expired(&self) -> bool {
        self.at.elapsed() >= Duration::from_secs(60)
    }
}

/// No arbitrary port, URL, profile name or command can come from a saved
/// setting or a user-entered string. The chooser returns a reviewed index.
pub fn request(
    unit: Unit,
    selection: Option<(&Review, usize)>,
    canceled: &AtomicBool,
) -> Result<Review> {
    if crate::TEST_SUPPORT || !known(unit.pid) || unit.bluetooth {
        return Err(Problem::Controller);
    }
    let _exclusive = ACTIVITY.try_lock().map_err(|_| Problem::Busy)?;
    let mut client = windows::Client::connect(unit, canceled)?;
    protocol::run(&mut client, unit, selection)
}
