use super::*;
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

#[test]
fn rescanning_an_open_service_needs_notifications_and_the_same_live_identity() -> Result<()> {
    let pid = 0xec;
    assert!(verify_rescan(pid, Family::Rz30, false, || panic!("lost stream")).is_err());
    assert!(verify_rescan(pid, Family::Kitty, true, || panic!("wrong service")).is_err());
    assert!(verify_rescan(pid, Family::Rz30, true, || Ok(0xe9)).is_err());
    assert!(verify_rescan(pid, Family::Rz30, true, || bail!("timeout")).is_err());
    for (family, id) in [
        (Family::Rz30, pid),
        (Family::Pod, 0x566),
        (Family::Kitty, 0x57e),
    ] {
        verify_rescan(id, family, true, || Ok(id))?;
    }
    Ok(())
}

#[derive(Default)]
pub(super) struct Script {
    pub(super) stream: Stream,
    pub(super) tx: Cell<u8>,
    pub(super) handoff: Option<Arc<AtomicBool>>,
    pub(super) sends: RefCell<Vec<Vec<u8>>>,
    pub(super) replies: RefCell<VecDeque<Vec<u8>>>,
}

impl Channel for Script {
    fn stream(&self) -> &Stream {
        &self.stream
    }

    fn transmit(&self, data: &[u8]) -> Result<()> {
        if data.len() == 8 {
            assert!(data[0] < 31);
            self.tx.set(data[0]);
            if let Some(flag) = &self.handoff
                && data[1] != 0
            {
                flag.store(true, Ordering::Release);
            }
        }
        self.sends.borrow_mut().push(data.to_vec());
        Ok(())
    }

    fn next_packet(&self) -> Result<Vec<u8>> {
        let mut frame = self
            .replies
            .borrow_mut()
            .pop_front()
            .context("No Bluetooth reply")?;
        if frame.len() >= 8 && frame[0] == 0xff {
            frame[0] = self.tx.get();
        }
        Ok(frame)
    }
}

impl Script {
    pub(super) fn reply(&self, data: &[u8]) {
        let mut replies = self.replies.borrow_mut();
        replies.push_back(vec![0xff, data.len() as u8, 0, 0, 0, 0, 0, 2]);
        if !data.is_empty() {
            replies.push_back(data.to_vec());
        }
    }
}

#[test]
fn each_fragment_and_late_result_stays_in_the_original_scope() -> Result<()> {
    use units::Scope;
    let io = Script::default();
    let pid = 0xe9;
    let unit = Unit::paired(pid, b"target");
    let twin = Unit::paired(pid, b"twin");
    assert!(io.stream().bind(Unit::new(pid, b"usb", 0)).is_err());
    io.stream().bind(unit)?;
    assert!(io.stream().bind(twin).is_err());
    Scope::Device(twin).run(|| {
        assert!(io.send(&[1]).is_err());
        assert!(io.sends.borrow().is_empty());
    });
    let primary = Scope::primary();
    let Scope::Primary(split) = &primary else {
        unreachable!()
    };
    primary.run(|| {
        let device = Protocol { io: &io, pid };
        let interrupted = device.set([11, 4, 1, 0], &[0; 38], || {
            if io.sends.borrow().len() == 1 {
                split.write().unwrap().insert(pid);
            }
            Ok(())
        });
        assert!(interrupted.is_err());
        assert_eq!(io.sends.borrow().len(), 1);
        assert!(io.stream().ready().is_err());

        split.write().unwrap().clear();
        let next = Stream::default();
        next.bind(unit)?;
        let late = next.on_route(|| {
            split.write().unwrap().insert(pid);
            Ok([2, 3, 4])
        });
        assert!(late.is_err());
        Ok(())
    })
}

