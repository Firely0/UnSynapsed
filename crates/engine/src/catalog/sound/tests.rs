use super::*;
use std::collections::VecDeque;

#[derive(Default)]
pub(super) struct Script {
    inputs: VecDeque<Vec<u8>>,
    writes: VecDeque<Vec<u8>>,
    pending: VecDeque<Vec<u8>>,
    fail_after_write: Option<Vec<u8>>,
}
impl Script {
    pub(super) fn expect(&mut self, frame: &[u8], len: usize) {
        let mut data = frame.to_vec();
        data.resize(len, 0);
        self.writes.push_back(data)
    }
    pub(super) fn respond(&mut self, frame: &[u8], len: usize) {
        let mut data = frame.to_vec();
        data.resize(len, 0);
        self.inputs.push_back(data)
    }
    fn run(self, pid: u16, setting: Setting, previous: Value, next: Value) -> Result<()> {
        Session {
            pid,
            device: Device::route(pid)?.0,
            io: Box::new(self),
            bank: None,
            baseline: vec![(setting, previous)],
        }
        .apply(Change {
            pid,
            control: Control::Sound(setting),
            previous,
            next,
        })
    }
}

impl Reports for Script {
    fn feature(&mut self, data: &mut [u8], read: bool) -> Result<()> {
        if !read {
            return self.output(data);
        }
        let reply = self.inputs.pop_front().expect("unexpected feature read");
        ensure!(reply.len() == data.len(), "Incomplete feature reply");
        assert_eq!(reply[0], data[0]);
        data.copy_from_slice(&reply);
        Ok(())
    }
    fn status(&mut self, data: &mut [u8; 64]) -> Result<()> {
        self.feature(data, true)
    }
    fn output(&mut self, data: &[u8]) -> Result<()> {
        assert_eq!(self.writes.pop_front().expect("unexpected write"), data);
        if self
            .fail_after_write
            .as_ref()
            .is_some_and(|prefix| data.starts_with(prefix))
        {
            self.fail_after_write = None;
            bail!("simulated timeout")
        }
        Ok(())
    }
    fn input(&mut self, timeout: i32) -> Result<Vec<u8>> {
        if timeout == 0 {
            return Ok(self.pending.pop_front().unwrap_or_default());
        }
        Ok(self.inputs.pop_front().expect("unexpected interrupt read"))
    }
}
impl Drop for Script {
    fn drop(&mut self) {
        if !thread::panicking() {
            assert!(
                self.writes.is_empty() && self.inputs.is_empty() && self.pending.is_empty(),
                "incomplete exchange"
            );
        }
    }
}

#[test]
fn firmware_uses_the_current_target_without_sending_a_mode_change() {
    use crate::catalog::firmware::Component;
    for headset in [true, false] {
        for wrong in [false, true] {
            let mut script = Script::default();
            script.expect(&[2, 128, 6, 0, 0, 80, 65, 14, 0, 1, 224], 64);
            script.respond(&[2, b'O'], 64);
            script.respond(
                &[2, 12, 80, 73, 14, 0, 0, 0, 0, 0, 2, 0, 224, headset as u8],
                64,
            );
            let (prefix, expected) = if headset {
                script.expect(&[2, 128, 8, 0, 0, 80, 65, 8, 0, 3, 2, 0, 0], 64);
                ([2, 1, 24], Component::Device([2, 2, 0, 0]))
            } else {
                script.expect(
                    &[2, 128, 11, 0, 0, 80, 65, 8, 0, 6, 1, 194, 3, 248, 95, 4],
                    64,
                );
                ([1, 194, 4], Component::Receiver([2, 2, 0, 0]))
            };
            script.respond(&[2, b'O'], 64);
            let mut report = vec![
                2,
                13 + prefix[2],
                80,
                73,
                8,
                0,
                0,
                0,
                0,
                0,
                3 + prefix[2],
                0,
            ];
            report.extend(prefix);
            report.extend([2, 2, 0, 0]);
            if wrong {
                report[12] ^= 1;
            }
            script.respond(&report, 64);
            let got = current_firmware(&mut script);
            if wrong {
                assert!(got.is_err());
            } else {
                assert_eq!(got.unwrap(), expected);
            }
        }
    }
}

#[test]
fn kraken_targets_one_region_and_requires_matching_confirmation() {
    for actual in [62, 63] {
        let mut io = Script::default();
        io.expect(&[64, 130, 4], 37);
        io.respond(&[65, 130, 0, 4, 9], 33);
        io.expect(&[64, 2, 0, 4, 62], 37);
        io.expect(&[64, 130, 4], 37);
        io.respond(&[65, 130, 0, 4, actual], 33);
        assert_eq!(
            io.run(
                0x521,
                Setting::Light,
                Value::Brightness(9),
                Value::Brightness(62)
            )
            .is_ok(),
            actual == 62
        );
    }
    for (zone, level) in [(3, 9), (4, 11)] {
        let mut io = Script::default();
        io.expect(&[64, 130, 4], 37);
        io.respond(&[65, 130, 0, zone, level], 33);
        assert!(
            io.run(
                0x521,
                Setting::Light,
                Value::Brightness(9),
                Value::Brightness(62)
            )
            .is_err()
        );
    }
}

