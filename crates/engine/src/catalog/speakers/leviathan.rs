//! USB soundbar EQ, separate from the base V2 and from Nommo.
//! Synapse 1352 / 1354, task 6259 uses the Noa 11-byte override for
//! ten bands, plus the 2.5 preset command. Presets use profile zero on
//! both. Pass the same explicit profile ID to getEQSetting as to
//! setEQSetting, including NoaT3's profile one. An omitted selector in
//! a generic read is insufficient evidence to edit profile one.
//! 1330 and 1443 use the separate THX interface and local monitor.
use super::{Control, Link, TX, Value, presets::Bank};
use crate::catalog::{
    WriteEvidence,
    listening::{Field, Mode},
};
use anyhow::{Context, Result, bail, ensure};

pub const PRO: u16 = 0x548;
pub const X: u16 = 0x54a;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum Model {
    Pro,
    X,
}
impl Model {
    fn of(pid: u16) -> Option<Self> {
        match pid {
            PRO => Some(Self::Pro),
            X => Some(Self::X),
            _ => None,
        }
    }
    fn bank(self) -> u8 {
        u8::from(self == Self::X)
    }
    fn range(self) -> i32 {
        match self {
            Self::Pro => 12,
            Self::X => 10,
        }
    }
    fn scale(self) -> u8 {
        match self {
            Self::Pro => 100,
            Self::X => 10,
        }
    }
    fn decode(self, value: u8) -> i32 {
        let levels = i32::from(self.scale());
        (i32::from(value) * 2 * self.range() + levels - 1) / levels - self.range()
    }
    fn encode(self, db: i32) -> u8 {
        ((db + self.range()) * i32::from(self.scale()) / (2 * self.range())) as u8
    }
}

pub fn supported(pid: u16) -> bool {
    Model::of(pid).is_some()
}

