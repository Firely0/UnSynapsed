//! Additional actions have their own foreground worker. These sessions
//! never install a hook and never consume the original desktop input.
use super::*;
use crate::catalog::onboard::local::mouse_buttons::Observer;

pub(super) const CHANGED: &str = "The selected device changed. Refresh the device list.";

fn batch(
    mut stopped: impl FnMut() -> Option<Completion>,
    mut next: impl FnMut() -> Result<Option<(u8, bool)>>,
    mut deliver: impl FnMut(u8, bool) -> bool,
) -> Option<Completion> {
    for _ in 0..64 {
        if let Some(end) = stopped() {
            return Some(end);
        }
        let event = next();
        if matches!(event, Ok(None)) {
            return None;
        }
        if let Some(end) = stopped() {
            return Some(end);
        }
        if !matches!(event,Ok(Some((key,pressed))) if deliver(key,pressed)) {
            return Some(Completion::SourceLost);
        }
    }
    None
}

pub(super) fn start(target: &Target, config: &Config) -> Result<Guard> {
    let Some((pid, MouseSession::Buttons)) = config.manual_mouse else {
        bail!(CHANGED);
    };
    let source = config.connections.get(&pid).context(CHANGED)?;
    let unit = source.arrival;
    ensure!(
        unit.pid == pid && !unit.bluetooth && source.child.is_none(),
        CHANGED
    );
    let selected: Vec<_> = config.sources().copied().collect();
    let process = owner(target.window);
    ensure!(
        process != 0 && process != std::process::id() && target.focused(),
        "The game lost focus"
    );
    let mut routing = assignments::Routing::begin(target, config)?;
    let target = target.clone();
    let (ready, wait) = mpsc::sync_channel(1);
    let (tx, rx) = mpsc::sync_channel(1);
    let join = thread::Builder::new().name("mouse-actions".into()).spawn(
        crate::catalog::units::scoped(move || {
            let focused = || {
                target.focused()
                    && owner(target.window) == process
                    && crate::foreground::interactive()
            };
            let mut completion = Completion::Stopped;
            if let Ok(mut input) =
                Observer::open(unit, target.window, process, selected.into_iter())
                && focused()
                && ready.send(()).is_ok()
            {
                let mut heartbeat = Instant::now();
                loop {
                    if !routing.healthy() {
                        if focused() {
                            completion = Completion::SourceLost;
                        }
                        break;
                    }
                    let mut stopped = || {
                        match rx.try_recv() {
                            Ok(()) => heartbeat = Instant::now(),
                            Err(mpsc::TryRecvError::Disconnected) => {
                                return Some(Completion::Stopped);
                            }
                            Err(mpsc::TryRecvError::Empty) => {}
                        }
                        if !focused() {
                            Some(Completion::Stopped)
                        } else if heartbeat.elapsed() >= Duration::from_secs(4) {
                            Some(Completion::SourceLost)
                        } else {
                            None
                        }
                    };
                    if let Some(end) = batch(
                        &mut stopped,
                        || input.edge(),
                        |key, down| routing.change(key, down).is_some(),
                    ) {
                        completion = end;
                        break;
                    }
                    thread::sleep(Duration::from_millis(3));
                }
            }
            // The existing output worker owns held releases. Stop it on
            // focus loss, unplug, stalled helper and explicit Stop alike.
            routing.finish()?;
            Ok(completion)
        }),
    )?;
    let mut guard = Guard {
        ping: Some(tx),
        join: Some(join),
    };
    if wait.recv_timeout(Duration::from_secs(1)).is_err() {
        guard.finish()?;
        bail!(CHANGED);
    }
    Ok(guard)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn focus_must_survive_receiving_each_physical_button() {
        let mut observations = [true, true, true, false].into_iter();
        let mut delivered = vec![];
        let keep = batch(
            || (!observations.next().unwrap_or(false)).then_some(Completion::Stopped),
            || Ok(Some((30, true))),
            |u, p| {
                delivered.push((u, p));
                true
            },
        );
        assert_eq!(keep, Some(Completion::Stopped));
        assert_eq!(delivered, [(30, true)]);
        assert_eq!(
            batch(|| None, || Err(anyhow::anyhow!("unplug")), |_, _| panic!()),
            Some(Completion::SourceLost)
        );
        assert_eq!(
            batch(|| None, || Ok(Some((30, true))), |_, _| false),
            Some(Completion::SourceLost)
        );
        let mut count = 0;
        assert_eq!(
            batch(
                || None,
                || Ok(Some((30, true))),
                |_, _| {
                    count += 1;
                    true
                }
            ),
            None
        );
        assert_eq!(count, 64);
    }

    #[test]
    fn unavailable_observer_disarms_instead_of_reopening_and_keeps_release_errors_distinct() {
        let check = |result: Result<Completion>| {
            let mut guard = Guard {
                ping: None,
                join: Some(thread::spawn(move || result)),
            };
            while guard.join.as_ref().is_some_and(|t| !t.is_finished()) {
                thread::yield_now();
            }
            let checked = guard_running(&mut guard);
            assert!(guard.finish().is_ok());
            checked
        };
        assert!(!check(Ok(Completion::Stopped)).unwrap());
        let error = check(Ok(Completion::SourceLost)).unwrap_err();
        assert_eq!(error.to_string(), CHANGED);
        assert!(!error.is::<ReleaseError>());
        assert!(
            check(Err(anyhow::anyhow!("release")))
                .unwrap_err()
                .is::<ReleaseError>()
        );
        let mut focus = [None, Some(Completion::Stopped)].into_iter();
        assert_eq!(
            batch(
                || focus.next().flatten(),
                || Err(anyhow::anyhow!("lost focus")),
                |_, _| panic!()
            ),
            Some(Completion::Stopped)
        );
    }
}