#[test]
fn ripsaw_firmware_requires_a_complete_version_response_in_character_codes() {
    use crate::catalog::firmware::Target;
    let read = |command, digits: &[u8; 4], length| {
        let mut io = Script::default();
        io.expect(&[90, 22], 17);
        let mut reply = [0; 17];
        reply[..2].copy_from_slice(&[90, command]);
        reply[6..10].copy_from_slice(digits);
        io.respond(&reply, length);
        capture_version(&mut io)
    };
    assert_eq!(read(22, b"0910", 17).unwrap(), [0, 9, 1, 0]);
    for digits in [b"0000", b"1.23", b"320a", &[1, 2, 3, 4], &[0xff; 4]] {
        assert!(read(22, digits, 17).is_err());
    }
    assert!(read(11, b"1234", 17).is_err());
    for length in [0, 9, 16, 18] {
        assert!(read(22, b"1234", length).is_err());
    }
    for pid in [0x0d01, 0x0d02] {
        assert!(!Target { pid, via: None }.readable());
    }
    assert!(
        Target {
            pid: RIPSAW_HD,
            via: None
        }
        .read(&[0x0d01, 0x0d02], &Default::default())
        .is_err()
    );
}

#[test]
fn ripsaw_writes_only_the_selected_channel() {
    let mut io = Script::default();
    io.expect(&[90, 11], 17);
    io.respond(&[90, 11, 0, 0, 0, 0, 10, 20, 30, 40], 17);
    io.expect(&[90, 14, 0, 0, 0, 0, 0, 75], 17);
    io.respond(&[90, 14], 17);
    io.expect(&[90, 11], 17);
    io.respond(&[90, 11, 0, 0, 0, 0, 10, 20, 75, 40], 17);
    io.run(0xd03, Setting::Hdmi, Value::Monitor(30), Value::Monitor(75))
        .unwrap()
}

#[test]
fn headset_status_is_independent_of_the_usb_receiver() {
    let mut io = Script::default();
    for status in [0, 1, 255] {
        io.expect(&[255, 10, 0, 253, 4, 0, 0, 5, 129, 170, 198, 1], 64);
        io.respond(&[255, 10, 0, 254, 0, 4, 15, 5, 129, 170, 198, status], 64);
        let expected = (status <= 1).then_some(status == 1);
        assert_eq!(link_status(Device::Avnera, &mut io).ok(), expected);

        // Already in remote mode. Reading link status must not change it.
        io.expect(&[1, 128, 6, 80, 65, 14, 8, 1, 224], 64);
        io.respond(&[1, 0, 12, 80, 73, 14, 0, 0, 0, 0, 0, 2, 0, 224, 1], 64);
        io.expect(&[1, 128, 8, 80, 65, 8, 8, 3, 32], 64);
        io.respond(
            &[1, 0, 14, 80, 73, 8, 0, 0, 0, 0, 0, 4, 0, 32, 1, 1, status],
            64,
        );
        assert_eq!(link_status(Device::Mxic(1), &mut io).ok(), expected);
    }
}

#[test]
fn avnera_battery_is_available_only_on_declared_models_and_keeps_the_edit() -> Result<()> {
    use crate::catalog::PRODUCTS;
    for pid in [0x51c, 0x51e] {
        assert!(PRODUCTS[&pid].battery_control().is_none());
        assert!(battery(pid, None).is_err());
    }
    for (pid, interface, marker, level) in [(0x51a, 5, 5, 43), (0x528, 3, 0, 100)] {
        let p = &PRODUCTS[&pid];
        assert_eq!(p.interface, Some(interface));
        assert_eq!(p.battery_control(), Some(&Control::Battery(0)));
        let mut io = Script::default();
        for _ in 0..2 {
            io.avnera_link(1);
            io.avnera_status(marker, level);
            io.avnera_link(1);
        }
        let mut session = Session {
            pid,
            device: Device::Avnera,
            io: Box::new(io),
            baseline: vec![(Setting::Power, Value::Toggle(true))],
            bank: None,
        };
        assert_eq!(battery(pid, Some(&mut session))?, (level, marker == 5));
        assert_eq!(
            session.battery_reading()?,
            Value::Battery(level, crate::catalog::Charge::Known(marker == 5))
        );
        assert_eq!(session.baseline, [(Setting::Power, Value::Toggle(true))]);
    }
    Ok(())
}

impl Script {
    fn avnera_link(&mut self, active: u8) {
        self.expect(&[255, 10, 0, 253, 4, 0, 0, 5, 129, 170, 198, 1], 64);
        self.respond(&[255, 10, 0, 254, 0, 4, 15, 5, 129, 170, 198, active], 64);
    }
    fn avnera_status(&mut self, marker: u8, level: u8) {
        self.expect(&[255, 10, 0, 253, 4, 18, 241, 2, 5], 64);
        self.respond(
            &[255, 10, 0, 254, 18, 4, 31, 8, 5, marker, 1, 2, 3, 4, level],
            64,
        );
    }
}

