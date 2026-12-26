//! Single-setting audio reports. The 4.0 bus includes a profile selector.
//! ProtocolAudio uses a one-byte payload and its own command numbers.
use super::{Control, Link, Value, audio, sidetone};
use anyhow::{Context, Result, bail, ensure};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    AutoPause,
    Gestures,
    Call,
    Latency,
    Source,
    NommoSource,
    BluetoothSwitch,
    Output,
    Spatial,
    Normalize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Mode {
    Combine,
    Lower,
    Mute,
    Always,
    Smart,
    Range,
    Usb,
    Aux,
    Bluetooth,
    Optical,
    Soundbar,
    Headset,
    Stereo,
    VirtualHeadset,
    VirtualSpeaker,
    RoomFill,
}
impl Mode {
    pub fn label(self) -> &'static str {
        use Mode::*;
        match self {
            Combine => "Combine 2.4GHz and Bluetooth",
            Lower => "Lower 2.4GHz volume",
            Mute => "Mute 2.4GHz volume",
            Always => "Always On",
            Smart => "Smart Switcher",
            Range => "Always Off",
            Usb => "USB",
            Aux => "AUX",
            Bluetooth => "Bluetooth",
            Optical => "Optical",
            Soundbar => "Soundbar",
            Headset => "Headset",
            Stereo => "Stereo",
            VirtualHeadset => "THX Spatial Audio Virtual Headset",
            VirtualSpeaker => "THX Spatial Audio Virtual Speaker",
            RoomFill => "Room Fill",
        }
    }
    fn raw(self) -> Option<u8> {
        use Mode::*;
        Some(match self {
            Combine | Range | Soundbar | Stereo => 0,
            Lower | Always | Optical | Headset | VirtualHeadset => 1,
            Mute | Aux | VirtualSpeaker => 2,
            Bluetooth | RoomFill => 3,
            Usb => 4,
            Smart => return None,
        })
    }
    pub fn latency(game: bool) -> Self {
        if game { Self::Always } else { Self::Range }
    }
}
const FIELDS: [Field; 10] = [
    Field::AutoPause,
    Field::Gestures,
    Field::Call,
    Field::Latency,
    Field::Source,
    Field::NommoSource,
    Field::BluetoothSwitch,
    Field::Output,
    Field::Spatial,
    Field::Normalize,
];
pub(super) fn controls(pid: u16) -> impl Iterator<Item = Control> {
    FIELDS
        .into_iter()
        .filter(move |f| f.supported(pid))
        .map(Control::Listening)
}
impl Field {
    pub fn supported(self, pid: u16) -> bool {
        match self {
            Self::AutoPause | Self::Gestures => audio::earbuds(pid),
            Self::Latency => sidetone::only_level(pid),
            Self::Call => Self::Latency.supported(pid) || matches!(pid, 0x592 | 0x593),
            Self::Source => matches!(pid, 0x5ab | 0x5ad),
            Self::NommoSource => pid == 0x518,
            Self::Output | Self::Spatial | Self::Normalize => pid == 0x548,
            Self::BluetoothSwitch => {
                // 055A echoes arbitrary 08/8A arguments (#38). It cannot
                // establish the live source or verify a USB-disconnecting SET.
                matches!(pid, 0x548 | 0x54a | 0x55c | 0x55e | 0x570) || audio::earbuds(pid)
            }
        }
    }
    pub fn group(self) -> &'static str {
        match self {
            Self::AutoPause => "Auto Pause",
            Self::Gestures => "Gestures",
            Self::Call => "In-Call Audio Mix",
            Self::Latency => "Ultra-Low Latency",
            Self::Source => "Primary Input Source",
            Self::NommoSource | Self::BluetoothSwitch => "Input Source",
            Self::Output => "Soundbar / Headset Toggle",
            Self::Spatial => "Audio Modes",
            Self::Normalize => "Sound Normalization",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::AutoPause | Self::Gestures | Self::Normalize => "Enabled",
            Self::Output => "Output",
            Self::Call => self.group(),
            Self::Latency | Self::Spatial => "Mode",
            Self::Source | Self::NommoSource | Self::BluetoothSwitch => "Input Source",
        }
    }
    pub fn tab(self) -> &'static str {
        match self {
            Self::Normalize => "EQ",
            Self::Spatial | Self::Output => "Sound",
            _ if self.input() => "Sound",
            _ => "Enhancement",
        }
    }
    pub fn choices(self) -> &'static [Mode] {
        use Mode::*;
        match self {
            Self::AutoPause | Self::Gestures | Self::Normalize => &[],
            Self::Output => &[Soundbar, Headset],
            Self::Spatial => &[Stereo, VirtualHeadset, VirtualSpeaker, RoomFill],
            Self::Call => &[Combine, Lower, Mute],
            Self::Latency => &[Always, Smart, Range],
            Self::Source => &[Usb, Aux, Bluetooth],
            Self::NommoSource => &[Usb, Bluetooth, Aux, Optical],
            Self::BluetoothSwitch => &[Usb, Bluetooth],
        }
    }
    pub fn base(self) -> Option<Value> {
        match self {
            Self::Source | Self::NommoSource | Self::BluetoothSwitch => None,
            Self::AutoPause | Self::Gestures => Some(Value::Toggle(true)),
            Self::Call => Some(Value::AudioMode(Mode::Combine)),
            Self::Latency => Some(Value::AudioMode(Mode::Smart)),
            Self::Output => Some(Value::AudioMode(Mode::Soundbar)),
            Self::Spatial => Some(Value::AudioMode(Mode::Stereo)),
            Self::Normalize => Some(Value::Toggle(false)),
        }
    }
    pub fn accepts(self, v: Value) -> bool {
        match v {
            Value::AudioMode(m) if self == Self::BluetoothSwitch => m == Mode::Bluetooth,
            Value::AudioMode(m) => self.choices().contains(&m),
            Value::Toggle(_) => self.choices().is_empty(),
            _ => false,
        }
    }
    pub fn op(self) -> u8 {
        match self {
            Self::AutoPause => 30,
            Self::Gestures => 34,
            Self::Call => 11,
            Self::Latency => 14,
            Self::Source | Self::BluetoothSwitch => 18,
            Self::NommoSource => 10,
            Self::Spatial => 16,
            Self::Output => 17,
            Self::Normalize => 18,
        }
    }
    pub fn from_op(pid: u16, op: u8) -> Option<Self> {
        FIELDS
            .into_iter()
            .find(|s| s.op() == op && s.supported(pid))
    }
    pub fn decode(self, b: u8) -> Option<Value> {
        if self.choices().is_empty() {
            (b <= 1).then_some(Value::Toggle(b == 1))
        } else {
            self.choices()
                .iter()
                .copied()
                .find(|m| m.raw() == Some(b))
                .map(Value::AudioMode)
        }
    }
    pub fn input(self) -> bool {
        matches!(
            self,
            Self::Source | Self::NommoSource | Self::BluetoothSwitch
        )
    }
    // The older Noa and Nommo Pro use profile zero. The newer 2.5
    // products send the same class 8 opcode with profile one. Only
    // the 4.0 Mako and Hammerhead use class 24.
    fn address(self, pid: u16) -> [u8; 3] {
        // 08/11 selects the speaker output on bank 1. Both spatial
        // and night EQ live in bank 0, independent of the input selector.
        if matches!(self, Self::Spatial | Self::Output | Self::Normalize) {
            [8, self.op(), u8::from(self == Self::Output)]
        } else if matches!(self, Self::NommoSource | Self::BluetoothSwitch) && !audio::earbuds(pid)
        {
            [8, 10, u8::from(!matches!(pid, 0x518 | 0x548 | 0x54a))]
        } else {
            [24, self.op(), 1]
        }
    }
    pub(super) fn allowed(pid: u16, p: &[u8; 90]) -> bool {
        if pid == 0x548
            && p[10..88].iter().all(|&b| b == 0)
            && matches!(
                p[5..10],
                [2, 8, 0x90 | 0x92, 0, 0]
                    | [2, 8, 0x91, 1, 0]
                    | [2, 8, 16, 0, 0..=3]
                    | [2, 8, 17, 1, 0..=1]
                    | [2, 8, 18, 0, 0..=1]
            )
        {
            return true;
        }
        let field = Self::BluetoothSwitch;
        if !field.supported(pid) || audio::earbuds(pid) || p[10..88].iter().any(|&b| b != 0) {
            return false;
        }
        let [class, op, id] = field.address(pid);
        p[5..7] == [2, class]
            && p[8] == id
            && ((p[7] == op | 128 && p[9] == 0) || (p[7] == op && p[9] == 3))
    }
    pub(super) fn read(self, l: &mut Link) -> Result<Value> {
        ensure!(self.supported(l.pid), "Unsupported audio function");
        let [class, op, id] = self.address(l.pid);
        match l.request(31, class, op | 128, 2, &[id])?.as_slice() {
            &[echo, b] if echo == id => self.decode(b).context("Unexpected audio setting"),
            _ => bail!("Incorrect audio selector or length"),
        }
    }
    pub(super) fn write(self, l: &mut Link, v: Value) -> Result<()> {
        ensure!(
            self.supported(l.pid) && self.accepts(v),
            "Invalid audio setting"
        );
        let raw = match v {
            Value::Toggle(on) => u8::from(on),
            Value::AudioMode(m) => m.raw().context("Select a hardware latency mode")?,
            _ => bail!("Invalid audio value"),
        };
        let [class, op, id] = self.address(l.pid);
        l.request(31, class, op, 2, &[id, raw])?;
        Ok(())
    }
}

