//! Opt-in status following for the laptop that owns this USB arrival.
//!
//! Synapse receives shifted key actions as host mapping events. A keyboard
//! label is not a physical report. Observe the controller or OS result,
//! never intercept a letter chord or run the action again. A private DKM
//! release can bring a check forward, but cannot choose an indicator value.
use super::{
    Control, Field, Link, TX, Value, cooling,
    panel::{self, Pad},
    screen,
};
use crate::catalog::{
    PRODUCTS,
    onboard::local::BladeInput,
    scenes,
    units::{self, Unit},
};
use anyhow::{Context, Result, ensure};
use std::time::{Duration, Instant};

#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows::Audio;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux::Audio;

#[cfg(target_os = "macos")]
struct Audio;
#[cfg(target_os = "macos")]
impl Audio {
    fn new() -> Result<Self> {
        anyhow::bail!(AUDIO_UNAVAILABLE)
    }
    fn read(&mut self) -> Mutes {
        Mutes::default()
    }
    fn changed(&self) -> bool {
        false
    }
}

pub const TITLE: &str = "Laptop shortcuts";
pub const STOPPED: &str = "Laptop shortcut monitoring stopped. Read controls again to restart it.";
pub const AUDIO_UNAVAILABLE: &str = "The default audio mute indicators are unavailable.";
const SYNC_FAILED: &str = "The laptop did not confirm the indicator update.";
const INTERVAL: Duration = Duration::from_secs(2);

pub fn supported(pid: u16) -> bool {
    cfg!(any(windows, target_os = "linux"))
        && matches!(pid,0x028a..=0x028c|0x029d..=0x02a0|0x02b6..=0x02b8|0x02c5..=0x02c7|0x02e0|0x02e1)
}

