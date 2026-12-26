//! No keyboard event channel. The callback consumes a fixed list of
//! shortcuts in place, on a thread owned by the visible session.
use super::{Held, Keys};
use anyhow::{Result, bail};
use std::{
    cell::RefCell,
    ptr::{null, null_mut},
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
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
            GetAsyncKeyState, VK_APPS, VK_F4, VK_F23, VK_LWIN, VK_RWIN, VK_SHIFT, VK_SLEEP,
            VK_SPACE, VK_TAB,
        },
        WindowsAndMessaging::*,
    },
};
thread_local! {
    static BLOCK:RefCell<(Keys,Held)>=RefCell::new((Keys::default(),Held::default()));
    // Debug-only single slot, local to the owning hook thread. No text,
    // arbitrary key codes, timestamps, history, disk or network output.
    static HYBRID_DEBUG:RefCell<Option<Arc<AtomicU8>>>=const { RefCell::new(None) };
    // Two setting bits, not key events. The visible owner can revise the
    // existing hook's policy without dropping its pressed/release state.
    static HYBRID_KEYS:RefCell<Option<Arc<AtomicU8>>>=const { RefCell::new(None) };
}
fn hybrid_flags(keys: Keys) -> u8 {
    u8::from(keys.tab) | (u8::from(keys.close) << 1)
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
                        VK_F23 if keys.copilot => {
                            // SAFETY: only test the modifier flags for the Copilot chord.
                            let modifier =
                                |code: u16| (unsafe { GetAsyncKeyState(i32::from(code)) }) < 0;
                            Some((
                                64,
                                modifier(VK_SHIFT)
                                    && (state.1.blocked & 3 != 0
                                        || modifier(VK_LWIN)
                                        || modifier(VK_RWIN)),
                            ))
                        }
                        _ => None,
                    }
                };
                let blocked = selection.is_some_and(|(mask, on)| state.1.stop(mask, down, on));
                // Only the two fixed Hybrid chords are observable, even when
                // their option is unchecked. Ordinary letters, modifiers,
                // standalone Tab/F4, releases and injected events are ignored.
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
    last_shortcut: Option<Arc<AtomicU8>>,
    hybrid_keys: Option<Arc<AtomicU8>>,
    // Hybrid has already reserved ownership before entering driver mode.
    _permit: Option<crate::game_input::hybrid::physical::OwnerPermit>,
}
impl Guard {
    pub(super) fn start(keys: Keys, hybrid_backend: bool) -> Result<Self> {
        let permit = if hybrid_backend {
            None
        } else {
            Some(crate::game_input::hybrid::physical::OwnerPermit::normal()?)
        };
        let last_shortcut = hybrid_backend.then(|| Arc::new(AtomicU8::new(0)));
        let debug = last_shortcut.clone();
        let hybrid_keys = hybrid_backend.then(|| Arc::new(AtomicU8::new(hybrid_flags(keys))));
        let live = hybrid_keys.clone();
        let (tx, rx) = mpsc::sync_channel(1);
        let (ready, wait) = mpsc::sync_channel(1);
        let h = thread::Builder::new()
            .name("gaming-shortcuts".into())
            .spawn(crate::catalog::units::scoped(move || -> Result<()> {
                BLOCK.with(|b| b.borrow_mut().0 = keys);
                HYBRID_DEBUG.with(|slot| *slot.borrow_mut() = debug);
                HYBRID_KEYS.with(|slot| *slot.borrow_mut() = live);
                // SAFETY: fixed callback, current executable. Pump and unhook on this thread.
                let hook = unsafe {
                    SetWindowsHookExW(WH_KEYBOARD_LL, Some(shortcut), GetModuleHandleW(null()), 0)
                };
                if hook.is_null() {
                    return Err(std::io::Error::last_os_error().into());
                }
                let _ = ready.send(());
                let mut seen = Instant::now();
                let mut msg = MSG::default();
                while seen.elapsed() < Duration::from_secs(4) {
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
                Ok(())
            }))?;
        let mut guard = Self {
            ping: Some(tx),
            handle: Some(h),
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
    pub(super) fn debug_shortcut(&self) -> Option<Option<(&'static str, bool)>> {
        if self.handle.as_ref().is_none_or(|h| h.is_finished()) {
            return None;
        }
        self.last_shortcut
            .as_ref()
            .map(|last| decode_shortcut(last.load(Ordering::Relaxed)))
    }
    pub(super) fn stop(&mut self) -> Result<()> {
        self.last_shortcut = None;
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
