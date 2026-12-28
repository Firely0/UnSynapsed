//! Read vertical wheel detents from the selected USB mouse only while an
//! approved F-key is held. The desktop keeps the original scroll events.
use super::WheelKey;
use crate::{
    catalog::{onboard::local::physical::record::VerticalWheel, units::Unit},
    wake::Wake,
};
use anyhow::{Context, Result, ensure};
use std::{
    sync::{
        Arc, Weak,
        atomic::{
            AtomicBool, AtomicI32, AtomicU64,
            Ordering::{AcqRel, Acquire, Release},
        },
        mpsc,
    },
    time::{Duration, Instant},
};

struct Listener {
    start: Instant,
    last_ms: AtomicU64,
    ticks: AtomicI32,
    alive: Arc<AtomicBool>,
}
impl Listener {
    fn current(&self, elapsed: Duration) -> bool {
        let last = Duration::from_millis(self.last_ms.load(Acquire));
        self.alive.load(Acquire)
            && elapsed < Duration::from_secs(120)
            && elapsed.saturating_sub(last) < Duration::from_secs(1)
    }
    async fn listen(&self, unit: Unit, key: &WheelKey, wake: &Wake) -> Result<()> {
        // Subscribe before opening evdev. Abort on lock, suspend, loss
        // of the active session or a lost login1 connection.
        let stop = tokio::time::timeout(
            Duration::from_secs(2),
            crate::screencast::login_monitor(false, false),
        )
        .await??
        .context("Could not verify an unlocked desktop session.")?;
        tokio::pin!(stop);
        if !self.current(self.start.elapsed()) || !key.pressed()? {
            return Ok(());
        }
        let wheel = VerticalWheel::open(unit)?;
        let mut pending = 0;
        while self.current(self.start.elapsed()) {
            tokio::select! {
                biased;
                _=&mut stop => break,
                _=tokio::time::sleep(Duration::from_millis(8))=> {
                    if !self.current(self.start.elapsed()) {break}
                    let delta=wheel.read()?;
                    if delta!=0 {
                        if !key.pressed()? {break;}
                        let ticks=detents(&mut pending,delta);
                        if ticks!=0 {
                            // Coalesce while HID is busy. Never replay a burst of old edits.
                            let _=self.ticks.fetch_update(AcqRel,Acquire,|n| Some((n+ticks).clamp(-16,16)));
                            wake.now();
                        }
                    }
                }
            }
        }
        Ok(())
    }
}
fn detents(pending: &mut i64, delta: i64) -> i32 {
    let count = pending.saturating_add(delta);
    *pending = count % 120;
    (count / 120).clamp(-16, 16) as i32
}
pub struct Wheel {
    listener: Arc<Listener>,
    failures: mpsc::Receiver<anyhow::Error>,
}
impl Wheel {
    pub fn start(key: WheelKey, unit: Unit, wake: Wake) -> Result<Self> {
        ensure!(
            !crate::TEST_SUPPORT && !unit.bluetooth,
            "Mouse input changed. Read controls and hold the shortcut again."
        );
        let listener = Arc::new(Listener {
            start: Instant::now(),
            last_ms: AtomicU64::new(0),
            ticks: AtomicI32::new(0),
            alive: Arc::new(AtomicBool::new(true)),
        });
        let (tx, failures) = mpsc::channel();
        let source = listener.clone();
        std::thread::Builder::new()
            .name("DPI wheel".into())
            .spawn(move || {
                let result = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(anyhow::Error::from)
                    .and_then(|rt| rt.block_on(source.listen(unit, &key, &wake)));
                if let Err(e) = result {
                    let _ = tx.send(e);
                }
                source.alive.store(false, Release);
                wake.now();
            })?;
        Ok(Self { listener, failures })
    }
    pub fn refresh(&self) {
        let elapsed = self.listener.start.elapsed();
        if self.listener.current(elapsed) {
            self.listener
                .last_ms
                .store(elapsed.as_millis() as u64, Release);
        } else {
            self.listener.alive.store(false, Release);
        }
    }
    pub fn live(&self) -> bool {
        self.listener.alive.load(Acquire)
    }
    pub fn error(&self) -> Option<anyhow::Error> {
        self.failures.try_recv().ok()
    }
    pub fn lease(&self) -> Weak<AtomicBool> {
        Arc::downgrade(&self.listener.alive)
    }
    pub fn take(&self) -> i32 {
        self.listener.ticks.swap(0, AcqRel)
    }
}
impl Drop for Wheel {
    fn drop(&mut self) {
        self.listener.alive.store(false, Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn high_resolution_wheel_coalesces_without_partial_drift_or_delayed_bursts() {
        let mut rest = 0;
        assert_eq!(detents(&mut rest, 90), 0);
        assert_eq!(detents(&mut rest, -60), 0);
        assert_eq!(detents(&mut rest, 210), 2);
        assert_eq!(detents(&mut rest, -121), -1);
        assert_eq!(detents(&mut rest, -119), -1);
        assert_eq!(detents(&mut rest, 120 * 100), 16);
        assert_eq!(detents(&mut rest, 0), 0);
        assert_eq!(detents(&mut rest, i64::MIN), -16);
    }
    #[test]
    fn stale_or_released_listener_cannot_revive_a_queued_adjustment() {
        let source = Listener {
            start: Instant::now(),
            last_ms: AtomicU64::new(420),
            ticks: AtomicI32::new(0),
            alive: Arc::new(AtomicBool::new(true)),
        };
        assert!(source.current(Duration::from_millis(800)));
        assert!(!source.current(Duration::from_millis(1420)));
        source.last_ms.store(119990, Release);
        assert!(!source.current(Duration::from_secs(120)));
        source.alive.store(false, Release);
        assert!(!source.current(Duration::from_millis(119995)));
    }
}
