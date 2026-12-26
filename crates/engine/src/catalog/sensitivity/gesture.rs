//! A held Windows sensitivity shortcut consumes the vertical wheel only
//! with an exclusive, verified mouse source. With other mouse collections
//! present, observe only the selected USB arrival via Raw Input in a helper
//! process, without suppressing any application's scrolling.
mod physical;
use crate::catalog::{
    onboard::local::raw_wheel::mouse_paths,
    units::{self, Unit},
};
use anyhow::{Context, Result, ensure};
pub use physical::helper;
use std::{
    cell::RefCell,
    ptr::null_mut,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering},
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
const SOURCE_CHANGED: &str = "Mouse input changed. Read controls and hold the shortcut again.";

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

// A collection from another arrival, including another unit of the same
// model, must never be included in the selected physical source set.
fn select_handles(items: impl IntoIterator<Item = (usize, bool)>) -> Result<(Vec<usize>, bool)> {
    let mut selected = Vec::new();
    let mut exclusive = true;
    let mut seen = std::collections::HashSet::new();
    for (handle, matches) in items {
        ensure!(handle != 0 && seen.insert(handle), SOURCE_CHANGED);
        if !matches {
            exclusive = false;
        } else {
            selected.push(handle);
        }
    }
    ensure!(!selected.is_empty(), SOURCE_CHANGED);
    Ok((selected, exclusive))
}

fn verified_handles(pid: u16, token: [u8; 24]) -> Result<(Vec<usize>, bool)> {
    ensure!(token != [0; 24], SOURCE_CHANGED);
    select_handles(mouse_paths()?.into_iter().map(|(handle, path)| {
        let matches = crate::matching::windows::target_path(&path, pid)
            && units::matches_input(pid, &path, token);
        (handle as usize, matches)
    }))
}

fn queue_ticks(queue: &AtomicI32, ticks: i32, wake: &crate::wake::Wake) {
    if ticks == 0 {
        return;
    }
    let mut old = queue.load(Ordering::Relaxed);
    loop {
        let new = old.saturating_add(ticks).clamp(-16, 16);
        match queue.compare_exchange_weak(old, new, Ordering::Release, Ordering::Relaxed) {
            Ok(_) => break,
            Err(actual) => old = actual,
        }
    }
    wake.now();
}

