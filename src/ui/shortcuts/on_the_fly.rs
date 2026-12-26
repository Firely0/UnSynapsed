//! Limit wheel interception and queued changes to the lifetime of a
//! deliberate held shortcut on the same mouse and profile.
use super::*;
#[cfg(windows)]
use crate::catalog::sensitivity::gesture::Wheel;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos::Wheel;
use std::time::Instant;
pub(super) struct Gesture {
    link: Link,
    targets: Targets,
    scope: sensitivity::Scope,
    sensor: Sensor,
    step: i32,
    wheel: Wheel,
    start: Instant,
    pending: Option<RequestId>,
}
impl Gesture {
    pub(super) fn pid(&self) -> u16 {
        self.sensor.pid
    }
    fn start(app: &App, link: Link, sensor: Sensor) -> anyhow::Result<Self> {
        let scope = app
            .sensitivity_scope(sensor)
            .ok_or_else(|| anyhow::anyhow!("Read controls on the same mouse first"))?;
        let unit = scope.unit;
        // The same receiver may also expose a keyboard's wheel.
        anyhow::ensure!(
            (!app.hardware.shared_dock || unit.pid != crate::model::DOCK)
                && !app
                    .hardware
                    .radios
                    .iter()
                    .any(|(&child, &master)| master == unit.pid && child != sensor.pid),
            "Wheel adjustment requires one mouse input source. Disconnect other pointers or use DPI up and down."
        );
        Ok(Self {
            link: link.clone(),
            targets: Targets::capture(app),
            scope,
            sensor,
            step: sensitivity::fly_step(app, sensor.model),
            #[cfg(windows)]
            wheel: Wheel::start(link.chord.usage, unit, app.wake.clone())?,
            #[cfg(target_os = "macos")]
            wheel: Wheel::start(link.chord.usage, app.wake.clone())?,
            start: Instant::now(),
            pending: None,
        })
    }
    pub(super) fn same_target(&self, app: &App) -> bool {
        self.targets == Targets::capture(app)
            && app.sensitivity_scope(self.sensor).as_ref() == Some(&self.scope)
    }
    fn current(&self, app: &App) -> bool {
        self.start.elapsed() < Duration::from_secs(120)
            && sensitivity::fly_enabled(app, self.sensor.model)
            && self.wheel.live()
            && crate::controls::pressed(self.link.chord.usage).unwrap_or(false)
            && app.global_links().contains(&self.link)
            && app.shortcuts.registry.registered(self.link.chord)
            && self.same_target(app)
            && self.step == sensitivity::fly_step(app, self.sensor.model)
            && (app.pending.is_none() || app.pending == self.pending)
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
        match Gesture::start(self, link, sensor) {
            Ok(gesture) => self.shortcuts.fly = Some(gesture),
            Err(e) => self.info(format!("{e:#}")),
        }
    }
    pub(super) fn poll_fly(&mut self, ctx: &Context) {
        let Some(mut gesture) = self.shortcuts.fly.take() else {
            return;
        };
        #[cfg(target_os = "macos")]
        gesture.wheel.refresh();
        if !gesture.current(self) {
            #[cfg(windows)]
            if let Some(e) = gesture.wheel.error() {
                self.info(format!("{e:#}"));
            }
            if self.hardware.selected == Some(gesture.pid()) {
                self.hardware.queue_read(gesture.pid());
            }
            return;
        }
        if self.scene_ready() {
            let ticks = gesture.wheel.take();
            if ticks != 0 {
                self.send(Job::Sensitivity(crate::catalog::sensitivity::Request {
                    sensor: gesture.sensor,
                    action: Adjustment::OnTheFly,
                    trigger: crate::catalog::sensitivity::Trigger::Wheel(
                        gesture.link.chord.usage,
                        gesture.wheel.lease(),
                        ticks,
                        gesture.step,
                    ),
                    expected: Some(gesture.scope.slot),
                    expected_key: gesture.scope.key.clone(),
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
