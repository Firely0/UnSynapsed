use super::*;

fn selected() -> (Focus, Filter) {
    let focus = Focus::begin(true).unwrap();
    let reader = Filter {
        kind: RIM_TYPEKEYBOARD,
        window: 7,
        guard: focus.0.clone(),
        handles: [(3, "a".into()), (4, "b".into())].into(),
        codes: [(0x1e, 4), (0xe01c, 0x58), (0xe045, 0x53)].into(),
        state: State::new([false; 256]),
    };
    (focus, reader)
}

#[test]
fn raw_input_names_need_an_exact_usb_interface_and_pid() {
    let name = r"\\?\HID#VID_1532&PID_026C&MI_00&Col01#slot";
    assert!(candidate(name, 0x26c));
    assert!(candidate(&name.to_ascii_lowercase(), 0x26c));
    assert!(!candidate(name, 0x26d));
    for (field, value) in [
        ("VID_1532", "VID_0532"),
        ("PID_026C", "PID_026CC"),
        ("HID", "ROOT"),
        ("MI_00", "Col01"),
        ("slot", ""),
    ] {
        assert!(!candidate(&name.replace(field, value), 0x26c));
    }
}

fn key(scan: u16, flags: u32) -> Option<Change> {
    Some(Change::Key(RAWKEYBOARD {
        MakeCode: scan,
        Flags: flags as u16,
        ..Default::default()
    }))
}

#[test]
fn unrelated_senders_have_no_payload_read_and_unselected_scans_do_not_trigger() {
    let (_focus, mut reader) = selected();
    reader.route((RIM_TYPEKEYBOARD, 5), || panic!("unexpected sender"));
    for scan in [0x1c, 0x30, 0x45, 0xff] {
        reader.route((RIM_TYPEKEYBOARD, 3), || key(scan, 0));
    }
    reader.route((RIM_TYPEKEYBOARD, 4), || key(0x1e, RI_KEY_E1));
    assert_eq!(reader.state.take().rise, [false; 256]);
    reader.route((RIM_TYPEKEYBOARD, 4), || key(0x1c, RI_KEY_E0));
    reader.route((RIM_TYPEKEYBOARD, 4), || {
        key(0x1c, RI_KEY_E0 | RI_KEY_BREAK)
    });
    reader.route((RIM_TYPEKEYBOARD, 3), || key(0x1e, 0));
    let edges = reader.state.take();
    assert!(edges.down[4] && edges.rise[4]);
    assert!(edges.rise[0x58] && edges.fall[0x58] && !edges.down[0x58]);
    reader.route((RIM_TYPEKEYBOARD, 3), || key(0x1e, 0));
    assert_eq!(reader.state.take().rise, [false; 256]);
}

#[test]
fn changing_any_reviewed_handle_or_window_permanently_closes_the_grant() {
    for mode in 0..4 {
        let (focus, mut reader) = selected();
        reader.changed(10);
        assert!(reader.ready(Some(7)));
        match mode {
            0 => reader.changed(4),
            1 => assert!(!reader.ready(Some(12))),
            2 => assert!(!reader.ready(None)),
            _ => reader.route((RIM_TYPEKEYBOARD, 3), || None),
        }
        assert!(!focus.update(true));
        assert!(!reader.ready(Some(7)));
        reader.route((RIM_TYPEKEYBOARD, 3), || panic!("expired"));
    }
}

#[test]
fn mouse_reads_only_approved_buttons_never_a_key_collection_or_a_wheel() {
    let (_focus, mut reader) = selected();
    reader.kind = RIM_TYPEMOUSE;
    reader.codes = [(1, 1), (1 << 8, 5)].into();
    reader.route((RIM_TYPEKEYBOARD, 3), || panic!("wrong collection"));
    reader.route((RIM_TYPEMOUSE, 9), || panic!("wrong device"));
    reader.route((RIM_TYPEMOUSE, 3), || {
        Some(Change::Buttons(0x0c02 | 4 | 16 | 64))
    });
    let sample = reader.state.take();
    assert_eq!(sample.rise, [false; 256]);
    assert_eq!(sample.fall, [false; 256]);
    reader.route((RIM_TYPEMOUSE, 3), || Some(Change::Buttons(0x101)));
    reader.route((RIM_TYPEMOUSE, 3), || Some(Change::Buttons(0x200)));
    let sample = reader.state.take();
    assert!(sample.down[1] && sample.rise[1] && !sample.fall[1]);
    assert!(!sample.down[5] && sample.rise[5] && sample.fall[5]);
}