#[test]
fn avnera_battery_rejects_unlinked_short_stale_and_invalid_replies() {
    let mut asleep = Script::default();
    asleep.avnera_link(0);
    assert!(avnera_power(&mut asleep).is_err());
    for case in ["short", "stale", "bad level", "lost link"] {
        let mut io = Script::default();
        io.avnera_link(1);
        io.avnera_status(5, 42);
        let reply = io.inputs.back_mut().unwrap();
        match case {
            "short" => reply.truncate(14),
            "bad level" => reply[14] = 101,
            "lost link" => io.avnera_link(0),
            "stale" => {
                reply[8] = 65;
                let old = reply.clone();
                for _ in 0..2 {
                    io.respond(&old, 64);
                }
            }
            _ => unreachable!(),
        }
        assert!(avnera_power(&mut io).is_err(), "{case}");
    }
}

#[test]
fn avnera_timeout_keeps_the_enable_bit_and_checks_the_pair() {
    let mut io = Script::default();
    for seconds in [900u16, 900, 3600] {
        if seconds == 3600 {
            io.expect(&[255, 10, 0, 255, 4, 18, 241, 5, 65, 0, 16, 14], 64);
        }
        io.expect(&[255, 10, 0, 253, 4, 0, 0, 5, 129, 170, 198, 1], 64);
        io.respond(&[255, 10, 0, 254, 0, 4, 15, 5, 129, 170, 198, 1], 64);
        io.expect(&[255, 10, 0, 253, 4, 18, 241, 2, 65], 64);
        let [lo, hi] = seconds.to_le_bytes();
        io.respond(&[255, 10, 0, 254, 18, 4, 31, 5, 65, 0, lo, hi], 64);
    }
    let pid = 0x51a;
    let previous = Value::Sleep(900);
    let session = Session {
        pid,
        device: Device::Avnera,
        io: Box::new(io),
        bank: None,
        baseline: vec![
            (Setting::Power, Value::Toggle(false)),
            (Setting::Timeout, previous),
        ],
    };
    session
        .apply(Change {
            pid,
            control: Control::Sound(Setting::Timeout),
            previous,
            next: Value::Sleep(3600),
        })
        .unwrap();
}

#[test]
fn mxic_headers_and_sidetone_replies_are_generation_specific() {
    assert_eq!(
        &mxic_packet(1, 152, Some(1))[..12],
        &[1, 128, 9, 80, 65, 8, 8, 4, 152, 0, 1, 1]
    );
    assert_eq!(
        &mxic_packet(2, 24, None)[..13],
        &[2, 128, 8, 0, 0, 80, 65, 8, 0, 3, 24, 0, 0]
    );
    let mut response = vec![2, 14, 80, 73, 8, 0, 0, 0, 0, 0, 4, 0, 24, 1, 1, 1];
    response.resize(64, 0);
    assert_eq!(mxic_reply(2, 24, &response).unwrap(), 1);
    for len in 0..64 {
        assert!(mxic_reply(2, 24, &response[..len]).is_err());
    }
    assert!(mxic_reply(1, 24, &response).is_err());
    assert!(mxic_reply(2, 152, &response).is_err());
    for index in [1, 4, 10, 12, 13, 15] {
        let mut invalid = response.clone();
        invalid[index] = 255;
        assert!(mxic_reply(2, 24, &invalid).is_err());
    }
}

#[test]
fn mxic_restores_remote_mode_even_on_an_unexpected_reply() {
    let mut io = Script::default();
    for state in [0, 1, 0] {
        if state == 1 {
            io.expect(&[1, 128, 7, 80, 65, 14, 8, 2, 225, 1], 64);
        }
        io.expect(&[1, 128, 6, 80, 65, 14, 8, 1, 224], 64);
        io.respond(&[1, 0, 12, 80, 73, 14, 0, 0, 0, 0, 0, 2, 0, 224, state], 64);
        if state == 1 {
            io.expect(&[1, 128, 8, 80, 65, 8, 8, 3, 24], 64);
            io.respond(&[1, 0, 0], 64);
            io.expect(&[1, 128, 7, 80, 65, 14, 8, 2, 225, 0], 64);
        }
    }
    assert!(mxic(&mut io, 1, None).is_err());
}

#[test]
fn mxic_checks_the_acknowledgment_before_the_interrupt_read() {
    let mut io = Script::default();
    io.expect(&[2, 128, 6, 0, 0, 80, 65, 14, 0, 1, 224], 64);
    io.respond(&[2, b'F'], 64);
    assert!(mxic(&mut io, 2, None).is_err());
}

mod mxic_battery {
    use super::*;
    use crate::catalog::{self, PRODUCTS, SpecialSession};

