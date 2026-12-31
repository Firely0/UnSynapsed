//! Own the selected playback route for this explicit session only. Start
//! both pinned streams before asking the OS to change the playback default.
use super::super::system::RestoreError;
#[cfg(windows)]
use super::super::system::apps::require_system_route;
#[cfg(target_os = "macos")]
use super::monitor;
#[cfg(windows)]
use super::output;
use super::{Mode, Shared, Source, backend, outputs};
use crate::catalog::levels::{Flow, outputs::Key};
use anyhow::{Context, Result, ensure};
#[cfg(windows)]
use cpal::traits::StreamTrait;
use std::{
    sync::atomic::Ordering,
    thread,
    time::{Duration, Instant},
};

const CHANGED: &str = "Audio devices changed. Refresh and choose the endpoint again.";
const STOPPED: &str = "Playback stopped. Check the selected audio devices.";
const RESTORE: RestoreError = RestoreError::OUTPUT;
struct Lease {
    old: String,
    source: String,
    #[cfg(windows)]
    roles: backend::DefaultChange,
    #[cfg(target_os = "macos")]
    owned: bool,
}

impl Lease {
    fn begin(
        source: String,
        old: String,
        expected: Option<Key>,
        #[cfg(windows)] check_route: impl FnOnce() -> Result<()>,
        before_write: impl Fn() -> Result<()>,
    ) -> Result<Self> {
        let mut guard = Self {
            old,
            source,
            #[cfg(windows)]
            roles: backend::DefaultChange::default(),
            #[cfg(target_os = "macos")]
            owned: false,
        };
        if let Some(key) = expected {
            ensure!(outputs::key(&guard.old) == key, CHANGED);
            // An app-specific override can look like the selected source even
            // when all other apps still use a different system default.
            #[cfg(windows)]
            check_route()?;
            if guard.old != guard.source {
                #[cfg(windows)]
                {
                    guard.roles = backend::switch_roles(
                        Flow::Playback,
                        &guard.old,
                        &guard.source,
                        outputs::routing::Roles::FollowLinked,
                        before_write,
                    )?;
                }
                #[cfg(target_os = "macos")]
                {
                    backend::request_endpoint(
                        Flow::Playback,
                        &guard.old,
                        &guard.source,
                        before_write,
                    )?;
                    guard.owned = true;
                    if let Err(error) =
                        backend::confirm_endpoint(Flow::Playback, &guard.old, &guard.source)
                    {
                        // Restore only if this exact output became active.
                        // Drop retries if the device list is still unsettled.
                        guard.restore()?;
                        return Err(error);
                    }
                }
            }
        }
        Ok(guard)
    }
    fn observe(&mut self, active: &str) -> Result<()> {
        #[cfg(windows)]
        if self.roles.active() {
            require_system_route()?;
            self.roles.observe(active, &self.source)?;
        }
        #[cfg(target_os = "macos")]
        if active != self.source {
            self.owned = false;
        }
        Ok(())
    }
    fn restore(&mut self) -> Result<()> {
        #[cfg(windows)]
        if self.roles.active() {
            require_system_route().context(RESTORE)?;
            self.roles
                .restore(&self.source, &self.old)
                .context(RESTORE)?;
        }
        #[cfg(target_os = "macos")]
        if self.owned {
            let (active, _) = backend::endpoints(Flow::Playback).context(RESTORE)?;
            self.observe(&active)?;
            if self.owned {
                backend::switch_endpoint(Flow::Playback, &self.source, &self.old, || Ok(()))
                    .context(RESTORE)?;
                self.owned = false;
            }
        }
        Ok(())
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

fn aborted(bus: &Shared) -> Result<bool> {
    if !bus.stopped() {
        return Ok(false);
    }
    ensure!(!bus.failed.load(Ordering::Acquire), STOPPED);
    Ok(true)
}

// Endpoint enumeration and policy calls can block while the user stops
// playback or an audio callback fails. Suppress only a clean cancellation.
// A failed rollback must always reach the recovery dialog.
fn checked_lease(bus: &Shared, result: Result<Lease>) -> Result<Option<Lease>> {
    match result {
        Err(error) if !error.is::<RestoreError>() && aborted(bus)? => Ok(None),
        other => other.map(Some),
    }
}

pub(in crate::catalog::levels::surround) fn system(
    source: String,
    target: String,
    bus: Shared,
    expected: Option<Key>,
) -> Result<()> {
    #[cfg(target_os = "macos")]
    if source == target {
        // Only the explicit direct-stereo selection may use this path.
        // Never switch the system default for a same-device session.
        ensure!(expected.is_none() && bus.meters.is_some(), CHANGED);
        return super::apple::direct::play(&source, &bus);
    }
    ensure!(source != target, CHANGED);
    #[cfg(windows)]
    let (mut listener, tap) = super::windows::listen(&source, &bus)?;
    #[cfg(target_os = "macos")]
    let (listener, _, tap) = monitor(&Source::Monitor(source.clone()), &bus, false)?;
    tap.offer(&Source::Monitor(source.clone()), &bus);
    #[cfg(windows)]
    let speaker = output(&target, &bus, Mode::Live, true, Some(tap))?;
    #[cfg(target_os = "macos")]
    let mut speaker = super::apple::speaker::system(&target, &bus, Mode::Live, Some(tap))?;
    if aborted(&bus)? {
        return Ok(());
    }
    speaker.play()?;
    super::wait_for_output(&bus)?;
    #[cfg(target_os = "macos")]
    speaker.check()?;
    if aborted(&bus)? {
        return Ok(());
    }
    listener.play()?;
    #[cfg(target_os = "macos")]
    {
        // Starting AUHAL can wait on a permission prompt. Require fresh
        // input and output callbacks, then recheck both pinned devices.
        if !listener.ready(&bus)? {
            return Ok(());
        }
        speaker.check()?;
    }
    let (old, devices) = backend::endpoints(Flow::Playback)?;
    for id in [&source, &target] {
        ensure!(devices.iter().filter(|d| &d.0 == id).count() == 1, CHANGED);
    }
    if aborted(&bus)? {
        return Ok(());
    }
    let lease = Lease::begin(
        source,
        old,
        expected,
        #[cfg(windows)]
        require_system_route,
        || {
            #[cfg(windows)]
            ensure!(crate::foreground::on_console(), STOPPED);
            ensure!(!bus.stopped(), STOPPED);
            Ok(())
        },
    );
    let Some(mut lease) = checked_lease(&bus, lease)? else {
        return Ok(());
    };
    // Require continued playback even when an output is still enumerated
    // after its callbacks stall. A silent source need not produce packets.
    let meters = bus.meters.as_ref().context(CHANGED)?;
    let rendered = &meters.rendering;
    rendered.store(false, Ordering::Release);
    let mut check = Instant::now();
    let result = (|| {
        // Even a successful setter can return after Stop. Restore below
        // without publishing a session or admitting captured packets.
        if aborted(&bus)? {
            return Ok(());
        }
        #[cfg(windows)]
        ensure!(crate::foreground::on_console(), STOPPED);
        #[cfg(target_os = "macos")]
        if lease.owned {
            // A default change can reconfigure a stream while the HAL
            // confirms the switch. Keep both callbacks gated until then.
            listener.check()?;
            speaker.check()?;
            if aborted(&bus)? {
                return Ok(());
            }
        }
        #[cfg(windows)]
        let mut port_check = Instant::now();
        #[cfg(windows)]
        if let Some(guard) = bus.blade {
            guard.check(&backend::blade_ports()?)?;
        }
        bus.opened.store(true, Ordering::Release);
        while !bus.stopped() {
            #[cfg(windows)]
            if let Some(guard) = bus.blade
                && port_check.elapsed() >= super::super::blade::CHECK_INTERVAL
            {
                guard.check(&backend::blade_ports()?)?;
                port_check = Instant::now();
            }
            if check.elapsed() >= Duration::from_secs(2) {
                ensure!(rendered.swap(false, Ordering::AcqRel), STOPPED);
                listener.check()?;
                #[cfg(target_os = "macos")]
                {
                    listener.check_input()?;
                    speaker.check()?;
                }
                let (current, devices) = backend::endpoints(Flow::Playback)?;
                lease.observe(&current)?;
                ensure!(
                    devices.iter().any(|d| d.0 == target)
                        && devices.iter().any(|d| d.0 == lease.source),
                    STOPPED
                );
                check = Instant::now();
            }
            thread::park_timeout(Duration::from_millis(20));
        }
        #[cfg(target_os = "macos")]
        ensure!(
            !meters.unmapped_channels.load(Ordering::Acquire),
            super::apple::ASSIGN_SPEAKERS
        );
        ensure!(!bus.failed.load(Ordering::Acquire), STOPPED);
        Ok(())
    })();
    bus.opened.store(false, Ordering::Release);
    lease.restore()?;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cancelling_open_suppresses_only_an_ordinary_startup_error() {
        let bus = Shared::new(Default::default());
        let cancelled = || checked_lease(&bus, Err(anyhow::anyhow!(STOPPED)));
        assert!(cancelled().is_err());
        bus.stop();
        assert!(matches!(cancelled(), Ok(None)));
        assert!(checked_lease(&bus, Err(RESTORE.into())).is_err_and(|e| e.is::<RestoreError>()));
        bus.fail();
        assert!(cancelled().is_err());
        assert!(!bus.opened.load(Ordering::Acquire));
    }

    #[cfg(windows)]
    #[test]
    fn a_pinned_source_never_confirms_the_system_default() {
        let begin = |expected| {
            Lease::begin(
                "source".into(),
                "source".into(),
                expected,
                || anyhow::bail!("pinned"),
                || unreachable!(),
            )
        };
        assert!(begin(Some(outputs::key("source"))).is_err_and(|e| e.to_string() == "pinned"));
        // A player explicitly targeting the source needs no default change.
        let mut manual = begin(None).unwrap();
        assert!(!manual.roles.active());
        manual.restore().unwrap();
    }

    #[test]
    fn unchanged_stale_and_manual_defaults_never_trigger_a_restore() {
        let begin = |source: &str, old: &str, expected| {
            Lease::begin(
                source.into(),
                old.into(),
                expected,
                #[cfg(windows)]
                || Ok(()),
                || unreachable!(),
            )
        };
        let key = outputs::key("same");
        assert!(begin("new", "manual", Some(key)).is_err());
        let lease = begin("same", "same", Some(key)).unwrap();
        #[cfg(windows)]
        assert!(!lease.roles.active());
        #[cfg(target_os = "macos")]
        assert!(!lease.owned);
        let mut lease = begin("new", "same", None).unwrap();
        #[cfg(target_os = "macos")]
        {
            assert!(!lease.owned);
            lease.owned = true;
        }
        lease.observe("manual").unwrap();
        lease.observe("new").unwrap();
        #[cfg(target_os = "macos")]
        assert!(!lease.owned);
        #[cfg(windows)]
        assert!(!lease.roles.active());
    }
}
