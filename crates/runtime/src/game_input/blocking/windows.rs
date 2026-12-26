//! No keyboard event channel. The callback consumes a fixed list of
//! shortcuts in place, on a thread owned by the visible session.
use super::{Held, Keys};
use crate::game_input::windows::hybrid_conflict;
use anyhow::{Result, bail, ensure};
use std::{
    cell::RefCell,
    ptr::{null, null_mut},
    sync::mpsc,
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
#[derive(Default)]
struct Policy {
    keys: Keys,
    held: Held,
    hybrid: bool,
}
thread_local! {
    static BLOCK: RefCell<Policy> = RefCell::default();
}
unsafe extern "system" fn shortcut(n: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if n == HC_ACTION as i32 && l != 0 {
        // SAFETY: Windows lends us this event only for HC_ACTION. No text,
        // event structure, scancode or timing is retained or sent anywhere.
        let k = unsafe { &*(l as *const KBDLLHOOKSTRUCT) };
        if k.flags & LLKHF_INJECTED == 0
            && BLOCK.with(|cell| {
                let Ok(mut state) = cell.try_borrow_mut() else {
                    return false;
                };
                let keys = state.keys;
                if state.hybrid && hybrid_conflict(keys) {
                    return false;
                }
                let alt = k.flags & LLKHF_ALTDOWN != 0;
                let (mask, on) = match k.vkCode as u16 {
                    VK_LWIN if keys.meta => (1, true),
                    VK_RWIN if keys.meta => (2, true),
                    VK_APPS if keys.menu => (4, true),
                    VK_TAB if keys.tab => (8, alt),
                    VK_F4 if keys.close => (16, alt),
                    VK_SPACE if keys.space => (32, alt),
                    VK_SLEEP if keys.sleep => (128, true),
                    VK_F23 if keys.copilot => {
                        // SAFETY: only test the modifier flags for the Copilot chord.
                        let modifier =
                            |code: u16| (unsafe { GetAsyncKeyState(i32::from(code)) }) < 0;
                        (
                            64,
                            modifier(VK_SHIFT)
                                && (state.held.blocked & 3 != 0
                                    || modifier(VK_LWIN)
                                    || modifier(VK_RWIN)),
                        )
                    }
                    _ => return false,
                };
                state.held.stop(mask, k.flags & LLKHF_UP == 0, on)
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
}
impl Guard {
    pub(super) fn start(keys: Keys, hybrid: bool) -> Result<Self> {
        ensure!(
            !unsynapsed_engine::TEST_SUPPORT,
            "Windows did not enable the selected shortcuts."
        );
        let (tx, rx) = mpsc::sync_channel(1);
        let (ready, wait) = mpsc::sync_channel(1);
        let h = thread::Builder::new()
            .name("gaming-shortcuts".into())
            .spawn(crate::catalog::units::scoped(move || -> Result<()> {
                let stop_reason = || {
                    if hybrid && !crate::foreground::interactive() {
                        Some("The active desktop changed.")
                    } else if hybrid && hybrid_conflict(keys) {
                        Some("A foreground mapping uses one of these shortcuts.")
                    } else {
                        None
                    }
                };
                if let Some(reason) = stop_reason() {
                    bail!(reason);
                }
                BLOCK.with(|b| {
                    *b.borrow_mut() = Policy {
                        keys,
                        hybrid,
                        held: Held::default(),
                    }
                });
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
                let mut failure = None;
                while seen.elapsed() < Duration::from_secs(4) {
                    match rx.try_recv() {
                        Ok(()) => seen = Instant::now(),
                        Err(mpsc::TryRecvError::Empty) => {}
                        Err(mpsc::TryRecvError::Disconnected) => break,
                    }
                    if let Some(reason) = stop_reason() {
                        failure = Some(reason);
                        break;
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
                if let Some(reason) = failure {
                    bail!(reason);
                }
                Ok(())
            }))?;
        let mut guard = Self {
            ping: Some(tx),
            handle: Some(h),
        };
        if wait.recv_timeout(Duration::from_secs(1)).is_err() {
            guard.stop()?;
            bail!("Windows did not enable the selected shortcuts.")
        }
        Ok(guard)
    }
    pub(super) fn stop(&mut self) -> Result<()> {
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
impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}
