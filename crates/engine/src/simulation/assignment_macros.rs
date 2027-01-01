//! Faults between macro resolution, assignment and recovery on a dedicated mouse.
use super::*;
use crate::device::{LocalState, MacroResolution};
use std::{cell::Cell, rc::Rc};

fn with_example_macro(mut hook: impl FnMut(&mut Mouse, &[u8; 90]) -> Result<()> + 'static) -> Link {
    let mut initial = true;
    intercept(move |mouse, packet| {
        if std::mem::take(&mut initial) {
            let mut header = vec![0; 250];
            header[16..20].copy_from_slice(&2u32.to_le_bytes());
            header[20..24].copy_from_slice(b"Hold");
            mouse.flash.insert(
                1,
                Image {
                    header,
                    data: example_macro().encode()?,
                },
            );
        }
        hook(mouse, packet)
    })
}

fn replace_body(mouse: &mut Mouse, id: u16) {
    // Same slot, metadata, name, length and event count. Only the key differs.
    mouse.flash.get_mut(&id).unwrap().data = vec![1, 5, 2, 5];
}

fn one_local_macro() -> (Profile, [Sequence; 2]) {
    let (mut profile, local) = local_macro_pair();
    profile.maps.remove(&65);
    profile.macro_names.remove(&65);
    (profile, local)
}

#[test]
fn an_unrelated_incomplete_slot_does_not_block_reusing_a_verified_macro() -> Result<()> {
    let mut link = with_example_macro(|mouse, packet| {
        // A previous interrupted allocation can leave an unreadable name.
        mouse.flash.entry(2).or_insert_with(|| Image {
            header: vec![0; 250],
            data: vec![0; 4],
        });
        if packet[6] == 6 {
            assert!(packet[7] >= 128, "unexpected flash write");
        }
        full_inventory(mouse, packet)
    });
    let (mut profile, local) = one_local_macro();
    let mut check = link.prepare_apply(Area::Keys, &profile)?;
    assert!(matches!(
        link.resolve_for_apply(&mut check, &mut profile, &local, false)?,
        MacroResolution::Ready
    ));
    link.apply_prepared(check, &profile)?;
    assert_eq!(link.key(0, 64)?[2..4], [0, 1]);
    assert_eq!(link.macro_ids()?, [1, 2]);
    Ok(())
}

#[test]
fn allocation_rechecks_the_directory_after_macro_event_reads() -> Result<()> {
    let mut link = with_example_macro(|mouse, packet| {
        assert!(
            packet[7] >= 128,
            "unexpected write after a concurrent upload"
        );
        full_inventory(mouse, packet)?;
        if packet[6..8] == [6, 0x89] && mouse.flash.len() == 1 {
            // Another editor supplied the missing copy during the first match.
            let first = &mouse.flash[&1];
            let mut header = first.header.clone();
            header[0] ^= 1;
            header[20..25].copy_from_slice(b"Other");
            let data = first.data.clone();
            mouse.flash.insert(2, Image { header, data });
        }
        Ok(())
    });
    let (mut profile, local) = local_macro_pair();
    let before = profile.clone();
    let error = link.resolve_macros(&mut profile, &local).unwrap_err();
    assert!(
        error.to_string().contains("macro slots changed"),
        "{error:#}"
    );
    assert_eq!(profile, before);
    assert_eq!(link.macro_ids()?, [1, 2]);
    link.resolve_macros(&mut profile, &local)?;
    assert_eq!(profile.maps[&64].value, 1);
    assert_eq!(profile.maps[&65].value, 2);
    Ok(())
}

#[test]
fn an_id_taken_while_checking_the_named_bank_is_not_allocated_again() -> Result<()> {
    let key = Slot {
        id: 2,
        label: "Work".into(),
        identity: Some([7; 16]),
    };
    let active = key.clone();
    let mut scanned = false;
    let mut link = intercept(move |mouse, packet| {
        match (packet[6], packet[7]) {
            (5, 0x84) => mouse.reply = response(packet, &[active.id]),
            (5, 0x88) => {
                mouse.reply = response(packet, &header_page(packet, &active));
                if std::mem::take(&mut scanned) {
                    mouse.flash.insert(
                        1,
                        Image {
                            header: vec![0; 250],
                            data: vec![1, 5, 2, 5],
                        },
                    );
                }
            }
            _ => {
                scanned |= packet[6..8] == [2, 0x8c] && packet[8] == 5;
                assert_ne!(packet[6..8], [6, 8], "allocated another editor's slot");
                full_inventory(mouse, packet)?;
            }
        }
        Ok(())
    });
    let (mut profile, local) = one_local_macro();
    let mut check = link.prepare_apply(Area::Keys, &profile)?;
    check.pin_live(&mut link, &key)?;
    let result = link.prepare_assignments(&mut check, &mut profile, &local);
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("macro slots changed")
    );
    assert_eq!(link.macro_ids()?, [1]);
    Ok(())
}

