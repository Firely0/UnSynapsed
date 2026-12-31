//! Audio-device shortcuts. Resolve active render endpoints at the time
//! of a press. Names are for display only, and raw OS IDs stay in memory.
use super::{Flow, backend};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
pub mod automatic;
#[cfg(any(windows, test))]
mod hs80;
pub mod pages;
#[cfg(any(windows, target_os = "macos"))]
pub(super) mod reservation;
pub mod routing;
pub type Key = [u8; 32];
pub const ROUTE: &str = "Sound\u{1f}Toggle PC Audio Devices\u{1f}Pair";

pub fn supported(pid: u16) -> bool {
    matches!(pid, 0x532 | 0x54a | 0x55a | 0x55c | 0x55e | 0x5a3)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Pair {
    pub pid: u16,
    pub first: Key,
    pub second: Key,
}
impl Pair {
    pub fn valid(self) -> bool {
        supported(self.pid) && Action::Toggle(self.first, self.second).valid()
    }
    pub fn active(self, list: &List) -> bool {
        self.valid()
            && list
                .available
                .iter()
                .any(|o| o.key == self.first && o.pid == Some(self.pid))
            && list
                .available
                .iter()
                .any(|o| o.key == self.second && o.pid != Some(self.pid))
    }
}

pub(in crate::catalog) fn key(id: &str) -> Key {
    let hash = ring::digest::digest(&ring::digest::SHA256, id.as_bytes());
    hash.as_ref().try_into().expect("SHA256 result length")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    CycleUp,
    CycleDown,
    Toggle(Key, Key),
    Speaker(Pair),
}
impl Action {
    pub fn label(self) -> &'static str {
        match self {
            Self::CycleUp => "Cycle up playback devices",
            Self::CycleDown => "Cycle down playback devices",
            Self::Toggle(..) | Self::Speaker(_) => "Toggle playback devices",
        }
    }
    pub fn valid(self) -> bool {
        match self {
            Self::Speaker(p) => p.valid(),
            Self::Toggle(a, b) => a != b && a != [0; 32] && b != [0; 32],
            _ => true,
        }
    }
}

#[derive(Clone)]
pub struct Output {
    pub key: Key,
    pub pid: Option<u16>,
    pub label: String,
    pub blade: Option<(u16, super::surround::blade::Port)>,
}
pub struct List {
    pub available: Vec<Output>,
    pub active: Key,
}
impl List {
    pub fn label(&self, k: Key) -> &str {
        self.label_or(k, "Unavailable")
    }
    pub fn label_or<'a>(&'a self, k: Key, fallback: &'a str) -> &'a str {
        self.available
            .iter()
            .find(|o| o.key == k)
            .map_or(fallback, |o| &o.label)
    }
    /// Preview the same choice a press would make in this snapshot.
    /// The worker always resolves a fresh list before switching.
    pub fn target_label(&self, action: Action) -> Option<&str> {
        Some(&self.available.get(self.target(action).ok()?)?.label)
    }
    fn target(&self, action: Action) -> Result<usize> {
        let outputs = &self.available;
        ensure!(outputs.len() > 1, "Connect another playback device.");
        ensure!(action.valid(), "Choose two different playback devices.");
        let find = |k| {
            outputs
                .iter()
                .position(|o| o.key == k)
                .context("Reconnect the selected playback devices.")
        };
        let current = find(self.active)?;
        let count = outputs.len();
        // In the desktop picker, Cycle up moves toward the preceding row.
        Ok(match action {
            Action::CycleUp | Action::CycleDown => {
                let step = if action == Action::CycleUp {
                    count - 1
                } else {
                    1
                };
                #[cfg(any(windows, target_os = "macos"))]
                {
                    (1..count)
                        .map(|i| (current + step * i) % count)
                        .find(|&i| !reservation::app_mic(outputs[i].key))
                        .context(reservation::BUSY)?
                }
                #[cfg(target_os = "linux")]
                {
                    (current + step) % count
                }
            }
            Action::Speaker(pair) => {
                ensure!(
                    pair.active(self),
                    "Reconnect the original USB speaker and the chosen playback device."
                );
                self.target(Action::Toggle(pair.first, pair.second))?
            }
            Action::Toggle(a, b) => {
                let (first, second) = (find(a)?, find(b)?);
                if current == first { second } else { first }
            }
        })
    }
}

