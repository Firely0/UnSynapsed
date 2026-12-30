//! Seiren V3 Chroma. The device's broadcaster switches are on the numbered
//! feature report. The USB host still owns sampling and mixer routing.
use super::{Control, Link, Value};
use anyhow::{Context, Result, bail, ensure};
pub const PID: u16 = 0x056f;
const TX: u8 = 0x1f;
const PROFILE: u8 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Field {
    Dial,
    Tap,
    Gain,
    Radio,
    Gate,
    Peak,
    Mute,
    Headphones,
    Mic,
    HighPass,
}
impl Field {
    pub const ALL: [Self; 10] = [
        Self::Dial,
        Self::Tap,
        Self::Gain,
        Self::Radio,
        Self::Gate,
        Self::Peak,
        Self::Mute,
        Self::Headphones,
        Self::Mic,
        Self::HighPass,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Dial => "Front Dial",
            Self::Tap => "Mute Button",
            Self::Gain => "Advanced Gain Settings",
            Self::Radio => "Radio Voice EQ",
            Self::Gate => "Noise Gate",
            Self::HighPass => "High Pass Filter",
            Self::Peak => "Peaking Indicator",
            Self::Mute => "Mute Effect",
            Self::Headphones => "Headphone Volume Adjustment Indicator",
            Self::Mic => "Microphone Volume Adjustment Indicator",
        }
    }
    pub fn group(self) -> &'static str {
        match self {
            Self::Gain | Self::Radio | Self::Gate | Self::HighPass => "Microphone",
            _ => self.label(),
        }
    }
    pub fn tab(self) -> &'static str {
        match self {
            Self::Peak | Self::Mute | Self::Headphones | Self::Mic => "Lighting",
            _ => "Mic",
        }
    }
    pub fn replaces(self, group: &str, field: &str) -> bool {
        group == self.group()
            && match self {
                Self::Dial => field == "Function",
                // Multi-Function is a mode. The extra rows describe gestures.
                Self::Tap => matches!(field, "Function" | "Multi-Function"),
                Self::Gain | Self::Radio | Self::Gate | Self::HighPass => field == self.label(),
                _ => field == "Enabled",
            }
    }
    pub fn options(self) -> &'static [&'static str] {
        match self {
            Self::Dial => &["Headphone Volume", "Microphone Volume"],
            Self::Tap => &["Mic Mute / Unmute", "Multi-Function"],
            Self::Gain => &["Off", "Digital Gain Limiter", "Auto Gain Control"],
            _ => &[],
        }
    }
    pub fn value(self, index: u8) -> Value {
        if self.options().is_empty() {
            Value::Toggle(index != 0)
        } else {
            Value::Seiren(self, index)
        }
    }
    pub fn index(self, value: Value) -> Option<u8> {
        match value {
            Value::Toggle(b) if self.options().is_empty() => Some(b.into()),
            Value::Seiren(s, i) if self == s && usize::from(i) < self.options().len() => Some(i),
            _ => None,
        }
    }
    pub fn initial(self) -> Value {
        self.value(u8::from(!matches!(self, Self::Gain | Self::HighPass)))
    }
    fn register(self) -> Register {
        match self {
            Self::Radio => Register::Radio,
            Self::Peak => Register::Peak,
            Self::Dial => Register::Dial,
            Self::Headphones => Register::Indicator(0),
            Self::Mic => Register::Indicator(1),
            Self::Mute => Register::Indicator(3),
            Self::Gate => Register::Input(2),
            Self::HighPass => Register::HighPass,
            Self::Tap => Register::Tap,
            Self::Gain => unreachable!("two audio modules"),
        }
    }
    fn current(self, l: &mut Link) -> Result<u8> {
        ensure!(l.pid == PID, "Wrong microphone connection");
        if self == Self::Gain {
            match (Register::Input(0).read(l)?, Register::Input(1).read(l)?) {
                (false, false) => Ok(0),
                (true, false) => Ok(1),
                (false, true) => Ok(2),
                _ => bail!("Unexpected gain mode. Both gain processors are active."),
            }
        } else {
            Ok(self.register().read(l)?.into())
        }
    }
    pub(super) fn read(self, l: &mut Link) -> Result<Value> {
        Ok(self.value(self.current(l)?))
    }
    pub(super) fn change(self, l: &mut Link, old: Value, new: Value) -> Result<()> {
        let a = self.index(old).context("Unexpected microphone setting")?;
        let b = self.index(new).context("Invalid microphone choice")?;
        ensure!(
            a != b && self.current(l)? == a,
            "Microphone setting changed. Refresh first."
        );
        if self != Self::Gain {
            return self.register().set(l, b != 0);
        }
        // Never enable a second processor while the first is active.
        if a != 0 {
            Register::Input(a - 1).set(l, false)?;
        }
        if b != 0 {
            ensure!(
                self.current(l)? == 0,
                "Gain control changed. Refresh first."
            );
            if let Err(problem) = Register::Input(b - 1).set(l, true) {
                // A failed response is not proof of a failed write.
                match self.current(l) {
                    Ok(now) if now == b => return Ok(()),
                    Ok(0) if a != 0 => {
                        Register::Input(a - 1).set(l, true).context(
                            "Check both gain processors. Could not restore the old setting.",
                        )?;
                        ensure!(self.current(l)? == a, "Gain setting could not be restored.");
                    }
                    Ok(0) => {}
                    _ => bail!(
                        "Could not confirm gain state. Refresh before trying again. {problem:#}"
                    ),
                }
                return Err(problem);
            }
        }
        ensure!(
            self.current(l)? == b,
            "Microphone did not confirm the gain setting."
        );
        Ok(())
    }
}
pub(super) fn controls() -> impl Iterator<Item = Control> {
    Field::ALL.into_iter().map(Control::Seiren)
}

