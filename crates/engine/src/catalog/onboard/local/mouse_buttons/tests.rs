//! Pure packet, identity and edge fixtures. Never enumerate inputs, start
//! a helper, open a desktop or send an event from a test build.
use super::*;
use input::{Edges, Event};
use mouse_ports::{EPIC_DOCK as DOCK, EPIC_WIRED as WIRED};
use source::{Port, Sender, Sources};
use windows_sys::Win32::UI::Input::{RAWINPUTHEADER, RAWKEYBOARD, RIM_TYPEKEYBOARD, RIM_TYPEMOUSE};

fn request() -> Request {
    Request {
        pid: DOCK,
        token: Unit::new(DOCK, b"selected", 21).token(),
        window: 32,
        process: 22,
        selection: (1 << COUNT) - 1,
    }
}
const KEYBOARD: &str = r"\\?\HID#VID_1532&PID_003F&MI_01#selected#{keyboard}";

#[test]
fn packet_request_uses_only_epic_controls_and_the_original_live_arrival() {
    let r = request();
    assert_eq!(Request::decode(&r.encode()), Some(r.clone()));
    let mut invalid = r.encode();
    invalid[3] ^= 1;
    assert!(Request::decode(&invalid).is_none());
    for bad in [
        Request {
            pid: 0x53,
            ..r.clone()
        },
        Request {
            pid: WIRED,
            ..r.clone()
        },
        Request {
            window: 0,
            ..r.clone()
        },
        Request {
            process: 0,
            ..r.clone()
        },
        Request {
            selection: 0,
            ..r.clone()
        },
        Request {
            selection: 1 << COUNT,
            ..r.clone()
        },
        Request {
            token: [0; 24],
            ..r.clone()
        },
        Request {
            token: Unit::new(DOCK, b"selected", 0).token(),
            ..r.clone()
        },
    ] {
        assert!(Request::decode(&bad.encode()).is_none());
    }
    let wire = Request {
        pid: WIRED,
        selection: 0xfff,
        ..r
    };
    assert_eq!(Request::decode(&wire.encode()), Some(wire.clone()));
    let mut frame = [0; 5];
    frame[0] = 1 | DOWN;
    frame[1..].copy_from_slice(&(u32::MAX - 5).to_le_bytes());
    assert_eq!(wire.event(frame, 4), Some((30, true)));
    assert!(wire.event(frame, 100).is_none());
    for n in [0, DOWN, 13, 19, 0xff] {
        frame[0] = n;
        assert!(wire.event(frame, 4).is_none());
    }
}

#[test]
fn a_stalled_helper_expires_after_a_press_even_if_both_pipes_stay_open() -> Result<()> {
    let r = request();
    let start = Instant::now();
    let at = |n| start + Duration::from_millis(n);
    let mut health = Heartbeat::start(start);
    assert!(!health.ping(at(249))?);
    assert!(health.ping(at(250))?);
    for ms in [500, 1000, 1500, 2000, 2500, 3000] {
        assert!(health.ping(at(ms))?);
        assert_eq!(
            health.receive(&r, packet(VERIFIED, ms as u32), at(ms), ms as u32)?,
            None
        );
    }
    assert_eq!(
        health.receive(&r, packet(1 | DOWN, 3250), at(3250), 3250)?,
        Some((30, true))
    );
    for ms in (3250..5000).step_by(250) {
        assert!(health.ping(at(ms))?);
    }
    assert!(
        health
            .receive(&r, packet(VERIFIED, 2999), at(4999), 4999)
            .is_err()
    );
    assert!(health.ping(at(5000)).is_err());
    assert!(r.event(packet(VERIFIED, 5000), 5000).is_none());
    Ok(())
}

#[test]
fn an_idle_check_may_arrive_late_without_extending_the_verification_deadline() -> Result<()> {
    let start = Instant::now();
    let at = |n| start + Duration::from_millis(n);
    let mut health = Heartbeat::start(start);
    let r = request();
    assert_eq!(
        health.receive(&r, packet(VERIFIED, 500), at(850), 850)?,
        None
    );
    assert!(health.ping(at(2000))?);
    assert!(health.ping(at(2500)).is_err());
    assert!(r.event(packet(1 | DOWN, 500), 850).is_none());
    Ok(())
}