#[test]
fn an_upload_must_not_hide_replacement_of_an_earlier_match() -> Result<()> {
    let mut link = with_example_macro(|mouse, packet| {
        if packet[6..8] == [6, 8] && packet[8..10] == [0, 2] {
            replace_body(mouse, 1);
        }
        assert_ne!(packet[6..8], [2, 12], "assigned a stale macro");
        full_inventory(mouse, packet)
    });
    let (mut profile, local) = local_macro_pair();
    let mut check = link.prepare_apply(Area::Keys, &profile)?;
    assert!(matches!(
        link.resolve_for_apply(&mut check, &mut profile, &local, false)?,
        MacroResolution::UploadRequired
    ));
    assert_eq!(link.macro_ids()?, [1]);
    link.prepare_assignments(&mut check, &mut profile, &local)?;
    let error = link.apply_prepared(check, &profile).unwrap_err();
    assert!(
        format!("{error:#}").contains("profile or macro changed"),
        "{error:#}"
    );
    assert_eq!(link.macro_ids()?, [1, 2]);
    assert_eq!(link.read_macro(2)?, local[1]);
    Ok(())
}

#[test]
fn verified_upload_after_lost_ack_is_still_checked_before_assignment() -> Result<()> {
    let mut link = intercept(|mouse, packet| {
        assert_ne!(packet[6..8], [2, 12], "assigned a replaced upload");
        assert_ne!(packet[6..8], [6, 3], "erased the replacement");
        full_inventory(mouse, packet)?;
        if packet[6..8] == [6, 9] {
            bail!("Lost data acknowledgement");
        }
        if packet[6..8] == [6, 137] {
            // Recovery sees our bytes, then another editor replaces them.
            replace_body(mouse, 1);
        }
        Ok(())
    });
    let (mut profile, local) = one_local_macro();
    let mut check = link.prepare_apply(Area::Keys, &profile)?;
    link.prepare_assignments(&mut check, &mut profile, &local)?;
    let error = link.apply_prepared(check, &profile).unwrap_err();
    assert!(
        format!("{error:#}").contains("profile or macro changed"),
        "{error:#}"
    );
    Ok(())
}

#[test]
fn a_replaced_body_cannot_be_activated_or_reported_as_an_unchanged_assignment() -> Result<()> {
    for activation in [false, true] {
        let swap = Rc::new(Cell::new(false));
        let pending = swap.clone();
        let mut link = with_example_macro(move |mouse, packet| {
            if pending.replace(false) {
                replace_body(mouse, 1);
                if !activation {
                    mouse.keys.insert((0, 64, 0), vec![3, 3, 0, 1, 1, 0, 0]);
                }
            }
            assert_ne!(packet[6..8], [2, 12], "assigned a stale macro");
            full_inventory(mouse, packet)
        });
        let (mut profile, local) = one_local_macro();
        let slot = Slot::named(1, "Default");
        let mut check = link.prepare_apply(Area::Keys, &profile)?;
        check.pin_live(&mut link, &slot)?;
        assert!(matches!(
            link.resolve_for_apply(&mut check, &mut profile, &local, false)?,
            MacroResolution::Ready
        ));
        swap.set(true);
        let result = if activation {
            LocalState::switch(&mut link, &check, &slot, &profile, None, Some([800; 2])).map(|_| ())
        } else {
            link.apply_prepared(check, &profile)
        };
        let error = result.unwrap_err();
        assert!(
            format!("{error:#}").contains("profile or macro changed"),
            "{error:#}"
        );
    }
    Ok(())
}

#[test]
fn reconnect_rechecks_a_matching_macro_without_any_writes() -> Result<()> {
    let mut link = with_example_macro(|mouse, packet| {
        assert!(packet[7] >= 128, "unexpected reconnect write");
        match (packet[6], packet[7]) {
            (5, 0x8a) => mouse.reply = response(packet, &[5]),
            (5, 0x80) => mouse.reply = response(packet, &[1]),
            (5, 0x81) => mouse.reply = response(packet, &[5, 1]),
            _ => full_inventory(mouse, packet)?,
        }
        if packet[6..8] == [6, 137] {
            replace_body(mouse, 1);
        }
        Ok(())
    });
    let (mut profile, local) = one_local_macro();
    let error = link
        .restore_slot_keys(Slot::named(1, "Default"), &mut profile, &local)
        .unwrap_err();
    assert!(
        format!("{error:#}").contains("profile or macro changed"),
        "{error:#}"
    );
    Ok(())
}

