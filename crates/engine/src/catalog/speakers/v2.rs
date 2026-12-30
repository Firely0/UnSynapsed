//! USB Nommo V2 family. The Synapse 1370, 1372 and 1374 middleware gives
//! the ten frequencies and editor range, but its generic 2.5 EQ helper
//! has only eight bands. Use the model-specific USB observations instead.
//! Pro full-length GETs and profile-zero preset selectors tested in
//! <https://github.com/remesis/UnSynapsed/issues/38>.
//! Pro: <https://github.com/aderiz/nommo-mac/blob/main/docs/PROTOCOL.md>
//! V2: <https://github.com/feroxes/razer-nommo-v2-macos/blob/main/docs/PROTOCOL.md>
//! X: <https://github.com/openrazer/openrazer/issues/2758> and the 11-byte
//! reports in pablopunk/nommac, Sources/Nommac/NommoDevice.swift.
use super::{Control, Link, Value, presets::Bank};
use anyhow::{Context, Result, bail, ensure};

pub const PRO: u16 = 0x55a;
pub const V2: u16 = 0x55c;
pub const X: u16 = 0x55e;

pub fn lighting(pid: u16) -> bool {
    matches!(pid, PRO | V2)
}
pub fn supported(pid: u16) -> bool {
    lighting(pid) || pid == X
}

fn tx(pid: u16) -> u8 {
    if pid == X { 0x3f } else { super::TX }
}

// Nommo V2 X re-enables power saving when the timeout changes. The
// caller has already checked the current timeout and the allowed list.
// See pablopunk/nommac NommoDevice.setSleepTimeout and nommarchy.
pub(in crate::catalog) fn set_timeout(l: &mut Link, seconds: u16) -> Result<()> {
    let delay = Control::SilenceTimeout;
    let eco = Control::SilenceDetection;
    let previous = eco.read(l)?;
    let ack = l.request(super::TX, 7, 3, 2, &seconds.to_be_bytes());
    let expected = Value::Sleep(seconds);
    if delay.read(l)? != expected {
        ack?;
        bail!("Check the speaker’s power saving switch and timeout")
    }
    let now = eco.read(l)?;
    if now == previous {
        return Ok(());
    }
    ensure!(
        previous == Value::Toggle(false)
            && now == Value::Toggle(true)
            && delay.read(l)? == expected,
        "Power saving changed. Check the speaker again."
    );
    let restore = l.request(super::TX, 7, 8, 2, &[0, 0]);
    if eco.read(l)? != previous || delay.read(l)? != expected {
        restore?;
        bail!("Check the power saving switch after setting the timeout")
    }
    Ok(())
}

// The Pro's live selector accepts Default and recalls Custom as 0x10.
// The V2 still uses Synapse's profile 1 and has no confirmed Default
// selector. The X uses profile zero but swaps Music and Movie.
pub(in crate::catalog) fn selector(pid: u16, preset: Bank) -> Option<[u8; 2]> {
    use Bank::*;
    Some(match (pid, preset) {
        (PRO | X, Default) => [0, 0],
        (PRO | X, Game) => [0, 1],
        (PRO, Music) => [0, 2],
        (PRO, Movie) => [0, 3],
        (PRO, Custom) => [0, 16],
        (V2, Game) => [1, 1],
        (V2, Music) => [1, 2],
        (V2, Movie) => [1, 3],
        (X, Movie) => [0, 2],
        (X, Music) => [0, 3],
        _ => return None,
    })
}