type Render = (String, String, Option<u16>);
pub type Endpoints = (String, Vec<Render>);

#[cfg(not(windows))]
pub(super) type UnverifiedEndpoints = (Endpoints, BTreeSet<String>);

// Keep every endpoint in the system list, including another headset that
// happens to be the default. A numbered editor may claim a matching USB
// model as its own only if the exact Core Audio UID belongs to this arrival.
#[cfg(any(target_os = "macos", test))]
pub(super) fn core_audio_pid(
    model: &str,
    uid: &str,
    parent: impl FnOnce(&str) -> Option<crate::catalog::units::Unit>,
) -> Option<u16> {
    let model = model.to_ascii_uppercase();
    let (_, suffix) = model.rsplit_once(":1532:")?;
    let pid = u16::from_str_radix(suffix, 16).ok()?;
    if let Some(unit) = crate::catalog::units::selected()
        && unit.pid == pid
        && (unit.bluetooth || parent(uid) != Some(unit))
    {
        return None;
    }
    Some(pid)
}

// Reserve literal names first, including names such as "Headset (2)".
// Stable IDs decide which duplicate gets a suffix across rescans. Sort
// only references so cycling and selection keep their original order.
pub(super) fn distinguish_labels<'a, K: Ord>(entries: impl Iterator<Item = (K, &'a mut String)>) {
    let mut entries: Vec<_> = entries.collect();
    let mut used: BTreeSet<_> = entries
        .iter()
        .map(|(_, label)| label.to_lowercase())
        .collect();
    if used.len() == entries.len() {
        return;
    }
    entries.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    let mut counts = std::collections::BTreeMap::new();
    for (_, label) in entries {
        let n = counts.entry(label.to_lowercase()).or_insert(0usize);
        *n += 1;
        if *n == 1 {
            continue;
        }
        loop {
            let candidate = format!("{label} ({n})");
            if used.insert(candidate.to_lowercase()) {
                *label = candidate;
                break;
            }
            *n += 1;
        }
    }
}

// Linux audio servers may use the node identifier (often including a
// serial number) as a fallback. Never save that as a priority label.
#[cfg(any(target_os = "linux", test))]
pub(super) fn node_description(id: &str, description: Option<&str>) -> String {
    description
        .filter(|label| label.trim() != id)
        .unwrap_or_default()
        .to_owned()
}

pub(super) fn describe((current, devices): &Endpoints) -> Result<List> {
    ensure!(
        (1..=1024).contains(&devices.len()),
        "No audio devices found."
    );
    let mut keys = BTreeSet::new();
    let mut available = vec![];
    let active = key(current);
    for (id, label, pid) in devices {
        let k = key(id);
        ensure!(
            !id.is_empty() && !id.contains('\0') && keys.insert(k),
            "Ambiguous audio devices."
        );
        let name = label
            .trim()
            .chars()
            .filter(|c| !c.is_control())
            .take(160)
            .collect::<String>();
        let name = if name.is_empty() {
            "Audio device".to_string()
        } else {
            name
        };
        // The same physical headset can expose independent Game and Chat
        // endpoints. Keep OS names (including user renames) for every picker.
        available.push(Output {
            key: k,
            label: name,
            pid: *pid,
            blade: None,
        });
    }
    ensure!(
        keys.contains(&active),
        "The default audio device changed. Refresh the device list."
    );
    distinguish_labels(
        devices
            .iter()
            .zip(&mut available)
            .map(|((id, ..), output)| (id, &mut output.label)),
    );
    Ok(List { active, available })
}