    impl Script {
        fn request(&mut self, id: u8, cmd: u8, value: Option<u8>) {
            self.expect(&mxic_packet(id, cmd, value), 64);
            if id == 2 {
                self.respond(&[2, b'O'], 64);
            }
        }
        fn reading(&mut self, id: u8, cmd: u8, value: u8) {
            self.request(id, cmd, None);
            let mut reply = vec![id];
            if id == 1 {
                reply.push(0);
            }
            if cmd == 224 {
                reply.extend([12, 80, 73, 14, 0, 0, 0, 0, 0, 2, 0, 224, value]);
            } else {
                reply.extend([14, 80, 73, 8, 0, 0, 0, 0, 0, 4, 0, cmd, 1, 1, value]);
            }
            self.respond(&reply, 64);
        }
        fn editing(self, pid: u16) -> Session {
            Session {
                pid,
                device: Device::route(pid).unwrap().0,
                io: Box::new(self),
                baseline: vec![(Setting::Sidetone, Value::Toggle(false))],
                bank: (pid == 0x555).then_some(bands::Bank {
                    index: 250,
                    gains: Some([2; 10]),
                    enabled: None,
                }),
            }
        }
    }

    #[test]
    fn only_the_three_declared_models_and_the_pro_receiver_expose_power() {
        for pid in [0x539, 0x53a, 0x53b, 0x53c, 0x555, 0x583, 0x584] {
            let supported = matches!(pid, 0x539 | 0x53a | 0x555 | 0x583);
            let product = &PRODUCTS[&pid];
            assert!(matches!(product.controls.first(), Some(Control::Sound(_))));
            assert_eq!(
                product.battery_control(),
                supported.then_some(&Control::Battery(0))
            );
            assert!(
                Control::Battery(0)
                    .read(&mut catalog::tests::fake(pid))
                    .is_err()
            );
            if !supported {
                assert!(Script::default().editing(pid).battery_reading().is_err());
                assert!(battery(pid, None).is_err());
            }
        }
    }

    #[test]
    fn inventory_on_either_generation_is_get_only_and_keeps_the_current_edit() {
        for (pid, id, charge, level) in [
            (0x539, 1, 0, 0),
            (0x53a, 1, 1, 63),
            (0x555, 2, 2, 100),
            (0x583, 2, 1, 77),
        ] {
            let mut io = Script::default();
            // A scan with local mode selected must stop after E0.
            io.reading(id, 224, 0);
            for (cmd, value) in [(224, 1), (32, 1), (42, charge), (33, level), (32, 1)] {
                io.reading(id, cmd, value);
            }
            let mut session = catalog::Session(
                None,
                Some(SpecialSession::Sound(io.editing(pid))),
                None,
                None,
            );
            assert!(session.battery(pid, &Default::default()).is_err());
            assert_eq!(
                session.battery(pid, &Default::default()).unwrap(),
                (level, crate::catalog::Charge::Known(charge == 1))
            );
            let Some(SpecialSession::Sound(s)) = session.1 else {
                panic!("lost edit")
            };
            assert_eq!(s.pid, pid);
            assert_eq!(s.baseline, [(Setting::Sidetone, Value::Toggle(false))]);
            assert_eq!(
                s.bank.and_then(|b| b.gains),
                (pid == 0x555).then_some([2; 10])
            );
        }
    }

    #[test]
    fn stale_incomplete_or_disconnected_status_is_never_used_or_cached() {
        for failure in [
            "pending", "offline", "charging", "overflow", "short", "wrong", "event", "lost",
        ] {
            let mut io = Script::default();
            io.reading(1, 224, 1);
            if failure == "pending" {
                io.pending.push_back(io.inputs.pop_back().unwrap());
                io.writes.clear();
            } else {
                io.reading(1, 32, u8::from(failure != "offline"));
                if failure != "offline" {
                    io.reading(1, 42, if failure == "charging" { 3 } else { 1 });
                    if failure != "charging" {
                        io.reading(1, 33, 56);
                        let last = io.inputs.back_mut().unwrap();
                        match failure {
                            "overflow" => last[16] = 101,
                            "wrong" => last[13] = 42,
                            "event" => last[14] = 2,
                            "short" => last.truncate(16),
                            "lost" => io.reading(1, 32, 0),
                            _ => unreachable!(),
                        }
                    }
                }
            }
            let mut session = io.editing(0x53a);
            assert!(battery(0x53a, Some(&mut session)).is_err(), "{failure}");
            assert_eq!(
                session.baseline,
                [(Setting::Sidetone, Value::Toggle(false))]
            );
        }
    }

