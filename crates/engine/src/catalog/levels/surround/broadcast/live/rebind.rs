//! Exchange approved endpoint assignments without overlapping capture.
//! Keep Stop effective during handover. A failed, blocked or cancelled
//! close cannot authorize a replacement stream.
use super::*;
use std::{
    sync::mpsc,
    time::{Duration, Instant},
};

const STOPPED: &str = "Review the audio devices before starting again.";

impl Session {
    /// Only call after showing the complete replacement inputs and
    /// destinations to the listener and receiving explicit approval.
    pub fn rebind(&mut self, preset: &Preset, devices: &Devices) -> Result<()> {
        preset.check(self.pid, devices)?;
        self.rebind_reviewed(preset.clone())
    }
    pub fn rebind_console(&mut self, desk: &console::Console, devices: &Devices) -> Result<()> {
        ensure!(self.pid == console::PID, "Select the Audio Mixer.");
        desk.check(devices)?;
        self.rebind_reviewed(*desk)
    }
    fn rebind_reviewed(&mut self, routes: impl Routing + Send + 'static) -> Result<()> {
        let pid = self.pid;
        let patch = routes.patch();
        let live = Live::new(&routes);
        self.replace(patch, live, move |shared| {
            Session::play(pid, &routes, shared)
        })
    }
    fn replace(
        &mut self,
        routes: Patch,
        mut live: Live,
        play: impl FnOnce(Live) -> Result<()> + Send + 'static,
    ) -> Result<()> {
        ensure!(
            self.started() && self.handle.is_some() && routes != self.routes,
            STOPPED
        );
        // A physical bleep key held across a handover must still suppress
        // the mic. Fresh buffers and meters never replay the old inputs.
        live.bleep = self.live.bleep.clone();
        let next = live.clone();
        let (tx, rx) = mpsc::sync_channel::<JoinHandle<Result<()>>>(1);
        let worker = thread::Builder::new().name("mixer-rebind".into()).spawn(
            crate::catalog::units::scoped(move || {
                let previous = rx.recv().context(STOPPED)?;
                let start = Instant::now();
                while !previous.is_finished() {
                    ensure!(start.elapsed() < Duration::from_secs(10), STOPPED);
                    thread::park_timeout(Duration::from_millis(5));
                }
                previous.join().map_err(|_| anyhow::anyhow!(STOPPED))??;
                if next.bus.stopped() {
                    return Ok(());
                }
                play(next)
            }),
        )?;
        // Only hand over the old worker once the new waiter exists.
        if let Err(e) = tx.send(self.handle.take().context(STOPPED)?) {
            self.handle = Some(e.0);
            anyhow::bail!(STOPPED);
        }
        self.stop();
        *self = Self {
            pid: self.pid,
            routes,
            live,
            handle: Some(worker),
        };
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prepare() -> (Session, console::Console) {
        let mut desk = console::Console::default();
        desk.sources[0] = Some(Feed::Input([5; 32]));
        desk.sources[1] = Some(Feed::Output([6; 32]));
        desk.destinations = std::array::from_fn(|i| Some([i as u8 + 1; 32]));
        for (i, bus) in desk.routing.iter_mut().enumerate() {
            bus[0] = true;
            bus[1] = console::allowed(i, 1);
        }
        desk.monitor.value = 31;
        desk.muted[1][0] = true;
        let session = Session {
            pid: console::PID,
            routes: desk.patch(),
            live: Live::new(&desk),
            handle: None,
        };
        session.live.bus.opened.store(true, Ordering::Release);
        assert!(session.client_check(0).is_none());
        assert!(session.client_check(1).is_some());
        assert!(session.client_check(N).is_none());
        assert!(session.destinations(0)[1].is_none());
        assert_eq!(session.destinations(1)[console::VOICE_BUS], None);
        session.bleep(true);
        assert_eq!(session.destinations(0), [None; BUSES]);
        desk.sources[0] = Some(Feed::Input([7; 32]));
        desk.destinations[2] = Some([8; 32]);
        (session, desk)
    }

    #[test]
    fn old_capture_must_exit_first_and_a_held_bleep_and_live_faders_survive() {
        let (mut s, desk) = prepare();
        let (release, wait) = mpsc::sync_channel(1);
        let previous = s.live.clone();
        s.handle = Some(thread::spawn(move || {
            wait.recv().unwrap();
            assert!(previous.bus.stopped());
            previous.bus.opened.store(false, Ordering::Release);
            Ok(())
        }));
        let old = s.client_check(1).unwrap();
        s.replace(desk.patch(), Live::new(&desk), move |next| {
            assert!(next.bleep.load(Ordering::Acquire));
            assert_eq!(next.levels.lock().unwrap().gains, desk.levels().gains);
            next.bus.opened.store(true, Ordering::Release);
            Ok(())
        })
        .unwrap();
        assert!(old.inspect().is_err());
        assert!(!s.started() && s.client_check(1).is_none());
        assert_eq!(s.destinations(1), [None; BUSES]);
        release.send(()).unwrap();
        s.handle.take().unwrap().join().unwrap().unwrap();
        assert_eq!(s.feed(0), desk.sources[0]);
        assert_eq!(s.destinations(1)[2], desk.destinations[2]);
        assert_eq!(s.destinations(0), [None; BUSES]);
        s.bleep(false);
        assert_eq!(s.destinations(0)[0], desk.destinations[0]);
        assert_eq!(s.destinations(0)[1], None);
        s.stop();
        assert!(s.client_check(1).is_none());
    }

    #[test]
    fn stop_during_handover_or_failed_old_worker_never_reopens_an_input() {
        for cancelled in [false, true] {
            let (mut s, desk) = prepare();
            let (tx, rx) = mpsc::sync_channel(1);
            s.handle = Some(thread::spawn(move || {
                rx.recv().unwrap();
                ensure!(cancelled, "fixture failure");
                Ok(())
            }));
            s.replace(desk.patch(), Live::new(&desk), |_| {
                panic!("unexpected capture")
            })
            .unwrap();
            if cancelled {
                s.stop()
            }
            tx.send(()).unwrap();
            let result = s.handle.take().unwrap().join().unwrap();
            assert_eq!(result.is_ok(), cancelled);
        }
    }
}
