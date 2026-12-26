//! A held Windows sensitivity shortcut is allowed to consume the vertical
//! wheel only while the selected USB arrival is the sole mouse input source.
//! Low-level hook messages have no device handle. Do identity checks off the
//! event thread, then require an unchanged set of handles on each detent.
use crate::catalog::{
    onboard::local::raw_wheel::mouse_paths,
    units::{self, Unit},
};
use anyhow::{Context, Result, ensure};
use std::{
    cell::RefCell,
    ptr::null_mut,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicI32, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{LPARAM, LRESULT, WPARAM},
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Input::{
            GetRawInputDeviceList, KeyboardAndMouse::GetAsyncKeyState, RAWINPUTDEVICELIST,
            RIM_TYPEMOUSE,
        },
        WindowsAndMessaging::*,
    },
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
pub const EXCLUSIVE: &str = "Wheel adjustment requires one mouse input source. Disconnect other pointers or use DPI up and down.";

fn same_sources(expected: &[usize], current: impl Iterator<Item = usize>) -> bool {
    if expected.is_empty() || expected.len() > 128 {
        return false;
    }
    let mut seen = 0u128;
    for handle in current {
        let Some(i) = expected.iter().position(|h| *h == handle) else {
            return false;
        };
        let bit = 1u128 << i;
        if handle == 0 || seen & bit != 0 {
            return false;
        }
        seen |= bit;
    }
    seen.count_ones() as usize == expected.len()
}

