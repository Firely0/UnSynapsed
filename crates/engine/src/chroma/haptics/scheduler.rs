//! One bounded sequence, never a backlog of delayed effects.
use super::{Activity, Grant, Pulse, Work};
use crate::chroma::Client;
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

const FOCUS_FRESH: Duration = Duration::from_millis(3500);
const STEP_WINDOW: Duration = Duration::from_millis(250);
const CUE_LIMIT: Duration = Duration::from_secs(6);

#[derive(Clone, Copy)]
pub(super) struct Playing {
    sequence: u64,
    owner: u64,
    cue: usize,
    index: usize,
    start: Instant,
    due: Instant,
}

impl Grant {
    fn focused(&self, client: &Client, now: Instant) -> bool {
        if !client.focus_reported {
            self.allow_unknown_focus
        } else {
            client.foreground
                && client
                    .last_focus
                    .is_some_and(|last| now.saturating_duration_since(last) < FOCUS_FRESH)
        }
    }

    pub(super) fn stop(&mut self, owner: u64) {
        if let Some(active) = self.playing
            && active.owner == owner
        {
            self.playing = None;
            self.last = Some(active.cue);
            self.activity = Activity::Stopped;
        }
    }

    fn expire(&mut self, now: Instant, clients: &BTreeMap<u64, Client>) {
        let Some(active) = self.playing else {
            return;
        };
        let reason = if !clients
            .get(&active.owner)
            .is_some_and(|client| self.focused(client, now))
        {
            Activity::Focus
        } else if now.saturating_duration_since(active.due) > STEP_WINDOW
            || now.saturating_duration_since(active.start) >= CUE_LIMIT
        {
            Activity::Late
        } else {
            return;
        };
        self.activity = reason;
        self.last = Some(active.cue);
        self.playing = None;
    }

    pub(super) fn event(
        &mut self,
        owner: u64,
        text: &str,
        now: Instant,
        clients: &BTreeMap<u64, Client>,
    ) -> bool {
        if text.is_empty() {
            self.stop(owner);
            return true;
        }
        let Some(client) = clients.get(&owner) else {
            return false;
        };
        // Exact event text only. No inherited lighting aliases, fallbacks,
        // key lists, channel normalization or sound-driven triggers.
        let Some(index) = self
            .cues
            .iter()
            .position(|cue| cue.title == client.title && cue.event == text)
        else {
            return false;
        };
        if self.cues[index].zones.is_empty() {
            self.stop(owner);
            return true;
        }
        self.expire(now, clients);
        self.last = Some(index);
        if !self.focused(client, now) {
            self.activity = Activity::Focus;
            return true;
        }
        if let Some(active) = self.playing {
            if owner == active.owner && index == active.cue {
                self.activity = Activity::Duplicate;
                return true;
            }
            let priority = self.cues[index].priority;
            let previous = self.cues[active.cue].priority;
            // A tie keeps the current game's turn. A fresh event from
            // that same registration may replace its own pattern.
            if priority < previous || (owner != active.owner && priority == previous) {
                self.activity = Activity::Priority;
                return true;
            }
        }
        self.counter = self.counter.wrapping_add(1);
        self.activity = Activity::Playing;
        self.playing = Some(Playing {
            owner,
            sequence: self.counter,
            cue: index,
            index: 0,
            start: now,
            due: now,
        });
        true
    }

    pub(super) fn next(&mut self, now: Instant, clients: &BTreeMap<u64, Client>) -> Work {
        self.expire(now, clients);
        let Some(active) = self.playing.filter(|p| p.due <= now) else {
            return Work::Waiting;
        };
        let cue = &self.cues[active.cue];
        Work::Pulse(Pulse {
            index: active.index,
            sequence: active.sequence,
            zone: cue.zones[active.index],
            max_level: cue.max_level,
            max_region: cue.max_region,
        })
    }

    pub(super) fn commit(
        &mut self,
        pulse: Pulse,
        result: Activity,
        now: Instant,
        clients: &BTreeMap<u64, Client>,
    ) -> bool {
        self.expire(now, clients);
        let Some(active) = self.playing.as_mut() else {
            return false;
        };
        if pulse.sequence != active.sequence || pulse.index != active.index || now < active.due {
            return false;
        }
        self.last = Some(active.cue);
        self.activity = result;
        let cue = &self.cues[active.cue];
        active.index += 1;
        if result != Activity::Sent || active.index >= cue.zones.len() {
            self.playing = None;
        } else {
            active.due = now + Duration::from_millis(cue.gap_ms.into());
        }
        result == Activity::Sent
    }
}
