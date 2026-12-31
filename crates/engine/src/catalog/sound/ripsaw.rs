//! Kate T2 (Ripsaw HD). Volume setters select a single channel. The mute
//! setter replaces all five bytes, including the unexposed PC microphone.
//! Volume is available independently on a valid level response. Once a
//! session has verified both blocks, require both throughout the edit.

use super::{Reports, Setting, Value, ripsaw, ripsaw_report};
use anyhow::{Context, Result, bail, ensure};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Channel {
    Mic = 0,
    Master = 1,
    Hdmi = 2,
    Pc = 3,
}

impl Channel {
    fn volume(self) -> u8 {
        match self {
            Self::Master => 12,
            Self::Mic => 13,
            Self::Hdmi => 14,
            Self::Pc => 15,
        }
    }
}

impl Setting {
    fn channel(self) -> Result<Channel> {
        Ok(match self {
            Self::Master => Channel::Master,
            Self::Mic => Channel::Mic,
            Self::Hdmi => Channel::Hdmi,
            Self::Pc => Channel::Pc,
            Self::Mute(channel) => channel,
            _ => bail!("Not a monitor channel"),
        })
    }
}

pub(super) const FIELDS: &[Setting] = &[
    Setting::Master,
    Setting::Mute(Channel::Master),
    Setting::Pc,
    Setting::Mute(Channel::Pc),
    Setting::Hdmi,
    Setting::Mute(Channel::Hdmi),
    Setting::Mic,
    Setting::Mute(Channel::Mic),
];

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct State {
    levels: [u8; 5],
    muted: Option<[u8; 5]>,
}

fn levels(io: &mut dyn Reports) -> Result<[u8; 5]> {
    let mut levels = [0; 5];
    levels.copy_from_slice(&ripsaw(io, 11, 0)?[6..=10]);
    ensure!(
        levels[..4].iter().all(|&v| v <= 100),
        "Invalid monitor volume"
    );
    Ok(levels)
}

fn mutes(io: &mut dyn Reports) -> Result<[u8; 5]> {
    let mut muted = [0; 5];
    muted.copy_from_slice(&ripsaw(io, 38, 0)?[6..=10]);
    ensure!(muted.iter().all(|&v| v <= 1), "Invalid monitor mute state");
    Ok(muted)
}

pub(super) fn read(io: &mut dyn Reports) -> Result<State> {
    Ok(State {
        levels: levels(io)?,
        muted: mutes(io).ok(),
    })
}

impl State {
    fn fields(self) -> impl Iterator<Item = Setting> {
        FIELDS
            .iter()
            .copied()
            .filter(move |s| self.muted.is_some() || !matches!(s, Setting::Mute(_)))
    }

    pub(super) fn field(self, s: Setting) -> Result<Value> {
        let index = s.channel()? as usize;
        Ok(if matches!(s, Setting::Mute(_)) {
            Value::Toggle(self.muted.context("Invalid monitor mute state")?[index] == 1)
        } else {
            Value::Monitor(self.levels[index])
        })
    }

    pub(super) fn record(self, baseline: &mut Vec<(Setting, Value)>) -> Result<()> {
        for s in self.fields() {
            baseline.push((s, self.field(s)?));
        }
        Ok(())
    }
}

pub(super) fn apply(
    io: &mut dyn Reports,
    baseline: &[(Setting, Value)],
    setting: Setting,
    next: Value,
) -> Result<()> {
    let channel = setting.channel()?;
    // Pin every visible field. For PC mic preserve the current, unedited
    // bytes, even if that external channel changed since opening the page.
    // A later mute failure cannot downgrade a full review to levels only.
    // If the first mute query failed, never send a mask or probe it again
    // during this edit. Commands 12–15 contain one level and no mute data.
    let full = baseline.iter().any(|(s, _)| matches!(s, Setting::Mute(_)));
    let snapshot = |io: &mut dyn Reports| -> Result<State> {
        Ok(State {
            levels: levels(io)?,
            muted: full.then(|| mutes(io)).transpose()?,
        })
    };
    let mut state = snapshot(io)?;
    for s in state.fields() {
        ensure!(
            baseline.contains(&(s, state.field(s)?)),
            "Sound setting changed. Read again"
        );
    }
    let index = channel as usize;
    match (setting, next) {
        (Setting::Mute(_), Value::Toggle(on)) => {
            let mask = state.muted.as_mut().context("Invalid monitor mute state")?;
            mask[index] = on.into();
            ripsaw_report(io, 39, *mask)?;
        }
        (
            Setting::Master | Setting::Mic | Setting::Hdmi | Setting::Pc,
            Value::Monitor(n @ 0..=100),
        ) => {
            state.levels[index] = n;
            ripsaw(io, channel.volume(), n)?;
        }
        _ => bail!("Invalid sound control or value"),
    }
    ensure!(
        snapshot(io)? == state,
        "Device did not confirm the sound setting"
    );
    Ok(())
}
