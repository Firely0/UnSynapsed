//! Local mixer for two or four independent buses. A saved preset describes routes and levels only.
//! Audio starts from an explicit action after checking the endpoint list.
use super::{Key, List, backend, outputs};
use crate::catalog::levels::Flow;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
pub mod console;
mod live;
pub use live::Session;
pub(super) use live::{Live, Mixdown, Wiring};
#[cfg(test)]
mod tests;

pub const TAB: &str = "Stream Mixer";

// A Stream Controller routes an external microphone. A USB microphone
// owns the Mic strip. Aux strips can take explicitly selected inputs.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Host {
    Microphone,
    Controller,
}
fn host(pid: u16) -> Option<Host> {
    let device = crate::catalog::PRODUCTS.get(&pid)?;
    if !crate::panels::for_tab(device.model, TAB)
        .iter()
        .any(|panel| panel.title.eq_ignore_ascii_case(TAB))
    {
        return None;
    }
    match device.family {
        "Microphone" => Some(Host::Microphone),
        "Stream controller" => Some(Host::Controller),
        _ => None,
    }
}
pub fn supported(pid: u16) -> bool {
    host(pid).is_some()
}
pub fn accepts_mic(pid: u16, input: Option<u16>) -> bool {
    match host(pid) {
        Some(Host::Controller) => true,
        Some(Host::Microphone) => input == Some(pid),
        None => false,
    }
}

