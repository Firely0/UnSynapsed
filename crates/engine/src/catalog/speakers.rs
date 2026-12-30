//! Ten-band Carol and Marci profiles and the Noa/Nommo subwoofer.
//! Several other speakers accept class 8 under different scales or selectors.
//! They must never inherit these requests from the lighting report layout.
use super::{Control, Link, Value};
use anyhow::{Result, bail, ensure};

pub mod leviathan;
pub mod nommo;
pub mod presets;
pub mod v2;
const TX: u8 = 0x1f;
const CUSTOM: u8 = 16;

pub(super) fn controls(pid: u16) -> Option<Control> {
    match pid {
        0x570 | 0x5a2 | 0xf66 => Some(Control::PlaybackEq),
        0x532 | 0x548 | 0x55a | 0x55c | 0x5a3 => Some(Control::Subwoofer),
        _ => None,
    }
}

// The Leviathan V2 Pro's subwoofer and output selector share bank 1.
// Its EQ, spatial settings and the other speakers' bass use bank 0.
fn subwoofer_bank(pid: u16) -> u8 {
    u8::from(pid == 0x548)
}

pub(super) fn allowed(pid: u16, b: &[u8; 90]) -> bool {
    if leviathan::supported(pid) && leviathan::allowed(pid, b) {
        return true;
    }
    if b[6] != 8 || b[10..88].iter().any(|n| *n != 0) && b[7] != 4 {
        return false;
    }
    match controls(pid) {
        Some(Control::PlaybackEq) => match b[5..10] {
            [2, 8, 0x82, 0, 0] | [11, 8, 0x84, 0, 0] | [2, 8, 2, 0, 1..=3 | CUSTOM] => true,
            [11, 8, 4, 0, _] => {
                b[19..88].iter().all(|&n| n == 0)
                    && b[9..19].iter().all(|&v| (-60..=60).contains(&(v as i8)))
            }
            _ => false,
        },
        Some(Control::Subwoofer) => {
            b[8] == subwoofer_bank(pid)
                && matches!(b[5..10], [2, 8, 0x87, _, 0] | [2, 8, 7, _, 1..=7])
        }
        _ => false,
    }
}

/// Hardware uses tenths of a dB. Preserve the exact signed value until
/// that band changes, including when the UI rounds to a whole dB.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Curve {
    Game,
    Music,
    Movie,
    Custom([i8; 10]),
    /// Selection command only. Reads always carry the actual stored gains.
    RecallCustom,
}
impl Curve {
    pub fn name(self) -> &'static str {
        match self {
            Self::Game => "Game",
            Self::Music => "Music",
            Self::Movie => "Movie",
            Self::Custom(_) | Self::RecallCustom => "Custom",
        }
    }
    pub fn describe(self) -> String {
        if let Self::Custom(g) = self {
            return format!(
                "Custom · {} dB",
                g.map(|n| format!("{:.1}", f32::from(n) * 0.1)).join(" / ")
            );
        }
        self.name().to_owned()
    }
    fn preset(self) -> u8 {
        match self {
            Self::Game => 1,
            Self::Music => 2,
            Self::Movie => 3,
            Self::Custom(_) | Self::RecallCustom => CUSTOM,
        }
    }
    pub fn valid(self) -> bool {
        !matches!(self,Self::Custom(g) if g.iter().any(|v|!(-60..=60).contains(v)))
    }
}

fn preset(l: &mut Link) -> Result<u8> {
    ensure!(
        controls(l.pid) == Some(Control::PlaybackEq),
        "Equalizer is unavailable"
    );
    match l.request(TX, 8, 0x82, 2, &[0])?.as_slice() {
        [0, n @ (1..=3 | CUSTOM)] => Ok(*n),
        _ => bail!("Unrecognized equalizer preset or profile"),
    }
}
pub(super) fn curve(l: &mut Link) -> Result<Curve> {
    match preset(l)? {
        1 => Ok(Curve::Game),
        2 => Ok(Curve::Music),
        3 => Ok(Curve::Movie),
        CUSTOM => {
            let values = l.request(TX, 8, 0x84, 11, &[0])?;
            ensure!(
                values.len() == 11 && values[0] == 0,
                "Wrong equalizer profile or band count"
            );
            let curve = Curve::Custom(std::array::from_fn(|i| values[i + 1] as i8));
            ensure!(
                curve.valid() && preset(l)? == CUSTOM,
                "Equalizer changed or unsupported gain"
            );
            Ok(curve)
        }
        _ => bail!("Unknown equalizer preset"),
    }
}
pub(super) fn change(l: &mut Link, old: Curve, new: Curve) -> Result<()> {
    ensure!(
        new.valid() && new != old && curve(l)? == old,
        "Equalizer changed or invalid gain. Read controls again."
    );
    if new == Curve::RecallCustom {
        ensure!(
            !matches!(old, Curve::Custom(_)),
            "Custom preset already active"
        );
        l.request(TX, 8, 2, 2, &[0, CUSTOM])?;
        ensure!(
            matches!(curve(l)?, Curve::Custom(_)),
            "Custom preset was not confirmed"
        );
        return Ok(());
    }
    if !matches!(new, Curve::Custom(_)) {
        l.request(TX, 8, 2, 2, &[0, new.preset()])?;
        ensure!(curve(l)? == new, "Preset change could not be confirmed");
        return Ok(());
    }
    let switched = old.preset() != CUSTOM;
    if switched {
        l.request(TX, 8, 2, 2, &[0, CUSTOM])?;
    }
    // Do not overwrite an inactive bank without first identifying the
    // now-active custom slot. Never try a second write after a timeout.
    let result = (|| -> Result<()> {
        let current = if switched { curve(l)? } else { old };
        ensure!(
            matches!(current, Curve::Custom(_)),
            "Custom preset was not activated"
        );
        if current != new
            && let Curve::Custom(gains) = new
        {
            let mut args = [0; 11];
            args[1..].copy_from_slice(&gains.map(|v| v as u8));
            l.request(TX, 8, 4, 11, &args)?;
            ensure!(curve(l)? == new, "Custom equalizer was not confirmed");
        }
        Ok(())
    })();
    if let Err(e) = result {
        // Only reverse our preset switch, never guess old band data or
        // overwrite an unrelated preset selected in the meantime.
        if switched && preset(l).ok() == Some(CUSTOM) {
            let restored =
                l.request(TX, 8, 2, 2, &[0, old.preset()]).is_ok() && curve(l).ok() == Some(old);
            if restored {
                bail!("{e}. Previous preset restored. Refresh to check the custom bands.")
            }
        }
        bail!("{e}. Refresh to check the current equalizer.")
    }
    Ok(())
}

pub(super) fn subwoofer(l: &mut Link) -> Result<Value> {
    ensure!(
        controls(l.pid) == Some(Control::Subwoofer),
        "Subwoofer is unavailable"
    );
    let bank = subwoofer_bank(l.pid);
    match l.request(TX, 8, 0x87, 2, &[bank])?.as_slice() {
        &[echo, n @ 1..=7] if echo == bank => Ok(Value::Subwoofer(n)),
        _ => bail!("Unknown subwoofer level or profile"),
    }
}
pub(super) fn set_subwoofer(l: &mut Link, n: u8) -> Result<()> {
    ensure!(
        controls(l.pid) == Some(Control::Subwoofer) && (1..=7).contains(&n),
        "Invalid subwoofer setting"
    );
    l.request(TX, 8, 7, 2, &[subwoofer_bank(l.pid), n])?;
    Ok(())
}