    #[test]
    fn panel_restores_remote_mode_even_after_partial_errors_and_reports_failed_restoration() {
        for (partial, restored) in [(false, true), (true, true), (false, false), (true, false)] {
            let mut io = Script::default();
            io.reading(1, 224, 0);
            io.request(1, 225, Some(1));
            for (cmd, value) in [(224, 1), (32, 1), (42, 2), (33, 100)] {
                io.reading(1, cmd, value);
            }
            if partial {
                io.inputs.back_mut().unwrap().truncate(12);
            } else {
                io.reading(1, 32, 1);
            }
            io.request(1, 225, Some(0));
            io.reading(1, 224, u8::from(!restored));
            let mut session = io.editing(0x53a);
            let result = session.battery_reading();
            if !restored {
                assert!(result.unwrap_err().to_string().contains("restoration"));
            } else if partial {
                assert!(result.is_err());
            } else {
                assert_eq!(
                    result.unwrap(),
                    Value::Battery(100, crate::catalog::Charge::Known(false))
                );
            }
            assert_eq!(
                session.baseline,
                [(Setting::Sidetone, Value::Toggle(false))]
            );
        }
    }
}

#[test]
fn barracuda_receiver_routes_stay_on_the_physical_model_and_interface() -> Result<()> {
    use crate::catalog::{PRODUCTS, audio_presence, noise, power, sidetone};
    for (pid, model, pro) in [(0x53a, 0x539, true), (0x53c, 0x53b, false)] {
        let p = &PRODUCTS[&pid];
        assert_eq!(
            (p.pid, p.model, p.variant, p.interface),
            (pid, model, "Receiver", Some(3))
        );
        assert_eq!(p.controls, PRODUCTS[&model].controls);
        assert!(audio_route(pid, model, "Receiver"));
        assert!(!audio_route(pid, pid, "Main"));
        assert!(!audio_route(pid, model, "BLE"));
        assert!(!audio_route(
            pid,
            if pro { 0x53b } else { 0x539 },
            "Receiver"
        ));
        for interface in [None, Some(0), Some(1), Some(2), Some(4)] {
            assert!(controls(pid, interface).is_err());
        }
        assert_eq!(Device::route(pid)?.0, Device::Mxic(1));
        assert!(audio_presence::supported(pid));
        assert_eq!(noise::adjustable(pid), pro);
        assert_eq!(noise::draft(pid), noise::draft(model));
        assert_eq!(
            p.controls.contains(&Control::Sound(Setting::Cancellation)),
            pro
        );
        assert!(sidetone::percentage(pid));
        assert_eq!(sidetone::raw(pid, 50), Some(7));
        assert_eq!(sidetone::display(pid, 7), 47);
        assert!(power::zero_disables(pid));
        assert_eq!(power::silence_presets(pid), None);
        for seconds in [0, 900, 960, 3540, 3600] {
            assert!(power::valid_silence_timeout(pid, seconds));
        }
        for seconds in [1, 840, 901, 3660] {
            assert!(!power::valid_silence_timeout(pid, seconds));
        }
    }
    assert!(!audio_route(0x584, 0x53b, "Receiver"));
    Ok(())
}

#[test]
fn barracuda_receiver_sidetone_requires_the_live_value_and_final_readback() {
    for pid in [0x53a, 0x53c] {
        for (before, after) in [(0, 1), (1, 1), (0, 0)] {
            let mut io = Script::default();
            for (op, value) in [(24, before), (152, 1), (24, after)] {
                io.expect(&[1, 128, 6, 80, 65, 14, 8, 1, 224], 64);
                io.respond(&[1, 0, 12, 80, 73, 14, 0, 0, 0, 0, 0, 2, 0, 224, 1], 64);
                if op == 24 {
                    io.expect(&[1, 128, 8, 80, 65, 8, 8, 3, 24], 64);
                } else {
                    io.expect(&[1, 128, 9, 80, 65, 8, 8, 4, 152, 0, 1, 1], 64);
                }
                io.respond(
                    &[1, 128, 14, 80, 73, 8, 0, 0, 0, 0, 0, 4, 0, op, 1, 1, value],
                    64,
                );
                if before == 1 {
                    break;
                }
            }
            assert_eq!(
                io.run(
                    pid,
                    Setting::Sidetone,
                    Value::Toggle(false),
                    Value::Toggle(true)
                )
                .is_ok(),
                before == 0 && after == 1
            );
        }
    }
}

#[test]
fn cancellation_is_a_single_strict_byte_on_mxic() -> Result<()> {
    use crate::catalog::noise;
    for (pid, id) in [(0x539, 1), (0x53a, 1), (0x583, 2)] {
        assert!(Device::route(pid)?.2.contains(&Setting::Cancellation));
        let mut report = [0; 64];
        let start = if id == 1 { 3 } else { 2 };
        report[0] = id;
        report[start - 1] = 14;
        report[start..start + 13].copy_from_slice(&[80, 73, 8, 0, 0, 0, 0, 0, 4, 0, 18, 1, 1]);
        for n in 0..=255 {
            report[start + 13] = n;
            let v = mxic_reply(id, 18, &report);
            if n <= 10 || n == 255 {
                assert_eq!(noise::legacy(noise::from_legacy(v?)?)?, n);
            } else {
                assert!(v.is_err());
            }
        }
        assert!(mxic_reply(id, 24, &report).is_err());
    }
    assert!(!Device::route(0x53b)?.2.contains(&Setting::Cancellation));
    assert!(!Device::route(0x53c)?.2.contains(&Setting::Cancellation));
    Ok(())
}

