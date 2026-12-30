use super::*;
use crate::catalog::{PRODUCTS, restore, saved};

const LEVELS: [u8; 5] = [10, 20, 30, 40, 59];
const MUTED: [u8; 5] = [1, 0, 1, 0, 1];

fn report(io: &mut Script, levels: [u8; 5], muted: [u8; 5]) {
    for (cmd, values) in [(11, levels), (38, muted)] {
        let mut data = [0; 17];
        data[..2].copy_from_slice(&[90, cmd]);
        data[6..=10].copy_from_slice(&values);
        io.expect(&[90, cmd], 17);
        io.respond(&data, 17);
    }
}

fn change(mut io: Script, setting: Setting, next: Value) -> Result<()> {
    let state = ripsaw::read(&mut io)?;
    let mut baseline = vec![];
    state.record(&mut baseline)?;
    let pid = 0xd03;
    Session {
        pid,
        device: Device::route(pid)?.0,
        io: Box::new(io),
        baseline,
        bank: None,
    }
    .apply(Change {
        pid,
        control: Control::Sound(setting),
        previous: state.field(setting)?,
        next,
    })
}

#[test]
fn ripsaw_monitoring_controls_are_individually_reviewed_and_typed() {
    let p = &PRODUCTS[&0xd03];
    assert_eq!(p.controls.len(), 8);
    for &s in ripsaw::FIELDS {
        let control = Control::Sound(s);
        assert!(p.controls.contains(&control));
        assert!(!restore::eligible(p.pid, control));
        let mute = matches!(s, Setting::Mute(_));
        assert_eq!(saved::accepts(p.pid, s.label(), Value::Toggle(true)), mute);
        assert_eq!(saved::accepts(p.pid, s.label(), Value::Monitor(0)), !mute);
        assert!(!saved::accepts(p.pid, s.label(), Value::Monitor(101)));
    }
}

#[test]
fn ripsaw_writes_only_the_selected_channel_and_keeps_mutes() {
    for (s, cmd, index) in [
        (Setting::Master, 12, 1),
        (Setting::Mic, 13, 0),
        (Setting::Hdmi, 14, 2),
        (Setting::Pc, 15, 3),
    ] {
        let mut io = Script::default();
        report(&mut io, LEVELS, MUTED);
        report(&mut io, LEVELS, MUTED);
        io.expect(&[90, cmd, 0, 0, 0, 0, 0, 75], 17);
        io.respond(&[90, cmd], 17);
        let mut level = LEVELS;
        level[index] = 75;
        report(&mut io, level, MUTED);
        change(io, s, Value::Monitor(75)).unwrap();
    }
}

#[test]
fn ripsaw_mute_and_unmute_preserve_levels_and_fresh_pc_mic_state() {
    for (ch, index) in [
        (Channel::Master, 1),
        (Channel::Mic, 0),
        (Channel::Hdmi, 2),
        (Channel::Pc, 3),
    ] {
        for on in [true, false] {
            let mut io = Script::default();
            let mut previous = MUTED;
            previous[index] = (!on).into();
            report(&mut io, LEVELS, previous);
            previous[4] = on.into();
            let mut levels = LEVELS;
            levels[4] = 88;
            report(&mut io, levels, previous);
            let mut expected = previous;
            expected[index] = on.into();
            let [mic, master, hdmi, pc, pc_mic] = expected;
            io.expect(&[90, 39, 0, 0, 0, 0, 0, mic, master, hdmi, pc, pc_mic], 17);
            io.respond(&[90, 39], 17);
            report(&mut io, levels, expected);
            change(io, Setting::Mute(ch), Value::Toggle(on)).unwrap();
        }
    }
}

#[test]
fn ripsaw_refuses_stale_siblings_malformed_mutes_and_wrong_types() {
    let change_mic = |io| change(io, Setting::Mute(Channel::Mic), Value::Toggle(false));
    for (levels, mutes) in [
        ([10, 20, 31, 40, 59], MUTED),
        (LEVELS, [1, 0, 1, 1, 1]),
        (LEVELS, [1, 0, 1, 0, 2]),
        (LEVELS, [1, 0, 255, 0, 1]),
    ] {
        let mut io = Script::default();
        report(&mut io, LEVELS, MUTED);
        report(&mut io, levels, mutes);
        assert!(change_mic(io).is_err());
    }
    for (s, v) in [
        (Setting::Mute(Channel::Mic), Value::Monitor(0)),
        (Setting::Mic, Value::Toggle(false)),
        (Setting::Master, Value::Monitor(101)),
    ] {
        let mut io = Script::default();
        report(&mut io, LEVELS, MUTED);
        report(&mut io, LEVELS, MUTED);
        assert!(change(io, s, v).is_err());
    }
    for (cmd, len) in [(38, 16), (39, 17)] {
        let mut io = Script::default();
        io.expect(&[90, 11], 17);
        io.respond(&[90, 11], 17);
        io.expect(&[90, 38], 17);
        io.respond(&[90, cmd], len);
        assert!(change_mic(io).is_err());
    }
}

#[test]
fn ripsaw_reports_lost_ack_or_changed_state_without_retry() {
    for (levels, muted) in [
        (LEVELS, MUTED),
        (LEVELS, [0, 0, 1, 0, 0]),
        ([20, 20, 30, 40, 59], [0, 0, 1, 0, 1]),
        (LEVELS, [0, 1, 1, 0, 1]),
        ([0; 5], [0; 5]),
    ] {
        let mut io = Script::default();
        report(&mut io, LEVELS, MUTED);
        report(&mut io, LEVELS, MUTED);
        io.expect(&[90, 39, 0, 0, 0, 0, 0, 0, 0, 1, 0, 1], 17);
        if levels == [0; 5] {
            io.fail_after_write = Some(vec![90, 39]);
        } else {
            io.respond(&[90, 39], 17);
            report(&mut io, levels, muted);
        }
        assert!(change(io, Setting::Mute(Channel::Mic), Value::Toggle(false)).is_err());
    }
}
