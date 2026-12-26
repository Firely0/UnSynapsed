//! Held DPI wheel gesture; platform-specific input, shared device safety.
use super::*;
use std::{
    sync::{Arc, atomic::Ordering},
    time::Instant,
};
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows::Wheel;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos::Wheel;

pub(super) struct Gesture {
    link: Link,
    targets: Targets,
    profile: String,
    sensor: Sensor,
    slot: u8,
    step: i32,
    owner: Arc<()>,
    wheel: Wheel,
    start: Instant,
    pending: Option<RequestId>,
}
impl Gesture {
    pub(super) fn pid(&self) -> u16 {
        self.sensor.pid
    }
    fn start(app: &App, link: Link, sensor: Sensor, slot: u8) -> anyhow::Result<Self> {
        Ok(Self {
            link: link.clone(),
            targets: Targets::capture(app),
            profile: Self::profile(app, sensor.model),
            sensor,
            slot,
            step: sensitivity::fly_step(app, sensor.model),
            owner: Arc::new(()),
            wheel: Wheel::start(link.chord.usage, app.wake.clone())?,
            start: Instant::now(),
            pending: None,
        })
    }
    fn profile(app: &App, model: u16) -> String {
        app.library
            .products
            .get(&model)
            .map(|p| p.selected.clone())
            .unwrap_or_else(|| "Default".into())
    }
    fn current(&self, app: &App) -> bool {
        self.start.elapsed() < Duration::from_secs(120)
            && sensitivity::fly_enabled(app, self.sensor.model)
            && self.wheel.alive.load(Ordering::Acquire)
            && crate::controls::pressed(self.link.chord.usage).unwrap_or(false)
            && app.global_links().contains(&self.link)
            && app.shortcuts.registry.registered(self.link.chord)
            && self.targets == Targets::capture(app)
            && self.profile == Self::profile(app, self.sensor.model)
            && app
                .shortcut_sensor(self.sensor.model)
                .is_some_and(|s| s.pid == self.sensor.pid)
            && (app.pending.is_none() || app.pending == self.pending)
            && !app.switching_busy()
    }
}
impl App {
    pub(super) fn start_fly(&mut self, key: Chord, model: u16) {
        if self.shortcuts.fly.is_some()
            || !self.scene_ready()
            || !sensitivity::fly_enabled(self, model)
        {
            return;
        }
        let Some(sensor) = self.shortcut_sensor(model) else {
            return;
        };
        let Some(link) = self
            .global_links()
            .iter()
            .find(|l| {
                l.enabled
                    && l.chord == key
                    && l.action
                        == (Destination::Sensitivity {
                            model,
                            action: Adjustment::OnTheFly,
                        })
            })
            .cloned()
        else {
            return;
        };
        let slot = if model == WIRED {
            Some(self.snap.slot).filter(|&s| s != 0)
        } else if crate::catalog::onboard::spec(sensor.pid).is_some_and(|s| s.slots > 1) {
            self.active_catalog_slot(sensor.pid)
        } else {
            Some(1)
        };
        let Some(slot) = slot else {
            self.info("Read the mouse profile before using On-the-fly Sensitivity.");
            return;
        };
        match Gesture::start(self, link, sensor, slot) {
            Ok(gesture) => self.shortcuts.fly = Some(gesture),
            Err(e) => self.info(format!("Could not start On-the-fly Sensitivity. {e:#}")),
        }
    }
    pub(super) fn poll_fly(&mut self, ctx: &Context) {
        let Some(mut gesture) = self.shortcuts.fly.take() else {
            return;
        };
        #[cfg(target_os = "macos")]
        let _ = gesture.wheel.refresh();
        if !gesture.current(self) {
            if self.hardware.selected == Some(gesture.pid()) {
                self.hardware.queue_read(gesture.pid());
            }
            return;
        }
        if self.scene_ready() {
            let ticks = gesture.wheel.ticks.swap(0, Ordering::AcqRel);
            if ticks != 0 {
                self.send(Job::Sensitivity(crate::catalog::sensitivity::Request {
                    sensor: gesture.sensor,
                    action: Adjustment::OnTheFly,
                    trigger: crate::catalog::sensitivity::Trigger::Wheel(
                        gesture.link.chord.usage,
                        Arc::downgrade(&gesture.owner),
                        ticks,
                        gesture.step,
                    ),
                    expected: Some(gesture.slot),
                    expected_key: None,
                }));
                gesture.pending = self.pending;
                if gesture.pending.is_none() {
                    return;
                }
            }
        }
        self.shortcuts.fly = Some(gesture);
        ctx.request_repaint_after(Duration::from_millis(16));
    }
}