#[test]
fn mouse_button_sessions_match_the_exact_factory_keyboard_collection() {
    for (pid, port, collection, count) in [
        (0x0015, 1, "", 12),
        (0x001f, 1, "", 12),
        (0x002e, 1, "&Col01", 12),
        (0x0036, 1, "&Col01", 6),
        (WIRED, 1, "", 12),
        (DOCK, 1, "", 12),
        (0x0040, 2, "", 12),
    ] {
        for mi in 0..=2 {
            let usb = format!("VID_1532&PID_{pid:04X}&MI_{mi:02}");
            assert_eq!(
                Port::Keys.child("USB", pid, &format!(r"USB\{usb}\port")),
                mi == port
            );
            for col in ["", "&Col01", "&Col02"] {
                let hid = format!("{usb}{col}");
                let expected = port == mi && collection == col;
                let path = format!(r"\\?\HID#{hid}#sender#{{kbd}}");
                assert_eq!(Port::Keys.matches(pid, &path), expected);
                assert_eq!(
                    Port::Keys.child("HID", pid, &format!(r"HID\{hid}\input")),
                    expected
                );
                assert_eq!(
                    Port::Mouse.matches(pid, &path),
                    matches!(pid, 0x003e..=0x0040) && mi == 0 && col.is_empty()
                );
            }
        }
        let mut r = Request {
            pid,
            selection: (1 << count) - 1,
            ..request()
        };
        assert_eq!(Request::decode(&r.encode()), Some(r.clone()));
        if pid != DOCK {
            r.selection |= 1 << count;
            assert!(Request::decode(&r.encode()).is_none());
        }
    }
    for pid in [0x25, 0x44, 0x45] {
        let mouse = format!(r"\\?\HID#VID_1532&PID_{pid:04X}&MI_00#sender#{{mouse}}");
        assert!(Port::Mouse.matches(pid, &mouse));
        assert!(!Port::Mouse.matches(pid, &mouse.replace("MI_00", "MI_01")));
        assert!(!Port::Keys.matches(pid, &mouse.replace("MI_00", "MI_01")));
        let mut r = Request {
            pid,
            selection: match pid {
                0x25 => 63 << 12,
                0x44 => 3 << FIRST_TILT,
                _ => 255 << 12,
            },
            ..request()
        };
        assert_eq!(Request::decode(&r.encode()), Some(r.clone()));
        r.selection |= 1;
        assert!(Request::decode(&r.encode()).is_none());
    }
    let modes = [
        0x47, 0x48, 0x49, 0x4a, 0x4b, 0x4c, 0x4d, 0x4e, 0x4f, 0x50, 0x51, 0x52,
    ];
    for scan in modes {
        let key = RAWKEYBOARD {
            MakeCode: scan,
            ..Default::default()
        };
        assert!(input::keyboard(key).unwrap().is_none());
    }
}