#[test]
fn paired_service_selection_requires_an_unambiguous_peer() {
    let first = Unit::paired(0x566, b"service a");
    let second = Unit::paired(0x566, b"service b");
    let both = [first, second];
    assert!(unique(first.pid, both.iter()).is_err());
    units::Scope::Device(first).run(|| {
        assert_eq!(unique(first.pid, both.iter()).unwrap(), first);
        assert!(unique(first.pid, [second].iter()).is_err());
    });
    let usb = Unit::new(first.pid, b"service a", 0);
    units::Scope::Device(usb).run(|| assert!(unique(first.pid, both.iter()).is_err()));
}

struct Fake(RefCell<VecDeque<(Vec<u8>, Vec<u8>)>>, Stream);

impl Fake {
    fn new(script: RefCell<VecDeque<(Vec<u8>, Vec<u8>)>>) -> Self {
        Self(script, Stream::default())
    }
}

impl Channel for Fake {
    fn stream(&self) -> &Stream {
        &self.1
    }

    fn transmit(&self, b: &[u8]) -> Result<()> {
        ensure!(
            self.0.borrow().front().unwrap().0 == b,
            "Unexpected request"
        );
        Ok(())
    }
    fn next_packet(&self) -> Result<Vec<u8>> {
        Ok(self.0.borrow_mut().pop_front().unwrap().1)
    }
}
pub(in crate::catalog) fn check_route(p: &Product) {
    match Family::of(p.pid).unwrap() {
        Family::Rz30 if p.pid == KITTY_V3 || input_battery(p.pid) || p.pid == lighting::STRIPS => {
            let presets = p.pid == lighting::STRIPS || p.family == "Keyboard" && p.pid != 0x0278;
            assert_eq!(p.controls.iter().any(|c| c.device_lighting()), presets);
            assert!(p.controls.iter().all(|c| c.read_only() == c.is_battery()));
            assert_eq!(
                p.can_write(),
                presets || p.family == "Mouse" || profile_capacity(p.pid).is_some_and(|n| n > 1)
            );
            assert!(p.bluetooth && p.interface.is_none());
        }
        Family::Rz30 => assert_eq!(p.controls, [Control::BluetoothLight]),
        Family::Pod => assert_eq!(p.controls, [Control::PodBattery]),
        Family::Kitty => {
            let [hi, lo] = p.pid.to_be_bytes();
            let mut replies = VecDeque::from([
                (vec![3, 0, 0], vec![3, 1, 2, hi, lo]),
                (vec![65, 0, 0], vec![65, 1, 1, 126]),
            ]);
            if p.pid == 0x562 {
                replies.push_back((vec![4, 0, 0], vec![4, 1, 1, 134]));
            }
            replies.push_back((vec![39, 0, 0], vec![39, 1, 1, 3]));
            let io = Fake::new(RefCell::new(replies));
            assert_eq!(kitty_id(&io).unwrap(), p.pid);
            assert_eq!(
                read(&io, p.pid, p.controls[0]).unwrap(),
                if p.pid == 0x562 {
                    Value::LimitedBrightness(126)
                } else {
                    Value::Brightness(126)
                }
            );
            assert_eq!(
                read(&io, p.pid, p.controls[1]).unwrap(),
                Value::PowerMinutes(30)
            );
            assert!(io.0.borrow().is_empty());
        }
    }
}
#[test]
#[cfg(windows)]
fn select_supported_write_mode_before_dispatch() {
    use super::transport::write_mode;
    use GattCharacteristicProperties as P;
    use GattWriteOption as Mode;
    use windows::Devices::Bluetooth::GenericAttributeProfile::*;
    let both = P::Write | P::WriteWithoutResponse;
    assert_eq!(
        write_mode(Family::Kitty, both).unwrap(),
        Mode::WriteWithoutResponse
    );
    for accessory in [Family::Pod, Family::Rz30] {
        assert_eq!(
            write_mode(accessory, both).unwrap(),
            Mode::WriteWithResponse
        );
        assert_eq!(
            write_mode(accessory, P::WriteWithoutResponse).unwrap(),
            Mode::WriteWithoutResponse
        );
    }
    assert_eq!(
        write_mode(Family::Kitty, P::Write).unwrap(),
        Mode::WriteWithResponse
    );
    assert!(write_mode(Family::Kitty, P::Read).is_err());
}

