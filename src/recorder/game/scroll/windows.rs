//! Observe only wheel messages destined for the foreground take. Windows
//! runs this callback on the installing UI thread, which owns the queue.
use super::*;
use std::{cell::RefCell, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::{LPARAM, LRESULT, WPARAM},
    System::LibraryLoader::GetModuleHandleW,
    UI::WindowsAndMessaging::*,
};
thread_local! {
    static ACTIVE:RefCell<Option<(Target,Turns)>>=const{RefCell::new(None)};
}
pub(super) struct Wheel(HHOOK);
impl Wheel {
    pub fn open(window: &Target) -> Result<Self> {
        ensure!(
            ACTIVE.with(|v| v.borrow().is_none()),
            "Wheel recording is already active."
        );
        // SAFETY: this callback is part of the current executable. Wheel
        // stays on the message-pumping UI thread until this take ends.
        let h = unsafe {
            SetWindowsHookExW(
                WH_MOUSE_LL,
                Some(on_scroll),
                GetModuleHandleW(null_mut()),
                0,
            )
        };
        if h.is_null() {
            return Err(std::io::Error::last_os_error().into());
        }
        ACTIVE.with(|v| *v.borrow_mut() = Some((window.clone(), Turns::default())));
        Ok(Self(h))
    }
    pub fn take(&mut self) -> Result<Vec<Pulse>> {
        // SAFETY: no pointers. Same wrapping millisecond clock as MSLLHOOKSTRUCT.time.
        let now = unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount() };
        ACTIVE.with(|v| {
            v.borrow_mut()
                .as_mut()
                .ok_or_else(|| anyhow::anyhow!("Wheel recording stopped."))?
                .1
                .take(Some(now))
        })
    }
}
impl Drop for Wheel {
    fn drop(&mut self) {
        ACTIVE.with(|v| {
            v.borrow_mut().take();
        });
        // SAFETY: the owner unregisters exactly once, on the same thread.
        unsafe {
            UnhookWindowsHookEx(self.0);
        }
    }
}
unsafe extern "system" fn on_scroll(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    let message = w as u32;
    if code == HC_ACTION as i32 && l != 0 && matches!(message, WM_MOUSEWHEEL | WM_MOUSEHWHEEL) {
        let _ = ACTIVE.try_with(|cell| {
            let Ok(mut state) = cell.try_borrow_mut() else {
                return;
            };
            if let Some((window, queue)) = state.as_mut()
                && window.focused()
            {
                // SAFETY: Windows supplies this structure only for the
                // duration of the callback. Only use wheel delta and time.
                let e = unsafe { &*(l as *const MSLLHOOKSTRUCT) };
                if e.flags & LLMHF_INJECTED == 0 {
                    queue.add(
                        message == WM_MOUSEHWHEEL,
                        i64::from((e.mouseData >> 16) as i16),
                        120,
                        e.time,
                    );
                }
            }
        });
    }
    // SAFETY: no substitution or cancellation. Forward all messages.
    unsafe { CallNextHookEx(null_mut(), code, w, l) }
}