struct Sources {
    handles: Vec<usize>,
    buffer: Vec<RAWINPUTDEVICELIST>,
}
impl Sources {
    fn verify(unit: Unit) -> Result<Option<Self>> {
        ensure!(!unit.bluetooth && unit.token() != [0; 24], SOURCE_CHANGED);
        let (handles, exclusive) = verified_handles(unit.pid, unit.token())?;
        if !exclusive {
            return Ok(None);
        }
        // Size the scratch buffer outside the hook. Non-mouse HID arrivals
        // must not exhaust a fixed 128-entry enumeration buffer.
        let mut count = 0;
        let rc = unsafe {
            GetRawInputDeviceList(
                null_mut(),
                &mut count,
                size_of::<RAWINPUTDEVICELIST>() as u32,
            )
        };
        ensure!(rc == 0 && (1..=16_384).contains(&count), SOURCE_CHANGED);
        let mut result = Self {
            handles,
            buffer: vec![RAWINPUTDEVICELIST::default(); (count as usize + 256).max(512)],
        };
        // An unreadable path or a new collection must not grant permission
        // to consume an anonymous low-level hook event.
        if !result.current() {
            return Ok(None);
        }
        Ok(Some(result))
    }
    fn current(&mut self) -> bool {
        // Avoid allocations, path queries, device opens and locks inside the hook.
        // A failed/truncated enumeration always passes the event through.
        let list = &mut self.buffer;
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
                &self.handles,
                v.iter()
                    .filter(|d| d.dwType == RIM_TYPEMOUSE)
                    .map(|d| d.hDevice as usize),
            )
        })
    }
}
struct Input {
    sources: Sources,
    heartbeat: Arc<Heartbeat>,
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
                if unsafe { GetAsyncKeyState(input.vk) } >= 0 || !input.heartbeat.current() {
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
                queue_ticks(&input.ticks, ticks, &input.wake);
                input.alive.load(Ordering::Acquire)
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
const MAX_GAP: Duration = Duration::from_secs(1);

// The listener has its own message loop. If the UI stops validating the
// profile or servicing the gesture, pass through instead of waiting two
// minutes for the absolute hold limit.
struct Heartbeat {
    start: Instant,
    last_ms: AtomicU64,
}
impl Heartbeat {
    fn new() -> Self {
        Self {
            start: Instant::now(),
            last_ms: AtomicU64::new(0),
        }
    }
    fn fresh(&self, elapsed: Duration) -> bool {
        let last = Duration::from_millis(self.last_ms.load(Ordering::Acquire));
        elapsed < MAX_HOLD && elapsed.saturating_sub(last) <= MAX_GAP
    }
    fn current(&self) -> bool {
        self.fresh(self.start.elapsed())
    }
    fn refresh(&self, elapsed: Duration) -> bool {
        if !self.fresh(elapsed) {
            return false;
        }
        self.last_ms
            .store(elapsed.as_millis() as u64, Ordering::Release);
        true
    }
}

pub struct Wheel {
    heartbeat: Arc<Heartbeat>,
    alive: Arc<AtomicBool>,
    ticks: Arc<AtomicI32>,
    failures: mpsc::Receiver<anyhow::Error>,
    source_changed: Arc<AtomicBool>,
}
impl Wheel {
    pub fn start(key: u8, unit: Unit, wake: crate::wake::Wake) -> Result<Self> {
        ensure!(
            !crate::TEST_SUPPORT && (104..=115).contains(&key),
            "Choose F13–F24 without modifiers."
        );
        let alive = Arc::new(AtomicBool::new(true));
        let ticks = Arc::new(AtomicI32::new(0));
        let (tx, failures) = mpsc::channel();
        let source_changed = Arc::new(AtomicBool::new(false));
        let heartbeat = Arc::new(Heartbeat::new());
        let gesture = Self {
            heartbeat: heartbeat.clone(),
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
                    heartbeat,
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
    pub fn refresh(&self) {
        if !self.heartbeat.refresh(self.heartbeat.start.elapsed()) {
            self.alive.store(false, Ordering::Release);
        }
    }
    pub fn error(&self) -> Option<anyhow::Error> {
        if self.source_changed.load(Ordering::Acquire) {
            return Some(anyhow::anyhow!(SOURCE_CHANGED));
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
    heartbeat: Arc<Heartbeat>,
) -> Result<()> {
    let vk = crate::controls::virtual_key(key).context("Unsupported function key")? as i32;
    let sources = Sources::verify(unit)?;
    if !alive.load(Ordering::Acquire) || !heartbeat.current() || !crate::controls::pressed(key)? {
        return Ok(());
    }
    let Some(sources) = sources else {
        return physical::listen(key, unit, &heartbeat, &alive, &ticks, &wake);
    };
    let input = Input {
        sources,
        heartbeat: heartbeat.clone(),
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
            && heartbeat.current()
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
    fn stalled_ui_cannot_restart_a_stale_listener() {
        let heartbeat = Heartbeat::new();
        assert!(heartbeat.refresh(Duration::from_millis(900)));
        assert!(heartbeat.fresh(Duration::from_millis(1850)));
        assert!(!heartbeat.refresh(Duration::from_millis(1901)));
        assert!(!heartbeat.fresh(Duration::from_millis(1902)));
        let heartbeat = Heartbeat::new();
        for second in 1..120 {
            assert!(heartbeat.refresh(Duration::from_secs(second)));
        }
        assert!(!heartbeat.refresh(MAX_HOLD));
    }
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
    fn multiple_collections_select_only_the_verified_arrival() {
        let (handles, exclusive) =
            select_handles([(12, true), (98, true), (80, false), (99, false)]).unwrap();
        assert_eq!(handles, [12, 98]);
        assert!(!exclusive);
        assert_eq!(
            select_handles([(12, true), (98, true)]).unwrap(),
            (vec![12, 98], true)
        );
        assert!(select_handles([(12, false), (98, false)]).is_err());
        assert!(select_handles([(0, true)]).is_err());
        assert!(select_handles([(12, true), (12, true)]).is_err());
        assert!(select_handles([(12, true), (12, false)]).is_err());
        assert!(select_handles([(12, false), (12, true)]).is_err());
        assert!(select_handles([(12, true), (0, true)]).is_err());
    }
    #[test]
    fn queue_bounds_wheel_bursts_and_skips_partial_detents() {
        let wakes = Arc::new(AtomicI32::new(0));
        let seen = wakes.clone();
        let wake = crate::wake::Wake::new(move || {
            seen.fetch_add(1, Ordering::Relaxed);
        });
        let queue = AtomicI32::new(0);
        queue_ticks(&queue, 0, &wake);
        assert_eq!(wakes.load(Ordering::Relaxed), 0);
        queue_ticks(&queue, 2, &wake);
        queue_ticks(&queue, i32::MAX, &wake);
        assert_eq!(queue.load(Ordering::Relaxed), 16);
        queue_ticks(&queue, -275, &wake);
        assert_eq!(queue.load(Ordering::Relaxed), -16);
        assert_eq!(wakes.load(Ordering::Relaxed), 3);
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
