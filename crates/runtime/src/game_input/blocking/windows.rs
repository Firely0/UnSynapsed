//! No keyboard event channel. The callback consumes a fixed list of
//! shortcuts in place, on a thread owned by the visible session.
use super::{Held, Keys};
use anyhow::{Result, bail};
use std::{
    cell::{Cell, RefCell},
    ptr::{null, null_mut},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{LPARAM, LRESULT, WPARAM},
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Input::KeyboardAndMouse::{
            VK_APPS, VK_CONTROL, VK_F4, VK_F23, VK_LWIN, VK_RWIN, VK_SHIFT, VK_SLEEP, VK_SPACE,
            VK_TAB,
        },
        WindowsAndMessaging::*,
    },
};
thread_local! {
    static BLOCK:RefCell<(Keys,Held)>=RefCell::new((Keys::default(),Held::default()));
    static DESKTOP_LOST: Cell<bool> = const { Cell::new(false) };
    // Debug-only single slot, local to the owning hook thread. No text,
    // arbitrary key codes, timestamps, history, disk or network output.
    #[cfg(debug_assertions)]
    static HYBRID_DEBUG:RefCell<Option<Arc<AtomicU8>>>=const { RefCell::new(None) };
    // Two setting bits, not key events. The visible owner can revise the
    // existing hook's policy without dropping its pressed/release state.
    static HYBRID_KEYS:RefCell<Option<Arc<AtomicU8>>>=const { RefCell::new(None) };
    static HYBRID_LIVE:RefCell<Option<Arc<AtomicBool>>>=const { RefCell::new(None) };
}

// A stop or workspace handover revokes suppression immediately, even if
// the independent HID read on the coordinator has not returned yet.
fn authorized() -> bool {
    HYBRID_LIVE.with(|slot| {
        slot.try_borrow().is_ok_and(|value| {
            value
                .as_ref()
                .is_none_or(|live| live.load(Ordering::Acquire))
        })
    })
}

fn interactive() -> bool {
    DESKTOP_LOST.with(|lost| {
        if !lost.get() && !crate::foreground::interactive() {
            lost.set(true);
        }
        !lost.get()
    })
}

// A press forwarded before hook installation must still get its release.
// A later Alt-modified repeat does not transfer that ownership.
pub(in crate::game_input) fn pressed_shortcuts(keys: Keys, down: impl Fn(u16) -> bool) -> Held {
    let mut held = Held::default();
    for (selected, vk, mask) in [
        (keys.meta, VK_LWIN, 1),
        (keys.meta, VK_RWIN, 2),
        (keys.menu, VK_APPS, 4),
        (keys.tab, VK_TAB, 8),
        (keys.close, VK_F4, 16),
        (keys.space, VK_SPACE, 32),
        (keys.copilot, VK_F23, 64),
        (keys.sleep, VK_SLEEP, 128),
    ] {
        if selected && down(vk) {
            held.pressed |= mask;
        }
    }
    held
}
fn hybrid_flags(keys: Keys) -> u8 {
    u8::from(keys.tab) | (u8::from(keys.close) << 1)
}

