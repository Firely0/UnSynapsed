//! Prevent a local playback switch from sending system audio into an app
//! mic cable. Only the in-use output key is held, with no lock over OS I/O.
use super::{Flow, Key};
use anyhow::{Result, ensure};
use std::sync::Mutex;

pub(in crate::catalog::levels) const BUSY: &str =
    "Stop app mic before switching playback to its cable.";

/// This operation was rejected before any system setting was changed.
#[derive(Debug)]
pub struct OutputReserved;

impl std::fmt::Display for OutputReserved {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(BUSY)
    }
}
impl std::error::Error for OutputReserved {}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Use {
    AppMic,
    Switch,
    #[cfg(windows)]
    AppOutput,
}

// A per-app preference and a system switch can target the same speaker.
// Hold one entry per operation until the last setter releases the endpoint.
static ACTIVE: Mutex<Vec<(Key, Use)>> = Mutex::new(Vec::new());

pub(in crate::catalog::levels) struct Hold((Key, Use));

impl Drop for Hold {
    fn drop(&mut self) {
        let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(i) = active.iter().position(|entry| *entry == self.0) {
            active.swap_remove(i);
        }
    }
}

fn take(key: Key, usage: Use) -> Result<Hold> {
    let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
    ensure!(!active.contains(&(key, Use::AppMic)), OutputReserved);
    ensure!(
        match usage {
            Use::AppMic => !active.iter().any(|(target, _)| *target == key),
            Use::Switch => !active.contains(&(key, Use::Switch)),
            #[cfg(windows)]
            Use::AppOutput => true,
        },
        "Another device operation is in progress. Try again after it finishes."
    );
    active.push((key, usage));
    Ok(Hold((key, usage)))
}

pub(in crate::catalog::levels) fn capture(key: Key) -> Result<Hold> {
    take(key, Use::AppMic)
}

pub(super) fn switch(flow: Flow, key: Key) -> Result<Option<Hold>> {
    (flow == Flow::Playback)
        .then(|| take(key, Use::Switch))
        .transpose()
}

#[cfg(windows)]
pub(in crate::catalog::levels) fn app_output(key: Key) -> Result<Hold> {
    take(key, Use::AppOutput)
}

pub(in crate::catalog::levels) fn app_mic(key: Key) -> bool {
    ACTIVE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains(&(key, Use::AppMic))
}

#[cfg(test)]
mod tests {
    use super::super::{Action, describe, key};
    use super::*;

    #[cfg(windows)]
    #[test]
    fn app_assignments_only_exclude_capture_until_the_last_write_finishes() -> Result<()> {
        let cable = key("app-policy-call-cable");
        let first = app_output(cable)?;
        let second = app_output(cable)?;
        let system = switch(Flow::Playback, cable)?;
        assert!(switch(Flow::Playback, cable).is_err());
        assert!(capture(cable).is_err());
        drop(first);
        drop(system);
        assert!(capture(cable).is_err());
        drop(second);
        let _mic = capture(cable)?;
        assert!(app_output(cable).is_err());
        let _other = app_output(key("app-policy-speaker"))?;
        Ok(())
    }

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