#[test]
fn receiver_keyboard_never_accepts_the_pointer_sibling_or_a_reused_usb_path() -> Result<()> {
    let r = request();
    let s = Sender {
        handle: 12,
        port: Port::Keys,
        path: KEYBOARD.into(),
    };
    let original = Unit::new(DOCK, b"selected", 21);
    assert!(s.current(&r, KEYBOARD, original));
    assert!(!s.current(&r, KEYBOARD, Unit::new(DOCK, b"selected", 22)));
    assert!(!s.current(&r, KEYBOARD, Unit::new(DOCK, b"another-port", 21)));
    assert!(!s.current(&r, KEYBOARD, Unit::new(WIRED, b"selected", 21)));
    for path in [
        KEYBOARD.replace("003F", "003E"),
        KEYBOARD.replace("003F", "0053"),
        KEYBOARD.replace("003F", "003FF"),
        KEYBOARD.replace("MI_01", "MI_01&Col01"),
        KEYBOARD.replace("MI_01", "MI_02"),
        KEYBOARD.replace("MI_01", "MI_00"),
        KEYBOARD.replace("VID_1532", "VID_1153"),
        KEYBOARD.replace("HID", "USB"),
        KEYBOARD.replace("selected", ""),
    ] {
        assert!(!s.port.matches(DOCK, &path), "{path}");
    }
    assert!(Port::Mouse.matches(DOCK, &KEYBOARD.replace("MI_01", "MI_00")));
    let sources = Sources(vec![s]);
    let mut header = RAWINPUTHEADER {
        hDevice: 12usize as _,
        dwType: RIM_TYPEKEYBOARD,
        dwSize: (size_of::<RAWINPUTHEADER>() + size_of::<RAWKEYBOARD>()) as u32,
        wParam: RIM_INPUTSINK as usize,
    };
    let arrival = GIDC_ARRIVAL as usize;
    let removal = GIDC_REMOVAL as usize;
    let change = |kind, handle, path: Option<&str>| {
        sources.invalidated(&r, kind, handle, path, |_, _| panic!("unrelated port"))
    };
    assert!(!change(arrival, 12, Some(KEYBOARD)));
    assert!(change(arrival, 12, None));
    assert!(change(arrival, 13, Some(KEYBOARD)));
    assert!(change(
        arrival,
        12,
        Some(&KEYBOARD.replace("selected", "new"))
    ));
    assert!(!change(
        arrival,
        13,
        Some(&KEYBOARD.replace("MI_01", "MI_02"))
    ));
    assert!(change(removal, 12, None));
    assert!(!change(removal, 13, None));
    let second = KEYBOARD.replace("selected", "another");
    let changed = |unit| sources.invalidated(&r, arrival, 13, Some(&second), |_, _| unit);
    assert!(changed(None));
    assert!(changed(Some(original)));
    assert!(changed(Some(Unit::new(DOCK, b"selected", 22))));
    assert!(!changed(Some(Unit::new(DOCK, b"other", 22))));
    assert!(sources.sender(&header)?.is_some());
    header.hDevice = 13usize as _;
    assert!(sources.sender(&header)?.is_none());
    header.hDevice = 12usize as _;
    header.dwSize -= 1;
    assert!(sources.sender(&header).is_err());
    header.dwSize += 1;
    header.dwType = RIM_TYPEMOUSE;
    assert!(sources.sender(&header).is_err());
    header.dwType = RIM_TYPEKEYBOARD;
    header.wParam = RIM_INPUT as usize;
    assert!(sources.sender(&header).is_err());
    Ok(())
}

#[test]
fn an_inherited_digit_can_be_released_on_an_unrelated_keyboard_without_consuming_the_next_thumb_press()
-> Result<()> {
    let mut edges = Edges {
        selection: 3,
        ignore: 1,
        ..Default::default()
    };
    let mut seen = vec![];
    edges.observe_releases(|usage| {
        seen.push(usage);
        Ok(true)
    })?;
    assert_eq!(seen, [30]);
    edges.accept(Event::Number(0, true), |_| panic!("inherited repeat"))?;
    edges.observe_releases(|usage| {
        assert_eq!(usage, 30);
        Ok(false)
    })?;
    assert_eq!(edges.ignore, 0);
    let mut sent = Vec::new();
    for pressed in [true, true, false] {
        edges.observe_releases(|_| panic!("no other digits queried"))?;
        edges.accept(Event::Number(0, pressed), |n| {
            sent.push(n);
            Ok(())
        })?;
    }
    assert_eq!(sent, [1 | DOWN, 1]);
    Ok(())
}

#[test]
fn thumb_edges_ignore_typing_inherited_repeats_and_unselected_keys() -> Result<()> {
    let mut edges = Edges {
        selection: 0x801,
        ignore: 1,
        ..Default::default()
    };
    let mut sent = Vec::new();
    let mut send = |n| {
        sent.push(n);
        Ok(())
    };
    for (scan, flags) in [
        (0x1e, 0),
        (0x02, 2),
        (0x02, 0),
        (0x02, 0),
        (0x02, 1),
        (0x03, 0),
        (0x03, 1),
        (0x02, 0),
        (0x02, 0),
        (0x02, 1),
        (0x02, 1),
        (0x0d, 0),
        (0x0d, 1),
    ] {
        if let Some(event) = input::keyboard(RAWKEYBOARD {
            MakeCode: scan,
            Flags: flags,
            ..Default::default()
        })? {
            edges.accept(event, &mut send)?;
        }
    }
    assert_eq!(sent, [DOWN | 1, 1, DOWN | 12, 12]);
    assert_eq!(edges.down, 0);
    assert!(
        input::keyboard(RAWKEYBOARD {
            MakeCode: 0xff,
            ..Default::default()
        })
        .is_err()
    );
    Ok(())
}

