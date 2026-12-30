//! Optional, local game cues for the existing USB seat previews. No raw
//! samples, duration commands, controller rumble, or gain writes.
mod library;
mod scheduler;
#[cfg(test)]
mod tests;
use super::{Client, Feed, State};
use crate::catalog::{freyja::Zone, units::Unit};
use anyhow::{Result, ensure};
pub use library::{
    Cue, Library, MAX_CUES, MAX_GAIN, MAX_GAP_MS, MAX_PULSES, MIN_GAP_MS, valid_cues,
};
use scheduler::Playing;
use std::{
    collections::BTreeSet,
    sync::Weak,
    time::{Duration, Instant},
};

const SESSION_LIMIT: Duration = Duration::from_secs(15 * 60);
const FOCUS_FRESH: Duration = Duration::from_millis(3500);

impl Client {
    pub(super) fn haptic_focus_expired(&self, now: Instant) -> bool {
        self.focus_reported
            && self
                .last_focus
                .is_none_or(|last| now.saturating_duration_since(last) >= FOCUS_FRESH)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Activity {
    Ready,
    Playing,
    Sent,
    Stopped,
    Focus,
    Priority,
    Duplicate,
    Late,
    TooFast,
    Muted,
    AboveLimit,
}

pub struct Status {
    pub activity: Activity,
    pub title: String,
    pub event: String,
    pub remaining: Duration,
}

// At most one seat per listener. Only the desktop holds the strong
// reference. UI cancellation also invalidates pending worker requests.
pub(super) struct Grant {
    id: u64,
    permit: Weak<()>,
    issued: Instant,
    unit: Unit,
    owners: BTreeSet<u64>,
    allow_unknown_focus: bool,
    cues: Vec<Cue>,
    counter: u64,
    playing: Option<Playing>,
    last: Option<usize>,
    activity: Activity,
}

/// Sole worker-side connection. Dropping an old worker cannot cancel a
/// newer grant, even if the same seat returned at the same USB port.
pub(crate) struct Connection {
    id: u64,
    feed: Feed,
    pub(crate) unit: Unit,
}

#[derive(Clone, Copy)]
pub(crate) struct Pulse {
    sequence: u64,
    index: usize,
    pub(crate) zone: Zone,
    pub(crate) max_level: u8,
    pub(crate) max_region: u8,
}

pub(crate) enum Work {
    Closed,
    Waiting,
    Pulse(Pulse),
}

impl Grant {
    fn valid(&self, now: Instant) -> bool {
        self.permit.strong_count() != 0
            && now.saturating_duration_since(self.issued) < SESSION_LIMIT
    }
}

impl Feed {
    pub(crate) fn enroll(
        &self,
        library: &Library,
        owners: BTreeSet<u64>,
        allow_unknown_focus: bool,
        permit: Weak<()>,
    ) -> Result<Connection> {
        let mut state = self.state();
        let now = Instant::now();
        let unit = library.unit();
        ensure!(
            state.listening && permit.strong_count() != 0,
            "Haptic request cancelled."
        );
        ensure!(
            !state.haptics.as_ref().is_some_and(|grant| grant.valid(now)),
            "Stop game haptics on the other seat first."
        );
        ensure!(
            !owners.is_empty()
                && owners.iter().all(|owner| {
                    state.clients.get(owner).is_some_and(|client| {
                        client.game
                            && client.haptic_source
                            && !state.rules.get(&client.title).is_some_and(|p| p.paused)
                            && library
                                .cues()
                                .iter()
                                .any(|cue| cue.title == client.title && !cue.zones.is_empty())
                    })
                }),
            "Select a connected game with a saved haptic pattern."
        );
        state.next += 1;
        let id = state.next;
        state.haptics = Some(Grant {
            id,
            permit,
            issued: now,
            unit,
            owners,
            allow_unknown_focus,
            cues: library.cues().to_vec(),
            counter: 0,
            playing: None,
            last: None,
            activity: Activity::Ready,
        });
        Ok(Connection {
            id,
            feed: self.clone(),
            unit,
        })
    }

    pub fn haptic_status(&self, unit: Unit) -> Option<Status> {
        let state = self.state();
        let grant = state.haptics.as_ref()?;
        let now = Instant::now();
        if unit != grant.unit || !state.listening || !grant.valid(now) {
            return None;
        }
        let cue = grant.last.map(|i| &grant.cues[i]);
        Some(Status {
            activity: grant.activity,
            title: cue.map_or_else(String::new, |cue| cue.title.clone()),
            event: cue.map_or_else(String::new, |cue| cue.event.clone()),
            remaining: SESSION_LIMIT.saturating_sub(now.saturating_duration_since(grant.issued)),
        })
    }
}

impl State {
    pub(super) fn remove_haptic_client(&mut self, id: u64) {
        self.cancel_haptics(id);
        if let Some(grant) = &mut self.haptics {
            grant.owners.remove(&id);
            if grant.owners.is_empty() {
                self.haptics = None;
            }
        }
    }

    pub(super) fn revoke_paused_haptics(&mut self) {
        if self.haptics.is_some() {
            let paused: Vec<_> = self
                .clients
                .iter()
                .filter(|(_, client)| self.rules.get(&client.title).is_some_and(|p| p.paused))
                .map(|(&id, _)| id)
                .collect();
            for id in paused {
                self.remove_haptic_client(id);
            }
        }
    }

    pub(super) fn cancel_haptics(&mut self, owner: u64) {
        if let Some(grant) = &mut self.haptics {
            grant.stop(owner);
        }
    }

    pub(super) fn haptic_event(&mut self, owner: u64, text: &str, now: Instant) -> bool {
        let Some(grant) = &mut self.haptics else {
            return false;
        };
        if !self.listening || !grant.valid(now) || !grant.owners.contains(&owner) {
            return false;
        }
        grant.event(owner, text, now, &self.clients)
    }
}

impl Connection {
    pub(crate) fn next(&self, clock: impl FnOnce() -> Instant) -> Work {
        let mut state = self.feed.state();
        let now = clock();
        let State {
            listening,
            haptics,
            clients,
            ..
        } = &mut *state;
        let Some(grant) = haptics else {
            return Work::Closed;
        };
        if !*listening || grant.id != self.id || !grant.valid(now) {
            return Work::Closed;
        }
        grant.next(now, clients)
    }

    // Check scope and time after entering the feed. Both the USB reads
    // and waiting for the lock can outlast the pulse or focus report.
    // Never do I/O with the feed locked.
    pub(crate) fn commit(
        &self,
        step: Pulse,
        activity: Activity,
        clock: impl FnOnce() -> Instant,
    ) -> bool {
        let mut state = self.feed.state();
        let now = clock();
        let State {
            listening,
            haptics,
            clients,
            ..
        } = &mut *state;
        let Some(grant) = haptics else {
            return false;
        };
        if !*listening || grant.id != self.id || !grant.valid(now) {
            return false;
        }
        grant.commit(step, activity, now, clients)
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        let mut state = self.feed.state();
        if state
            .haptics
            .as_ref()
            .is_some_and(|grant| grant.id == self.id)
        {
            state.haptics = None;
        }
    }
}
