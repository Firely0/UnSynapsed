use super::*;
use anyhow::{Context as _, Result};
use std::{
    ptr::null_mut,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
};
use windows_sys::Win32::{
    System::{SystemInformation::GetTickCount, Threading::GetCurrentThreadId},
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

fn vk(k: u8) -> u32 {
    match k {
        4..=29 => u32::from(k - 4 + b'A'),
        30..=38 => u32::from(k - 30 + b'1'),
        39 => u32::from(b'0'),
        _ => crate::controls::shortcut_function_vk(k).unwrap_or(0),
    }
}
// MSG.time and GetTickCount use 32-bit milliseconds since boot. Include
// time spent in the native queue in the same deadline as the UI queue.
fn posted_at(now: Instant, ticks: u32, posted: u32) -> Option<Instant> {
    // Retain delayed stops. The registry applies the freshness deadline to
    // starts. Reject future times, including across the 32-bit tick wrap.
    let age = ticks.wrapping_sub(posted) as i32;
    now.checked_sub(Duration::from_millis(u64::try_from(age).ok()?))
}

fn modifiers(m: u8) -> u32 {
    ((m & 1) as u32 * MOD_CONTROL)
        | (((m >> 1) & 1) as u32 * MOD_SHIFT)
        | (((m >> 2) & 1) as u32 * MOD_ALT)
        | (((m >> 3) & 1) as u32 * MOD_WIN)
}

// WM_HOTKEY identifies a successful registration and includes the actual
// modifier mask and virtual key. Never dispatch a failed ID or stale chord.
fn matching(keys: &[Chord], id: usize, data: isize) -> Option<Chord> {
    let &key = keys.get(id.checked_sub(1)?)?;
    let value = u32::try_from(data).ok()? & !MOD_NOREPEAT;
    (value == (vk(key.usage) << 16 | modifiers(key.mods))).then_some(key)
}

struct Listener {
    active: Arc<AtomicBool>,
    wake: Wake,
}

impl Drop for Listener {
    fn drop(&mut self) {
        // Wake on either GetMessage failure or an unexpected WM_QUIT.
        // A deliberate shutdown has already cleared the flag.
        if self.active.swap(false, Ordering::AcqRel) {
            self.wake.now();
        }
    }
}

pub(crate) struct Owner {
    active: Arc<AtomicBool>,
    thread_id: u32,
    join: Option<thread::JoinHandle<()>>,
}
impl Owner {
    pub(super) fn ended(&self) -> Option<End> {
        (!self.active.load(Ordering::Acquire)).then_some(End::Lost)
    }

    pub(super) fn new(keys: Vec<Chord>, events: Events) -> Result<(Self, Errors)> {
        let (tx, ready) = mpsc::sync_channel(1);
        let active = Arc::new(AtomicBool::new(true));
        let listener = Listener {
            active: active.clone(),
            wake: events.wake.clone(),
        };
        let join = thread::Builder::new()
            .name("desktop shortcuts".into())
            .spawn(move || {
                let mut errors = Errors::new();
                let mut registered = Vec::with_capacity(keys.len());
                let worker = listener;
                // SAFETY: this thread creates its own queue and owns all IDs.
                // No UI address is retained or passed between threads.
                unsafe {
                    let mut msg = MSG::default();
                    PeekMessageW(&mut msg, null_mut(), 0, 0, PM_NOREMOVE);
                    for k in keys {
                        let id = registered.len() as i32 + 1;
                        if RegisterHotKey(
                            null_mut(),
                            id,
                            modifiers(k.mods) | MOD_NOREPEAT,
                            vk(k.usage),
                        ) == 0
                        {
                            errors.insert(
                                k,
                                "This shortcut is reserved or in use by another program.".into(),
                            );
                        } else {
                            registered.push(k);
                        }
                    }
                    if tx.send((GetCurrentThreadId(), errors)).is_ok() {
                        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                            if !worker.active.load(Ordering::Acquire) {
                                break;
                            }
                            if msg.message == WM_HOTKEY
                                && msg.hwnd.is_null()
                                && let Some(key) = matching(&registered, msg.wParam, msg.lParam)
                                && let Some(at) =
                                    posted_at(Instant::now(), GetTickCount(), msg.time)
                            {
                                events.notify_at(key, at.into());
                            }
                        }
                    }
                    for i in 1..=registered.len() {
                        UnregisterHotKey(null_mut(), i as i32);
                    }
                }
            })?;
        let (thread_id, errors) = ready.recv().context("Could not register shortcuts")?;
        Ok((
            Self {
                active,
                thread_id,
                join: Some(join),
            },
            errors,
        ))
    }
}
impl Drop for Owner {
    fn drop(&mut self) {
        // A harmless wake also avoids sending WM_QUIT to a recycled ID.
        // If the queue is already full the worker will see the flag on its
        // next message. Do not block shutdown if posting the wake failed.
        let ended = !self.active.swap(false, Ordering::AcqRel);
        // SAFETY: a pointer-free wake on the dedicated message thread.
        if (ended || unsafe { PostThreadMessageW(self.thread_id, WM_NULL, 0, 0) } != 0)
            && let Some(handle) = self.join.take()
        {
            let _ = handle.join();
        }
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn registration_and_release_check_the_same_function_key() {
        for usage in (58..=68).chain(104..=115) {
            assert_eq!(Some(super::vk(usage)), crate::controls::virtual_key(usage));
        }
        assert_eq!(super::vk(69), 0); // F12 stays unavailable for registration.
    }

    #[test]
    fn shortcut_lifetime_includes_windows_queue_time_and_tick_wrap() {
        use super::*;
        let now = Instant::now();
        let ms = Duration::from_millis;
        assert_eq!(posted_at(now, 300, 51), Some(now - ms(249)));
        assert_eq!(posted_at(now, 300, 50), Some(now - ms(250)));
        assert_eq!(posted_at(now, u32::MAX, 0), None);
        assert_eq!(posted_at(now, 0, u32::MAX), Some(now - ms(1)));
        assert_eq!(posted_at(now, 5, 6), None);
        let at = posted_at(now, 1000, 800).unwrap();
        let (tx, rx) = mpsc::sync_channel(1);
        let mut registry = Registry {
            input: Some(rx),
            ..Default::default()
        };
        let key = Chord {
            usage: 104,
            mods: 0,
        };
        tx.send(Press {
            key,
            at: (at - ms(100)).into(),
            window: Some(1),
        })
        .unwrap();
        assert!(registry.poll_press().is_none());
        let delayed = posted_at(now, 1000, 500).unwrap();
        tx.send(Press::new(key, delayed.into())).unwrap();
        assert!(matches!(
            registry.poll_or_stop(Some((key, now - ms(900)))),
            Some(Dispatch::Stop)
        ));
    }

    #[test]
    fn hotkey_needs_the_registered_id_modifiers_and_virtual_key() {
        use super::*;
        for mods in 0..16 {
            let key = Chord { usage: 104, mods };
            let data = ((VK_F13 as isize) << 16) | modifiers(mods) as isize;
            assert_eq!(matching(&[key], 1, data), Some(key));
            assert_eq!(matching(&[key], 1, data | MOD_NOREPEAT as isize), Some(key));
            assert_eq!(matching(&[key], 1, data ^ MOD_SHIFT as isize), None);
            assert_eq!(matching(&[key], 1, data + (1 << 16)), None);
            assert_eq!(matching(&[key], 0, data), None);
            assert_eq!(matching(&[key], 2, data), None);
            assert_eq!(matching(&[], 1, data), None);
        }
    }

    #[test]
    fn stopped_listener_drops_pending_presses_and_invalidates_the_registration() {
        use super::*;
        let key = Chord {
            usage: 104,
            mods: 0,
        };
        let (send, receive) = mpsc::sync_channel(1);
        send.send(Press {
            key,
            at: PressTime::now(),
            window: Some(1),
        })
        .unwrap();
        let active = Arc::new(AtomicBool::new(true));
        let mut registry = Registry {
            owner: Some(Owner {
                active: active.clone(),
                thread_id: 0,
                join: None,
            }),
            requested: BTreeSet::from([key]),
            input: Some(receive),
            ..Default::default()
        };
        let (notify, notified) = mpsc::channel();
        let listener = Listener {
            active,
            wake: Wake::new(move || notify.send(()).unwrap()),
        };
        assert!(registry.registered(key));
        drop(listener);
        notified.try_recv().unwrap();
        assert!(!registry.registered(key));
        assert!(registry.poll_press().is_none());
        assert!(registry.keep_listener());
        assert!(registry.owner.is_none() && registry.input.is_none());
        assert!(registry.errors[&key].contains("reconnect"));
    }

    #[test]
    fn coverage() {
        for usage in 0..=u8::MAX {
            assert_eq!(
                super::vk(usage) != 0,
                super::Chord { usage, mods: 1 }.valid()
            );
        }
    }
}