#[test]
fn earlier_writes_cannot_authorize_later_use_of_a_replaced_macro() -> Result<()> {
    let mut link = with_example_macro(|mouse, packet| {
        if packet[6..8] == [2, 12] {
            assert_eq!(packet[9], 64, "assigned stale second macro");
            replace_body(mouse, 1);
        }
        full_inventory(mouse, packet)
    });
    let (mut profile, local) = local_macro_pair();
    profile
        .maps
        .insert(64, Binding::new(ActionKind::DoubleClick));
    profile.macro_names.remove(&64);
    profile.macro_names.insert(65, local[0].name.clone());
    let original = link.key(0, 64)?;
    let mut check = link.prepare_apply(Area::Keys, &profile)?;
    link.prepare_assignments(&mut check, &mut profile, &local)?;
    let error = link.apply_prepared(check, &profile).unwrap_err();
    assert!(
        format!("{error:#}").contains("profile or macro changed"),
        "{error:#}"
    );
    assert_eq!(link.key(0, 64)?, original);
    Ok(())
}

#[test]
fn ordinary_button_batches_do_not_read_macro_flash() -> Result<()> {
    let mut link = intercept(|mouse, packet| {
        assert_ne!(packet[6], 6, "unrelated flash access");
        full_inventory(mouse, packet)
    });
    let mut profile = Profile::default();
    for key in [64, 65] {
        profile
            .maps
            .insert(key, Binding::new(ActionKind::DoubleClick));
    }
    link.apply(Area::Keys, &profile)?;
    link.apply(Area::Keys, &profile)
}

#[test]
fn hardware_only_assignment_and_single_button_repair_need_no_event_reads() -> Result<()> {
    let mut link = with_example_macro(|mouse, packet| {
        assert_ne!(packet[6..8], [6, 137], "read a hardware-only macro");
        full_inventory(mouse, packet)?;
        if packet[6..8] == [2, 12] {
            mouse.flash.clear();
        }
        Ok(())
    });
    let (mut profile, _) = one_local_macro();
    profile.maps.get_mut(&64).unwrap().value = 1;
    link.apply(Area::Keys, &profile)?;
    profile.macro_names.clear();
    let next = Binding::new(ActionKind::DoubleClick);
    profile.maps.insert(64, next.clone());
    link.apply(Area::Keys, &profile)?;
    assert_eq!(link.key(0, 64)?, next.encode()?);
    Ok(())
}

#[test]
fn rollback_requires_the_original_macro_metadata_and_bytes() -> Result<()> {
    for fault in ["unchanged", "opaque", "removed", "events", "metadata"] {
        let mut link = with_example_macro(move |mouse, packet| {
            if fault == "opaque" {
                mouse.flash.get_mut(&1).unwrap().data = vec![0xff];
            }
            if packet[6..8] == [2, 12] && packet[9] == 65 {
                match fault {
                    "removed" => {
                        mouse.flash.remove(&1);
                    }
                    "events" => replace_body(mouse, 1),
                    "metadata" => mouse.flash.get_mut(&1).unwrap().header[0] ^= 1,
                    _ => {}
                }
                bail!("second assignment failed");
            }
            full_inventory(mouse, packet)
        });
        let seq = example_macro();
        let mut profile = Profile::default();
        let original = Binding {
            value: 1,
            ..Binding::new(ActionKind::MacroHeld)
        };
        profile.maps.insert(64, original.clone());
        profile.macro_names.insert(64, seq.name);
        link.apply(Area::Keys, &profile)?;
        let next = Binding::new(ActionKind::DoubleClick);
        profile.macro_names.clear();
        for key in [64, 65] {
            profile.maps.insert(key, next.clone());
        }
        let error = link.apply(Area::Keys, &profile).unwrap_err();
        let reason = format!("{error:#}");
        assert!(reason.contains("second assignment failed"), "{reason}");
        let intact = matches!(fault, "unchanged" | "opaque");
        let expected = if intact { &original } else { &next };
        assert_eq!(link.key(0, 64)?, expected.encode()?, "{fault}");
        assert_eq!(reason.contains("Could not restore button 64"), !intact);
        assert_eq!(
            reason.contains("Original macro for button 64 is missing or changed"),
            !intact
        );
    }
    Ok(())
}