pub(in crate::catalog) fn eq_report(pid: u16, b: &[u8; 90]) -> bool {
    if !supported(pid) || b[1] != tx(pid) || b[6] != 8 {
        return false;
    }
    let data = &b[8..88];
    match (b[5], b[7]) {
        (2, 0x82) | (11, 0x84) => data == [0; 80],
        (2, 2) => {
            [
                Bank::Default,
                Bank::Game,
                Bank::Music,
                Bank::Movie,
                Bank::Custom,
            ]
            .into_iter()
            .any(|p| selector(pid, p).is_some_and(|s| data[..2] == s))
                && data[2..].iter().all(|&b| b == 0)
        }
        (11, 4) => {
            data[0] == 0
                && data[1..11].iter().all(|&b| b <= 24)
                && data[11..].iter().all(|&b| b == 0)
        }
        _ => false,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Equalizer {
    pub preset: Bank,
    // Keep the actual custom registers even under a factory preset. A
    // change to the dormant curve must invalidate an in-progress edit.
    pub bands: [i8; 10],
}
impl Equalizer {
    fn named(self, pid: u16, preset: Bank) -> Option<Self> {
        if self.preset == preset {
            return Some(self);
        }
        selector(pid, preset)?;
        // The X clears the custom registers when switching presets.
        // Reflect that in the reviewed target and require a flat readback.
        Some(Self {
            preset,
            bands: if pid == X { [0; 10] } else { self.bands },
        })
    }
    pub(in crate::catalog) fn describe(self) -> String {
        if self.preset == Bank::Custom {
            format!(
                "Custom · {}",
                self.bands.map(|n| format!("{n:+}")).join(" / ")
            )
        } else {
            self.preset.label().into()
        }
    }

    pub fn target(self, pid: u16, title: &str, edited: bool, levels: &[i32]) -> Option<Self> {
        let preset = match title {
            "Custom" => Bank::Custom,
            "Default" | "Game" | "Music" | "Movie" if edited => Bank::Custom,
            "Default" => Bank::Default,
            "Game" => Bank::Game,
            "Music" => Bank::Music,
            "Movie" => Bank::Movie,
            _ => return None,
        };
        if !supported(pid) {
            return None;
        }
        if preset != Bank::Custom {
            return self.named(pid, preset);
        }
        let bands: [i32; 10] = levels.try_into().ok()?;
        bands.iter().all(|v| (-12..=12).contains(v)).then(|| Self {
            preset,
            bands: bands.map(|n| n as i8),
        })
    }

    // Only the Pro has a confirmed recall command. Selecting Custom
    // elsewhere previews the local curve until an edit or explicit Apply.
    pub fn recall(self, pid: u16) -> Option<Self> {
        selector(pid, Bank::Custom)?;
        Some(Self {
            preset: Bank::Custom,
            ..self
        })
    }
}

// On the Pro a zero-length request succeeds but returns no data. Request
// the complete profile-zero response and verify the selector on each read.
fn preset(l: &mut Link) -> Result<Bank> {
    let raw = l.request(tx(l.pid), 8, 0x82, 2, &[0])?;
    let &[0, code] = raw.as_slice() else {
        bail!("Invalid Nommo EQ selector response")
    };
    match code {
        0 => Ok(Bank::Default),
        4 if l.pid == PRO => Ok(Bank::Custom),
        16 => Ok(Bank::Custom),
        _ => [Bank::Game, Bank::Movie, Bank::Music]
            .into_iter()
            .find(|&p| selector(l.pid, p).is_some_and(|s| s[1] == code))
            .context("Unknown Nommo EQ preset"),
    }
}
pub(in crate::catalog) fn read(l: &mut Link) -> Result<Equalizer> {
    ensure!(
        supported(l.pid) && l.io.paired_receiver().is_none(),
        "No Nommo EQ on this connection"
    );
    let active = preset(l)?;
    let data = l.request(tx(l.pid), 8, 0x84, 11, &[0])?;
    ensure!(
        data.len() == 11 && data[0] == 0 && data[1..].iter().all(|&n| n <= 24),
        "Expected ten Nommo EQ levels from 0 to 24"
    );
    ensure!(
        active == preset(l)?,
        "Nommo EQ preset changed during the read"
    );
    Ok(Equalizer {
        preset: active,
        bands: std::array::from_fn(|i| data[i + 1] as i8 - 12),
    })
}

fn select(l: &mut Link, next: Bank) -> Result<Equalizer> {
    let args = selector(l.pid, next).context("No selector for this Nommo preset")?;
    let ack = l.request(tx(l.pid), 8, 2, 2, &args);
    let now = read(l).context("Read the speaker again to check the active preset")?;
    if now.preset != next {
        ack?;
        bail!("The speaker did not confirm the Nommo preset")
    }
    Ok(now)
}

pub(in crate::catalog) fn change(l: &mut Link, old: Equalizer, new: Equalizer) -> Result<()> {
    ensure!(
        old != new
            && new.bands.iter().all(|n| (-12..=12).contains(n))
            && (new.preset == Bank::Custom || old.named(l.pid, new.preset) == Some(new))
            && read(l)? == old,
        "Invalid or stale Nommo EQ. Read the device again."
    );
    if new.preset != Bank::Custom {
        ensure!(
            select(l, new.preset)? == new,
            "The preset changed but its custom bands were unexpected. Read the speaker again."
        );
        return Ok(());
    }
    let switch = l.pid == PRO && old.preset != Bank::Custom;
    let current = if switch {
        let now = select(l, Bank::Custom)?;
        ensure!(
            now.bands == old.bands,
            "Custom EQ changed. Review the current bands before editing."
        );
        if now == new {
            return Ok(());
        }
        now
    } else {
        old
    };
    let mut data = [0; 11];
    data[1..].copy_from_slice(&new.bands.map(|n| (n + 12) as u8));
    let ack = l.request(tx(l.pid), 8, 4, 11, &data);
    let actual = read(l).context("Could not verify the custom bands. Read the speaker again.")?;
    if actual == new {
        return Ok(());
    }
    // A selector rollback is safe only if all registers still match the
    // exact Custom state we just selected. Never resend or restore bands.
    if switch && actual == current && selector(l.pid, old.preset).is_some() {
        ensure!(
            select(l, old.preset)? == old,
            "Check the previous preset and custom bands"
        );
        bail!("Custom bands did not apply. Previous preset restored.")
    }
    ack.context("Check the current Nommo equalizer before editing again")?;
    bail!("The active preset and ten bands did not match. Read the speaker again.")
}
