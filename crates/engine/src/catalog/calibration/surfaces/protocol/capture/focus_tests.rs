use super::*;
use crate::catalog::calibration::surfaces::tests::{intercept, sensor};

fn aborted(
    fault: Option<u8>,
    mut edit: impl FnMut(&mut [u8; 90], &Handle) + 'static,
) -> Result<Vec<u8>> {
    let (mut link, writes) = sensor(0x7b, [0, 4], fault);
    let dev = Sensor::open(&mut link)?;
    let (handle, request) = Request::new(
        link.pid,
        Mat {
            key: "Desk".into(),
            level: 5,
            landing: None,
            sample: None,
        },
    );
    let cancel = Handle(request.signals.clone());
    let link = intercept(link, move |frame| edit(frame, &cancel));
    let result = request.capture(link, &dev, false, Some(Distances::Standard(2)), |emit| {
        match handle.phase() {
            0 => {
                emit(SurfaceEvent::Status(0));
                handle.finish();
            }
            1 => {}
            3 => emit(SurfaceEvent::Status(1)),
            _ => unreachable!(),
        }
        Ok(())
    });
    assert!(result.is_err());
    let writes = writes.borrow();
    for (i, command) in writes.iter().enumerate() {
        assert!(!writes[..i].contains(command), "repeated {command:?}");
    }
    Ok(writes.iter().map(|(op, _)| *op).collect())
}

#[test]
fn cancellation_during_sensor_preparation_never_starts_sampling() -> Result<()> {
    for (at, expected) in [(0x85, vec![]), (3, vec![3, 3]), (11, vec![3, 11, 11, 3])] {
        let ops = aborted(None, move |frame, handle| {
            if frame[7] == at {
                handle.cancel()
            }
        })?;
        assert_eq!(ops, expected);
    }
    Ok(())
}

#[test]
fn lost_acks_restore_only_attempted_steps_without_resending_the_command() -> Result<()> {
    for (at, expected) in [
        (3, vec![3, 3]),
        (11, vec![3, 11, 11, 3]),
        (9, vec![3, 11, 9, 9, 5, 11, 3]),
        (5, vec![3, 11, 9, 9, 5, 11, 3]),
    ] {
        assert_eq!(aborted(Some(at), |_, _| {})?, expected);
    }
    Ok(())
}

#[test]
fn failed_setup_does_not_claim_another_mode_or_curve() -> Result<()> {
    let mut previous = false;
    let ops = aborted(None, move |frame, _| match frame[7] {
        0x85 if previous => frame[10] = 9,
        0x85 => previous = true,
        _ => {}
    })?;
    assert!(ops.is_empty());

    let mut enabled = false;
    let ops = aborted(None, move |frame, _| match frame[7] {
        3 => enabled = true,
        0x8b if enabled => frame[10..12].copy_from_slice(&[5, 0]),
        _ => {}
    })?;
    assert_eq!(ops, [3]);

    let mut switched = false;
    let ops = aborted(None, move |frame, _| match frame[7] {
        11 => switched = true,
        0x85 if switched => frame[10..18].copy_from_slice(&[32, 48, 17, 8, 17, 5, 15, 10]),
        _ => {}
    })?;
    assert_eq!(ops, [3, 11]);
    Ok(())
}

#[test]
fn a_new_curve_after_the_result_read_is_never_undone() -> Result<()> {
    let mut stopped = false;
    let mut observed = false;
    let ops = aborted(None, move |frame, _| match frame[7] {
        9 if frame[11] == 1 => stopped = true,
        0x85 if stopped && observed => frame[17] = 9,
        0x85 if stopped => observed = true,
        _ => {}
    })?;
    assert_eq!(ops, [3, 11, 9, 9]);

    let mut reset = false;
    let ops = aborted(None, move |frame, _| match frame[7] {
        5 => reset = true,
        0x85 if reset => frame[10] = 11,
        _ => {}
    })?;
    assert_eq!(ops, [3, 11, 9, 9, 5]);
    Ok(())
}