struct Sources(Vec<usize>);
impl Sources {
    fn verify(unit: Unit) -> Result<Self> {
        ensure!(!unit.bluetooth && unit.token() != [0; 24], EXCLUSIVE);
        let mut handles = Vec::new();
        for (handle, path) in mouse_paths()? {
            ensure!(
                crate::matching::windows::target_path(&path, unit.pid)
                    && units::matches_input(unit.pid, &path, unit.token()),
                EXCLUSIVE
            );
            handles.push(handle as usize);
        }
        let result = Self(handles);
        // Also catches paths that could not be queried and arrivals mid-scan.
        ensure!(result.current(), EXCLUSIVE);
        Ok(result)
    }
    fn current(&self) -> bool {
        // Avoid allocations, path queries, device opens and locks inside the hook.
        // A failed/truncated enumeration always passes the event through.
        let mut list = [RAWINPUTDEVICELIST::default(); 128];
        let mut count = list.len() as u32;
        // SAFETY: count is the capacity and Windows returns the number written.
        let n = unsafe {
            GetRawInputDeviceList(
                list.as_mut_ptr(),
                &mut count,
                size_of::<RAWINPUTDEVICELIST>() as u32,
            )
        };
        list.get(..n as usize).is_some_and(|v| {
            same_sources(
                &self.0,
                v.iter()
                    .filter(|d| d.dwType == RIM_TYPEMOUSE)
                    .map(|d| d.hDevice as usize),
            )
        })
    }
}
struct Input {
    sources: Sources,
    start: Instant,
    vk: i32,
    alive: Arc<AtomicBool>,
    ticks: Arc<AtomicI32>,
    source_changed: Arc<AtomicBool>,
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
                if unsafe { GetAsyncKeyState(input.vk) } >= 0 || input.start.elapsed() >= MAX_HOLD {
                    input.alive.store(false, Ordering::Release);
                    return false;
                }
                if !input.sources.current() {
                    input.source_changed.store(true, Ordering::Release);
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
const MAX_HOLD: Duration = Duration::from_secs(120);

pub struct Wheel {
    alive: Arc<AtomicBool>,
    ticks: Arc<AtomicI32>,
    failures: mpsc::Receiver<anyhow::Error>,
    source_changed: Arc<AtomicBool>,
}
impl Wheel {
    pub fn start(key: u8, unit: Unit, wake: crate::wake::Wake) -> Result<Self> {
        ensure!(
            (104..=115).contains(&key),
            "Choose F13–F24 without modifiers."
        );
        let alive = Arc::new(AtomicBool::new(true));
        let ticks = Arc::new(AtomicI32::new(0));
        let (tx, failures) = mpsc::channel();
        let source_changed = Arc::new(AtomicBool::new(false));
        let gesture = Self {
            alive: alive.clone(),
            ticks: ticks.clone(),
            failures,
            source_changed: source_changed.clone(),
        };
        thread::Builder::new()
            .name("sensitivity wheel".into())
            .spawn(move || {
                if let Err(e) = run(
                    key,
                    unit,
                    alive.clone(),
                    ticks,
                    wake.clone(),
                    source_changed,
                ) {
                    let _ = tx.send(e);
                }
                alive.store(false, Ordering::Release);
                wake.now();
            })?;
        Ok(gesture)
    }
    pub fn live(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }
    pub fn error(&self) -> Option<anyhow::Error> {
        if self.source_changed.load(Ordering::Acquire) {
            return Some(anyhow::anyhow!(EXCLUSIVE));
        }
        self.failures.try_recv().ok()
    }
    pub fn lease(&self) -> std::sync::Weak<AtomicBool> {
        Arc::downgrade(&self.alive)
    }
    pub fn take(&self) -> i32 {
        self.ticks.swap(0, Ordering::AcqRel)
    }
}
impl Drop for Wheel {
    fn drop(&mut self) {
        // No join on the UI thread. A stopped hook passes all input through,
        // and its own thread tears it down on the next timer message.
        self.alive.store(false, Ordering::Release);
    }
}
fn run(
    key: u8,
    unit: Unit,
    alive: Arc<AtomicBool>,
    ticks: Arc<AtomicI32>,
    wake: crate::wake::Wake,
    source_changed: Arc<AtomicBool>,
) -> Result<()> {
    let start = Instant::now();
    let vk = crate::controls::virtual_key(key).context("Unsupported function key")? as i32;
    let sources = Sources::verify(unit)?;
    if !alive.load(Ordering::Acquire) || !crate::controls::pressed(key)? {
        return Ok(());
    }
    let input = Input {
        sources,
        start,
        vk,
        alive: alive.clone(),
        ticks,
        source_changed,
        residual: Default::default(),
        wake,
    };
    INPUT.with(|s| *s.borrow_mut() = Some(input));
    // SAFETY: only this thread owns the timer, hook, and callback state.
    // No thread IDs or window handles are posted to after thread exit.
    unsafe {
        let timer = SetTimer(null_mut(), 0, 32, None);
        ensure!(timer != 0, "Could not start wheel input");
        let hook = SetWindowsHookExW(
            WH_MOUSE_LL,
            Some(wheel_event),
            GetModuleHandleW(null_mut()),
            0,
        );
        if hook.is_null() {
            KillTimer(null_mut(), timer);
            anyhow::bail!("Could not install wheel input hook");
        }
        let mut msg = MSG::default();
        while alive.load(Ordering::Acquire)
            && start.elapsed() < MAX_HOLD
            && GetMessageW(&mut msg, null_mut(), 0, 0) > 0
        {
            if msg.message == WM_TIMER && !crate::controls::pressed(key).unwrap_or(false) {
                break;
            }
        }
        alive.store(false, Ordering::Release);
        UnhookWindowsHookEx(hook);
        KillTimer(null_mut(), timer);
    }
    INPUT.with(|s| s.borrow_mut().take());
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_second_pointer_reconnect_or_missing_identity_ends_the_gesture() {
        let ids = [12, 98];
        assert!(same_sources(&ids, [98, 12].into_iter()));
        for sources in [
            vec![],
            vec![0, 12],
            vec![12],
            vec![12, 12],
            vec![12, 99],
            vec![98, 12, 80],
        ] {
            assert!(!same_sources(&ids, sources.into_iter()));
        }
        assert!(!same_sources(&[], [].into_iter()));
    }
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
