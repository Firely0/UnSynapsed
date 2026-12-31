//! Audio Mixer buses. These are desktop audio routes; endpoint selections
//! never turn into undocumented driver requests or start capture on load.
use super::*;
pub mod fx;
pub const CHAT: usize = 1;
pub const VOICE_BUS: usize = 3;
pub fn allowed(bus: usize, input: usize) -> bool {
    bus < BUSES.len() && input < WIDTH && !(bus == VOICE_BUS && input == CHAT)
}

pub const PID: u16 = 0x53e;
pub const INPUTS: [&str; 7] = [
    "Mic", "Chat", "Music", "Game", "Optical", "Line In", "System",
];
pub const BUSES: [&str; 4] = ["Playback Mix", "Stream Mix", "Line Out", "Voice Chat"];
pub const KEY: &str = "Audio mixer channels";
pub const WIDTH: usize = INPUTS.len();

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Console {
    pub sources: [Option<Feed>; WIDTH],
    pub destinations: [Option<Key>; BUSES.len()],
    pub inputs: [Level; WIDTH],
    pub outputs: [Level; BUSES.len()],
    pub routing: [[bool; WIDTH]; BUSES.len()],
    #[serde(default)]
    pub muted: [[bool; WIDTH]; BUSES.len()],
    #[serde(default)]
    pub effects: fx::Effects,
    #[serde(default = "monitor")]
    pub monitor: Level,
    #[serde(default)]
    pub surface: bool,
}
fn monitor() -> Level {
    Level {
        value: 100,
        enabled: true,
    }
}
impl Default for Console {
    fn default() -> Self {
        Self {
            sources: Default::default(),
            destinations: Default::default(),
            inputs: [Level::default(); WIDTH],
            outputs: [Level::default(); BUSES.len()],
            routing: [[false; WIDTH]; BUSES.len()],
            muted: Default::default(),
            effects: Default::default(),
            monitor: monitor(),
            surface: false,
        }
    }
}
impl Console {
    pub fn valid(&self, pid: u16) -> bool {
        pid == PID
            && self.monitor.value <= 100
            && self.effects.valid()
            && !self.routing[VOICE_BUS][CHAT]
            && self
                .inputs
                .iter()
                .chain(&self.outputs)
                .all(|l| l.value <= 100)
            && self
                .sources
                .iter()
                .enumerate()
                .all(|(i, src)| src.is_none_or(|f| f.key() != [0; 32] && Self::allows(i, f)))
            && self.destinations.iter().flatten().all(|k| *k != [0; 32])
    }
    pub fn allows(i: usize, f: Feed) -> bool {
        match f {
            Feed::Input(_) => matches!(i, 0 | 4 | 5),
            Feed::Output(_) => (1..WIDTH).contains(&i),
        }
    }
    pub fn check(&self, devices: &Devices) -> Result<()> {
        self.validate_routes()?;
        for (i, feed) in self.feeds() {
            ensure!(
                !devices.returns_to(feed, &self.destinations),
                "{} would feed back into its own source.",
                INPUTS[i]
            );
            ensure!(
                devices
                    .source(feed)
                    .available
                    .iter()
                    .any(|d| d.key == feed.key() && (i != 0 || d.pid == Some(PID))),
                "Reconnect the {} input or select a new one.",
                INPUTS[i]
            );
        }
        for (bus, dest) in self.destinations.iter().enumerate() {
            ensure!(
                dest.is_none_or(|k| devices.outputs.available.iter().any(|d| d.key == k)),
                "Reconnect the {} output or select a new one.",
                BUSES[bus]
            );
        }
        Ok(())
    }
    pub fn feeds(&self) -> impl Iterator<Item = (usize, Feed)> + '_ {
        self.sources
            .iter()
            .enumerate()
            .filter_map(|(i, &f)| f.map(|f| (i, f)))
    }
    pub(super) fn validate_routes(&self) -> Result<()> {
        ensure!(self.valid(PID), "Check channel sources and levels.");
        let mut used = BTreeSet::new();
        for k in self.destinations.iter().flatten() {
            ensure!(
                used.insert(*k),
                "Choose a separate output device for each mix."
            );
        }
        ensure!(!used.is_empty(), "Choose at least one output.");
        let mut routed = false;
        let mut inputs = BTreeSet::new();
        for (i, feed) in self.feeds() {
            ensure!(
                inputs.insert(feed),
                "{} shares a source with another channel.",
                INPUTS[i]
            );
            ensure!(
                !matches!(feed, Feed::Output(k) if used.contains(&k)),
                "{} would feed back into its own source.",
                INPUTS[i]
            );
            routed |= self
                .destinations
                .iter()
                .enumerate()
                .any(|(bus, k)| k.is_some() && self.routing[bus][i]);
        }
        ensure!(
            routed,
            "Route at least one selected input to a selected output."
        );
        Ok(())
    }
}