pub(super) fn allowed(pid: u16, packet: &[u8; 90]) -> bool {
    let Some(model) = Model::of(pid) else {
        return false;
    };
    if packet[1] != TX || packet[19..88].iter().any(|&v| v != 0) {
        return false;
    }
    match packet[5..10] {
        [2, 8, 0x82, 0, 0] | [2, 8, 2, 0, 0..=3 | 16] => packet[10..19] == [0; 9],
        [11, 8, 0x84, bank, 0] => bank == model.bank() && packet[10..19] == [0; 9],
        [11, 8, 4, bank, _] => {
            bank == model.bank() && packet[9..19].iter().all(|&v| v <= model.scale())
        }
        _ => false,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Equalizer {
    pub preset: Bank,
    model: Model,
    // Higher resolution than the editor on Pro. Guard all registers,
    // even under factory presets and when only one gain is edited.
    raw: [u8; 10],
}
impl Equalizer {
    pub(in crate::catalog) fn valid(self, pid: u16) -> bool {
        Self::from_registers(pid, self.preset, self.raw) == Some(self)
    }

    pub fn from_registers(pid: u16, preset: Bank, raw: [u8; 10]) -> Option<Self> {
        let model = Model::of(pid)?;
        raw.iter()
            .all(|&n| n <= model.scale())
            .then_some(Self { preset, model, raw })
    }

    pub fn gains(self) -> [i32; 10] {
        self.raw.map(|v| self.model.decode(v))
    }
    pub(in crate::catalog) fn describe(self) -> String {
        if self.preset == Bank::Custom {
            format!(
                "Custom · {} dB",
                self.gains().map(|v| format!("{v:+}")).join(" / ")
            )
        } else {
            self.preset.label().to_owned()
        }
    }

    pub fn target(self, pid: u16, title: &str, edited: bool, gains: &[i32]) -> Option<Self> {
        let model = Model::of(pid)?;
        let gains: [i32; 10] = gains.try_into().ok()?;
        if self.model != model
            || gains
                .iter()
                .any(|db| !(-model.range()..=model.range()).contains(db))
        {
            return None;
        }
        let preset = BANKS.into_iter().find(|p| p.label() == title)?;
        if !edited && preset != Bank::Custom {
            return Some(Self { preset, ..self });
        }
        let raw = std::array::from_fn(|i| {
            if model.decode(self.raw[i]) == gains[i] {
                self.raw[i]
            } else {
                model.encode(gains[i])
            }
        });
        Some(Self {
            preset: Bank::Custom,
            model,
            raw,
        })
    }
}

const BANKS: [Bank; 5] = [
    Bank::Default,
    Bank::Game,
    Bank::Music,
    Bank::Movie,
    Bank::Custom,
];

fn preset(l: &mut Link) -> Result<Bank> {
    let data = l.request(TX, 8, 0x82, 2, &[0])?;
    let &[0, code] = data.as_slice() else {
        bail!("Invalid equalizer response")
    };
    BANKS
        .into_iter()
        .find(|p| p.index() == code)
        .context("Unrecognized equalizer preset or profile")
}

fn check_output(l: &mut Link) -> Result<()> {
    ensure!(
        Control::Listening(Field::BluetoothSwitch).read(l)? == Value::AudioMode(Mode::Usb)
            && (l.pid != PRO
                || Control::Listening(Field::Output).read(l)? == Value::AudioMode(Mode::Soundbar)),
        "Choose USB input and the soundbar output, then read the equalizer again."
    );
    Ok(())
}

pub(in crate::catalog) fn read(l: &mut Link) -> Result<Equalizer> {
    let model = Model::of(l.pid).context("Equalizer is unavailable")?;
    ensure!(l.io.paired_receiver().is_none(), "Equalizer is unavailable");
    check_output(l)?;
    let current = preset(l)?;
    let data = l.request(TX, 8, 0x84, 11, &[model.bank()])?;
    ensure!(
        data.len() == 11 && data[0] == model.bank(),
        "Wrong equalizer profile or band count"
    );
    let raw = std::array::from_fn(|i| data[1 + i]);
    ensure!(
        preset(l)? == current,
        "Equalizer preset changed while reading"
    );
    check_output(l)?;
    Equalizer::from_registers(l.pid, current, raw).context("Invalid equalizer gains")
}

fn select(l: &mut Link, expected: Equalizer) -> Result<()> {
    let ack = l.request(TX, 8, 2, 2, &[0, expected.preset.index()]);
    let actual = read(l).context("Read the speaker again to check the active preset")?;
    if actual.preset != expected.preset {
        ack?;
        bail!("The speaker did not confirm the new preset")
    }
    ensure!(
        actual == expected,
        "Custom EQ changed. Review the current bands before editing."
    );
    Ok(())
}

pub(in crate::catalog) fn change(
    l: &mut Link,
    old: Equalizer,
    new: Equalizer,
    evidence: &mut Option<WriteEvidence>,
) -> Result<()> {
    *evidence = Some(WriteEvidence::NotSent);
    ensure!(
        old != new
            && new.model == old.model
            && new.raw.iter().all(|&v| v <= new.model.scale())
            && (new.preset == Bank::Custom || new.raw == old.raw),
        "Invalid Custom equalizer bands"
    );
    ensure!(
        read(l)? == old,
        "Custom EQ changed. Refresh before editing."
    );
    let selected = Equalizer {
        preset: new.preset,
        ..old
    };
    *evidence = None;
    if selected != old {
        select(l, selected)?;
        if new == selected {
            return Ok(());
        }
    }
    let mut data = [new.model.bank(); 11];
    data[1..].copy_from_slice(&new.raw);
    let ack = l.request(TX, 8, 4, 11, &data);
    let actual = read(l).context("Could not verify the custom bands. Read the speaker again.")?;
    if actual == new {
        return Ok(());
    }
    // No retries. Only undo our own selector if the whole state is
    // unchanged. A concurrent edit, lost route or unknown state wins.
    if selected != old && actual == selected {
        select(l, old).context("Check the previous preset and custom bands")?;
        *evidence = Some(WriteEvidence::Different(Value::SoundbarEq(old)));
        bail!("Custom bands did not apply. Previous preset restored.")
    }
    *evidence = Some(WriteEvidence::Different(Value::SoundbarEq(actual)));
    ack?;
    bail!("The active preset and ten bands did not match. Read the speaker again.")
}
