//! A single, user-requested view of applications attached to a running
//! playback source or virtual endpoint. Report only display names, never paths or titles.
use super::{Shared, outputs};
use crate::catalog::levels::Flow;
use anyhow::{Context, Result, ensure};
use std::sync::{
    Arc, Weak,
    atomic::{AtomicBool, Ordering},
};

/// Read-only and short-lived. Only a running playback monitor can issue
/// a check. Stop invalidates outstanding requests even before cleanup.
pub struct Query {
    source: outputs::Key,
    open: Weak<AtomicBool>,
    stop: Weak<AtomicBool>,
}

impl Query {
    pub(super) fn playback(bus: &Shared, source: outputs::Key) -> Option<Self> {
        (bus.opened.load(Ordering::Acquire) && !bus.stopped()).then(|| Self {
            source,
            open: Arc::downgrade(&bus.opened),
            stop: Arc::downgrade(&bus.stop),
        })
    }
    fn active(&self) -> bool {
        self.open
            .upgrade()
            .is_some_and(|v| v.load(Ordering::Acquire))
            && self
                .stop
                .upgrade()
                .is_some_and(|v| !v.load(Ordering::Acquire))
    }
    pub fn inspect(self) -> Result<Vec<String>> {
        ensure!(self.active(), "Playback stopped");
        if crate::TEST_SUPPORT {
            return Ok(vec![]);
        }
        #[cfg(any(windows, target_os = "macos"))]
        let found = {
            let devices = super::backend::endpoints(Flow::Playback)?;
            let mut matching = devices
                .1
                .iter()
                .filter(|(id, ..)| outputs::key(id) == self.source);
            let (id, ..) = matching
                .next()
                .filter(|_| matching.next().is_none())
                .context("Audio devices changed")?;
            ensure!(self.active(), "Playback stopped");
            #[cfg(windows)]
            let found = super::system::apps::clients(id, Flow::Playback)?;
            #[cfg(target_os = "macos")]
            let found = super::backend::clients(id, Flow::Playback)?;
            found
        };
        #[cfg(target_os = "linux")]
        let found = super::pulse::playback_clients(self.source)?;
        self.active()
            .then(|| names(found))
            .context("Playback stopped")
    }
}

#[cfg(target_os = "linux")]
pub(super) fn node_name(mic: bool) -> String {
    let kind = if mic { "input" } else { "output" };
    format!("unsynapsed.{kind}.{}", std::process::id())
}

fn names(mut names: Vec<String>) -> Vec<String> {
    names.retain(|name| {
        !name.is_empty()
            && name.trim() == name
            && name.chars().count() <= 96
            && !name.chars().any(|ch| {
                ch.is_control() || matches!(ch, '/' | '\\' | ':' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            })
    });
    names.sort();
    names.dedup();
    names.truncate(16);
    names
}

/// The snapshot is informational. Missing permissions, shared sessions
/// and indirect routes may hide clients. It cannot authorize a stream.
pub fn snapshot(
    flow: Flow,
    #[cfg(any(windows, target_os = "macos"))] cable: &super::cable::Cable,
) -> Result<Vec<String>> {
    if crate::TEST_SUPPORT {
        return Ok(vec![]);
    }
    #[cfg(any(windows, target_os = "macos"))]
    let id = cable.verified_target(flow)?;
    #[cfg(windows)]
    let found = super::system::apps::clients(id, flow)?;
    #[cfg(target_os = "macos")]
    let found = super::backend::clients(id, flow)?;
    #[cfg(target_os = "linux")]
    let found = super::backend::clients(&node_name(flow == Flow::Capture), flow)?;
    Ok(names(found))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playback_check_is_bound_to_the_live_session() {
        let bus = Shared::new(super::super::Mix::default());
        let source = [9; 32];
        assert!(Query::playback(&bus, source).is_none());
        bus.opened.store(true, Ordering::Release);
        let check = Query::playback(&bus, source).unwrap();
        assert_eq!(check.source, source);
        assert!(check.active());
        bus.stop.store(true, Ordering::Release);
        assert!(check.inspect().is_err());
        assert!(Query::playback(&bus, source).is_none());

        let bus = Shared::new(super::super::Mix::default());
        bus.opened.store(true, Ordering::Release);
        let check = Query::playback(&bus, source).unwrap();
        drop(bus);
        assert!(check.inspect().is_err());
    }

    #[test]
    fn route_check_never_publishes_paths_hidden_text_or_an_unbounded_list() {
        let raw = [
            "call.exe",
            "a/b",
            "",
            r"C:\Users\name\file.exe",
            "call.exe",
            "a\n",
            "ab\u{202e}cd",
            "com.chat.app",
        ];
        assert_eq!(
            names(raw.map(String::from).into()),
            ["call.exe", "com.chat.app"]
        );
        assert_eq!(
            names((0..200).map(|n| format!("app-{n}")).collect()).len(),
            16
        );
    }
}