// A game rule is scoped to a live USB session. Logical Smart is never sent
// as a third firmware value. The last verified raw reading remains the edit
// guard for both the next transition and the restore on application exit.
const LATENCY: Control = Control::Listening(Field::Latency);
#[derive(Debug, Clone, Copy)]
pub struct Guarded {
    pid: u16,
    initial: Mode,
    current: Mode,
}

impl Guarded {
    pub fn select(
        session: &mut super::Session,
        prior: Option<Self>,
        change: super::Change,
        game: bool,
    ) -> Result<Option<Self>> {
        let pid = change.pid;
        let (Value::AudioMode(previous), Value::AudioMode(mode)) = (change.previous, change.next)
        else {
            bail!("Invalid latency selection")
        };
        ensure!(
            change.control == LATENCY
                && Field::Latency.supported(pid)
                && Field::Latency.accepts(change.previous)
                && Field::Latency.accepts(change.next),
            "Invalid latency selection"
        );
        let mut rule = match prior {
            Some(rule) if previous == Mode::Smart && rule.pid == pid => rule,
            None if previous != Mode::Smart => Self {
                pid,
                initial: previous,
                current: previous,
            },
            _ => bail!("Latency mode changed. Refresh the headset."),
        };
        rule.set(
            session,
            if mode == Mode::Smart {
                Mode::latency(game)
            } else {
                mode
            },
        )?;
        Ok((mode == Mode::Smart).then_some(rule))
    }