#[test]
fn blackshark_eq_checks_the_legacy_delivery_and_interrupt_report() {
    use bands::Io;
    let mut io = Script::default();
    io.expect(&[2, 128, 7, 0, 0, 80, 65, 14, 0, 2, 225, 1], 64);
    io.respond(&[2, b'O'], 64);
    io.expect(&[2, 128, 8, 0, 0, 80, 65, 8, 0, 3, 21, 0, 0], 64);
    io.respond(&[2, b'O'], 64);
    io.respond(&[2, 14, 80, 73, 8, 0, 0, 0, 0, 0, 4, 0, 33, 2, 1, 78], 64);
    io.respond(
        &[2, 23, 80, 73, 8, 0, 0, 0, 0, 0, 13, 0, 21, 1, 10, 255],
        64,
    );
    let gains = Eq(&mut io).run(bands::Op::Bands).unwrap();
    assert_eq!(gains[0] as i8, -1);
    io.expect(&[2, 128, 7, 0, 0, 80, 65, 14, 0, 2, 225, 1], 64);
    io.respond(&[2, b'O'], 64);
    io.expect(&[2, 128, 18, 0, 0, 80, 65, 8, 0, 13, 149, 0, 10, 255], 64);
    io.respond(&[2, b'O'], 64);
    io.respond(&[2, 14, 80, 73, 8, 0, 0, 0, 0, 0, 4, 0, 147, 1, 1], 64);
    assert!(
        Eq(&mut io)
            .run(bands::Op::SetBands([-1, 0, 0, 0, 0, 0, 0, 0, 0, 0]))
            .is_err()
    );
}

#[test]
fn blackshark_selector_needs_a_real_ack_even_next_to_its_own_notification() {
    use bands::Io;
    let mut io = Script::default();
    io.expect(&[2, 128, 6, 0, 0, 80, 65, 14, 0, 1, 224], 64);
    io.respond(&[2, b'O'], 64);
    io.respond(&[2, 12, 80, 73, 14, 0, 0, 0, 0, 0, 2, 0, 224, 1], 64);
    for _ in 0..2 {
        io.expect(&[2, 128, 7, 0, 0, 80, 65, 14, 0, 2, 225, 1], 64);
        io.respond(&[2, b'O'], 64);
    }
    io.expect(&[2, 128, 8, 0, 0, 80, 65, 8, 0, 3, 19, 0, 0], 64);
    io.respond(&[2, b'O'], 64);
    io.respond(
        &[
            2, 28, 80, 73, 8, 0, 0, 0, 0, 0, 4, 0, 19, 2, 1, 7, 80, 73, 8, 0, 0, 0, 0, 0, 4, 0, 19,
            1, 1, 255,
        ],
        64,
    );
    assert_eq!(
        with_eq(&mut io, |eq| eq.run(bands::Op::Preset)).unwrap(),
        [255]
    );
}

#[test]
fn hypersense_changes_only_its_own_report_and_verifies_both_fields() -> Result<()> {
    let mut io = Script::default();
    for (enabled, n) in [(1, 2), (0, 3)] {
        if enabled == 0 {
            let mut write = [0; 37];
            write[..5].copy_from_slice(&[96, 138, 1, 0, 3]);
            write[36] = 114;
            io.expect(&write, 37);
            io.respond(&[97, 138], 33);
        }
        let mut read = [0; 37];
        read[..2].copy_from_slice(&[96, 139]);
        read[36] = 117;
        io.expect(&read, 37);
        io.respond(&[97, 139, 0, 0, enabled, n], 33);
    }
    io.run(
        0x533,
        Setting::Haptic,
        Value::Haptics {
            enabled: true,
            level: 2,
        },
        Value::Haptics {
            enabled: false,
            level: 3,
        },
    )?;
    for pid in [0x51c, 0x549, 0x554, 0x56d] {
        assert!(!Device::route(pid)?.2.contains(&Setting::Haptic));
    }
    Ok(())
}
#[test]
fn nari_haptic_gain_is_little_endian_and_requires_a_live_headset() -> Result<()> {
    let mut io = Script::default();
    for level in [40, 70] {
        if level == 70 {
            io.expect(&[255, 10, 0, 255, 4, 2, 241, 6, 32, 1, 70, 0], 64);
        }
        io.expect(&[255, 10, 0, 253, 4, 0, 0, 5, 129, 170, 198, 1], 64);
        io.respond(&[255, 10, 0, 254, 0, 4, 15, 5, 129, 170, 198, 1], 64);
        io.expect(&[255, 10, 0, 253, 4, 2, 241, 3, 32, 0], 64);
        io.respond(&[255, 10, 0, 254, 2, 4, 31, 6, 32, 1, level, 0], 64);
    }
    io.run(
        0x51a,
        Setting::Haptic,
        Value::Haptics {
            enabled: true,
            level: 40,
        },
        Value::Haptics {
            enabled: true,
            level: 70,
        },
    )
}

