//! Follow a mouse's native Hypershift switch without replacing its mapping.
//! One observer can feed several local keypads. It has no output, input-mode,
//! keyboard hook or feature-report access. Never infer a hold from a binding.
use super::{PRODUCTS, listener::MouseInput};
use crate::catalog::units::{Scope, Unit};
use crate::pairing::Inventory;
use std::{
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

// DKM_HYPERSHIFT or DKM_FN in the product's Razer key array (report 4).
// 57 is the firmware switch address, not this notification code. Other mice
// can store Hypershift without announcing it to the host.
const KEY: u8 = 89;
const MAX_HOLD: Duration = Duration::from_secs(120);

/// A successful press/release check belongs to one model and connection.
/// Permissions live in local playback preferences, never an imported profile.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Link {
    usb: u16,
    mouse: u16,
    connection: [u8; 16],
}
impl Link {
    pub fn mouse(self) -> u16 {
        self.mouse
    }
    pub fn usb(self) -> u16 {
        self.usb
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, PartialOrd, Ord)]
pub struct Source {
    unit: Unit,
    mouse: u16,
}
impl Source {
    pub fn identify(unit: Unit, slots: Option<&Inventory>) -> Option<Self> {
        if unit.bluetooth {
            return None;
        }
        let mouse = match unit.pid {
            0x00a4 | 0x00b3 | 0x00cf | 0x00f1 => {
                let list = slots.filter(|i| i.receiver == unit.pid && i.known())?;
                let id = list.devices().next()?.pid;
                // A second occupant can make this same report a keyboard's.
                if !list.sole_mouse(id) {
                    return None;
                }
                id
            }
            pid => pid,
        };
        if !matches!(
            mouse,
            0x00b9 | 0x00d3 | 0x00d4 | 0x00e2 | 0x00e3 | 0x00e7 | 0x00e8 | 0x00ea | 0x00eb
        ) || PRODUCTS.get(&mouse)?.family != "Mouse"
        {
            return None;
        }
        Some(Self { unit, mouse })
    }
    pub fn mouse(self) -> u16 {
        self.mouse
    }
    pub fn usb(self) -> u16 {
        self.unit.pid
    }
    fn link(self) -> Link {
        Link {
            usb: self.unit.pid,
            mouse: self.mouse,
            connection: self.unit.connection_key(),
        }
    }
    pub fn matches(self, link: Link) -> bool {
        self.link() == link
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Status {
    #[default]
    Opening,
    Waiting,
    Held,
    Released,
    Expired,
    Unavailable,
}

#[derive(Default)]
struct SignalState {
    status: Status,
    pressed: Option<Instant>,
    // A press predating the observer or an expired hold must end first.
    ignore: bool,
    checked: Option<Instant>,
}
impl SignalState {
    fn status(&self, now: Instant) -> Status {
        if self
            .pressed
            .is_some_and(|at| now.saturating_duration_since(at) >= MAX_HOLD)
        {
            Status::Expired
        } else {
            self.status
        }
    }
    fn ready(&mut self) {
        self.ignore = self.pressed.take().is_some();
        self.checked = None;
        self.status = Status::Waiting;
    }
    fn verified(&self, since: Instant) -> bool {
        self.status == Status::Released && self.checked.is_some_and(|at| at >= since)
    }
    fn snapshot(&mut self, keys: &[u8], now: Instant) -> anyhow::Result<()> {
        // A Razer mouse uses a 15-byte array. Other lengths are distinct
        // keyboard layouts. A malformed notification cannot prove release.
        anyhow::ensure!(
            keys.len() == 15 && keys.iter().filter(|&&x| x == KEY).count() <= 1,
            "Unexpected special-key report"
        );
        if keys.contains(&KEY) {
            if !self.ignore {
                self.pressed.get_or_insert(now);
                self.status = Status::Held;
            }
        } else {
            self.ignore = false;
            if let Some(at) = self
                .pressed
                .take()
                .filter(|at| now.saturating_duration_since(*at) < MAX_HOLD)
            {
                self.checked = Some(at);
            }
            self.status = if self.checked.is_some() {
                Status::Released
            } else {
                Status::Waiting
            };
        }
        Ok(())
    }
}

/// A playback session may consult the hold but cannot keep its observer alive.
#[derive(Debug, Clone)]
pub struct Hold {
    link: Link,
    signal: Weak<Mutex<SignalState>>,
}
impl PartialEq for Hold {
    fn eq(&self, other: &Self) -> bool {
        self.link == other.link && self.signal.ptr_eq(&other.signal)
    }
}
impl Eq for Hold {}
impl Hold {
    pub(super) fn matches(&self, link: Link) -> bool {
        self.link == link
    }
    pub(super) fn pressed(&self, since: Instant) -> bool {
        self.signal.upgrade().is_some_and(|s| {
            s.lock().is_ok_and(|s| {
                s.status(Instant::now()) == Status::Held && s.pressed.is_some_and(|at| at >= since)
            })
        })
    }
}

pub struct Watch {
    source: Source,
    signal: Arc<Mutex<SignalState>>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}
impl Watch {
    pub fn start(source: Source) -> Self {
        let signal = Arc::<Mutex<SignalState>>::default();
        let stop = Arc::<AtomicBool>::default();
        let worker = {
            let (state, cancel) = (signal.clone(), stop.clone());
            thread::Builder::new()
                .name("mouse hypershift".into())
                .spawn(move || {
                    let _ = observe(source, &state, &cancel);
                    if let Ok(mut s) = state.lock() {
                        *s = SignalState {
                            status: Status::Unavailable,
                            ..Default::default()
                        };
                    }
                })
                .ok()
        };
        Self {
            source,
            signal,
            stop,
            worker,
        }
    }
    pub fn status(&self) -> Status {
        if self.worker.as_ref().is_none_or(JoinHandle::is_finished) {
            return Status::Unavailable;
        }
        self.signal
            .lock()
            .map_or(Status::Unavailable, |s| s.status(Instant::now()))
    }
    /// Only a complete press and release can enroll a new connection.
    pub fn verified(&self, since: Instant) -> Option<Link> {
        let s = self.signal.lock().ok()?;
        s.verified(since).then(|| self.source.link())
    }
    pub fn hold(&self, approved: Link) -> Option<Hold> {
        (self.source.matches(approved)
            && matches!(
                self.status(),
                Status::Waiting | Status::Held | Status::Released | Status::Expired
            ))
        .then(|| Hold {
            link: approved,
            signal: Arc::downgrade(&self.signal),
        })
    }
}
impl Drop for Watch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            worker.thread().unpark();
            let _ = worker.join();
        }
    }
}