// This desktop command can also come from an ordinary keyboard shortcut.
// Do not consume user-defined F23 chords with extra modifiers.
fn copilot(alt: bool, blocked: u8, down: impl Fn(u16) -> bool) -> bool {
    !alt && !down(VK_CONTROL)
        && down(VK_SHIFT)
        && (blocked & 3 != 0 || down(VK_LWIN) || down(VK_RWIN))
}
fn hybrid_selection(code: u16, alt: bool, flags: u8) -> Option<(u8, bool)> {
    match code {
        VK_TAB => Some((8, alt && flags & 1 != 0)),
        VK_F4 => Some((16, alt && flags & 2 != 0)),
        _ => None,
    }
}
unsafe extern "system" fn shortcut(n: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if n == HC_ACTION as i32 && l != 0 {
        // SAFETY: Windows lends us this event only for HC_ACTION. No text,
        // event structure, scancode or timing is retained or sent anywhere.
        // Hybrid debug may retain one fixed shortcut classification only.
        let k = unsafe { &*(l as *const KBDLLHOOKSTRUCT) };
        if k.flags & LLKHF_INJECTED == 0
            && authorized()
            && interactive()
            && BLOCK.with(|cell| {
                let Ok(mut state) = cell.try_borrow_mut() else {
                    return false;
                };
                let keys = state.0;
                let alt = k.flags & LLKHF_ALTDOWN != 0;
                let down = k.flags & LLKHF_UP == 0;
                let code = k.vkCode as u16;
                let live = HYBRID_KEYS.with(|slot| {
                    slot.try_borrow()
                        .ok()
                        .and_then(|slot| slot.as_ref().map(|flags| flags.load(Ordering::Acquire)))
                });
                let selection = if let Some(flags) = live {
                    // Track the balanced release of both fixed chords even
                    // if their option switches off while a key is held.
                    hybrid_selection(code, alt, flags)
                } else {
                    match code {
                        VK_LWIN if keys.meta => Some((1, true)),
                        VK_RWIN if keys.meta => Some((2, true)),
                        VK_APPS if keys.menu => Some((4, true)),
                        VK_TAB if keys.tab => Some((8, alt)),
                        VK_F4 if keys.close => Some((16, alt)),
                        VK_SPACE if keys.space => Some((32, alt)),
                        VK_SLEEP if keys.sleep => Some((128, true)),
                        VK_F23 if keys.copilot => Some((
                            64,
                            copilot(alt, state.1.blocked, crate::game_input::windows::down),
                        )),
                        _ => None,
                    }
                };
                let blocked = selection.is_some_and(|(mask, on)| state.1.stop(mask, down, on));
                // Only the two fixed Hybrid chords are observable, even when
                // their option is unchecked. Ordinary letters, modifiers,
                // standalone Tab/F4, releases and injected events are ignored.
                #[cfg(debug_assertions)]
                if down && alt {
                    let sample = match code {
                        VK_TAB => 1,
                        VK_F4 => 3,
                        _ => 0,
                    };
                    if sample != 0 {
                        HYBRID_DEBUG.with(|slot| {
                            if let Ok(slot) = slot.try_borrow()
                                && let Some(last) = slot.as_ref()
                            {
                                last.store(sample + u8::from(blocked), Ordering::Relaxed);
                            }
                        });
                    }
                }
                blocked
            })
        {
            return 1;
        }
    }
    // SAFETY: forward unchanged, without retaining pointers.
    unsafe { CallNextHookEx(null_mut(), n, w, l) }
}
pub(super) struct Guard {
    ping: Option<mpsc::SyncSender<()>>,
    handle: Option<thread::JoinHandle<Result<()>>>,
    #[cfg(debug_assertions)]
    last_shortcut: Option<Arc<AtomicU8>>,
    hybrid_keys: Option<Arc<AtomicU8>>,
    // Hybrid has already reserved ownership before entering driver mode.
    _permit: Option<crate::game_input::hybrid::physical::OwnerPermit>,
}
impl Guard {
    pub(super) fn start(keys: Keys, hybrid_backend: Option<Arc<AtomicBool>>) -> Result<Self> {
        crate::game_input::windows::on_user_desktop(|| Self::install(keys, hybrid_backend))
    }
    fn install(keys: Keys, authorization: Option<Arc<AtomicBool>>) -> Result<Self> {
        let hybrid_backend = authorization.is_some();
        let permit = if hybrid_backend {
            None
        } else {
            Some(crate::game_input::hybrid::physical::OwnerPermit::normal()?)
        };
        #[cfg(debug_assertions)]
        let last_shortcut = hybrid_backend.then(|| Arc::new(AtomicU8::new(0)));
        #[cfg(debug_assertions)]
        let debug = last_shortcut.clone();
        let hybrid_keys = hybrid_backend.then(|| Arc::new(AtomicU8::new(hybrid_flags(keys))));
        let live = hybrid_keys.clone();
        let (tx, rx) = mpsc::sync_channel(1);
        let (ready, wait) = mpsc::sync_channel(1);
        let h = thread::Builder::new()
            .name("gaming-shortcuts".into())
            .spawn(crate::catalog::units::scoped(move || -> Result<()> {
                #[cfg(debug_assertions)]
                HYBRID_DEBUG.with(|slot| *slot.borrow_mut() = debug);
                HYBRID_KEYS.with(|slot| *slot.borrow_mut() = live);
                HYBRID_LIVE.with(|slot| *slot.borrow_mut() = authorization);
                if !authorized() || !interactive() {
                    bail!("The active desktop changed.");
                }
                // SAFETY: fixed callback, current executable. Pump and unhook on this thread.
                let hook = unsafe {
                    SetWindowsHookExW(WH_KEYBOARD_LL, Some(shortcut), GetModuleHandleW(null()), 0)
                };
                if hook.is_null() {
                    return Err(std::io::Error::last_os_error().into());
                }
                let observed = if hybrid_backend {
                    // Both fixed options can change while the hook runs.
                    super::hybrid::keys(true, true)
                } else {
                    keys
                };
                let inherited = pressed_shortcuts(observed, crate::game_input::windows::down);
                BLOCK.with(|b| *b.borrow_mut() = (keys, inherited));
                let _ = ready.send(());
                let mut seen = Instant::now();
                let mut msg = MSG::default();
                while seen.elapsed() < Duration::from_secs(4) && authorized() && interactive() {
                    match rx.try_recv() {
                        Ok(()) => seen = Instant::now(),
                        Err(mpsc::TryRecvError::Empty) => {}
                        Err(mpsc::TryRecvError::Disconnected) => break,
                    }
                    // SAFETY: no handles are supplied. Polling also delivers sent notifications.
                    unsafe {
                        PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE);
                        MsgWaitForMultipleObjectsEx(
                            0,
                            null(),
                            30,
                            QS_ALLINPUT,
                            MWMO_INPUTAVAILABLE,
                        );
                    }
                }
                // SAFETY: handle installed above on this thread.
                if unsafe { UnhookWindowsHookEx(hook) } == 0 {
                    return Err(std::io::Error::last_os_error().into());
                }
                if DESKTOP_LOST.with(Cell::get) {
                    bail!("The active desktop changed.");
                }
                Ok(())
            }))?;
        let mut guard = Self {
            ping: Some(tx),
            handle: Some(h),
            #[cfg(debug_assertions)]
            last_shortcut,
            hybrid_keys,
            _permit: permit,
        };
        if wait.recv_timeout(Duration::from_secs(1)).is_err() {
            guard.stop()?;
            bail!("Windows did not enable the selected shortcuts.")
        }
        Ok(guard)
    }
    pub(super) fn update_hybrid_keys(&mut self, next: Keys) -> Result<()> {
        self.check()?;
        let Some(live) = self.hybrid_keys.as_ref() else {
            bail!("Advanced Shortcut Control shortcut update not authorized");
        };
        live.store(hybrid_flags(next), Ordering::Release);
        Ok(())
    }
    #[cfg(debug_assertions)]
    pub(super) fn debug_shortcut(&self) -> Option<Option<(&'static str, bool)>> {
        if self.handle.as_ref().is_none_or(|h| h.is_finished()) {
            return None;
        }
        self.last_shortcut
            .as_ref()
            .map(|last| decode_shortcut(last.load(Ordering::Relaxed)))
    }
    pub(super) fn stop(&mut self) -> Result<()> {
        #[cfg(debug_assertions)]
        {
            self.last_shortcut = None;
        }
        self.hybrid_keys = None;
        self.ping.take();
        if let Some(h) = self.handle.take() {
            h.join()
                .map_err(|_| anyhow::anyhow!("Windows shortcut session stopped."))??;
        }
        Ok(())
    }
    pub(super) fn check(&mut self) -> Result<()> {
        if self.handle.as_ref().is_none_or(|h| h.is_finished()) {
            self.stop()?;
            bail!("Shortcut blocking timed out.");
        }
        if let Some(t) = &self.ping {
            let _ = t.try_send(());
        }
        Ok(())
    }
}
#[cfg(debug_assertions)]
fn decode_shortcut(sample: u8) -> Option<(&'static str, bool)> {
    match sample {
        1 => Some(("Alt + Tab", false)),
        2 => Some(("Alt + Tab", true)),
        3 => Some(("Alt + F4", false)),
        4 => Some(("Alt + F4", true)),
        _ => None,
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn copilot_requires_the_windows_shift_chord_even_if_windows_is_already_blocked() {
        for win in [VK_LWIN, VK_RWIN] {
            let held = |vk| vk == win || vk == VK_SHIFT;
            assert!(copilot(false, 0, held));
            assert!(!copilot(true, 0, held));
            assert!(!copilot(false, 0, |vk| held(vk) || vk == VK_CONTROL));
            assert!(!copilot(false, 0, |vk| vk == win));
        }
        for mask in [1, 2, 3] {
            assert!(copilot(false, mask, |vk| vk == VK_SHIFT));
            assert!(!copilot(false, mask, |_| false));
        }
        assert!(!copilot(false, 4, |vk| vk == VK_SHIFT));
    }
    #[test]
    fn arming_during_a_held_key_always_passes_the_original_release() {
        for vk in [VK_TAB, VK_F4] {
            let mut held =
                pressed_shortcuts(super::super::hybrid::keys(true, true), |key| key == vk);
            let (mask, on) = hybrid_selection(vk, true, 3).unwrap();
            assert!(held.stop(mask, true, on));
            assert!(!held.stop(mask, false, false));
            assert!(held.stop(mask, true, on));
            assert!(held.stop(mask, false, false));
            assert_eq!(held, Held::default());
        }
    }

    #[test]
    fn test_support_refuses_both_installers() {
        for hybrid in [None, Some(Arc::new(AtomicBool::new(true)))] {
            assert!(Guard::start(super::super::hybrid::keys(true, true), hybrid).is_err());
        }
    }
    #[test]
    fn cancellation_revokes_the_live_filter_without_waiting_for_led_io() {
        let live = Arc::new(AtomicBool::new(true));
        HYBRID_LIVE.with(|slot| *slot.borrow_mut() = Some(live.clone()));
        assert!(authorized());
        live.store(false, Ordering::Release);
        assert!(!authorized());
        HYBRID_LIVE.with(|slot| *slot.borrow_mut() = None);
        assert!(authorized());
    }
    #[test]
    fn live_option_change_keeps_the_original_release_balanced() {
        let mut held = Held::default();
        let first = AtomicU8::new(hybrid_flags(super::super::hybrid::keys(true, false)));
        let mut event = |code, alt, down| {
            let (bit, block) = hybrid_selection(code, alt, first.load(Ordering::Acquire)).unwrap();
            held.stop(bit, down, block)
        };
        assert!(event(VK_TAB, true, true));
        // Tab was blocked on first press; switching the option off must
        // continue swallowing its repeat and release. F4 now blocks.
        first.store(
            hybrid_flags(super::super::hybrid::keys(false, true)),
            Ordering::Release,
        );
        assert!(event(VK_TAB, true, true));
        assert!(event(VK_TAB, false, false));
        assert!(!event(VK_TAB, true, true));
        assert!(!event(VK_TAB, false, false));
        assert!(event(VK_F4, true, true));
        first.store(
            hybrid_flags(super::super::hybrid::keys(true, false)),
            Ordering::Release,
        );
        assert!(event(VK_F4, false, false));
        assert!(!event(VK_F4, true, true));
        // An initially passed key may have a blocked repeat after its
        // option is enabled, but its original release still passes.
        first.store(
            hybrid_flags(super::super::hybrid::keys(true, true)),
            Ordering::Release,
        );
        assert!(event(VK_F4, true, true));
        assert!(!event(VK_F4, false, false));
        assert_eq!(hybrid_selection(VK_LWIN, true, 3), None);
    }

    #[cfg(debug_assertions)]
    #[test]
    fn only_fixed_hybrid_debug_outcomes_decode() {
        assert_eq!(decode_shortcut(0), None);
        assert_eq!(decode_shortcut(1), Some(("Alt + Tab", false)));
        assert_eq!(decode_shortcut(2), Some(("Alt + Tab", true)));
        assert_eq!(decode_shortcut(3), Some(("Alt + F4", false)));
        assert_eq!(decode_shortcut(4), Some(("Alt + F4", true)));
        assert_eq!(decode_shortcut(255), None);
    }
}