#[test]
fn mxic_disturbance_switch_reads_the_remote_target_and_checks_the_final_value() -> Result<()> {
    let setting = Setting::DoNotDisturb;
    let label = setting.label();
    assert!(Device::route(0x555)?.2.contains(&setting));
    assert!(super::super::saved::accepts(
        0x555,
        label,
        Value::Toggle(true)
    ));
    for pid in [0x53b, 0x584, 0x583] {
        assert!(!Device::route(pid)?.2.contains(&setting));
        assert!(
            Script::default()
                .run(pid, setting, Value::Toggle(false), Value::Toggle(true))
                .is_err()
        );
    }
    for confirmed in [0, 1] {
        let mut io = Script::default();
        for (op, n) in [(39, 0), (167, 1), (39, confirmed)] {
            io.expect(&[2, 128, 6, 0, 0, 80, 65, 14, 0, 1, 224], 64);
            io.respond(&[2, b'O'], 64);
            io.respond(&[2, 12, 80, 73, 14, 0, 0, 0, 0, 0, 2, 0, 224, 1], 64);
            if op == 39 {
                io.expect(&[2, 128, 8, 0, 0, 80, 65, 8, 0, 3, 39, 0, 0], 64);
            } else {
                io.expect(&[2, 128, 9, 0, 0, 80, 65, 8, 0, 4, 167, 0, 1, 1], 64);
            }
            io.respond(&[2, b'O'], 64);
            io.respond(&[2, 14, 80, 73, 8, 0, 0, 0, 0, 0, 4, 0, op, 1, 1, n], 64);
        }
        assert_eq!(
            io.run(0x555, setting, Value::Toggle(false), Value::Toggle(true))
                .is_ok(),
            confirmed == 1
        );
    }
    Ok(())
}

#[test]
fn stored_headset_effect_uses_its_own_selector_and_confirms() {
    use super::super::presets::{Palette, Preset};
    let a = Value::Effect(3, [0; 3]);
    let b = Value::Preset(Preset::Breathing(Palette::Pair([1, 2, 3], [4, 5, 6])));
    for pid in [0x521, 0x554] {
        for ignore in [false, true] {
            let mut io = Script::default();
            io.expect(&[64, 129, 0, 1], 37);
            io.respond(&[65, 129, 0, 1, 3, 0], 33);
            io.expect(&[64, 1, 1, 15, 2, 2, 1, 2, 3, 4, 5, 6], 37);
            io.expect(&[64, 129, 0, 1], 37);
            if ignore {
                io.respond(&[65, 129, 0, 1, 3, 0], 33);
            } else {
                io.respond(&[65, 129, 1, 1, 2, 2, 1, 2, 3, 4, 5, 6], 33);
            }
            assert_eq!(io.run(pid, Setting::Cosplay, a, b).is_err(), ignore);
        }
        for reply in [
            [65, 129, 0, 4, 3, 0],
            [65, 129, 0, 1, 8, 0],
            [65, 129, 0, 1, 2, 3],
            [65, 129, 0, 1, 1, 1],
        ] {
            let mut io = Script::default();
            io.expect(&[64, 129, 0, 1], 37);
            io.respond(&reply, 33);
            assert!(io.run(pid, Setting::Cosplay, a, b).is_err());
        }
    }
    assert!(!cosplay::valid(Value::Effect(8, [0; 3])));
    assert!(!cosplay::valid(Value::Preset(Preset::Spectrum(2))));
}

#[test]
fn lighting_handoff_skips_headset_brightness_and_stored_effects() {
    use std::sync::{Arc, atomic::AtomicBool};
    let blocked = Arc::new(AtomicBool::new(true));
    for (pid, setting) in [
        (0x521, Setting::Light),
        (0x521, Setting::Cosplay),
        (0x51a, Setting::Light),
    ] {
        let mut io = Script::default();
        let (old, new) = if setting == Setting::Cosplay {
            io.expect(&[64, 129, 0, 1], 37);
            io.respond(&[65, 129, 0, 1, 3, 0], 33);
            (Value::Effect(3, [0; 3]), Value::Effect(1, [16; 3]))
        } else {
            if pid == 0x51a {
                io.avnera_link(1);
                io.expect(&[255, 10, 0, 253, 4, 18, 241, 2, 113], 64);
                io.respond(&[255, 10, 0, 254, 18, 4, 31, 3, 113, 9], 64);
            } else {
                io.expect(&[64, 130, 4], 37);
                io.respond(&[65, 130, 0, 4, 9], 33);
            }
            (Value::Brightness(9), Value::Brightness(62))
        };
        let result =
            crate::catalog::scenes::with_management(&blocked, || io.run(pid, setting, old, new));
        assert_eq!(
            result.unwrap_err().to_string(),
            crate::catalog::scenes::MANAGEMENT_DISABLED
        );
    }
}