fn capture_list(endpoints: &outputs::Endpoints) -> Result<List> {
    if endpoints.1.is_empty() {
        // Routing a playback loopback to another output is useful on a
        // machine with no default recording endpoint.
        return Ok(List {
            active: [0; 32],
            available: Vec::new(),
        });
    }
    outputs::describe(endpoints)
}
pub const CHANNELS: [&str; 11] = [
    "System",
    "Music",
    "Game",
    "Voice Chat",
    "Browser",
    "Sound Effects",
    "Aux 1",
    "Aux 2",
    "Aux 3",
    "Headphone",
    "Microphone",
];
pub const OUTPUTS: [&str; 2] = ["Stream Mix", "Playback Mix"];
pub const MIC: usize = 10;
pub const HEADPHONES: usize = 9;
pub const N: usize = CHANNELS.len();

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Level {
    pub enabled: bool,
    pub value: u8,
}
impl Default for Level {
    fn default() -> Self {
        Self {
            enabled: true,
            value: 50,
        }
    }
}
impl Level {
    fn gain(self) -> f32 {
        if self.enabled {
            f32::from(self.value) / 100.
        } else {
            0.
        }
    }
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
pub enum Feed {
    Output(Key),
    Input(Key),
}
impl Feed {
    pub fn key(self) -> Key {
        match self {
            Self::Input(k) | Self::Output(k) => k,
        }
    }
    pub fn allowed(self, i: usize) -> bool {
        match self {
            Self::Input(_) => matches!(i, MIC | 6..=8),
            Self::Output(_) => i != MIC,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Channel {
    pub visible: bool,
    pub source: Option<Feed>,
    pub linked: bool,
    pub mix: [Level; 2],
}

impl Channel {
    pub fn edit(&mut self, bus: usize, value: u8) {
        self.mix[bus].value = value;
        if self.linked {
            self.mix[1 - bus].value = value;
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Preset {
    pub name: String,
    pub channels: [Channel; N],
    pub outputs: [Option<Key>; 2],
    pub master: [Level; 2],
    pub monitor: bool,
}
impl Default for Preset {
    fn default() -> Self {
        Self {
            name: "Default Preset".into(),
            channels: std::array::from_fn(|i| Channel {
                visible: i == MIC || i == HEADPHONES,
                source: None,
                linked: true,
                mix: Default::default(),
            }),
            outputs: [None; 2],
            master: Default::default(),
            monitor: false,
        }
    }
}
impl Preset {
    pub fn feeds(&self) -> impl Iterator<Item = (usize, Feed)> + '_ {
        self.channels
            .iter()
            .enumerate()
            .filter(|(_, c)| c.visible)
            .filter_map(|(i, c)| c.source.map(|s| (i, s)))
    }
    fn valid(&self) -> bool {
        !self.name.trim().is_empty()
            && self.name.len() <= 100
            && !self.name.chars().any(char::is_control)
            && self.master.iter().all(|v| v.value <= 100)
            && self.channels.iter().enumerate().all(|(i, c)| {
                c.mix.iter().all(|l| l.value <= 100)
                    && (!c.linked || c.mix[0].value == c.mix[1].value)
                    && c.source.is_none_or(|v| v.allowed(i) && v.key() != [0; 32])
            })
            && self.outputs.iter().flatten().all(|&k| k != [0; 32])
    }
    fn validate_routes(&self) -> Result<()> {
        ensure!(self.valid(), "Check the preset name and levels.");
        let outputs: BTreeSet<_> = self.outputs.iter().flatten().copied().collect();
        ensure!(
            !outputs.is_empty(),
            "Choose an output for at least one mix."
        );
        ensure!(
            self.outputs[0] != self.outputs[1],
            "Use separate outputs for the two mixes."
        );
        ensure!(
            !self.monitor || self.outputs[1].is_some(),
            "Select a playback device to monitor the stream."
        );
        let mut feeds = BTreeSet::new();
        for (i, feed) in self.feeds() {
            ensure!(
                feeds.insert(feed),
                "{} shares a source with another channel. Pick a different source.",
                CHANNELS[i]
            );
            if let Feed::Output(id) = feed {
                ensure!(
                    !outputs.contains(&id),
                    "{} would feed audio back into itself. Choose a different source.",
                    CHANNELS[i]
                );
            }
        }
        ensure!(!feeds.is_empty(), "Choose at least one input.");
        Ok(())
    }
    pub fn check(&self, pid: u16, devices: &Devices) -> Result<()> {
        self.validate_routes()?;
        ensure!(supported(pid), "Select a device with Stream Mixer.");
        for (i, feed) in self.feeds() {
            ensure!(
                !devices.returns_to(feed, &self.outputs),
                "{} would feed audio back into itself. Choose a different source.",
                CHANNELS[i]
            );
            ensure!(
                devices
                    .source(feed)
                    .available
                    .iter()
                    .any(|o| o.key == feed.key() && (i != MIC || accepts_mic(pid, o.pid))),
                "Reconnect the selected {} input.",
                CHANNELS[i]
            );
        }
        for (i, k) in self.outputs.iter().enumerate() {
            ensure!(
                k.is_none_or(|key| devices.outputs.available.iter().any(|o| o.key == key)),
                "Reconnect the selected {} output.",
                OUTPUTS[i]
            );
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Bank {
    pub current: u32,
    next: u32,
    pub presets: BTreeMap<u32, Preset>,
}
impl Default for Bank {
    fn default() -> Self {
        Self {
            current: 1,
            next: 2,
            presets: [(1, Preset::default())].into(),
        }
    }
}
impl Bank {
    pub fn pristine(&self) -> bool {
        self == &Self::default()
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(
            (1..=64).contains(&self.presets.len()) && self.presets.contains_key(&self.current),
            "Choose one of up to 64 mixer presets."
        );
        let mut names = BTreeSet::new();
        ensure!(
            self.presets.iter().all(|(&id, p)| id != 0
                && id < self.next
                && p.valid()
                && names.insert(p.name.trim().to_lowercase())),
            "Use unique preset names up to 100 bytes and valid channel levels."
        );
        Ok(())
    }
    pub fn add(&mut self, copy: bool) -> Result<()> {
        ensure!(
            self.presets.len() < 64 && self.next < u32::MAX,
            "The mixer preset list is full."
        );
        let mut preset = if copy {
            self.presets[&self.current].clone()
        } else {
            Preset::default()
        };
        let prefix = if copy {
            preset.name.chars().take(21).collect::<String>()
        } else {
            "Preset".into()
        };
        preset.name = (1..)
            .map(|i| format!("{prefix} ({i})"))
            .find(|name| {
                self.presets
                    .values()
                    .all(|p| p.name.trim().to_lowercase() != name.to_lowercase())
            })
            .unwrap();
        self.current = self.next;
        self.next += 1;
        self.presets.insert(self.current, preset);
        Ok(())
    }
    pub fn remove(&mut self) -> Result<()> {
        ensure!(self.presets.len() > 1, "Keep one mixer preset.");
        self.presets.remove(&self.current);
        self.current = *self.presets.keys().next().unwrap();
        Ok(())
    }
}

pub struct Devices {
    pub inputs: List,
    pub outputs: List,
    // A desktop cable can have different input and output IDs. Prevent
    // feeding it back even if the corresponding channel is currently muted.
    returns: BTreeSet<(Key, Key)>,
}
impl Devices {
    #[cfg(feature = "test-support")]
    pub fn simulated(inputs: List, outputs: List) -> Self {
        Self {
            inputs,
            outputs,
            returns: Default::default(),
        }
    }
    pub fn source(&self, k: Feed) -> &List {
        match k {
            Feed::Input(_) => &self.inputs,
            Feed::Output(_) => &self.outputs,
        }
    }
    fn returns_to(&self, feed: Feed, destinations: &[Option<Key>]) -> bool {
        let Feed::Input(input) = feed else {
            return false;
        };
        destinations
            .iter()
            .flatten()
            .any(|out| self.returns.contains(&(input, *out)))
    }

    pub fn scan() -> Result<Self> {
        Self::from_raw(
            &backend::endpoints(Flow::Capture).unwrap_or_default(),
            &backend::endpoints(Flow::Playback)?,
        )
    }
    fn from_raw(capture: &outputs::Endpoints, render: &outputs::Endpoints) -> Result<Self> {
        let inputs = capture_list(capture)?;
        let outputs = outputs::describe(render)?;
        // Pulse monitor sources are filtered from the recording list.
        #[cfg(target_os = "linux")]
        let returns = BTreeSet::new();
        #[cfg(target_os = "macos")]
        let returns = ["BlackHole2ch_UID", "BlackHole16ch_UID"]
            .into_iter()
            .map(|name| (outputs::key(name), outputs::key(name)))
            .collect();
        #[cfg(windows)]
        let returns = if inputs.available.is_empty() || crate::TEST_SUPPORT {
            BTreeSet::new()
        } else {
            cable_returns(&backend::mixer_cables()?)
        };
        Ok(Self {
            inputs,
            outputs,
            returns,
        })
    }
}
#[cfg(windows)]
fn cable_returns(ports: &[super::cable::Port]) -> BTreeSet<(Key, Key)> {
    let mut returns = BTreeSet::new();
    for input in ports.iter().filter(|p| p.flow == Flow::Capture) {
        for output in ports
            .iter()
            .filter(|p| p.flow == Flow::Playback && p.adapter == input.adapter)
        {
            returns.insert((outputs::key(&input.id), outputs::key(&output.id)));
        }
    }
    returns
}