fn observe(source: Source, state: &Mutex<SignalState>, cancel: &AtomicBool) -> anyhow::Result<()> {
    let io = Scope::Device(source.unit).run(|| MouseInput::open(source.unit.pid))?;
    // An already-held button must come up before the first fresh press.
    let mut initial = SignalState::default();
    io.flush(|keys| initial.snapshot(keys, Instant::now()))?;
    initial.ready();
    let lock = || {
        state
            .lock()
            .map_err(|_| anyhow::anyhow!("Lost the device input interface"))
    };
    *lock()? = initial;
    while !cancel.load(Ordering::Acquire) {
        io.wait(|keys| lock()?.snapshot(keys, Instant::now()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::{Automatic, ShiftLinks};
    use super::*;
    use anyhow::Result;

    fn sample(key: u8) -> [u8; 15] {
        let mut buf = [0; 15];
        buf[0] = key;
        buf
    }
    fn mouse(pid: u16) -> Source {
        Source::identify(Unit::new(pid, b"mouse", 1), None).unwrap()
    }

    #[test]
    fn only_mouse_connections_declaring_this_key_offer_a_check() {
        let mut pids = Vec::new();
        for &pid in PRODUCTS.keys() {
            if let Some(s) = Source::identify(Unit::new(pid, b"test", 1), None) {
                pids.push(s.mouse());
            }
            assert!(Source::identify(Unit::paired(pid, b"ble"), None).is_none());
        }
        assert_eq!(pids, [0xb9, 0xd3, 0xd4, 0xe2, 0xe3, 0xe7, 0xe8, 0xea, 0xeb]);
        let link = mouse(0xe8).link();
        assert!(!mouse(0xe7).matches(link));
        let source =
            |endpoint: &[u8]| Source::identify(Unit::new(0xe8, endpoint, 2), None).unwrap();
        assert!(source(b"mouse").matches(link));
        assert!(!source(b"other receiver").matches(link));
    }

    #[test]
    fn require_a_fresh_native_press_and_release_not_profile_or_ai_events() -> Result<()> {
        let mut s = SignalState::default();
        let t = Instant::now();
        s.snapshot(&sample(KEY), t)?;
        s.ready();
        for key in [KEY, 0, 0x50, 0, 0xd2, 0, 57, 0] {
            s.snapshot(&sample(key), t)?;
            assert!(!s.verified(t));
            assert_eq!(s.status(t), Status::Waiting);
        }
        let mut both = sample(0xd2);
        both[1] = KEY;
        s.snapshot(&both, t)?;
        assert_eq!(s.status(t), Status::Held);
        assert!(!s.verified(t));
        s.snapshot(&sample(KEY), t)?;
        s.snapshot(&sample(0), t)?;
        assert!(s.verified(t));
        assert!(!s.verified(t + Duration::from_secs(1)));
        assert!(s.snapshot(&[0; 21], t).is_err());
        assert!(s.snapshot(&[KEY; 15], t).is_err());
        Ok(())
    }

    #[test]
    fn lost_release_expires_and_repeated_snapshots_cannot_renew_it() -> Result<()> {
        let mut s = SignalState::default();
        let t = Instant::now();
        s.ready();
        s.snapshot(&sample(KEY), t)?;
        s.snapshot(&sample(KEY), t + MAX_HOLD)?;
        assert_eq!(s.status(t + MAX_HOLD), Status::Expired);
        s.snapshot(&sample(0), t + MAX_HOLD)?;
        assert!(!s.verified(t));
        s.snapshot(&sample(KEY), t + MAX_HOLD)?;
        assert_eq!(s.status(t + MAX_HOLD), Status::Held);
        Ok(())
    }

    #[test]
    fn keypad_five_follows_the_mouse_and_releases_the_key_that_was_pressed() -> Result<()> {
        use super::super::{Assignment, Library, Player, selected_rules, tests::Log};
        use crate::bindings::{ActionKind, Binding};

        for pid in [0x022b, 0x0244] {
            let p = &PRODUCTS[&pid];
            let mut library = Library::default();
            let set = library.products.entry(p.model).or_default();
            let layers = set.entries.get_mut(&set.selected).unwrap();
            for (layer, value) in layers.iter_mut().zip([33, 37]) {
                // 4, 8
                layer.insert(
                    "KEY_5".into(),
                    Assignment {
                        binding: Binding {
                            value,
                            ..Binding::new(ActionKind::Shortcut)
                        },
                        name: None,
                    },
                );
            }
            let mut plan = Automatic::default();
            for shift in [false, true] {
                plan.record_layer(p, &library, false, &["KEY_5"], shift)?;
            }
            let signal = Arc::<Mutex<SignalState>>::default();
            let link = mouse(0xe8).link();
            plan.mouse_shift = Some(link);
            let hold = Hold {
                link,
                signal: Arc::downgrade(&signal),
            };
            let active = plan.with_links(Default::default(), Some(hold));
            let links = ShiftLinks::new(&active);
            let (rules, errors, _) = selected_rules(p, &library, false, Some(&active));
            assert!(errors.is_empty() && rules.len() == 1);
            let key = &rules[0].program;
            let log = Log::default();
            let mut player = Player::new(&log, 1);
            let mut event = |down| {
                player.external_shift(links.shifted())?;
                player.event(0, key, down)
            };
            // Press first, then lift the mouse modifier before releasing Key 5.
            signal
                .lock()
                .unwrap()
                .snapshot(&sample(KEY), Instant::now())?;
            event(true)?;
            signal
                .lock()
                .unwrap()
                .snapshot(&sample(0), Instant::now())?;
            event(false)?;
            event(true)?;
            event(false)?;
            // Losing the mouse must neither strand 8 nor shift the next press.
            signal
                .lock()
                .unwrap()
                .snapshot(&sample(KEY), Instant::now())?;
            event(true)?;
            drop(signal);
            event(false)?;
            event(true)?;
            event(false)?;
            assert_eq!(
                *log.0.borrow(),
                [(37, true), (37, false), (33, true), (33, false)].repeat(2)
            );
        }
        Ok(())
    }

    #[test]
    fn two_keypads_share_one_hold_and_disconnect_never_latches_it() -> Result<()> {
        let signal = Arc::<Mutex<SignalState>>::default();
        let link = mouse(0xe8).link();
        let hold = Hold {
            link,
            signal: Arc::downgrade(&signal),
        };
        let mut enrolled = Automatic::default();
        enrolled.mouse_shift = Some(link);
        let active = enrolled.with_links(Default::default(), Some(hold.clone()));
        let first = ShiftLinks::new(&active);
        let second = ShiftLinks::new(&active);
        // Saved permissions alone cannot replay a hold, even on the same model.
        let cold: Automatic = serde_json::from_slice(&serde_json::to_vec(&active)?)?;
        assert!(!cold.linked());
        assert_eq!(cold.mouse_shift, Some(link));
        enrolled.mouse_shift = Some(mouse(0xe7).link());
        assert!(!enrolled.with_links(Default::default(), Some(hold)).linked());
        signal
            .lock()
            .unwrap()
            .snapshot(&sample(KEY), Instant::now())?;
        assert!(first.shifted() && second.shifted());
        let late = ShiftLinks::new(&active);
        assert!(!late.shifted());
        signal
            .lock()
            .unwrap()
            .snapshot(&sample(0), Instant::now())?;
        assert!(!first.shifted() && !second.shifted());
        signal
            .lock()
            .unwrap()
            .snapshot(&sample(KEY), Instant::now())?;
        assert!(first.shifted() && second.shifted() && late.shifted());
        drop(signal);
        assert!(!first.shifted() && !second.shifted() && !late.shifted());
        Ok(())
    }
}
