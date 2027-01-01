use super::*;
use anyhow::{Context as _, Result, ensure};
use std::{
    sync::{Arc, OnceLock},
    thread,
};
use x11rb::{
    connection::Connection,
    protocol::{Event, xproto::*},
};
use xkbcommon_dl::keysyms;

// X11 assigns keycodes to eight modifier slots. Ignore only slots made
// entirely of lock keys. On a custom layout, Mod2 can be AltGr or another
// ordinary shortcut modifier. Never grab those combinations as plain keys.
fn lock_masks(min: u8, slots: &[u8], width: u8, syms: &[u32]) -> Vec<u16> {
    let mut masks = vec![0];
    let width = usize::from(width);
    if width == 0 || slots.is_empty() || !slots.len().is_multiple_of(8) {
        return masks;
    }
    let lock_key = |code: u8| {
        let Some(index) = code.checked_sub(min).map(usize::from) else {
            return false;
        };
        let Some(row) = syms.get(index * width..(index + 1) * width) else {
            return false;
        };
        row.iter().any(|&s| s != 0)
            && row.iter().all(|&s| {
                matches!(
                    s,
                    0 | keysyms::Caps_Lock
                        | keysyms::Shift_Lock
                        | keysyms::Num_Lock
                        | keysyms::Scroll_Lock
                )
            })
    };
    for (index, codes) in slots.chunks_exact(slots.len() / 8).enumerate() {
        let bit = 1 << index;
        // Shift, Control, Alt and Super are explicit parts of a chord.
        if bit & 0x4d != 0
            || !codes.iter().any(|&c| c != 0)
            || !codes.iter().all(|&c| c == 0 || lock_key(c))
        {
            continue;
        }
        for j in 0..masks.len() {
            masks.push(masks[j] | bit);
        }
    }
    masks
}

fn locks(conn: &impl Connection) -> Result<Vec<u16>> {
    let setup = conn.setup();
    let min = setup.min_keycode;
    let count = setup
        .max_keycode
        .checked_sub(min)
        .and_then(|n| n.checked_add(1))
        .context("No matching keyboard code on this desktop.")?;
    let keys = conn.get_keyboard_mapping(min, count)?.reply()?;
    let slots = conn.get_modifier_mapping()?.reply()?;
    Ok(lock_masks(
        min,
        &slots.keycodes,
        keys.keysyms_per_keycode,
        &keys.keysyms,
    ))
}

#[derive(Default)]
struct Edges {
    held: BTreeSet<u8>,
    release: Option<(u8, u32)>,
}
impl Edges {
    fn up(&mut self, code: u8, time: u32) {
        self.release = (self.held.remove(&code) && time != 0).then_some((code, time));
    }
    fn down(&mut self, code: u8, time: u32) -> bool {
        // Core X11 may deliver a synthetic release/press pair at one
        // timestamp for autorepeat. Restore held state without retriggering.
        let repeat = self.release.take() == Some((code, time));
        self.held.insert(code) && !repeat
    }
    fn sample(&mut self, keys: &[u8; 32]) {
        self.held
            .retain(|&code| keys[usize::from(code / 8)] & (1 << (code % 8)) != 0);
    }
}

