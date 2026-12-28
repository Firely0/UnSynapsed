use super::*;
fn e(type_: u16, code: u16, value: i32) -> Event {
    // SAFETY: integer-only synthetic event with a zero timestamp.
    Event {
        type_,
        code,
        value,
        ..unsafe { std::mem::zeroed() }
    }
}
fn sent(frame: &Frame) -> Vec<(u16, u16, i32)> {
    frame
        .events
        .iter()
        .map(|x| (x.type_, x.code, x.value))
        .collect()
}
#[test]
fn forward_only_unassigned_events_and_keep_a_press_with_its_release() -> Result<()> {
    let mut frame = Frame::default();
    frame.configure(Source::Key(30), 4)?;
    let mut received = Vec::new();
    for event in [
        e(MSC, 4, 14),
        e(KEY, 30, 1),
        e(KEY, 30, 2),
        e(MSC, 4, 15),
        e(KEY, 31, 1),
        e(KEY, 30, 0),
        e(KEY, 31, 0),
        e(0, 0, 0),
    ] {
        frame.receive(event, &mut |v| {
            received.push(v);
            if received.len() == 1 {
                Route::Consume
            } else {
                Route::Pass
            }
        })?;
    }
    assert_eq!(received, [Switch::Key(4, true), Switch::Key(4, false)]);
    assert_eq!(
        sent(&frame),
        [(MSC, 4, 15), (KEY, 31, 1), (KEY, 31, 0), (0, 0, 0)]
    );
    assert!(frame.forwarded.is_empty());
    assert!(frame.consumed.is_empty());
    Ok(())
}
#[test]
fn paired_key_reversal_has_an_up_for_every_down() -> Result<()> {
    let mut frame = Frame::default();
    frame.configure(Source::Key(30), 4)?;
    frame.configure(Source::Key(32), 7)?;
    for (code, v, action) in [
        (30, 1, Route::Pass),
        (32, 1, Route::Swap { up: 4, down: 7 }),
        (30, 2, Route::Consume),
        (32, 0, Route::Swap { up: 7, down: 4 }),
        (30, 0, Route::Pass),
    ] {
        frame.receive(e(KEY, code, v), &mut |_| action)?;
    }
    assert_eq!(
        sent(&frame),
        [
            (KEY, 30, 1),
            (KEY, 30, 0),
            (KEY, 32, 1),
            (KEY, 32, 0),
            (KEY, 30, 1),
            (KEY, 30, 0)
        ]
    );
    assert!(frame.forwarded.is_empty());
    Ok(())
}
#[test]
fn mirrored_motion_keeps_its_frame_and_never_doubles_a_wheel_tick() -> Result<()> {
    let mut frame = Frame::default();
    let up = Button::Up as u8;
    frame.configure(
        Source::Wheel {
            horizontal: false,
            precise: true,
        },
        up,
    )?;
    let mut received = Vec::new();
    for event in [
        e(REL, 0, -13),
        e(REL, WHEEL, 1),
        e(REL, WHEEL_HI, 120),
        e(REL, 1, 7),
        e(REL, WHEEL, -1),
        e(REL, WHEEL_HI, -120),
        e(0, 0, 0),
    ] {
        frame.receive(event, &mut |v| {
            received.push(v);
            Route::Consume
        })?;
    }
    assert_eq!(
        received,
        [
            Switch::Duplicate(up),
            Switch::Wheel {
                horizontal: false,
                delta: 120,
                tick: 120
            }
        ]
    );
    assert_eq!(
        sent(&frame),
        [
            (REL, 0, -13),
            (REL, 1, 7),
            (REL, WHEEL, -1),
            (REL, WHEEL_HI, -120),
            (0, 0, 0)
        ]
    );
    assert!(frame.receive(e(0, 3, 0), &mut |_| unreachable!()).is_err());
    Ok(())
}