#[derive(Clone, Copy)]
enum Register {
    Dial,
    Tap,
    Radio,
    Peak,
    HighPass,
    Indicator(u8),
    Input(u8),
}
impl Register {
    fn descriptor(self) -> (u8, u8, u8) {
        match self {
            Self::Radio => (8, 2, 2),
            Self::Peak => (8, 0x14, 2),
            // 056F loads rzDevice25AudioCamy. Its inherited getMicrophoneHPF
            // and setMicrophoneHPF take a profile and state (6259.a7744a10).
            // Do not copy the single-boolean V2 service call onto this route.
            Self::HighPass => (8, 0x15, 2),
            Self::Input(_) => (8, 0x16, 3),
            Self::Dial => (8, 0x18, 2),
            Self::Indicator(_) => (15, 0x12, 3),
            Self::Tap => (15, 0x13, 4),
        }
    }
    fn read(self, l: &mut Link) -> Result<bool> {
        let (class, id, len) = self.descriptor();
        // Only the selector bytes are echoed. The remaining bytes of a GET
        // are zero on the wire but hold the setting in the reply.
        let data = match self {
            Self::Indicator(n) | Self::Input(n) => {
                l.request(TX, class, id | 0x80, len, &[PROFILE, n])?
            }
            _ => l.request(TX, class, id | 0x80, len, &[PROFILE])?,
        };
        match (self, data.as_slice()) {
            (Self::Radio, [PROFILE, b @ (0 | 5)]) => Ok(*b == 5),
            (Self::Peak | Self::HighPass, [PROFILE, b @ 0..=1]) => Ok(*b == 1),
            (Self::Dial, [PROFILE, b @ 0..=1]) => Ok(*b == 0),
            (Self::Indicator(m) | Self::Input(m), [PROFILE, j, b @ 0..=1]) if m == *j => {
                Ok(*b == 1)
            }
            (Self::Tap, [PROFILE, b @ 1..=2, 0, 1]) => Ok(*b == 1),
            _ => bail!(
                "Unknown microphone reply to {class:02X}/{id:02X}. Refresh before changing this setting."
            ),
        }
    }
    fn set(self, l: &mut Link, on: bool) -> Result<()> {
        let (class, id, len) = self.descriptor();
        let data = match self {
            Self::Dial => [PROFILE, u8::from(!on), 0, 0],
            Self::Tap => [PROFILE, if on { 1 } else { 2 }, 0, 1],
            Self::Radio => [PROFILE, if on { 5 } else { 0 }, 0, 0],
            Self::Peak | Self::HighPass => [PROFILE, u8::from(on), 0, 0],
            Self::Input(n) | Self::Indicator(n) => [PROFILE, n, u8::from(on), 0],
        };
        let sent = l.request(TX, class, id, len, &data[..usize::from(len)]);
        let result = self.read(l);
        if matches!(result, Ok(v) if v==on) {
            return Ok(());
        }
        sent?;
        result?;
        bail!("The microphone did not confirm the new setting.")
    }
}