pub fn run(action: Option<Action>) -> Result<List> {
    let mut list = execute(
        action,
        || backend::endpoints(Flow::Playback),
        |from, to| switch(Flow::Playback, from, to),
    )?;
    super::surround::blade::annotate(&mut list);
    Ok(list)
}

// Playback shortcuts and stand events run on different threads. Check the
// actual target even if a mic session began after the picker was drawn.
fn switch(flow: Flow, from: &str, to: &str) -> Result<()> {
    switch_if(flow, from, to, routing::Roles::FollowLinked, &|| true).map(|_| ())
}

fn switch_if(
    flow: Flow,
    from: &str,
    to: &str,
    roles: routing::Roles,
    current: &impl Fn() -> bool,
) -> Result<routing::Roles> {
    #[cfg(any(windows, target_os = "macos"))]
    let _target = reservation::switch(flow, key(to))?;
    let check = || -> Result<()> {
        ensure!(current(), "Audio device scan interrupted.");
        Ok(())
    };
    check()?;
    #[cfg(windows)]
    {
        backend::switch_endpoint(flow, from, to, roles, check)
    }
    #[cfg(not(windows))]
    {
        let _ = roles;
        backend::switch_endpoint(flow, from, to, check)?;
        Ok(routing::Roles::PrimaryOnly)
    }
}

