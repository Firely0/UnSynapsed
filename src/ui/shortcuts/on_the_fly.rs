//! Windows-only, explicitly held DPI wheel gesture. The hook only handles
//! vertical wheel messages, and never injects mouse or keyboard input.
use super::*;
use std::{
    cell::RefCell,
    ptr::null_mut,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicI32, Ordering},
        mpsc,
    },
    thread,
    time::Instant,
};
use windows_sys::Win32::{
    Foundation::{LPARAM, LRESULT, WPARAM},
    System::{LibraryLoader::GetModuleHandleW, Threading::GetCurrentThreadId},
    UI::{Input::KeyboardAndMouse::GetAsyncKeyState, WindowsAndMessaging::*},
};

#[derive(Default)]
struct Detents {
    residual: i32,
}
impl Detents {
    fn add(&mut self, delta: i32) -> i32 {
        self.residual += delta;
        let ticks = self.residual / 120;
        self.residual %= 120;
        ticks
    }
}
struct Input {
    vk: i32,
    alive: Arc<AtomicBool>,
    ticks: Arc<AtomicI32>,
    residual: Detents,
    wake: crate::wake::Wake,
}
thread_local! {
    static INPUT: RefCell<Option<Input>> = const { RefCell::new(None) };
}
unsafe extern "system" fn wheel_event(n: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if n == HC_ACTION as i32 && w as u32 == WM_MOUSEWHEEL && l != 0 {
        // SAFETY: Windows provides the event only for this callback.
        let event = unsafe { &*(l as *const MSLLHOOKSTRUCT) };
        if event.flags & LLMHF_INJECTED == 0 {
            let consume = INPUT.with(|slot| {
                let Ok(mut slot) = slot.try_borrow_mut() else {
                    return false;
                };
                let Some(input) = slot.as_mut() else {
                    return false;
                };
                if !input.alive.load(Ordering::Acquire) {
                    return false;
                }
                // SAFETY: query only the one configured function key.
                if unsafe { GetAsyncKeyState(input.vk) } >= 0 {
                    input.alive.store(false, Ordering::Release);
                    return false;
                }
                let delta = (event.mouseData >> 16) as u16 as i16 as i32;
                let ticks = input.residual.add(delta);
                let mut old = input.ticks.load(Ordering::Relaxed);
                loop {
                    let new = (old + ticks).clamp(-16, 16);
                    match input.ticks.compare_exchange_weak(
                        old,
                        new,
                        Ordering::Release,
                        Ordering::Relaxed,
                    ) {
                        Ok(_) => break,
                        Err(actual) => old = actual,
                    }
                }
                if ticks != 0 {
                    input.wake.now();
                }
                true
            });
            if consume {
                return 1;
            }
        }
    }
    // SAFETY: pass through the original event unchanged.
    unsafe { CallNextHookEx(null_mut(), n, w, l) }
}
struct Wheel {
    alive: Arc<AtomicBool>,
    ticks: Arc<AtomicI32>,
    thread_id: u32,
    join: Option<thread::JoinHandle<()>>,
}
impl Wheel {
    fn start(key: u8, wake: crate::wake::Wake) -> anyhow::Result<Self> {
        use anyhow::{Context, ensure};
        ensure!(
            crate::controls::pressed(key)?,
            "Hold the assigned button first."
        );
        let vk = crate::controls::virtual_key(key).context("Unsupported function key")? as i32;
        let alive = Arc::new(AtomicBool::new(true));
        let ticks = Arc::new(AtomicI32::new(0));
        let input = Input {
            vk,
            alive: alive.clone(),
            ticks: ticks.clone(),
            residual: Default::default(),
            wake,
        };
        let (tx, rx) = mpsc::sync_channel(1);
        let join = thread::Builder::new()
            .name("sensitivity wheel".into())
            .spawn(move || {
                INPUT.with(|s| *s.borrow_mut() = Some(input));
                // SAFETY: this thread owns the hook and its message queue.
                unsafe {
                    let mut msg = MSG::default();
                    PeekMessageW(&mut msg, null_mut(), 0, 0, PM_NOREMOVE);
                    let hook = SetWindowsHookExW(
                        WH_MOUSE_LL,
                        Some(wheel_event),
                        GetModuleHandleW(null_mut()),
                        0,
                    );
                    if hook.is_null() {
                        let _ = tx.send(None);
                    } else {
                        if tx.send(Some(GetCurrentThreadId())).is_ok() {
                            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {}
                        }
                        UnhookWindowsHookEx(hook);
                    }
                }
                INPUT.with(|s| {
                    if let Some(input) = s.borrow_mut().take() {
                        input.alive.store(false, Ordering::Release);
                    }
                });
            })?;
        let thread_id = rx
            .recv()
            .context("Could not start wheel input")?
            .context("Could not install wheel input hook")?;
        Ok(Self {
            alive,
            ticks,
            thread_id,
            join: Some(join),
        })
    }
}
impl Drop for Wheel {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Release);
        // SAFETY: thread_id belongs to the hook thread's message queue.
        if unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, 0, 0) } != 0
            && let Some(join) = self.join.take()
        {
            let _ = join.join();
        }
    }
}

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
    fn high_resolution_wheel_accumulates_signed_detents() {
        let mut d = Detents::default();
        assert_eq!(d.add(60), 0);
        assert_eq!(d.add(60), 1);
        assert_eq!(d.add(-240), -2);
        assert_eq!(d.add(90), 0);
        assert_eq!(d.add(-90), 0);
    }
}
