//! One explicitly granted, existing room connection. A shortcut never
//! acquires a light. It may update an eligible saved scene or the software
//! level on an active stream, without changing the lamp's own brightness.
use super::*;
use std::sync::Weak;
use std::sync::atomic::AtomicU64;
use unsynapsed_engine::{
    brightness::{Memory, Scope, Turns},
    hotkeys::TRIGGER_LIFETIME,
};

pub(super) const CHANGED: &str = "The lighting target changed.";

pub(super) fn generation() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub struct Instance(u64);
impl Instance {
    pub(super) fn fresh() -> Self {
        Self(generation())
    }
}

/// Held by one approved binding. Replacing or removing that binding also
/// cancels queued requests, without stopping the current manual override.
#[derive(Default)]
pub struct ShortcutPermit(Arc<()>);

pub struct Shortcut {
    light: Light,
    strip: Option<u8>,
    change: Change,
    permits: Vec<Weak<()>>,
}
pub(super) enum Change {
    Play(Show),
    Dim(Track, Turns),
}
impl Control {
    /// Nonpersistent identity of this particular override, even after
    /// another controller opens the same light on the same network adapter.
    pub fn instance(&self) -> Instance {
        self.instance
    }
    pub fn ticket_at(&self, instance: Instance, at: Instant) -> Option<u64> {
        if self.instance == instance && self.ready_since <= at && at.elapsed() < TRIGGER_LIFETIME {
            self.stream_ticket()
        } else {
            None
        }
    }
    pub fn shortcut_play(&mut self, ticket: u64, show: &Show, permit: &ShortcutPermit) -> bool {
        if !show.shortcut() || self.stream_ticket() != Some(ticket) {
            return false;
        }
        self.change(Change::Play(show.clone()), &[permit])
    }
    pub fn shortcut_brightness(
        &mut self,
        ticket: u64,
        turns: Turns,
        permits: &[&ShortcutPermit],
    ) -> bool {
        if permits.is_empty() || turns.is_empty() || self.stream_ticket() != Some(ticket) {
            return false;
        }
        let Some(playing) = &self.playing else {
            return false;
        };
        self.change(Change::Dim(playing.clone(), turns), permits)
    }
    fn change(&mut self, change: Change, permits: &[&ShortcutPermit]) -> bool {
        self.send(Action::Shortcut(Box::new(Shortcut {
            light: self.light,
            strip: self.controls.as_ref().and_then(|c| c.strip),
            change,
            permits: permits.iter().map(|p| Arc::downgrade(&p.0)).collect(),
        })))
    }
}

impl Shortcut {
    fn approved(&self) -> bool {
        self.permits.iter().all(|p| p.strong_count() != 0)
    }
    #[cfg(feature = "test-support")]
    pub fn queued_show(&self) -> Option<&Show> {
        if let Change::Play(show) = &self.change
            && self.approved()
        {
            Some(show)
        } else {
            None
        }
    }
    pub(super) fn preflight(self, out: &mut Output) -> Result<Option<(Change, Option<u8>)>> {
        if !self.approved() {
            return Ok(None);
        }
        ensure!(
            self.light == out.light && out.channel.owner.is_some() && !out.link.enabled(),
            CHANGED
        );
        let state = out.channel.checked_mode(out.light.pid)?;
        ensure!(
            state.power && state.kind != 0 && out.channel.brightness(false)? > 0,
            CHANGED
        );
        let length = if out.light.pid == room_lights::STRIP {
            Some(out.channel.strip_length()?)
        } else {
            None
        };
        ensure!(
            length == self.strip,
            "Strip length changed. Check the layout and start the effect again."
        );
        ensure!(out.lease.active() && !out.link.enabled(), CHANGED);
        // The user may have edited any one of the bindings while the
        // lamp was replying. Never hold a strong permit during these reads.
        Ok(self.approved().then_some((self.change, length)))
    }
}

pub(super) fn adjust(
    pid: u16,
    memory: &mut Memory,
    turns: &Turns,
    before: &Track,
    show: &mut Show,
) -> Result<()> {
    ensure!(
        show.track()
            .is_some_and(|current| current.same(before) && current.level() == before.level()),
        CHANGED
    );
    // Each player owns one stream and discards this memory on replacement.
    memory.program(
        Scope {
            pid,
            slot: None,
            turns,
            origin: Default::default(),
        },
        0,
        0,
        before.level(),
        |value| {
            show.set_level(value);
            Ok(())
        },
    )?;
    Ok(())
}

#[cfg(test)]
mod tests;