fn execute(
    action: Option<Action>,
    mut scan: impl FnMut() -> Result<Endpoints>,
    mut apply: impl FnMut(&str, &str) -> Result<()>,
) -> Result<List> {
    let first = scan()?;
    let list = describe(&first)?;
    let Some(action) = action else {
        return Ok(list);
    };
    let target = list.target(action)?;
    let id = &first.1[target].0;
    apply(&first.0, id)?;
    let now = scan()?;
    ensure!(
        now.0 == *id,
        "The selected device did not become the default audio output."
    );
    describe(&now)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn speakers() -> Endpoints {
        (
            "A".into(),
            [("A", "Screen"), ("B", "Headset"), ("C", "Headset")]
                .map(|(id, name)| (id.to_owned(), name.to_owned(), None))
                .to_vec(),
        )
    }
    #[test]
    fn audio_endpoint_names_keep_roles_and_user_renames() -> Result<()> {
        let rows = [
            ("1", "Game", Some(0x568)),
            ("2", "Chat", Some(0x568)),
            ("3", "Speakers (CORSAIR HS80 MAX WIRELESS)", None),
            ("4", "Desk", Some(0x568)),
        ];
        let list = describe(&(
            "1".into(),
            rows.map(|(id, label, pid)| (id.into(), label.into(), pid))
                .to_vec(),
        ))?;
        for (id, name, _) in rows {
            assert_eq!(list.label(key(id)), name);
        }
        Ok(())
    }

    #[test]
    fn automatic_labels_never_copy_the_raw_node_fallback() -> Result<()> {
        let raw = "alsa_output.usb-Generic_AUDIO_SERIAL_12345-00.analog-stereo";
        let devices = describe(&(
            raw.into(),
            vec![
                (raw.into(), node_description(raw, Some(raw)), None),
                ("other".into(), node_description("other", None), None),
            ],
        ))?;
        assert_eq!(devices.label(key(raw)), "Audio device");
        assert_eq!(devices.label(key("other")), "Audio device (2)");
        let rule = automatic::Entry::from(&devices.available[0]);
        assert!(!serde_json::to_string(&rule)?.contains("SERIAL_12345"));
        Ok(())
    }

    #[test]
    fn duplicate_picker_labels_reserve_literal_suffixes_and_survive_reordering() -> Result<()> {
        let mut devices = speakers();
        devices.1.extend([
            ("D".into(), "Headset (2)".into(), None),
            ("E".into(), "headset (3)".into(), None),
            ("F".into(), " Headset\n".into(), None),
            ("G".into(), "Headset (2)".into(), None),
        ]);
        for _ in 0..2 {
            let list = describe(&devices)?;
            assert_eq!(list.active, key("A"));
            assert_eq!(list.label(key("B")), "Headset");
            assert_eq!(list.label(key("C")), "Headset (4)");
            assert_eq!(list.label(key("D")), "Headset (2)");
            assert_eq!(list.label(key("E")), "headset (3)");
            assert_eq!(list.label(key("F")), "Headset (5)");
            assert_eq!(list.label(key("G")), "Headset (2) (2)");
            for (output, (id, ..)) in list.available.iter().zip(&devices.1) {
                assert_eq!(output.key, key(id));
            }
            devices.1.reverse();
        }
        Ok(())
    }

    #[test]
    fn speaker_notification_only_toggles_an_exact_usb_pair() -> Result<()> {
        let mut data = speakers();
        let pair = Pair {
            pid: 0x55a,
            first: key("A"),
            second: key("B"),
        };
        assert!(describe(&data)?.target(Action::Speaker(pair)).is_err());
        data.1[0].2 = Some(0x55a);
        assert_eq!(describe(&data)?.target(Action::Speaker(pair))?, 1);
        data.0 = "C".into();
        assert_eq!(describe(&data)?.target(Action::Speaker(pair))?, 0);
        data.1[0].2 = Some(0x55c);
        assert!(describe(&data)?.target(Action::Speaker(pair)).is_err());
        Ok(())
    }
    #[test]
    fn playback_cycles_wrap_and_toggle_requires_both_original_ids() -> Result<()> {
        let mut source = speakers();
        let pair = Action::Toggle(key("B"), key("C"));
        let mut list = describe(&source)?;
        assert_eq!(list.target(Action::CycleUp)?, 2);
        assert_eq!(list.target(Action::CycleDown)?, 1);
        assert_eq!(list.target(pair)?, 1);
        assert_eq!(list.label(key("C")), "Headset (2)");
        assert_eq!(list.label_or(key("C"), "N/A"), "Headset (2)");
        assert_eq!(list.label_or(key("missing"), "N/A"), "N/A");
        list.active = key("B");
        assert_eq!(list.target(pair)?, 2);
        list.active = key("C");
        assert_eq!(list.target(pair)?, 1);
        source.1[1].0 = "unrelated".into();
        assert!(describe(&source)?.target(pair).is_err());
        assert!(!Action::Toggle(key("A"), key("A")).valid());
        source.1[1].0 = "C".into();
        assert!(describe(&source).is_err());
        Ok(())
    }
    #[test]
    fn source_click_preview_and_press_skip_disconnected_outputs_in_live_order() -> Result<()> {
        use std::cell::RefCell;
        let mut before = speakers();
        let action = Action::CycleDown;
        let shown = describe(&before)?;
        assert_eq!(shown.target_label(action), Some("Headset"));
        before.1.remove(1);
        let devices = RefCell::new(before);
        let scan = || Ok(devices.borrow().clone());
        let after = execute(Some(action), scan, |from, to| {
            assert_eq!((from, to), ("A", "C"));
            devices.borrow_mut().0 = to.into();
            Ok(())
        })?;
        assert_eq!(after.target_label(action), Some("Screen"));
        devices.borrow_mut().1.remove(0);
        assert!(describe(&scan()?)?.target_label(action).is_none());
        assert!(execute(Some(action), scan, |_, _| panic!("no other output")).is_err());
        Ok(())
    }

    #[test]
    fn playback_lists_are_read_only_and_commands_verify_the_result() -> Result<()> {
        use std::cell::RefCell;
        let live = RefCell::new(speakers());
        let scan = || Ok(live.borrow().clone());
        let old = execute(None, scan, |_, _| panic!())?;
        assert!(execute(Some(Action::CycleUp), scan, |_, _| Ok(())).is_err());
        let new = execute(Some(Action::CycleDown), scan, |a, b| {
            assert_eq!(a, "A");
            assert_eq!(b, "B");
            live.borrow_mut().0 = b.to_owned();
            Ok(())
        })?;
        assert_ne!(old.active, new.active);
        assert_eq!(new.active, key("B"));
        Ok(())
    }
}