#[test]
fn naga_v3_pro_and_basilisk_v4_hyperspeed_vendor_source_is_model_specific() {
    let naga = [2, 0x8e, 0x06, 0xe9, 0, 1, 0];
    assert_eq!(parse_pnp(&naga, Family::Rz30).unwrap(), 0xe9);
    assert!(parse_pnp(&naga, Family::Pod).is_err());
    let basilisk = [2, 0x8e, 0x06, 0xec, 0, 0, 1];
    assert_eq!(parse_pnp(&basilisk, Family::Rz30).unwrap(), 0xec);
    assert!(parse_pnp(&basilisk, Family::Kitty).is_err());
    assert!(parse_pnp(&[2, 0x8e, 0x06, 0xac, 0, 0, 1], Family::Rz30).is_err());
    assert!(parse_pnp(&[2, 0x8e, 0x06, 0x66, 5, 1, 0], Family::Pod).is_err());
}

#[test]
fn require_vendor_and_service_specific_identity() {
    assert_eq!(
        parse_pnp(&[2, 50, 21, 102, 5, 1, 0], Family::Pod).unwrap(),
        0x566
    );
    assert!(parse_pnp(&[2, 50, 21, 102, 5, 1, 0], Family::Rz30).is_err());
    assert!(parse_pnp(&[1, 50, 21, 102, 5, 1, 0], Family::Pod).is_err());
    assert_eq!(
        Family::Kitty.ids()[2],
        0x416d0001_2d52_617a_6572_424c4501f40a
    );
}
#[test]
fn a_late_unsequenced_reply_cannot_answer_the_next_headset_request() {
    let io = Script::default();
    assert!(kitty(&io, 39, None, 1).is_err());
    io.replies.borrow_mut().push_back(vec![39, 1, 1, 4]);
    assert!(kitty(&io, 39, None, 1).is_err());
    assert!(set_kitty_timer(&io, 5).is_err());
    assert_eq!(io.sends.borrow().len(), 1);
    assert_eq!(io.replies.borrow().len(), 1);
}

#[test]
fn reject_unrelated_and_incomplete_notifications() {
    for data in [
        vec![65, 1, 1, 1],
        vec![39, 2, 1, 1],
        vec![39, 1, 2, 2],
        vec![39, 1, 1, 6],
    ] {
        let io = Fake::new(RefCell::new(VecDeque::from([(vec![39, 0, 0], data)])));
        assert!(read(&io, 0x530, Control::BluetoothSleep).is_err());
    }
    assert!(is_headset_event(Family::Kitty, &[41, 2, 1, 1]));
    assert!(!is_headset_event(Family::Kitty, &[39, 1, 1, 1]));
    assert!(!is_headset_event(Family::Kitty, &[41, 2, 2, 1]));
    assert!(!is_headset_event(Family::Rz30, &[1, 2, 1, 1]));
}

#[test]
fn bluetooth_restore_keeps_the_first_subscription_even_on_the_same_path() -> Result<()> {
    let mut held = None;
    let first = Rc::new(Unit::paired(0x0f2d, b"same strip"));
    let weak = Rc::downgrade(&first);
    let lock = service::Service::path("simulated multi-port restoration");
    let available = || {
        std::thread::spawn(move || lock.enter().is_ok())
            .join()
            .unwrap()
    };
    hold_subscription(&mut held, &first, || lock.enter())?;
    drop(first);
    assert!(!available());
    let original = weak.upgrade().unwrap();
    hold_subscription(&mut held, &original, || unreachable!())?;
    let replacement = Rc::new(*original);
    assert!(hold_subscription(&mut held, &replacement, || unreachable!()).is_err());
    drop(original);
    drop(held);
    assert!(available() && weak.upgrade().is_none());
    Ok(())
}