/// The short, numbered HID transport accepts only these selectors, lengths
/// and domains. In particular, never send arbitrary EQ presets or gestures.
pub(super) fn allowed(pid: u16, p: &[u8; 90]) -> bool {
    pid == PID
        && p[12..88].iter().all(|&b| b == 0)
        && matches!(
            p[5..12],
            [2, 8, 0x82 | 0x94 | 0x95 | 0x98, PROFILE, 0, 0, 0]
                | [2, 8, 2, PROFILE, 0 | 5, 0, 0]
                | [2, 8, 0x14 | 0x15 | 0x18, PROFILE, 0..=1, 0, 0]
                | [3, 8, 0x96, PROFILE, 0..=2, 0, 0]
                | [3, 8, 0x16, PROFILE, 0..=2, 0..=1, 0]
                | [3, 15, 0x92, PROFILE, 0 | 1 | 3, 0, 0]
                | [3, 15, 0x12, PROFILE, 0 | 1 | 3, 0..=1, 0]
                | [4, 15, 0x93, PROFILE, 0, 0, 0]
                | [4, 15, 0x13, PROFILE, 1..=2, 0, 1]
        )
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::link::Transport;
    use std::{cell::RefCell, collections::BTreeMap, rc::Rc};
    type History = Rc<RefCell<Vec<Vec<u8>>>>;
    struct Mic {
        values: BTreeMap<(u8, u8, u8), Vec<u8>>,
        last: [u8; 90],
        history: History,
        reject_auto: bool,
        bad_echo: bool,
    }
    impl Transport for Mic {
        fn send(&mut self, p: &[u8; 90]) -> Result<()> {
            ensure!(
                p[..5] == [0, TX, 0, 0, 0] && allowed(PID, p),
                "Unexpected packet"
            );
            self.last = *p;
            let (class, op) = (p[6], p[7] & 127);
            let key = (
                class,
                op,
                if matches!((class, op), (8, 22) | (15, 18)) {
                    p[9]
                } else {
                    0
                },
            );
            if p[7] < 128 {
                self.history
                    .borrow_mut()
                    .push(p[5..8 + p[5] as usize].to_vec());
                if !(self.reject_auto && key == (8, 22, 1) && p[10] == 1) {
                    self.values.insert(key, p[8..8 + p[5] as usize].to_vec());
                }
            } else if let Some(data) = self.values.get(&key) {
                self.last[8..8 + data.len()].copy_from_slice(data);
            } else if key == (15, 19, 0) {
                self.last[8..12].copy_from_slice(&[1, 2, 0, 1]);
            }
            if self.bad_echo {
                self.last[8] = 0;
            }
            self.last[0] = 2;
            self.last[88] = self.last[2..88].iter().fold(0, |c, &b| c ^ b);
            Ok(())
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            Ok(self.last)
        }
    }
    pub(in crate::catalog) fn simulated() -> Link {
        mic(false, false).0
    }

    fn mic(reject_auto: bool, bad_echo: bool) -> (Link, History) {
        let history = History::default();
        let io = Box::new(Mic {
            values: BTreeMap::new(),
            last: [0; 90],
            history: history.clone(),
            reject_auto,
            bad_echo,
        });
        (Link { pid: PID, io }, history)
    }

    #[test]
    fn only_the_declared_microphone_receives_broadcaster_settings() -> Result<()> {
        let (mut l, history) = mic(false, false);
        let product = &super::super::PRODUCTS[&PID];
        for field in Field::ALL {
            let c = Control::Seiren(field);
            assert!(product.controls.contains(&c));
            let before = c.read(&mut l)?;
            let target = field.value(u8::from(field.index(before) == Some(0)));
            assert!(super::super::saved::accepts(PID, field.label(), target));
            c.change(&mut l, before, target)?;
            assert_eq!(c.read(&mut l)?, target);
            assert!(c.change(&mut l, before, target).is_err());
        }
        assert_eq!(
            &*history.borrow(),
            &[
                vec![2, 8, 24, 1, 1],
                vec![4, 15, 19, 1, 1, 0, 1],
                vec![3, 8, 22, 1, 0, 1],
                vec![2, 8, 2, 1, 5],
                vec![3, 8, 22, 1, 2, 1],
                vec![2, 8, 20, 1, 1],
                vec![3, 15, 18, 1, 3, 1],
                vec![3, 15, 18, 1, 0, 1],
                vec![3, 15, 18, 1, 1, 1],
                vec![2, 8, 21, 1, 1]
            ]
        );
        Ok(())
    }
    #[test]
    fn high_pass_requires_a_profile_read_and_never_runs_on_reconnect() -> Result<()> {
        let field = Field::HighPass;
        assert!(!super::super::restore::eligible(
            PID,
            Control::Seiren(field)
        ));
        let (mut l, history) = mic(false, true);
        assert!(
            field
                .change(&mut l, field.value(0), field.value(1))
                .is_err()
        );
        assert!(history.borrow().is_empty());

        let (mut l, history) = mic(false, false);
        field.change(&mut l, field.value(0), field.value(1))?;
        field.change(&mut l, field.value(1), field.value(0))?;
        assert_eq!(
            &*history.borrow(),
            &[vec![2, 8, 21, 1, 1], vec![2, 8, 21, 1, 0]]
        );
        for (cmd, n, ok) in [
            (149, 0, true),
            (149, 1, false),
            (21, 0, true),
            (21, 1, true),
            (21, 2, false),
        ] {
            let mut p = [0; 90];
            p[5..10].copy_from_slice(&[2, 8, cmd, 1, n]);
            assert_eq!(allowed(PID, &p), ok);
            for other in [0x542, 0x543, 0x56a, 0x58e, 0x5a6] {
                assert!(!allowed(other, &p));
            }
            p[8] = 0;
            assert!(!allowed(PID, &p));
        }
        Ok(())
    }
    #[test]
    fn gain_restore_never_combines_processors() -> Result<()> {
        for fail in [false, true] {
            let (mut l, history) = mic(fail, false);
            let gain = Field::Gain;
            gain.change(&mut l, gain.value(0), gain.value(1))?;
            let res = gain.change(&mut l, gain.value(1), gain.value(2));
            assert_eq!(res.is_err(), fail);
            assert_eq!(gain.current(&mut l)?, if fail { 1 } else { 2 });
            let writes = history.borrow();
            assert_eq!(writes[1], [3, 8, 22, 1, 0, 0]);
            assert_eq!(writes[2], [3, 8, 22, 1, 1, 1]);
            assert_eq!(writes.len(), if fail { 4 } else { 3 });
            if fail {
                assert_eq!(writes[3], writes[0]);
            }
        }
        Ok(())
    }
    #[test]
    fn wrong_profile_module_and_unknown_values_cannot_be_written() {
        let (mut l, history) = mic(false, true);
        for f in Field::ALL {
            assert!(f.change(&mut l, f.value(0), f.value(1)).is_err());
        }
        assert!(history.borrow().is_empty());
        let mut p = [0; 90];
        p[5..11].copy_from_slice(&[3, 15, 18, 1, 0, 1]);
        assert!(allowed(PID, &p));
        assert!(!allowed(0x58e, &p));
        for (byte, n) in [(5, 4), (6, 8), (8, 0), (9, 2), (10, 3), (11, 1), (44, 1)] {
            let mut other = p;
            other[byte] = n;
            assert!(!allowed(PID, &other));
        }
        assert!(!super::super::saved::accepts(
            PID,
            Field::Dial.label(),
            Field::Gain.initial()
        ));
        assert!(!super::super::saved::accepts(
            PID,
            Field::Tap.label(),
            Field::Tap.value(2)
        ));
    }
}
