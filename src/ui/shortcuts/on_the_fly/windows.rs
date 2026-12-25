use std::{
    cell::RefCell,
    ptr::null_mut,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicI32, Ordering},
        mpsc,
    },
    thread,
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
pub(super) struct Wheel {
    pub(super) alive: Arc<AtomicBool>,
    pub(super) ticks: Arc<AtomicI32>,
    thread_id: u32,
    join: Option<thread::JoinHandle<()>>,
}
impl Wheel {
    pub(super) fn start(key: u8, wake: crate::wake::Wake) -> anyhow::Result<Self> {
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