pub fn mute_lights(pid: u16) -> bool {
    matches!(pid, 0x02c5..=0x02c7 | 0x02e0 | 0x02e1)
}
pub fn pad_light(pid: u16) -> bool {
    matches!(pid, 0x02c7 | 0x02e1)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Mutes {
    pub speaker: Option<bool>,
    pub mic: Option<bool>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Snapshot {
    pub function: Option<bool>,
    pub gaming: Option<bool>,
    pub mode: Option<&'static str>,
    pub rate: Option<u32>,
    pub charge: Option<bool>,
    pub vapor: Option<bool>,
    pub pad: Option<Pad>,
    pub mute: Mutes,
}

impl Snapshot {
    /// One notification per confirmed change. Missing data is neither an
    /// off state nor a new edge, including during resume and default swaps.
    pub fn changes(self, previous: Self) -> Self {
        fn changed<T: PartialEq>(current: Option<T>, old: Option<T>) -> Option<T> {
            current.filter(|v| old.as_ref().is_some_and(|before| v != before))
        }
        Self {
            function: changed(self.function, previous.function),
            gaming: changed(self.gaming, previous.gaming),
            mode: changed(self.mode, previous.mode),
            rate: changed(self.rate, previous.rate),
            charge: changed(self.charge, previous.charge),
            vapor: changed(self.vapor, previous.vapor),
            pad: changed(self.pad, previous.pad),
            mute: Mutes {
                speaker: changed(self.mute.speaker, previous.mute.speaker),
                mic: changed(self.mute.mic, previous.mute.mic),
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Status {
    pub device: Unit,
    pub audio: bool,
    pub values: Snapshot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Start {
        device: Unit,
        audio: bool,
        generation: u64,
    },
    Stop,
}
impl Command {
    pub fn lights(self) -> bool {
        matches!(self, Self::Start {device,audio,..} if audio || pad_light(device.pid))
    }
}

#[derive(Clone, Copy)]
enum Lamp {
    Speaker,
    Mic,
    Trackpad,
}
impl Lamp {
    fn state(self, values: Snapshot) -> Option<bool> {
        match self {
            Self::Speaker => values.mute.speaker,
            Self::Mic => values.mute.mic,
            Self::Trackpad => match values.pad? {
                Pad::Enabled => Some(true),
                Pad::Disabled => Some(false),
                // This is a policy. It does not identify the current state.
                Pad::External => None,
            },
        }
    }
    fn enabled(self, pid: u16, audio: bool) -> bool {
        match self {
            Self::Speaker | Self::Mic => audio && mute_lights(pid),
            Self::Trackpad => pad_light(pid),
        }
    }
    fn update(self, link: &mut Link, enabled: bool) -> Result<()> {
        // rzDevice25LedMatrixBlade2.setAudioMuteStatus uses profile zero.
        // System Multi Function type 1 reflects touchpad enabled. Neither
        // command toggles the OS setting. Game and Fn states are the
        // actual controls themselves and are always read-only here.
        let (class, op, index) = match self {
            Self::Speaker => (24, 4, 1),
            Self::Mic => (24, 4, 2),
            Self::Trackpad => (0, 89, 1),
        };
        scenes::require_device_management(link.pid)?;
        let payload = [0, index, u8::from(enabled)];
        let reply = link.request(TX, class, op, 3, &payload)?;
        ensure!(
            reply == payload || (reply.is_empty() && !matches!(self, Self::Trackpad)),
            SYNC_FAILED
        );
        Ok(())
    }
}

fn reflect(link: &mut Link, audio: bool, previous: Snapshot, current: Snapshot) -> Result<()> {
    for lamp in [Lamp::Speaker, Lamp::Mic, Lamp::Trackpad] {
        if lamp.enabled(link.pid, audio)
            && let Some(value) = lamp.state(current)
            && lamp.state(previous) != Some(value)
        {
            lamp.update(link, value)?;
        }
    }
    Ok(())
}

fn toggle(link: &mut Link, c: Control) -> Option<bool> {
    let Value::Toggle(value) = c.read(link).ok()? else {
        return None;
    };
    Some(value)
}
fn read_hardware(link: &mut Link) -> Result<Snapshot> {
    let pid = link.pid;
    let controls = &PRODUCTS[&pid].controls;
    let function = controls
        .iter()
        .copied()
        .find(|c| matches!(c, Control::FunctionRow { .. }))
        .and_then(|field| toggle(link, field));
    let gaming = controls
        .contains(&Control::BladeGame)
        .then(|| toggle(link, Control::BladeGame))
        .flatten();
    let mode = cooling::observed_preset(link).ok();
    let charge = if super::one_full_charge(pid) {
        super::get_byte(link, 15).ok().map(|b| b & super::ONCE != 0)
    } else {
        None
    };
    let vapor = Field::Vapor
        .supported(pid)
        .then(|| toggle(link, Control::System(Field::Vapor)))
        .flatten();
    ensure!(
        mode.is_some()
            || function.is_some()
            || gaming.is_some()
            || charge.is_some()
            || vapor.is_some(),
        STOPPED
    );
    let pad = match panel::Field::Trackpad.read(link) {
        Ok(Value::Laptop(panel::Setting::Trackpad(pad))) => Some(pad),
        _ => None,
    };
    Ok(Snapshot {
        mode,
        function,
        gaming,
        charge,
        vapor,
        pad,
        rate: screen::observed_rate(pid),
        mute: Mutes::default(),
    })
}

pub struct Session {
    status: Status,
    link: Link,
    input: Option<BladeInput>,
    audio: Option<Audio>,
    next: Instant,
}
impl Session {
    pub fn status(&self) -> Status {
        self.status
    }
    pub fn start(device: Unit, audio: bool, active: impl Fn() -> bool) -> Result<Self> {
        let pid = device.pid;
        ensure!(
            !crate::TEST_SUPPORT
                && active()
                && supported(pid)
                && !device.bluetooth
                && (!audio || mute_lights(pid))
                && units::selected() == Some(device)
                && units::unique_usb(pid)? == device,
            STOPPED
        );
        let link = PRODUCTS.get(&pid).context(STOPPED)?.open_controls()?;
        let input = BladeInput::open(pid);
        let audio = audio
            .then(Audio::new)
            .transpose()
            .context(AUDIO_UNAVAILABLE)?;
        ensure!(units::unique_usb(pid)? == device, STOPPED);
        let mut session = Self {
            status: Status {
                device,
                audio: audio.is_some(),
                values: Snapshot::default(),
            },
            link,
            input,
            audio,
            next: Instant::now(),
        };
        session.tick(active)?;
        Ok(session)
    }
    pub fn tick(&mut self, active: impl Fn() -> bool) -> Result<()> {
        ensure!(
            active() && units::selected() == Some(self.status.device),
            STOPPED
        );
        let now = Instant::now();
        let hardware = self
            .input
            .as_mut()
            .map(BladeInput::changed)
            .transpose()?
            .unwrap_or(false);
        let poll = hardware || now >= self.next;
        if !poll && !self.audio.as_ref().is_some_and(Audio::changed) {
            return Ok(());
        }
        let previous = self.status.values;
        let mut current = if poll {
            let snapshot = read_hardware(&mut self.link)?;
            self.next = Instant::now() + INTERVAL;
            snapshot
        } else {
            previous
        };
        if let Some(audio) = &mut self.audio {
            current.mute = audio.read();
        }
        // A desktop or USB query can take long enough to cross a sleep
        // boundary. Never send an old sample after power has changed.
        ensure!(active(), STOPPED);
        reflect(&mut self.link, self.status.audio, previous, current)?;
        self.status.values = current;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
