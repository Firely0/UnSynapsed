//! Follow a mouse's native Hypershift switch without replacing its mapping.
//! One observer can feed several local keypads. It has no output, input-mode,
//! keyboard hook or feature-report access. Never infer a hold from a binding.
use super::{PRODUCTS, listener::MouseInput};
mod direct;
pub use direct::MAX_READS_PER_SECOND;
#[cfg(target_os = "linux")]
pub(super) mod linux;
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
const CHECK_TIME: Duration = Duration::from_secs(20);

/// A successful press/release check belongs to one model and connection.
/// Permissions live in local playback preferences, never an imported profile.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Link {
    usb: u16,
    mouse: u16,
    connection: [u8; 16],
    // An existing notification link must never start polling after an update.
    #[serde(default)]
    direct: bool,
}
impl Link {
    pub fn direct_read(self) -> bool {
        self.direct
    }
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
    direct: bool,
}
fn supported_mouse(pid: u16) -> bool {
    matches!(
        pid,
        0x00b9 | 0x00d3 | 0x00d4 | 0x00e2 | 0x00e3 | 0x00e7 | 0x00e8 | 0x00ea | 0x00eb
    ) && PRODUCTS.get(&pid).is_some_and(|p| p.family == "Mouse")
}

fn shared_receiver(pid: u16) -> bool {
    matches!(pid, 0x00a4 | 0x00b3 | 0x00cf | 0x00f1)
}

impl Source {
    /// Only an affirmative sleep reading for this receiver's own mouse
    /// suspends its primary report. A paired keyboard has its own report.
    pub fn asleep(unit: Unit, slots: &Inventory, link: Option<Link>) -> bool {
        !unit.bluetooth
            && supported_mouse(unit.pid)
            && crate::pairing::original::host(unit.pid)
            && slots.receiver == unit.pid
            && slots.asleep(unit.pid)
            && link.is_none_or(|saved| {
                Self {
                    unit,
                    mouse: unit.pid,
                    direct: saved.direct,
                }
                .matches(saved)
            })
    }

