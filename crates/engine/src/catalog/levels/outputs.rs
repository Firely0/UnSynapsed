//! Audio-device shortcuts. Resolve active render endpoints at the time
//! of a press. Names are for display only, and raw OS IDs stay in memory.
use super::{Flow, backend};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
pub mod pages;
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

pub(super) fn key(id: &str) -> Key {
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
            Action::CycleUp => (current + count - 1) % count,
            Action::CycleDown => (current + 1) % count,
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
pub(super) fn describe((current, devices): &Endpoints) -> Result<List> {
    ensure!(
        (1..=1024).contains(&devices.len()),
        "No audio devices found."
    );
    let mut keys = BTreeSet::new();
    let mut available = vec![];
    let active = key(current);
    let mut labels = std::collections::BTreeMap::new();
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
        let mut label = if name.is_empty() {
            "Audio device".to_string()
        } else {
            name
        };
        let n = labels.entry(label.clone()).or_insert(0u32);
        *n += 1;
        if *n > 1 {
            label.push_str(&format!(" ({n})"))
        }
        available.push(Output {
            key: k,
            label,
            pid: *pid,
        });
    }
    ensure!(
        keys.contains(&active),
        "The default audio device changed. Refresh the device list."
    );
    Ok(List { active, available })
}

pub fn run(action: Option<Action>) -> Result<List> {
    execute(
        action,
        || backend::endpoints(Flow::Playback),
        |from, to| backend::switch_endpoint(Flow::Playback, from, to),
    )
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