#[test]
fn bluetooth_profiles_require_an_explicit_route_and_verified_identity() {
    let supported: Vec<_> = super::super::PRODUCTS
        .keys()
        .copied()
        .filter(|&pid| supports_profiles(pid))
        .collect();
    assert_eq!(
        supported,
        [
            0x61, 0x82, 0x92, 0x95, 0x9d, 0xa9, 0xb5, 0xba, 0xd5, 0xe1, 0xe9, 0x2f6
        ]
    );
    for pid in supported {
        let [lo, hi] = pid.to_le_bytes();
        assert_eq!(
            parse_pnp(&[2, 50, 21, lo, hi, 1, 0], Family::Rz30).unwrap(),
            pid
        );
        assert_eq!(
            profile_capacity(pid),
            Some(match pid {
                0x92 | 0xa9 | 0xe9 => 5,
                0x2f6 => 6,
                _ => 1,
            })
        );
    }
    assert!(input_battery(0x272) && !supports_profiles(0x272));
    for pid in [0xa7u16, 0xa8, 0xe7, 0xe8, 0x258] {
        let [lo, hi] = pid.to_le_bytes();
        assert!(parse_pnp(&[2, 50, 21, lo, hi, 1, 0], Family::Rz30).is_err());
    }
}
#[test]
fn kitty_sleep_uses_presets_and_requires_success() {
    for (index, minutes) in [(0, 0), (1, 5), (2, 15), (3, 30), (4, 45), (5, 60)] {
        let io = Fake::new(RefCell::new(VecDeque::from([
            (vec![167, 0, 1, index], vec![167, 1, 1, 0]),
            (vec![39, 0, 0], vec![39, 1, 1, index]),
        ])));
        set_kitty_timer(&io, minutes).unwrap();
        assert_eq!(
            read(&io, 0x530, Control::BluetoothSleep).unwrap(),
            Value::PowerMinutes(minutes)
        );
        assert!(io.0.borrow().is_empty());
    }
    let io = Fake::new(RefCell::new(VecDeque::from([(
        vec![167, 0, 1, 1],
        vec![167, 1, 1, 255],
    )])));
    assert!(set_kitty_timer(&io, 5).is_err());
    assert!(io.0.borrow().is_empty());
    assert!(set_kitty_timer(&io, 10).is_err());
}
#[test]
fn kitty_v2_requires_edition_for_scale() {
    for (edition, raw, expected) in [
        (134, 154, None),
        (137, 153, Some(Value::LimitedBrightness(153))),
        (0, 255, Some(Value::Brightness(255))),
    ] {
        let io = Fake::new(RefCell::new(VecDeque::from([
            (vec![65, 0, 0], vec![65, 1, 1, raw]),
            (vec![4, 0, 0], vec![4, 1, 1, edition]),
        ])));
        assert_eq!(read(&io, 0x562, Control::BluetoothLight).ok(), expected);
        assert!(io.0.borrow().is_empty());
    }
}

#[test]
fn lighting_handoff_skips_only_the_kitty_brightness_command() -> Result<()> {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    let io = Fake::new(RefCell::new(VecDeque::from([
        (vec![65, 0, 0], vec![65, 1, 1, 100]),
        (vec![167, 0, 1, 1], vec![167, 1, 1, 0]),
    ])));
    let blocked = Arc::<AtomicBool>::default();
    crate::catalog::scenes::with_management(&blocked, || {
        assert_eq!(
            read(&io, 0x530, Control::BluetoothLight)?,
            Value::Brightness(100)
        );
        blocked.store(true, Ordering::Release);
        let error = kitty(&io, KITTY_SET_BRIGHTNESS, Some(51), 1).unwrap_err();
        assert_eq!(
            error.to_string(),
            crate::catalog::scenes::MANAGEMENT_DISABLED
        );
        set_kitty_timer(&io, 5)
    })?;
    assert!(io.0.borrow().is_empty());
    Ok(())
}
