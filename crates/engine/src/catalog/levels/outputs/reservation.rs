//! Prevent a local playback switch from sending system audio into an app
//! mic cable. Only the in-use output key is held, with no lock over OS I/O.
use super::{Flow, Key};
use anyhow::{Result, ensure};
use std::{collections::BTreeMap, sync::Mutex};

pub(super) const BUSY: &str = "Stop app mic before switching playback to its cable.";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Use {
    AppMic,
    Switch,
}

static ACTIVE: Mutex<BTreeMap<Key, Use>> = Mutex::new(BTreeMap::new());

pub(in crate::catalog::levels) struct Hold(Key);

impl Drop for Hold {
    fn drop(&mut self) {
        ACTIVE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.0);
    }
}

fn take(key: Key, usage: Use) -> Result<Hold> {
    let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
    ensure!(active.get(&key) != Some(&Use::AppMic), BUSY);
    ensure!(
        !active.contains_key(&key),
        "Another device operation is in progress. Try again after it finishes."
    );
    active.insert(key, usage);
    Ok(Hold(key))
}

pub(in crate::catalog::levels) fn capture(key: Key) -> Result<Hold> {
    take(key, Use::AppMic)
}

pub(super) fn switch(flow: Flow, key: Key) -> Result<Option<Hold>> {
    (flow == Flow::Playback)
        .then(|| take(key, Use::Switch))
        .transpose()
}

pub(super) fn app_mic(key: Key) -> bool {
    ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).get(&key) == Some(&Use::AppMic)
}

#[cfg(test)]
mod tests {
    use super::super::{Action, describe, key};
    use super::*;

    #[test]
    fn a_mic_and_a_playback_switch_cannot_claim_the_same_output_in_either_order() -> Result<()> {
        let output = key("stand-call-cable");
        let mic = capture(output)?;
        assert!(switch(Flow::Playback, output).is_err());
        assert!(switch(Flow::Capture, output)?.is_none());
        assert!(switch(Flow::Playback, key("stand-speaker"))?.is_some());
        drop(mic);
        let changing = switch(Flow::Playback, output)?;
        assert!(capture(output).is_err());
        drop(changing);
        let _mic = capture(output)?;
        Ok(())
    }

    #[test]
    fn cycling_skips_only_an_active_call_cable_and_never_selects_the_current_device() -> Result<()>
    {
        let mut list = describe(&(
            "speaker".into(),
            ["speaker", "pod-call-cable", "headset"]
                .map(|name| (name.to_string(), name.to_string(), None))
                .to_vec(),
        ))?;
        assert_eq!(list.target_label(Action::CycleDown), Some("pod-call-cable"));
        let mic = capture(key("pod-call-cable"))?;
        assert_eq!(list.target_label(Action::CycleDown), Some("headset"));
        list.active = key("headset");
        assert_eq!(list.target_label(Action::CycleUp), Some("speaker"));
        list.active = key("speaker");
        list.available.truncate(2);
        assert_eq!(list.target_label(Action::CycleDown), None);
        drop(mic);
        assert_eq!(list.target_label(Action::CycleDown), Some("pod-call-cable"));
        Ok(())
    }
}