#[test]
fn secondary_mouse_edges_and_wheel_pulses_leave_primary_and_tilt_alone() -> Result<()> {
    let mut edges = Edges {
        selection: (1 << FIRST_TILT) - 1,
        ..Default::default()
    };
    let mut sent = Vec::new();
    let mut send = |n| {
        sent.push(n);
        Ok(())
    };
    for (flags, delta) in [
        (RI_MOUSE_LEFT_BUTTON_DOWN, 0),
        (RI_MOUSE_LEFT_BUTTON_UP, 0),
        (RI_MOUSE_RIGHT_BUTTON_DOWN | RI_MOUSE_BUTTON_5_DOWN, 0),
        (RI_MOUSE_BUTTON_5_UP | RI_MOUSE_RIGHT_BUTTON_UP, 0),
        (RI_MOUSE_HWHEEL, 120),
        (RI_MOUSE_WHEEL, 30),
        (RI_MOUSE_WHEEL, 90),
        (RI_MOUSE_WHEEL, -120),
    ] {
        edges.accept(edges.pointer(flags as u16, delta, 0x60).unwrap(), &mut send)?;
    }
    assert_eq!(
        sent,
        [DOWN | 13, DOWN | 16, 13, 16, DOWN | 17, 17, DOWN | 18, 18]
    );
    assert_eq!(edges.down, 0);
    assert!(
        edges
            .accept(
                edges.pointer(RI_MOUSE_WHEEL as u16, i16::MIN, 0).unwrap(),
                |_| panic!()
            )
            .is_err()
    );
    Ok(())
}

#[test]
fn tilt_needs_a_selected_switch_and_never_infers_it_from_vertical_scrolling() -> Result<()> {
    for pid in [WIRED, DOCK, 0x40, 0x15, 0x25, 0x36, 0x44, 0x45, 0x46] {
        let r = Request {
            pid,
            selection: 3 << FIRST_TILT,
            ..request()
        };
        assert_eq!(
            Request::decode(&r.encode()).is_some(),
            matches!(pid, 0x3e..=0x40 | 0x44 | 0x45)
        );
    }
    let mut edges = Edges {
        selection: 3 << FIRST_TILT,
        ..Default::default()
    };
    let mut emitted = Vec::new();
    for (flags, delta, raw) in [
        (RI_MOUSE_WHEEL, 120, 0),
        (RI_MOUSE_HWHEEL, 40, 0),
        (RI_MOUSE_WHEEL, -120, 0),
        (RI_MOUSE_HWHEEL, 80, 0),
        (RI_MOUSE_HWHEEL, -120, 0),
        (RI_MOUSE_HWHEEL | RI_MOUSE_WHEEL, 120, 0),
        (RI_MOUSE_HWHEEL, 120, 0x40),
        (RI_MOUSE_WHEEL, 120, 0x40),
        (0, 0, 0x40),
        (RI_MOUSE_HWHEEL, 120, 0),
        (0, 0, 0x20),
        (0, 0, 0),
    ] {
        if let Some(event) = edges.pointer(flags as u16, delta, raw) {
            edges.accept(event, |n| {
                emitted.push(request().event(packet(n, 1), 1).unwrap());
                Ok(())
            })?;
        }
    }
    let right = Button::RightTilt as u8;
    let left = Button::LeftTilt as u8;
    assert_eq!(
        emitted,
        [right, left, right, left]
            .into_iter()
            .flat_map(|k| [(k, true), (k, false)])
            .collect::<Vec<_>>()
    );
    assert!(edges.pointer(0, 0, 0x1f).is_none());
    assert_eq!(edges.down, 0);
    Ok(())
}