    pub fn identify(unit: Unit, slots: Option<&Inventory>) -> Option<Self> {
        if unit.bluetooth || slots.is_some_and(|s| Self::asleep(unit, s, None)) {
            return None;
        }
        let mouse = match unit.pid {
            pid if shared_receiver(pid) => {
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
        if !supported_mouse(mouse) {
            return None;
        }
        Some(Self {
            unit,
            mouse,
            direct: false,
        })
    }
    pub fn direct_read(self) -> bool {
        self.direct
    }
    pub fn with_direct_read(self, direct: bool) -> Self {
        Self { direct, ..self }
    }
    pub fn for_link(self, link: Link) -> Option<Self> {
        let source = self.with_direct_read(link.direct);
        source.matches(link).then_some(source)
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
            direct: self.direct,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    Open,
    Lost,
    Direct,
    Unchanged,
    Silent,
    OtherButton,
    NoRelease,
    #[cfg(target_os = "linux")]
    Denied(Option<crate::catalog::units::access::MouseButtons>),
    #[cfg(target_os = "linux")]
    Driver,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Check {
    #[default]
    Opening,
    Ready,
    ReleaseFirst,
    Held,
    Verified(Link),
    Failed(Problem),
}
impl Check {
    pub fn finished(self) -> bool {
        matches!(self, Self::Verified(_) | Self::Failed(_))
    }
}

// Observe only the existence of a private report or the two edges of
// Hypershift. A completed pair stays valid until the UI consumes it, even
// when another press arrives between that release and the next repaint.
struct Window {
    request: Instant,
    began: Instant,
    end: Instant,
    evidence: Evidence,
    armed: bool,
}
#[derive(Clone, Copy)]
enum Evidence {
    None,
    Other,
    Down,
    Pair,
}
impl Window {
    fn observe(&mut self, started: Instant, now: Instant, down: bool, fresh: bool) {
        if started >= self.began && now < self.end {
            // For requested reports, first see a released sample after the
            // prompt. A preheld or cached report cannot start the check.
            self.armed |= !down;
            self.evidence = match self.evidence {
                Evidence::Pair => Evidence::Pair,
                Evidence::Down if !down => Evidence::Pair,
                Evidence::Down => Evidence::Down,
                _ if self.armed && fresh => Evidence::Down,
                _ => Evidence::Other,
            };
        }
    }
}

#[derive(Default)]
struct SignalState {
    status: Status,
    pressed: Option<Instant>,
    valid_until: Option<Instant>,
    // A press predating the observer or an expired hold must end first.
    ignore: bool,
    window: Option<Window>,
    failure: Option<Problem>,
    silent_hint: Option<Problem>,
}
impl SignalState {
    fn opening(source: Source, now: Instant) -> Self {
        // A saved link must not defer keypad startup forever if opening
        // the interface or requesting the initial report stalls.
        Self {
            valid_until: source.direct.then_some(now + CHECK_TIME),
            ..Default::default()
        }
    }
    fn status(&self, now: Instant) -> Status {
        if self.stale(now) {
            return Status::Unavailable;
        }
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
        self.window = None;
        self.status = Status::Waiting;
    }
    fn completed_pair(&self) -> Option<&Window> {
        self.window
            .as_ref()
            .filter(|w| matches!(w.evidence, Evidence::Pair))
    }
    // Start only when the UI can show the press prompt. An existing
    // listener can still be following this mouse for a different keypad.
    fn check(&mut self, source: Source, request: Instant, now: Instant) -> Check {
        if let Some(issue) = self.failure {
            return Check::Failed(issue);
        }
        if self.status == Status::Opening {
            return if now < request + CHECK_TIME && !self.stale(now) {
                Check::Opening
            } else if source.direct {
                Check::Failed(Problem::Direct)
            } else {
                Check::Failed(Problem::Open)
            };
        }
        if self.window.as_ref().is_none_or(|w| w.request != request) {
            self.window = Some(Window {
                request,
                began: now,
                end: now + CHECK_TIME,
                evidence: Evidence::None,
                armed: !source.direct,
            });
        }
        let window = self.window.as_ref().unwrap();
        match window.evidence {
            Evidence::Pair => Check::Verified(source.link()),
            Evidence::Down if now >= window.end => Check::Failed(Problem::NoRelease),
            Evidence::Other if source.direct && now >= window.end => {
                Check::Failed(Problem::Unchanged)
            }
            Evidence::None if source.direct && now >= window.end => Check::Failed(Problem::Direct),
            _ if self.stale(now) => Check::Failed(Problem::Direct),
            Evidence::Other if now >= window.end => Check::Failed(Problem::OtherButton),
            Evidence::None if now >= window.end => {
                Check::Failed(self.silent_hint.unwrap_or(Problem::Silent))
            }
            Evidence::Down => Check::Held,
            _ if self.ignore || self.pressed.is_some() => Check::ReleaseFirst,
            _ => Check::Ready,
        }
    }
    fn snapshot(&mut self, keys: &[u8], now: Instant) -> anyhow::Result<()> {
        self.update(keys, now, now)
    }
    fn update(&mut self, keys: &[u8], started: Instant, now: Instant) -> anyhow::Result<()> {
        // A Razer mouse uses a 15-byte array. Other lengths are distinct
        // keyboard layouts. A malformed notification cannot prove release.
        anyhow::ensure!(
            keys.len() == 15 && keys.iter().filter(|&&x| x == KEY).count() <= 1,
            "Unexpected special-key report"
        );
        let down = keys.contains(&KEY);
        if let Some(w) = &mut self.window {
            w.observe(
                started,
                now,
                down,
                down && !self.ignore && self.pressed.is_none(),
            );
        }
        if down {
            if !self.ignore {
                self.pressed.get_or_insert(started);
                self.status = Status::Held;
            }
        } else {
            self.ignore = false;
            self.status = if self
                .pressed
                .take()
                .is_some_and(|at| now.saturating_duration_since(at) < MAX_HOLD)
            {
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
    approved: bool,
    signal: Arc<Mutex<SignalState>>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}
impl Watch {
    pub fn start(source: Source, link: Option<Link>) -> Self {
        let approved = link.is_some_and(|link| source.matches(link));
        let mut watch = Self {
            source,
            approved,
            signal: Arc::new(Mutex::new(SignalState::opening(source, Instant::now()))),
            stop: Arc::default(),
            worker: None,
        };
        if link.is_some() && !approved {
            return watch;
        }
        let Ok(reader) = source
            .direct
            .then(|| direct::Reader::begin(source))
            .transpose()
        else {
            watch.signal.lock().unwrap().failure = Some(Problem::Direct);
            return watch;
        };
        let (state, cancel) = (watch.signal.clone(), watch.stop.clone());
        watch.worker = thread::Builder::new()
            .name("mouse hypershift".into())
            .spawn(move || {
                let _reader = reader;
                let Err(failure) = observe(source, approved, &state, &cancel) else {
                    return;
                };
                if let Ok(mut s) = state.lock() {
                    *s = SignalState {
                        status: Status::Unavailable,
                        failure: Some(failure),
                        ..Default::default()
                    };
                }
            })
            .ok();
        watch
    }
    pub fn accepts(&self, link: Option<Link>) -> bool {
        self.approved == link.is_some_and(|link| self.source.matches(link))
    }
    pub fn status(&self) -> Status {
        if self.worker.as_ref().is_none_or(JoinHandle::is_finished) {
            return Status::Unavailable;
        }
        self.signal
            .lock()
            .map_or(Status::Unavailable, |s| s.status(Instant::now()))
    }
    pub fn check(&self, since: Instant) -> Check {
        let Ok(mut s) = self.signal.lock() else {
            return Check::Failed(Problem::Lost);
        };
        // A successful standalone direct check closes its handle. Only
        // offer Link once that worker has released the physical reader.
        if self.source.direct
            && !self.approved
            && let Some(w) = s.completed_pair().filter(|w| w.request == since)
            && let Some(worker) = &self.worker
        {
            return if worker.is_finished() {
                Check::Verified(self.source.link())
            } else if Instant::now() >= w.end {
                Check::Failed(Problem::Direct)
            } else {
                Check::Held
            };
        }
        if s.failure.is_none() && self.worker.as_ref().is_none_or(JoinHandle::is_finished) {
            return Check::Failed(Problem::Open);
        }
        s.check(self.source, since, Instant::now())
    }
    pub fn hold(&self, approved: Link) -> Option<Hold> {
        (self.approved
            && self.source.matches(approved)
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
        if self.source.direct
            && let Ok(mut state) = self.signal.lock()
        {
            // A delayed request can retain its handle. Revoke the hold
            // immediately, before detaching a still-blocked worker.
            state.status = Status::Unavailable;
            state.pressed = None;
        }
        if let Some(worker) = self.worker.take() {
            worker.thread().unpark();
            if !self.source.direct || worker.is_finished() {
                let _ = worker.join();
            }
        }
    }
}

fn observe(
    source: Source,
    approved: bool,
    state: &Mutex<SignalState>,
    cancel: &AtomicBool,
) -> Result<(), Problem> {
    if crate::TEST_SUPPORT {
        return Err(Problem::Open);
    }
    #[cfg(target_os = "linux")]
    let (io, hint) = Scope::Device(source.unit).run(|| MouseInput::open(source.unit.pid))?;
    #[cfg(not(target_os = "linux"))]
    let io = Scope::Device(source.unit)
        .run(|| MouseInput::open(source.unit.pid))
        .map_err(|_| Problem::Open)?;
    if source.direct {
        return direct::observe(approved, || io.current(), state, cancel);
    }
    // An already-held button must come up before the first fresh press.
    let mut initial = SignalState {
        #[cfg(target_os = "linux")]
        silent_hint: hint,
        ..Default::default()
    };
    io.flush(|keys| initial.snapshot(keys, Instant::now()))
        .map_err(|_| Problem::Lost)?;
    initial.ready();
    *state.lock().map_err(|_| Problem::Lost)? = initial;
    while !cancel.load(Ordering::Acquire) {
        io.wait(|keys| {
            state
                .lock()
                .map_err(|_| anyhow::anyhow!("Lost the device input interface"))?
                .snapshot(keys, Instant::now())
        })
        .map_err(|_| Problem::Lost)?;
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
    fn secondary_keyboard_reports_cannot_press_or_release_the_mouse_layer() -> Result<()> {
        let mut signal = SignalState::default();
        let now = Instant::now();
        let source = mouse(0xe8);
        signal.ready();
        assert_eq!(signal.check(source, now, now), Check::Ready);
        let input = |s: &mut SignalState, id, key| -> Result<()> {
            let mut frame = [0; 16];
            frame[0] = id;
            frame[1] = key;
            if let Some(keys) = MouseInput::snapshot(&frame)? {
                s.snapshot(keys, now)?;
            }
            Ok(())
        };
        for id in [1, 5, 8, 9] {
            input(&mut signal, id, KEY)?;
            input(&mut signal, id, 0)?;
        }
        assert_eq!(signal.check(source, now, now), Check::Ready);
        input(&mut signal, 4, KEY)?;
        assert_eq!(signal.check(source, now, now), Check::Held);
        for id in [1, 5, 8, 9] {
            input(&mut signal, id, 0)?;
            input(&mut signal, id, KEY)?;
        }
        assert_eq!(signal.check(source, now, now), Check::Held);
        assert!(MouseInput::snapshot(&[4, KEY]).is_err());
        assert!(MouseInput::snapshot(&[4; 22]).is_err());
        assert!(MouseInput::snapshot(&[8; 22])?.is_none());
        input(&mut signal, 4, 0)?;
        assert_eq!(
            signal.check(source, now, now),
            Check::Verified(source.link())
        );
        Ok(())
    }

    #[test]
    fn a_bundled_mouse_keeps_its_own_report_with_an_awake_or_sleeping_keyboard() -> Result<()> {
        for pid in [0x00b9u16, 0x00d4, 0x00e3, 0x00e8, 0x00ea] {
            let unit = Unit::new(pid, b"receiver", 1);
            let expected = Source::identify(unit, None).unwrap();
            let [a, b] = pid.to_be_bytes();
            let slots = |awake, other: [u8; 3]| {
                let [on, h, l] = other;
                Inventory::read(&mut crate::simulation::receiver(
                    pid,
                    [2, awake, a, b, on, h, l],
                ))
            };
            assert_eq!(
                Source::identify(unit, Some(&slots(1, [0, 255, 255])?)),
                Some(expected)
            );
            for &(key, _) in crate::pairing::KEYBOARDS {
                if crate::pairing::supports(pid, key) {
                    let [hi, lo] = key.to_be_bytes();
                    for on in [0, 1] {
                        let list = slots(1, [on, hi, lo])?;
                        assert!(list.known());
                        assert_eq!(list.asleep(key), on == 0);
                        assert_eq!(Source::identify(unit, Some(&list)), Some(expected));
                        let asleep = slots(0, [on, hi, lo])?;
                        assert!(Source::asleep(unit, &asleep, Some(expected.link())));
                        assert!(!Source::asleep(
                            Unit::new(pid, b"other", 2),
                            &asleep,
                            Some(expected.link())
                        ));
                        assert!(Source::identify(unit, Some(&asleep)).is_none());
                        assert_eq!(Source::identify(unit, Some(&list)), Some(expected));
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn check_starts_after_drain_and_only_accepts_a_fresh_pair_in_the_window() -> Result<()> {
        let mouse = mouse(0xe7);
        let mut s = SignalState::default();
        let start = Instant::now();
        let ready = start + Duration::from_secs(6);
        assert_eq!(s.check(mouse, start, ready), Check::Opening);
        s.snapshot(&sample(KEY), start)?;
        s.ready();
        assert_eq!(s.check(mouse, start, ready), Check::ReleaseFirst);
        s.snapshot(&sample(0), ready)?;
        assert_eq!(s.check(mouse, start, ready), Check::Ready);
        let end = ready + CHECK_TIME;
        s.snapshot(&sample(KEY), end - Duration::from_millis(50))?;
        assert_eq!(
            s.check(mouse, start, end - Duration::from_millis(30)),
            Check::Held
        );
        s.snapshot(&sample(0), end - Duration::from_millis(20))?;
        s.snapshot(&sample(KEY), end + Duration::from_millis(10))?;
        // A second press cannot erase the first pair before the next repaint.
        let next = end + Duration::from_millis(25);
        assert_eq!(s.check(mouse, start, next), Check::Verified(mouse.link()));
        assert_eq!(s.check(mouse, next, next), Check::ReleaseFirst);
        s.snapshot(&sample(0), next)?;
        let deadline = next + CHECK_TIME;
        s.snapshot(&sample(KEY), deadline - Duration::from_millis(1))?;
        s.snapshot(&sample(0), deadline)?;
        assert_eq!(
            s.check(mouse, next, deadline),
            Check::Failed(Problem::NoRelease)
        );
        Ok(())
    }

    #[test]
    fn check_distinguishes_silence_another_report_and_a_failed_listener() -> Result<()> {
        let mouse = mouse(0xe8);
        let start = Instant::now();
        let end = start + CHECK_TIME;
        let mut s = SignalState::default();
        assert_eq!(s.check(mouse, start, end), Check::Failed(Problem::Open));
        s.snapshot(&sample(0), start)?;
        s.ready();
        assert_eq!(s.check(mouse, start, start), Check::Ready);
        for key in [KEY, 0, 0x51] {
            s.snapshot(&sample(key), end)?;
            assert_eq!(s.check(mouse, start, end), Check::Failed(Problem::Silent));
        }
        assert_eq!(s.check(mouse, end, end), Check::Ready);
        for key in [0x51, 57, 0xd2, 0] {
            s.snapshot(&sample(key), end)?;
        }
        assert_eq!(
            s.check(mouse, end, end + CHECK_TIME),
            Check::Failed(Problem::OtherButton)
        );
        s.failure = Some(Problem::Lost);
        assert_eq!(s.check(mouse, start, end), Check::Failed(Problem::Lost));
        Ok(())
    }

    #[test]
    fn require_a_fresh_native_press_and_release_not_profile_or_ai_events() -> Result<()> {
        let mut s = SignalState::default();
        let t = Instant::now();
        s.snapshot(&sample(KEY), t)?;
        s.ready();
        let m = mouse(0xe7);
        assert_eq!(s.check(m, t, t), Check::ReleaseFirst);
        for key in [KEY, 0, 0x50, 0, 0xd2, 0, 57, 0] {
            s.snapshot(&sample(key), t)?;
            assert!(!s.check(m, t, t).finished());
            assert_eq!(s.status(t), Status::Waiting);
        }
        let mut both = sample(0xd2);
        both[1] = KEY;
        s.snapshot(&both, t)?;
        assert_eq!(s.status(t), Status::Held);
        assert!(!s.check(m, t, t).finished());
        s.snapshot(&sample(KEY), t)?;
        s.snapshot(&sample(0), t)?;
        assert_eq!(s.check(m, t, t), Check::Verified(m.link()));
        let later = t + Duration::from_secs(1);
        assert_eq!(s.check(m, later, later), Check::Ready);
        assert!(s.snapshot(&[0; 21], t).is_err());
        assert!(s.snapshot(&[KEY; 15], t).is_err());
        Ok(())
    }

    #[test]
    fn lost_release_expires_and_repeated_snapshots_cannot_renew_it() -> Result<()> {
        let mut s = SignalState::default();
        let t = Instant::now();
        s.ready();
        let m = mouse(0xe7);
        assert_eq!(s.check(m, t, t), Check::Ready);
        s.snapshot(&sample(KEY), t)?;
        s.snapshot(&sample(KEY), t + MAX_HOLD)?;
        assert_eq!(s.status(t + MAX_HOLD), Status::Expired);
        s.snapshot(&sample(0), t + MAX_HOLD)?;
        assert_eq!(
            s.check(m, t, t + MAX_HOLD),
            Check::Failed(Problem::NoRelease)
        );
        s.snapshot(&sample(KEY), t + MAX_HOLD)?;
        assert_eq!(s.status(t + MAX_HOLD), Status::Held);
        Ok(())
    }

    #[test]
    fn keypad_five_follows_the_mouse_and_releases_the_key_that_was_pressed() -> Result<()> {
        use super::super::{Assignment, Library, Player, selected_rules, tests::Log};
        use crate::bindings::{ActionKind, Binding};

        let receiver = crate::pairing::HYPERPOLLING;
        let slots = Inventory::read(&mut crate::simulation::receiver(
            receiver,
            [1, 1, 0, 0xe8, 0, 0, 0],
        ))?;
        let radio = Source::identify(Unit::new(receiver, b"receiver", 1), Some(&slots)).unwrap();
        for (pid, source) in [
            (0x022b, mouse(0xe8)),
            (0x0244, mouse(0xe8)),
            (0x022b, mouse(0xe7).with_direct_read(true)),
            (0x022b, radio.with_direct_read(true)),
        ] {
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
            let link = source.link();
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
            let input = |key: u8| -> Result<()> {
                let mut s = signal.lock().unwrap();
                let now = Instant::now();
                if source.direct {
                    let keys = MouseInput::request(|report| {
                        assert_eq!(report[0], 4);
                        report[1] = key;
                        Ok(16)
                    })?;
                    s.sample(&keys, now, now, true).unwrap();
                } else {
                    s.snapshot(&sample(key), now)?;
                }
                Ok(())
            };
            // Press first, then lift the mouse modifier before releasing Key 5.
            input(0)?;
            input(KEY)?;
            event(true)?;
            input(0)?;
            event(false)?;
            event(true)?;
            event(false)?;
            // Losing the mouse must neither strand 8 nor shift the next press.
            input(KEY)?;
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

        // Reconnecting the same mouse creates a new source. A stale
        // pre-session press must not carry over to either keypad.
        let fresh = Arc::<Mutex<SignalState>>::default();
        let hold = Hold {
            link,
            signal: Arc::downgrade(&fresh),
        };
        let resumed = cold.with_links(Default::default(), Some(hold));
        assert_ne!(active.mouse_hold, resumed.mouse_hold);
        fresh
            .lock()
            .unwrap()
            .snapshot(&sample(KEY), Instant::now() - Duration::from_secs(1))?;
        let next = ShiftLinks::new(&resumed);
        assert!(!next.shifted());
        fresh.lock().unwrap().snapshot(&sample(0), Instant::now())?;
        fresh
            .lock()
            .unwrap()
            .snapshot(&sample(KEY), Instant::now())?;
        assert!(next.shifted());
        assert!(!first.shifted() && !second.shifted() && !late.shifted());
        Ok(())
    }
}
