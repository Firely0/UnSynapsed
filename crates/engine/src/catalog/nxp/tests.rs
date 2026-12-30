use super::*;
use std::{collections::VecDeque, io};

#[derive(Default)]
struct Script {
    input: VecDeque<u8>,
    sent: Vec<Vec<u8>>,
}
impl Read for Script {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        let n = b.len().min(3).min(self.input.len());
        assert!(n > 0, "Unexpected read");
        for next in &mut b[..n] {
            *next = self.input.pop_front().unwrap();
        }
        Ok(n)
    }
}
impl Write for Script {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.sent.push(b.to_vec());
        Ok(b.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
impl Script {
    fn link(&mut self, status: u8) {
        self.input.extend([4, 14, 5, 1, 154, 252, 0, status]);
    }
    fn reply(&mut self, op: u8, set: bool, body: &[u8]) {
        self.input.extend([
            4,
            14,
            (7 + body.len()) as u8,
            1,
            243,
            255,
            0,
            2,
            if set { 33 } else { 32 },
            op,
        ]);
        self.input.extend(body.iter().copied());
    }
    fn prepare(&mut self) {
        self.link(2);
        self.reply(33, false, b"AB123456\0");
    }
}
fn action() -> Change {
    Change {
        pid: 0x52c,
        control: Control::Sound(Haptic),
        previous: Value::Haptics {
            enabled: true,
            level: 2,
        },
        next: Value::Haptics {
            enabled: true,
            level: 3,
        },
    }
}
fn headset() -> Headset {
    Headset {
        serial: b"AB123456".to_vec(),
        values: vec![(Query::Intensity, State::Intensity(true, 2))],
    }
}
#[test]
fn presence_checks_only_the_link_and_rejects_unverified_disconnects() {
    for state in [0, 1, 2, 3] {
        let mut s = Script::default();
        s.link(state);
        assert_eq!(
            Board(&mut s).online().ok(),
            (state <= 2).then_some(state != 0)
        );
        assert_eq!(s.sent, [vec![1, 154, 252, 0]]);
    }
    let mut s = Script::default();
    s.input.extend([4, 14, 5, 1, 154, 252, 1, 0]);
    assert!(Board(&mut s).online().is_err());
}

#[test]
fn asynchronous_events_are_never_treated_as_acknowledgements() {
    let mut s = Script::default();
    s.prepare();
    s.reply(64, false, &[144, 1, 0, 1, 3]);
    s.reply(64, false, &[139, 1, 0, 1, 2]);
    s.reply(64, true, &[138, 1]);
    s.reply(64, false, &[139, 1, 0, 1, 3]);
    headset().change(&mut s, action()).unwrap();
    assert!(s.input.is_empty());
    assert_eq!(s.sent.len(), 5);
    assert_eq!(s.sent[0], [1, 154, 252, 0]);
    assert_eq!(&s.sent[2][..8], &[1, 243, 255, 24, 2, 32, 64, 139]);
    assert_eq!(
        &s.sent[3][..11],
        &[1, 243, 255, 24, 2, 33, 64, 138, 0, 1, 3]
    );
    for frame in &s.sent[1..] {
        assert_eq!(frame[7..].iter().copied().fold(0u8, u8::wrapping_add), 0);
    }
}
#[test]
fn changed_serial_wrong_setting_or_asleep_never_reach_a_set() {
    for mode in 0..4 {
        let mut s = Script::default();
        match mode {
            0 => s.link(0),
            1 => {
                s.link(1);
                s.reply(33, false, b"XY999999\0");
            }
            2 => {
                s.prepare();
                s.reply(64, false, &[139, 1, 0, 1, 1]);
            }
            _ => {
                s.prepare();
                s.reply(64, false, &[139, 0, 0, 1, 2]);
            }
        }
        assert!(headset().change(&mut s, action()).is_err());
        assert!(s.sent.iter().all(|f| f.get(5) != Some(&33)));
    }
    let mut s = Script::default();
    let mut c = action();
    c.next = Value::Haptics {
        enabled: true,
        level: 4,
    };
    assert!(headset().change(&mut s, c).is_err());
    assert!(s.sent.is_empty());
}
#[test]
fn every_serial_field_has_a_bounded_payload_and_preserves_its_neighbour() {
    let mut s = Script::default();
    s.prepare();
    s.reply(36, false, &[5, 0, 0, 86]);
    s.reply(64, false, &[141, 1, 0, 0, 1, 1, 1, 2, 3, 0, 0, 0, 0]);
    s.reply(64, false, &[143, 1, 0, 0, 127]);
    s.reply(64, false, &[139, 1, 0, 1, 2]);
    s.reply(37, false, &[0, 1]);
    s.reply(38, false, &[1, 132, 3]);
    let (h, rows) = Headset::inspect(&mut s, 0x52c).unwrap();
    assert_eq!(rows.len(), 8);
    assert!(rows.iter().all(|(_, v)| v.is_ok()), "{rows:?}");
    assert_eq!(
        rows[0].1,
        Ok(Value::Battery(86, crate::catalog::Charge::Known(true)))
    );
    assert_eq!(rows[1].1, Ok(Value::NxpLight(Effect::Static([1, 2, 3]))));
    assert!(s.input.is_empty());
    s.prepare();
    s.reply(38, false, &[1, 132, 3]);
    s.reply(38, true, &[0, 132, 3]);
    s.reply(38, false, &[0, 132, 3]);
    h.change(
        &mut s,
        Change {
            control: Control::Sound(Power),
            previous: Value::Toggle(true),
            next: Value::Toggle(false),
            ..action()
        },
    )
    .unwrap();
    assert_eq!(&s.sent[s.sent.len() - 2][5..10], &[33, 38, 0, 132, 3]);
    for fx in [
        Effect::Off,
        Effect::Static([1, 2, 3]),
        Effect::Breathing(Palette::Random),
        Effect::Breathing(Palette::Pair([1, 2, 3], [4, 5, 6])),
        Effect::Meter(1),
        Effect::Spectrum,
        Effect::Frame([45, 67, 89], [42, 69, 9]),
    ] {
        assert_eq!(Effect::decode(&fx.payload()).unwrap(), fx);
    }
}

#[test]
fn external_meter_interval_can_be_replaced_but_not_injected() {
    let external = Effect::Meter(255);
    let prior = State::Color(Effect::decode(&external.payload()).unwrap());
    let patch = |before, after| Change {
        pid: 0x52d,
        control: Control::NxpLight,
        previous: Value::NxpLight(before),
        next: Value::NxpLight(after),
    };
    assert_eq!(
        prior.patch(patch(external, Effect::Meter(1))).unwrap(),
        State::Color(Effect::Meter(1))
    );
    for n in [0, 2, 255] {
        assert!(
            State::Color(Effect::Off)
                .patch(patch(Effect::Off, Effect::Meter(n)))
                .is_err()
        );
    }
}

#[test]
fn lighting_handoff_preserves_headset_brightness_and_allows_haptics() -> Result<()> {
    use std::sync::{Arc, atomic::AtomicBool};
    let blocked = Arc::new(AtomicBool::new(true));
    let mut script = Script::default();
    let mut device = headset();
    device.values.push((Query::Level, State::Level(127)));
    script.prepare();
    script.reply(64, false, &[143, 1, 0, 0, 127]);
    script.prepare();
    script.reply(64, false, &[139, 1, 0, 1, 2]);
    script.reply(64, true, &[138, 1]);
    script.reply(64, false, &[139, 1, 0, 1, 3]);
    crate::catalog::scenes::with_management(&blocked, || {
        let level = Change {
            control: Control::Sound(Light),
            previous: Value::Brightness(127),
            next: Value::Brightness(56),
            ..action()
        };
        let error = device.change(&mut script, level).unwrap_err();
        assert_eq!(
            error.to_string(),
            crate::catalog::scenes::MANAGEMENT_DISABLED
        );
        device.change(&mut script, action())
    })?;
    assert_eq!(script.sent.len(), 8);
    assert!(script.input.is_empty());
    Ok(())
}
