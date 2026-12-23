//! Synthetic records with the same QDataStream envelope and body offsets as
//! Swarm 1.9478 and Swarm II 1.0.0.48. Never load a personal macro library.
use super::*;

fn name(group: &str) -> Vec<u8> {
    let data = group
        .encode_utf16()
        .flat_map(u16::to_be_bytes)
        .collect::<Vec<_>>();
    [(data.len() as u32).to_be_bytes().as_slice(), &data].concat()
}

fn group(title: &str, slots: &[Vec<u8>]) -> Vec<u8> {
    let mut group = name(title);
    group.extend_from_slice(&(slots.len() as u32).to_be_bytes());
    for slot in slots {
        group.extend_from_slice(&(slot.len() as u32).to_be_bytes());
        group.extend_from_slice(slot);
    }
    group
}

fn slot(title: &str, rows: &[(u8, u8, u32)]) -> Vec<u8> {
    let mut data = vec![0u8; SLOT];
    data[..5].copy_from_slice(&[1, 0, 0, 1, 0]);
    data[5..5 + title.len()].copy_from_slice(title.as_bytes());
    data[85..87].copy_from_slice(&(rows.len() as u16).to_le_bytes());
    for (event, (key, action, ms)) in data[87..].chunks_exact_mut(8).zip(rows) {
        event[0] = *key;
        event[1] = *action;
        event[4..8].copy_from_slice(&ms.to_le_bytes());
    }
    data
}

#[test]
fn swarm_preserves_multiple_groups_loops_and_post_event_timing() -> Result<()> {
    let mut combo = slot(
        "Click",
        &[(224, 1, 3), (0xf1, 1, 2), (0xf1, 2, 1), (224, 2, 0)],
    );
    combo[3..5].copy_from_slice(&4u16.to_le_bytes());
    let mut held = slot("Held", &[(4, 1, 0x0100_0001), (4, 2, 0)]);
    held[1] = 1;
    let mut toggle = slot("Toggle", &[(0xf0, 1, 10), (0xf0, 2, 0)]);
    toggle[1] = 2;
    let body = [
        MAGIC,
        &2u32.to_be_bytes(),
        &group("Mäuse", &[combo]),
        &group("⌨", &[held, toggle]),
    ]
    .concat();
    let index = [&2u32.to_be_bytes()[..], &name("Mäuse"), &name("⌨")].concat();
    let mut warnings = vec![];
    let got = parse_library(&body, Some(&index), &mut warnings)?;
    assert_eq!(got.len(), 3);
    assert_eq!(warnings.len(), 2);
    assert!(warnings[0].contains("Play while"));
    assert!(warnings[1].contains("Toggle"));
    assert_eq!(
        got[0].steps,
        [
            Step::LoopStart(4),
            Step::Down(224),
            Step::Delay(3),
            Step::Buttons(2),
            Step::Delay(2),
            Step::Buttons(0),
            Step::Delay(1),
            Step::Up(224),
            Step::LoopEnd
        ]
    );
    assert_eq!(
        got[1].steps,
        [Step::Down(4), Step::Delay(0x0100_0001), Step::Up(4)]
    );
    assert_eq!(
        got[2].steps,
        [Step::Buttons(1), Step::Delay(10), Step::Buttons(0)]
    );
    Ok(())
}

#[test]
fn full_swarm_slot_keeps_high_count_byte_and_ignores_stale_padding() -> Result<()> {
    let keys = [(4, 1, 1), (4, 2, 0)].repeat(1024);
    let mut full = slot("Renamed", &keys);
    full[43..47].copy_from_slice(&[0, 0x40, 0x57, 1]);
    let data = [
        MAGIC,
        &1u32.to_be_bytes(),
        &group("Group", &[full]),
        b"old bytes",
    ]
    .concat();
    let mut warnings = vec![];
    let list = parse("mine.dat", &data, &mut warnings)?.unwrap();
    assert!(warnings.is_empty());
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].name, "Renamed");
    assert_eq!(list[0].steps.len(), 3072);
    Ok(())
}

#[test]
fn old_swarm_splits_trigger_bits_and_supports_headerless_dat() -> Result<()> {
    let mut old = vec![0; OLD_SLOT];
    old[..4].copy_from_slice(&[3, b'A', 0, b'B']);
    old[33..35].copy_from_slice(&0x2002u16.to_le_bytes());
    old[35..43].copy_from_slice(&[0xf2, 1, 255, 1, 0xf2, 2, 0, 0]);
    let data = [
        &2u32.to_be_bytes()[..],
        &group("Empty", &[]),
        &group("Old", &[old]),
    ]
    .concat();
    for file in [&data[..], &[MAGIC, &data].concat()] {
        let mut warnings = vec![];
        let list = parse("legacy.DAT", file, &mut warnings)?.unwrap();
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("Toggle"));
        assert_eq!(list[0].name, "A");
        assert_eq!(
            list[0].steps,
            [
                Step::LoopStart(3),
                Step::Buttons(4),
                Step::Delay(511),
                Step::Buttons(0),
                Step::LoopEnd
            ]
        );
    }
    Ok(())
}