impl Script {
    fn avnera_sidetone(&mut self, gain: i8) {
        self.avnera_link(1);
        self.expect(&[255, 10, 0, 253, 4, 0, 241, 5, 129, 96, 180, 1], 64);
        self.respond(
            &[255, 10, 0, 254, 0, 4, 31, 5, 129, 96, 180, gain as u8],
            64,
        );
        if (-64..=-18).contains(&gain) {
            self.avnera_link(1);
        }
    }
    fn krystal_sidetone(&mut self, on: bool, level: u8) {
        self.expect(&[112, 129], 37);
        self.respond(&[113, 129, 1, on as u8, level], 37);
    }
}

#[test]
fn avnera_sidetone_checks_signed_range_link_and_confirmation() -> Result<()> {
    use Value::MonitorLevel;
    for (pid, max) in [(0x51a, 44), (0x51c, 44), (0x51e, 44), (0x528, 46)] {
        let mut io = Script::default();
        io.avnera_sidetone(-64);
        io.expect(&[255, 10, 0, 255, 4, 14, 241, 5, 1, 4, 0, 192 + max], 64);
        io.avnera_sidetone(-64 + max as i8);
        io.fail_after_write = Some(vec![255, 10, 0, 255]);
        io.run(pid, Setting::SideLevel, MonitorLevel(0), MonitorLevel(max))?;
    }
    let mut io = Script::default();
    io.avnera_link(0);
    assert!(monitor::read(0x51c, &mut io).is_err());
    let mut io = Script::default();
    io.avnera_sidetone(-65);
    assert!(monitor::read(0x51e, &mut io).is_err());
    let mut io = Script::default();
    io.avnera_sidetone(-19);
    io.inputs.pop_back();
    io.writes.pop_back();
    assert!(monitor::read(0x51a, &mut io).is_err());
    let mut io = Script::default();
    io.avnera_sidetone(-42);
    assert!(
        io.run(0x528, Setting::SideLevel, MonitorLevel(0), MonitorLevel(15))
            .is_err()
    );
    let mut io = Script::default();
    io.avnera_sidetone(-42);
    io.expect(&[255, 10, 0, 255, 4, 14, 241, 5, 1, 4, 0, 192], 64);
    io.avnera_sidetone(-42);
    assert!(
        io.run(0x51a, Setting::SideLevel, MonitorLevel(22), MonitorLevel(0))
            .is_err()
    );
    Ok(())
}

#[test]
fn krystal_sidetone_preserves_both_fields_and_rechecks_lost_ack() -> Result<()> {
    let baseline = [
        (Setting::Sidetone, Value::Toggle(false)),
        (Setting::SideLevel, Value::MonitorLevel(30)),
    ];
    for pid in [0x533, 0x549] {
        for (field, value, on, level) in [
            (Setting::Sidetone, Value::Toggle(true), true, 30),
            (Setting::SideLevel, Value::MonitorLevel(87), false, 87),
        ] {
            let mut io = Script::default();
            io.krystal_sidetone(false, 30);
            io.expect(&[112, 1, 1, on as u8, level], 37);
            io.krystal_sidetone(on, level);
            io.fail_after_write = Some(vec![112, 1]);
            Session {
                pid,
                device: Device::route(pid)?.0,
                io: Box::new(io),
                bank: None,
                baseline: baseline.to_vec(),
            }
            .apply(Change {
                pid,
                control: Control::Sound(field),
                previous: baseline[usize::from(!on)].1,
                next: value,
            })?;
        }
    }
    let update = |io: &mut Script| {
        monitor::apply(0x533, io, &baseline, Setting::Sidetone, Value::Toggle(true))
    };
    let mut io = Script::default();
    io.krystal_sidetone(false, 90);
    assert!(update(&mut io).is_err());
    let mut io = Script::default();
    io.krystal_sidetone(false, 30);
    io.expect(&[112, 1, 1, 1, 30], 37);
    io.krystal_sidetone(true, 73);
    assert!(update(&mut io).is_err());
    Ok(())
}

#[test]
fn sidetone_rejects_unrelated_or_ambiguous_packets() {
    for bad in [
        &[113, 129, 1, 1][..],
        &[113, 129, 1, 2, 90],
        &[113, 129, 1, 1, 101],
        &[113, 128, 1, 1, 5],
        &[97, 129, 1, 1, 5],
    ] {
        let mut io = Script::default();
        io.expect(&[112, 129], 37);
        io.respond(bad, bad.len());
        assert!(monitor::read(0x549, &mut io).is_err());
    }
    let mut io = Script::default();
    io.pending.push_back(vec![113, 129, 1, 1, 40]);
    assert!(monitor::read(0x533, &mut io).is_err());
    for pid in [0x521, 0x527, 0x529, 0x554, 0x560, 0x56d, 0x59f, 0x5b6] {
        assert!(!monitor::handles(pid, Setting::SideLevel));
        assert!(monitor::read(pid, &mut io).is_err());
    }
}
