//! Limit wheel interception and queued changes to the lifetime of a
//! deliberate held shortcut on the same mouse and profile.
use super::*;
use crate::catalog::sensitivity::WheelKey;
#[cfg(windows)]
use crate::catalog::sensitivity::gesture::Wheel;
#[cfg(target_os = "linux")]
use crate::catalog::sensitivity::linux::Wheel;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos::Wheel;
use std::sync::atomic::{AtomicBool, Ordering};

// Even with distinct hotkeys different workspaces would intercept the
// same system-wide wheel. Hold the claim until native input is revoked.
struct WheelOwner;
static CLAIMED: AtomicBool = AtomicBool::new(false);
impl WheelOwner {
    fn acquire() -> Option<Self> {
        CLAIMED
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| Self)
    }
}
impl Drop for WheelOwner {
    fn drop(&mut self) {
        CLAIMED.store(false, Ordering::Release);
    }
}

pub(super) struct Gesture {
    link: Link,
    targets: Targets,
    scope: sensitivity::Scope,
    sensor: Sensor,
    step: i32,
    wheel: Wheel,
    key: WheelKey,
    // Fields drop in declaration order. The old native callback must
    // already pass through before a different window can acquire input.
    _owner: WheelOwner,
    start: PressTime,
    pending: Option<RequestId>,
}
impl Gesture {
    pub(super) fn pid(&self) -> u16 {
        self.sensor.pid
    }
    fn start(
        app: &App,
        link: Link,
        scope: sensitivity::Scope,
        key: WheelKey,
    ) -> anyhow::Result<Self> {
        let owner = WheelOwner::acquire().ok_or_else(|| {
            anyhow::anyhow!("Wheel adjustment is already active in another window.")
        })?;
        let sensor = scope.sensor;
        // The same receiver may also expose a keyboard's wheel.
        anyhow::ensure!(
            !app.fly_shared_source(sensor),
            "This receiver can’t identify the wheel. Use the DPI slider or DPI up and down."
        );
        #[cfg(any(windows, target_os = "linux"))]
        let unit = scope.unit;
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
            #[cfg(target_os = "linux")]
            wheel: Wheel::start(key.clone(), unit, app.wake.clone())?,
            key,
            _owner: owner,
            start: PressTime::now(),
            pending: None,
        })
    }
    pub(super) fn same_target(&self, app: &App) -> bool {
        self.targets == Targets::capture(app)
            && app.registration_scope(&self.link).as_ref() == Some(&self.scope)
    }
    pub(super) fn saved(&self, links: &[Link]) -> bool {
        links.contains(&self.link)
    }
    fn current(&self, app: &App) -> bool {
        self.start.elapsed() < Duration::from_secs(120)
            && self.wheel.live()
            && self.saved(app.global_links())
            && app.shortcuts.registry.registered(self.link.chord)
            && self.same_target(app)
            && self.step == sensitivity::fly_step(app, self.sensor.model)
            && (app.pending.is_none() || app.pending == self.pending)
            && self.key.pressed().unwrap_or(false)
    }
}
impl App {
    pub(super) fn start_fly(&mut self, link: Link, scope: sensitivity::Scope, at: PressTime) {
        if unsynapsed_engine::TEST_SUPPORT
            || self.shortcuts.fly.is_some()
            || !self.scene_ready()
            || !self.shortcuts.registry.registered(link.chord)
            || self.registration_scope(&link).as_ref() != Some(&scope)
            || !self.global_links().contains(&link)
        {
            return;
        }
        if at.elapsed() > crate::hotkeys::TRIGGER_LIFETIME {
            return;
        }
        let key = WheelKey::Function(link.chord.usage);
        #[cfg(target_os = "linux")]
        let key = if crate::hotkeys::wayland::session() {
            let Some(hold) = self
                .shortcuts
                .registry
                .portal_hold(link.chord, at.instant())
            else {
                return;
            };
            WheelKey::Activation(hold)
        } else {
            key
        };
        match Gesture::start(self, link, scope, key) {
            Ok(gesture) => self.shortcuts.fly = Some(gesture),
            Err(e) => self.info(format!("{e:#}")),
        }
    }
    pub(super) fn poll_fly(&mut self, ctx: &Context) {
        let Some(mut gesture) = self.shortcuts.fly.take() else {
            return;
        };
        gesture.wheel.refresh();
        if !gesture.current(self) {
            #[cfg(any(windows, target_os = "linux"))]
            if let Some(e) = gesture.wheel.error() {
                self.info(format!("{e:#}"));
            }
            if self.hardware.selected == Some(gesture.pid())
                && !ROUTES.iter().any(|route| route.id == gesture.pid())
            {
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
                        gesture.key.clone(),
                        gesture.wheel.lease(),
                        ticks,
                        gesture.step,
                    ),
                    expected: Some(gesture.scope.slot),
                    expected_key: gesture.scope.key.clone(),
                    power_generation: gesture.scope.generation,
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_one_window_can_consume_the_wheel() {
        let owner = WheelOwner::acquire().unwrap();
        assert!(WheelOwner::acquire().is_none());
        assert!(WheelOwner::acquire().is_none());
        drop(owner);
        assert!(WheelOwner::acquire().is_some());
    }
}