pub(crate) struct Owner {
    shutdown: mpsc::Sender<()>,
    join: Option<thread::JoinHandle<()>>,
    ended: Arc<OnceLock<End>>,
}
impl Owner {
    pub(super) fn new(keys: Vec<Chord>, events: Events) -> Result<(Self, Errors)> {
        let display = std::env::var("DISPLAY").unwrap_or_default();
        ensure!(
            crate::foreground::x11::local_display(&display),
            "Global shortcuts require a local X11 session."
        );
        let (conn, screen) = x11rb::connect(Some(&format!("unix/{display}")))?;
        let root = conn.setup().roots[screen].root;
        let (shutdown, rx) = mpsc::channel();
        let mut errors = Errors::new();
        let mut registered = BTreeMap::new();
        let masks = locks(&conn)?;
        let started = PressTime::now();
        let range = conn.setup().min_keycode..=conn.setup().max_keycode;
        for k in keys {
            let Some(code) = crate::keycodes::code(k.usage)
                .and_then(|c| u8::try_from(c + 8).ok())
                .filter(|code| range.contains(code))
            else {
                errors.insert(k, "No matching keyboard code on this desktop.".into());
                continue;
            };
            let m = u16::from(k.mods);
            let flags = ((m & 1) << 2) | ((m & 2) >> 1) | ((m & 4) << 1) | ((m & 8) << 3);
            let mut success = vec![];
            for &lock in &masks {
                let mods = ModMask::from(flags | lock);
                if conn
                    .grab_key(false, root, mods, code, GrabMode::ASYNC, GrabMode::ASYNC)?
                    .check()
                    .is_err()
                {
                    errors.insert(k, "Shortcut in use by another program.".into());
                    for old in success.drain(..) {
                        conn.ungrab_key(code, root, old)?.check()?;
                    }
                    break;
                }
                success.push(mods);
            }
            for mask in success {
                registered.insert((code, u16::from(mask)), k);
            }
        }
        conn.flush()?;
        let ended = Arc::new(OnceLock::new());
        let worker = ended.clone();
        let join = thread::Builder::new()
            .name("desktop shortcuts".into())
            .spawn(move || {
                let run = || -> Result<Option<End>> {
                    let mut edges = Edges::default();
                    let mut since = started;
                    while matches!(
                        rx.recv_timeout(Duration::from_millis(8)),
                        Err(mpsc::RecvTimeoutError::Timeout)
                    ) {
                        // Server timestamps and Instant have different origins. Count
                        // the full wait and previous drain against the UI lifetime.
                        let at = std::mem::replace(&mut since, PressTime::now());
                        while let Some(event) = conn.poll_for_event()? {
                            match event {
                                Event::KeyRelease(e) => edges.up(e.detail, e.time),
                                Event::KeyPress(e) => {
                                    let state = u16::from(e.state) & 0xff;
                                    if let Some(&key) = registered.get(&(e.detail, state)) {
                                        // End the passive grab before dispatch so it cannot
                                        // intercept the shortcut's own text.
                                        conn.ungrab_keyboard(e.time)?.check()?;
                                        if edges.down(e.detail, e.time) {
                                            events.notify_at(key, at);
                                        }
                                    }
                                }
                                Event::MappingNotify(e)
                                    if matches!(
                                        e.request,
                                        Mapping::KEYBOARD | Mapping::MODIFIER
                                    ) && locks(&conn)? != masks =>
                                {
                                    return Ok(Some(End::Layout));
                                }
                                _ => {}
                            }
                        }
                        // We ungrab immediately, so releases may go to the app.
                        // Apply the current snapshot only after buffered repeats.
                        if !edges.held.is_empty() {
                            edges.sample(&conn.query_keymap()?.reply()?.keys);
                        }
                    }
                    Ok(None)
                };
                if let Some(reason) = run().unwrap_or(Some(End::Lost)) {
                    let _ = worker.set(reason);
                    events.wake.now();
                }
            })?;
        Ok((
            Self {
                shutdown,
                join: Some(join),
                ended,
            },
            errors,
        ))
    }
    pub(super) fn ended(&self) -> Option<End> {
        self.ended
            .get()
            .copied()
            .or_else(|| self.join.as_ref()?.is_finished().then_some(End::Lost))
    }
}
impl Drop for Owner {
    fn drop(&mut self) {
        let _ = self.shutdown.send(());
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignore_only_lock_slots_on_the_actual_keyboard_map() {
        let syms = [
            keysyms::Caps_Lock,
            0,
            keysyms::Num_Lock,
            0,
            keysyms::Scroll_Lock,
            keysyms::Scroll_Lock,
            keysyms::ISO_Level3_Shift,
            0,
            keysyms::Num_Lock,
            keysyms::Alt_R,
        ];
        // Standard Caps and Num Lock, then Num Lock on Mod3, Scroll Lock
        // on Mod5 and an unrelated modifier on the usual Num Lock slot.
        assert_eq!(
            lock_masks(8, &[0, 8, 0, 0, 9, 0, 0, 11], 2, &syms),
            [0, 2, 16, 18]
        );
        assert_eq!(
            lock_masks(8, &[0, 8, 0, 0, 11, 9, 0, 10], 2, &syms),
            [0, 2, 32, 34, 128, 130, 160, 162]
        );
        // Empty, out of range, explicit chord modifiers, mixed keycodes or
        // alternate symbols cannot turn an extra modifier into a wildcard.
        let slots = [8, 0, 11, 9, 9, 0, 10, 0, 12, 0, 7, 0, 9, 0, 255, 0];
        assert_eq!(lock_masks(8, &slots, 2, &syms), [0]);
        assert_eq!(lock_masks(8, &slots[..15], 2, &syms), [0]);
        assert_eq!(lock_masks(8, &slots, 0, &syms), [0]);
        assert_eq!(lock_masks(8, &[], 2, &syms), [0]);
    }

    #[test]
    fn held_repeats_and_quick_taps_keep_distinct_edges() {
        let mut edges = Edges::default();
        assert!(edges.down(191, 1));
        assert!(!edges.down(191, 2));
        edges.up(191, 3);
        assert!(!edges.down(191, 3));
        assert!(!edges.down(191, 4));
        // The passive grab was released before the physical key, so the
        // target gets the up event. Sampling must allow a subsequent press.
        edges.sample(&[0; 32]);
        assert!(edges.down(191, 5));
        edges.up(191, 6);
        assert!(edges.down(191, 7));
        assert!(edges.down(192, 8));
        let mut keys = [0; 32];
        keys[24] = 1;
        edges.sample(&keys);
        assert!(!edges.down(192, 9));
        assert!(edges.down(191, 9));
        edges.up(191, 0);
        assert!(edges.down(191, 0));
    }

    #[test]
    fn an_ended_listener_cannot_run_queued_presses_or_hide_a_conflict() {
        let key = Chord {
            mods: 0,
            usage: 104,
        };
        let other = Chord { usage: 105, ..key };
        let (shutdown, _) = mpsc::channel();
        let (tx, rx) = mpsc::sync_channel(1);
        tx.send(Press {
            key,
            at: PressTime::now(),
            window: Some(1),
        })
        .unwrap();
        let mut registry = Registry {
            requested: BTreeSet::from([key, other]),
            input: Some(rx),
            errors: Errors::from([(other, "conflict".into())]),
            owner: Some(Owner {
                shutdown,
                join: None,
                ended: Arc::new(OnceLock::from(End::Layout)),
            }),
            ..Default::default()
        };
        assert!(!registry.keep_listener());
        assert!(!registry.registered(key));
        assert!(registry.poll_press().is_none());
        registry.owner.as_mut().unwrap().ended = Arc::new(OnceLock::from(End::Lost));
        assert!(registry.keep_listener());
        assert!(registry.owner.is_none() && registry.input.is_none());
        assert!(!registry.registered(key));
        assert!(registry.errors[&key].contains("reconnect"));
        assert_eq!(registry.errors[&other], "conflict");
    }
}