#[test]
fn malformed_records_do_not_import_partial_macros_or_swallow_other_files() -> Result<()> {
    let good = slot("Good", &[(4, 1, 0), (4, 2, 0)]);
    let mut oversized = good.clone();
    oversized[85..87].copy_from_slice(&2049u16.to_le_bytes());
    let mut bad_tag = good.clone();
    bad_tag[1] = 4;
    let items = [
        slot("Unknown key", &[(4, 1, 0), (255, 1, 0), (4, 2, 0)]),
        oversized,
        bad_tag,
        slot("Unpaired", &[(0xf0, 1, 1)]),
        good,
    ];
    let file = [MAGIC, &1u32.to_be_bytes(), &group("Mixed", &items)].concat();
    let mut warnings = vec![];
    let list = parse("mixed.dat", &file, &mut warnings)?.unwrap();
    assert_eq!(warnings.len(), 4);
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].name, "Good");
    assert!(parse("short.dat", &file[..file.len() - 1], &mut warnings).is_err());
    assert!(parse("bad.dat", b"ROCCAT01\xff\xff\xff\xff", &mut warnings).is_err());
    assert!(parse("index.dat", &name("Group"), &mut warnings)?.is_none());
    assert!(
        parse(
            "settings.ini",
            b"[Main]\n0=Sound\n[Sound]\n0=1",
            &mut warnings
        )?
        .is_none()
    );
    Ok(())
}

#[test]
fn pre_swarm_hex_records_are_checked_before_decoding() -> Result<()> {
    use std::fmt::Write;
    for (section, len, offset, press) in [
        ("SetMacro", 2061, 56, 1),
        ("SetMacro", 2057, 52, 1),
        ("Main", 2109, 56, 0),
        ("Main", 2105, 52, 0),
    ] {
        let mut record = vec![0u8; len - 1];
        record[0] = b'T';
        if len == 2061 {
            record[52] = 2;
        }
        record[offset] = 2;
        record[offset + 4..offset + 12].copy_from_slice(&[4, press, 5, 0, 4, press + 1, 0, 0]);
        record.push(record.iter().copied().fold(0, u8::wrapping_add));
        let mut data = format!("[{section}]\n0=Game\n[Game]\n0=");
        for b in record {
            write!(&mut data, "{b:02X}")?;
        }
        let mut warnings = vec![];
        let got = parse("keys.ini", data.as_bytes(), &mut warnings)?.unwrap();
        assert!(warnings.is_empty());
        let mut expected = vec![Step::Down(4), Step::Delay(5), Step::Up(4)];
        if len == 2061 {
            expected.insert(0, Step::LoopStart(2));
            expected.push(Step::LoopEnd);
        }
        assert_eq!(got[0].steps, expected);
        let latin1 = data
            .as_bytes()
            .iter()
            .map(|&x| if x == b'm' { 0xe4 } else { x })
            .collect::<Vec<_>>();
        let legacy = parse("keys.ini", &latin1, &mut warnings)?.unwrap();
        assert_eq!(legacy[0].steps, expected);
        let partial = format!("{data}\n1=AA");
        assert_eq!(
            parse("partial.dat", partial.as_bytes(), &mut warnings)?
                .unwrap()
                .len(),
            1
        );
        assert!(warnings.remove(0).contains("truncated"));
        let damaged = data.replacen("0=54", "0=55", 1);
        assert!(
            parse("broken.dat", damaged.as_bytes(), &mut warnings)?
                .unwrap()
                .is_empty()
        );
        assert!(warnings[0].contains("checksum"));
    }
    Ok(())
}

#[test]
fn installed_libraries_keep_custom_and_modified_groups_but_skip_untouched_presets() -> Result<()> {
    // The two stock Skype shortcuts are Alt+Page Up and Alt+Page Down.
    let chord = |key| [(0xe2, 1, 0), (key, 1, 0), (key, 2, 0), (0xe2, 2, 0)];
    let mut rows = [
        slot("Answer call", &chord(0x4b)),
        slot("Hang up", &chord(0x4e)),
    ];
    let library = |rows: &[Vec<u8>]| [MAGIC, &1u32.to_be_bytes(), &group("Skype", rows)].concat();
    let stock = library(&rows);
    let mut warnings = vec![];
    assert!(parse_library(&stock, None, &mut warnings)?.is_empty());
    assert_eq!(
        parse("export.dat", &stock, &mut warnings)?.unwrap().len(),
        2
    );
    let index = [&1u32.to_be_bytes()[..], &name("Skype")].concat();
    assert_eq!(parse_library(&stock, Some(&index), &mut warnings)?.len(), 2);
    rows[1][87 + 4] = 10;
    assert_eq!(
        parse_library(&library(&rows), None, &mut warnings)?.len(),
        2
    );
    assert!(warnings.is_empty());
    assert!(parse_library(&stock, Some(&index[..5]), &mut warnings)?.is_empty());
    assert!(warnings[0].contains("index"));
    Ok(())
}
