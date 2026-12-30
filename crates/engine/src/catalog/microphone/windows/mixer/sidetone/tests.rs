use super::*;
use monitor::Action::{self, *};

fn channel(pid: u16, muted: bool, db: f32) -> Channel {
    let id = "mock|capture";
    let mut row = Channel {
        id: id.into(),
        label: "Headset microphone".into(),
        levels: vec![0.2],
        muted: Some(false),
        usb: Default::default(),
    };
    row.usb.sidetone = Some(Status::Verified(Reading::simulated(
        pid,
        key(id),
        key("headset"),
        muted,
        db,
    )));
    row
}

fn reading(channel: &Channel) -> Reading {
    let Some(Status::Verified(r)) = channel.usb.sidetone else {
        panic!()
    };
    r
}

fn plan(before: &Channel, action: Action) -> Option<(Edit, Channel)> {
    let target = reading(before).next(action, before.muted)?;
    let mut after = before.clone();
    after.usb.sidetone = Some(Status::Verified(target.project(before)?));
    Some((
        Edit {
            before: before.clone(),
            change: Change::Sidetone(target),
        },
        after,
    ))
}

#[test]
fn dedicated_monitor_edits_change_one_exact_subunit_and_preserve_both_masters() {
    for pid in [0x560, 0x56d, 0x59f, 0x5b6] {
        for (db, muted, action, command) in [
            (-48., true, Enable, Command::MonitorMute(false)),
            (-18., true, Enable, Command::MonitorMute(false)),
            (-1., false, Disable, Command::MonitorMute(true)),
            (-18., false, Quieter, Command::MonitorDb(-21., 2)),
            (-59., true, Quieter, Command::MonitorDb(-60., 2)),
            (-22.5, false, Louder, Command::MonitorDb(-19.5, 2)),
            (-18.5, true, Louder, Command::MonitorDb(-18., 2)),
        ] {
            let row = channel(pid, muted, db);
            let (edit, expected) = plan(&row, action).unwrap();
            let mut reads = [row.clone(), expected.clone()].into_iter();
            let mut sent = None;
            issue(
                &edit,
                || reads.next(),
                |actual| {
                    sent = Some(actual);
                    true
                },
            )
            .unwrap();
            assert_eq!(sent, Some(command));
            assert!(reads.next().is_none());
            assert_eq!(row.levels, expected.levels);
            assert_eq!(row.muted, expected.muted);
            match action {
                Enable | Disable => assert_eq!(reading(&expected).db(), db),
                _ => assert_eq!(reading(&expected).muted(), muted),
            }
        }
    }
}

#[test]
fn never_raise_a_quiet_value_on_enable_or_reach_through_an_unknown_mic_mute() {
    for n in 0..=120 {
        let db = -0.5 * n as f32;
        for muted in [true, false] {
            let mut row = channel(0x560, muted, db);
            assert_eq!(plan(&row, Enable).is_some(), muted && db <= -18.);
            assert_eq!(plan(&row, Disable).is_some(), !muted);
            assert_eq!(plan(&row, Quieter).is_some(), db > -60.);
            assert_eq!(plan(&row, Louder).is_some(), db < -18.);
            for mic in [Some(true), None] {
                row.muted = mic;
                assert!(plan(&row, Enable).is_none());
                if !muted {
                    assert!(plan(&row, Louder).is_none());
                }
            }
        }
    }
    let mut row = channel(0x5b6, true, -48.);
    let mut r = reading(&row);
    r.level = Level::read(1, |_| Some([-48., -60., 0., 6.])).unwrap();
    row.usb.sidetone = Some(Status::Verified(r));
    assert!(plan(&row, Louder).is_none());
    let (edit, expected) = plan(&row, Quieter).unwrap();
    let mut pair = [row, expected].into_iter();
    issue(
        &edit,
        || pair.next(),
        |cmd| cmd == Command::MonitorDb(-54., 1),
    )
    .unwrap();
}

#[test]
fn stale_topology_endpoint_or_sibling_field_never_reaches_a_setter() {
    let row = channel(0x56d, true, -27.);
    let (edit, after) = plan(&row, Enable).unwrap();
    let never = |_| panic!("unexpected write");
    let mut wrong = Vec::new();
    for change in [
        Status::Unavailable,
        Status::Ambiguous,
        Status::Verified(Reading {
            input: key("replacement"),
            ..reading(&row)
        }),
        Status::Verified(Reading {
            output: key("default"),
            ..reading(&row)
        }),
        Status::Verified(Reading {
            connectors: (4, 6),
            ..reading(&row)
        }),
        Status::Verified(Reading {
            arrival: Unit::new(0x56d, b"mock", 456),
            ..reading(&row)
        }),
    ] {
        let mut mismatch = row.clone();
        mismatch.usb.sidetone = Some(change);
        wrong.push(mismatch);
    }
    wrong.extend([
        Channel {
            muted: Some(true),
            ..row.clone()
        },
        Channel {
            levels: vec![0.21],
            ..row.clone()
        },
        Channel {
            id: "different".into(),
            ..row.clone()
        },
        Channel {
            usb: Default::default(),
            ..row.clone()
        },
        channel(0x59f, true, -27.),
        channel(0x56d, true, -28.),
        after,
    ]);
    for wrong in wrong {
        assert!(issue(&edit, || Some(wrong.clone()), never).is_err());
    }
    for change in [Change::Mute(true), Change::Volume(41)] {
        let forged = Edit {
            before: row.clone(),
            change,
        };
        assert!(issue(&forged, || Some(row.clone()), never).is_err());
    }
    assert!(issue(&edit, || None, never).is_err());
}

#[test]
fn a_lost_ack_rechecks_once_without_retry_and_changed_channels_are_unconfirmed() {
    let row = channel(0x59f, false, -48.);
    let (edit, after) = plan(&row, Quieter).unwrap();
    for (ack, final_state) in [
        (false, Some(after.clone())),
        (false, None),
        (true, None),
        (true, Some(row.clone())),
        (
            true,
            Some(Channel {
                muted: Some(true),
                ..after.clone()
            }),
        ),
        (true, Some(channel(0x59f, true, -51.))),
    ] {
        let mut reads = [Some(row.clone()), final_state].into_iter();
        let mut count = 0;
        let err = issue(
            &edit,
            || reads.next().unwrap(),
            |cmd| {
                count += 1;
                assert_eq!(cmd, Command::MonitorDb(-51., 2));
                ack
            },
        )
        .unwrap_err();
        assert_eq!(err.to_string(), UNCERTAIN);
        assert_eq!(count, 1);
        assert!(reads.next().is_none());
    }
}