    pub fn overlay(self, rows: &mut super::Readings) -> bool {
        if let Some((_, Ok(actual))) = rows.iter_mut().find(|(c, _)| *c == LATENCY)
            && *actual == Value::AudioMode(self.current)
        {
            *actual = Value::AudioMode(Mode::Smart);
            true
        } else {
            false
        }
    }
    fn set(&mut self, session: &mut super::Session, target: Mode) -> Result<()> {
        let (link, allowed) = session.0.as_mut().context("Read the headset first")?;
        ensure!(link.pid == self.pid, "Headset connection changed");
        let old = Value::AudioMode(self.current);
        let saved = allowed
            .iter_mut()
            .find(|(c, v)| *c == LATENCY && *v == old)
            .context("Read latency mode again")?;
        if target == self.current {
            ensure!(LATENCY.read(link)? == old, "Headset latency changed");
        } else {
            let new = Value::AudioMode(target);
            LATENCY.change(link, old, new)?;
            self.current = target;
            saved.1 = new;
        }
        Ok(())
    }
    /// Verify the old rule after a rejected selection without writing.
    pub fn verify_current(&self, session: &mut super::Session) -> Result<()> {
        let mut copy = *self;
        copy.set(session, self.current)
    }

    pub fn transition(&mut self, session: &mut super::Session, game: bool) -> Result<()> {
        self.set(session, Mode::latency(game))
    }
    pub fn finish(mut self, session: &mut super::Session) -> Result<()> {
        if self.initial != self.current {
            self.set(session, self.initial)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{Change, Session, tests::fake};
    const PID: u16 = 0x576;
    fn session() -> Session {
        Session::from_controls(
            fake(PID),
            vec![(LATENCY, Value::AudioMode(Mode::Always))],
            None,
        )
    }
    fn select(before: Mode, next: Mode) -> Change {
        Change {
            pid: PID,
            control: LATENCY,
            previous: Value::AudioMode(before),
            next: Value::AudioMode(next),
        }
    }
    fn live(s: &mut Session) -> Result<Value> {
        LATENCY.read(&mut s.0.as_mut().unwrap().0)
    }
    #[test]
    fn soundbar_output_modes_use_independent_selectors_and_domains() -> Result<()> {
        use crate::catalog::{PRODUCTS, saved};
        use Mode::*;
        let mut l = fake(0x548);
        for (f, next) in [
            (Field::Spatial, Value::AudioMode(RoomFill)),
            (Field::Output, Value::AudioMode(Headset)),
            (Field::Normalize, Value::Toggle(true)),
        ] {
            let c = Control::Listening(f);
            assert!(PRODUCTS[&l.pid].controls.contains(&c));
            assert!(saved::accepts(l.pid, c.label(), next));
            for pid in [0x532, 0x54a, 0x55c, 0x5a3] {
                assert!(!f.supported(pid));
                assert!(!PRODUCTS[&pid].controls.contains(&c));
            }
            let before = c.read(&mut l)?;
            assert_eq!(Some(before), f.base());
            assert!(
                c.change(&mut l, before, Value::AudioMode(Bluetooth))
                    .is_err()
            );
            c.change(&mut l, before, next)?;
            assert_eq!(c.read(&mut l)?, next);
            assert!(c.change(&mut l, before, next).is_err());
        }
        Ok(())
    }
    #[test]
    fn source_uses_live_selector_only_and_bluetooth_is_one_way() -> Result<()> {
        use crate::catalog::PRODUCTS;
        for (pid, target) in [
            (0x518, 0),
            (0x548, 0),
            (0x54a, 0),
            (0x55c, 1),
            (0x55e, 1),
            (0x570, 1),
        ] {
            let f = if pid == 0x518 {
                Field::NommoSource
            } else {
                Field::BluetoothSwitch
            };
            let control = Control::Listening(f);
            assert!(PRODUCTS[&pid].controls.contains(&control));
            assert!(control.live_only() && f.base().is_none());
            let mut l = fake(pid);
            assert_eq!(control.read(&mut l)?, Value::AudioMode(Mode::Usb));
            let mut current = Mode::Usb;
            for next in [Mode::Bluetooth, Mode::Optical, Mode::Usb, Mode::Aux] {
                let result =
                    control.change(&mut l, Value::AudioMode(current), Value::AudioMode(next));
                if f == Field::NommoSource || next == Mode::Bluetooth {
                    result?;
                    current = next;
                } else {
                    assert!(result.is_err());
                }
                assert_eq!(control.read(&mut l)?, Value::AudioMode(current));
            }
            if pid == 0x518 {
                continue;
            }
            let mut write = [0; 90];
            write[5..10].copy_from_slice(&[2, 8, 10, target, 3]);
            assert!(Field::allowed(pid, &write));
            assert!(!Field::allowed(0x532, &write));
            write[8] ^= 1;
            assert!(!Field::allowed(pid, &write));
            write[8] = target;
            write[9] = 4;
            assert!(!Field::allowed(pid, &write));
        }
        Ok(())
    }
    #[test]
    fn smart_switcher_keeps_the_logical_choice_and_restores_on_exit() -> Result<()> {
        let mut s = session();
        let mut g =
            Guarded::select(&mut s, None, select(Mode::Always, Mode::Smart), false)?.unwrap();
        for playing in [false, true, true, false] {
            g.transition(&mut s, playing)?;
            let actual = live(&mut s)?;
            assert_eq!(actual, Value::AudioMode(Mode::latency(playing)));
            let mut rows = vec![(LATENCY, Ok(actual))];
            assert!(g.overlay(&mut rows));
            assert_eq!(rows[0].1, Ok(Value::AudioMode(Mode::Smart)));
        }
        g.finish(&mut s)?;
        assert_eq!(live(&mut s)?, Value::AudioMode(Mode::Always));
        Ok(())
    }
    #[test]
    fn smart_switcher_never_overwrites_manual_or_external_choices() -> Result<()> {
        let mut s = session();
        let g = Guarded::select(&mut s, None, select(Mode::Always, Mode::Smart), true)?;
        assert!(Guarded::select(&mut s, g, select(Mode::Smart, Mode::Range), true)?.is_none());
        let mut g = Guarded::select(&mut s, None, select(Mode::Range, Mode::Smart), true)?.unwrap();
        let l = &mut s.0.as_mut().unwrap().0;
        LATENCY.change(
            l,
            Value::AudioMode(Mode::Always),
            Value::AudioMode(Mode::Range),
        )?;
        assert!(g.transition(&mut s, false).is_err());
        assert!(g.finish(&mut s).is_err());
        assert_eq!(live(&mut s)?, Value::AudioMode(Mode::Range));
        Ok(())
    }
}
