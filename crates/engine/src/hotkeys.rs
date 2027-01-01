//! Register only the user's explicit shortcuts with the desktop. A listener
//! receives shortcut IDs, never a stream of keystrokes or typed characters.
use crate::{
    bindings::{ActionKind, Binding, key_name},
    wake::Wake,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as platform;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux as platform;
#[cfg(any(target_os = "macos", test))]
mod carbon;
mod check;
mod timing;
pub use check::Tester;
pub use timing::{DevicePress, PressTime};
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "linux")]
pub mod wayland;
#[cfg(target_os = "macos")]
use macos as platform;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Chord {
    pub usage: u8,
    /// USB modifiers Ctrl, Shift, Alt, Super.
    pub mods: u8,
}
impl Chord {
    pub fn valid(self) -> bool {
        self.mods < 16
            && matches!(self.usage,4..=39|58..=68|104..=115)
            && (self.usage >= 58 || self.mods & 0b1101 != 0)
    }
    /// Hotkey modifiers are side-independent. A blocker or linked profile
    /// that intercepts either side can make the saved chord unreliable.
    pub fn physical_usages(self) -> impl Iterator<Item = u8> {
        std::iter::once(self.usage)
            .chain((0xe0u8..=0xe7).filter(move |key| self.mods & (1 << (key & 3)) != 0))
    }
    pub fn binding(self) -> Binding {
        Binding {
            kind: ActionKind::Shortcut,
            value: self.usage.into(),
            mods: self.mods,
            ..Default::default()
        }
    }
    pub fn label(self) -> String {
        let mut parts: Vec<_> = crate::bindings::MODS
            .iter()
            .take(4)
            .enumerate()
            .filter_map(|(i, &s)| (self.mods & (1 << i) != 0).then_some(s))
            .collect();
        parts.push(key_name(self.usage));
        parts.join(" + ")
    }
}

/// A registered shortcut can sit in the UI queue while another window
/// takes focus. Only compare the transient identity of the original window.
/// We don't read titles or log input.
#[derive(Clone, Copy)]
pub struct Press {
    pub key: Chord,
    pub at: PressTime,
    window: Option<u64>,
    #[cfg(target_os = "macos")]
    mouse_app: Option<i32>,
}

/// Only a fresh press can start an action. An expired stop request
/// carries no key or window that a caller could dispatch as a new action.
pub enum Dispatch {
    Press(Press),
    Stop,
}

impl Press {
    fn new(key: Chord, at: PressTime) -> Self {
        // Already expired in the native queue. A delayed stop doesn't
        // need another focus lookup and must not carry a usable target.
        if at.elapsed() >= TRIGGER_LIFETIME {
            return Self {
                key,
                at,
                window: None,
                #[cfg(target_os = "macos")]
                mouse_app: None,
            };
        }
        // Resolve the application and window in the same AX query. Never
        // retry a failed window lookup against a different application.
        #[cfg(target_os = "macos")]
        let focus = crate::foreground::macos::shortcut_focus();
        Self {
            key,
            at,
            #[cfg(not(target_os = "macos"))]
            window: crate::foreground::shortcut_window(),
            #[cfg(target_os = "macos")]
            window: focus.and_then(crate::foreground::macos::Focus::window),
            #[cfg(target_os = "macos")]
            mouse_app: focus.and_then(crate::foreground::macos::Focus::mouse_app),
        }
    }

    /// Check again after any blocking focus or permission lookup. Expiring
    /// while resolving one shortcut must not stop an unrelated action.
    pub fn dispatch(self, active: Option<(Chord, Instant)>) -> Option<Dispatch> {
        if self.at.elapsed() < TRIGGER_LIFETIME {
            // Keep registered modifiers even if released before dispatch.
            return Some(Dispatch::Press(self));
        }
        // X11 timestamps a whole drain together. FIFO order still makes
        // a second tap in that drain a stop, even across a stalled frame.
        active
            .filter(|&(key, start)| key == self.key && start <= self.at.instant())
            .map(|_| Dispatch::Stop)
    }

    /// A delayed desktop press cannot arm a recording or type into an
    /// unrelated foreground window. A slow foreground lookup also counts
    /// against the same lifetime as a delayed UI frame.
    pub fn target(&self) -> Option<crate::foreground::Target> {
        self.window?;
        let target = crate::foreground::target()?;
        self.matches_window(&target, PressTime::now())
            .then_some(target)
    }

    fn matches_window(&self, target: &crate::foreground::Target, now: PressTime) -> bool {
        self.window == Some(target.window) && self.fresh(now)
    }

    fn fresh(&self, now: PressTime) -> bool {
        now.instant() >= self.at.instant() && self.at.age_at(now) < TRIGGER_LIFETIME
    }

    /// Direct mouse output only. A press captured with a window cannot
    /// downgrade to an application target after the original window closes.
    #[cfg(target_os = "macos")]
    pub fn mouse_app(&self) -> Option<i32> {
        let pid = self.mouse_app?;
        (self.window.is_none()
            && crate::foreground::macos::windowless_pid() == Some(pid)
            && self.fresh(PressTime::now()))
        .then_some(pid)
    }
}

struct Events {
    wake: Wake,
    tx: mpsc::SyncSender<Press>,
    overflow: Arc<AtomicBool>,
}
impl Events {
    fn notify_at(&self, key: Chord, at: PressTime) {
        self.offer(Press::new(key, at));
    }
    fn offer(&self, press: Press) {
        if self.overflow.load(Ordering::Acquire) {
            return;
        }
        match self.tx.try_send(press) {
            Ok(()) => {}
            Err(mpsc::TrySendError::Full(_)) => self.overflow.store(true, Ordering::Release),
            Err(mpsc::TrySendError::Disconnected(_)) => return,
        }
        self.wake.now();
    }
}
type Errors = BTreeMap<Chord, String>;

#[cfg(any(windows, target_os = "linux"))]
#[derive(Clone, Copy)]
enum End {
    #[cfg(target_os = "linux")]
    Layout,
    Lost,
}

// A reviewed desktop mouse action needs all modifier combinations of exactly
// one extended function key. Other shortcuts always match their exact chord.
fn base_chord(key: Chord, mouse: &BTreeSet<Chord>) -> Chord {
    let plain = Chord { mods: 0, ..key };
    if mouse.contains(&plain) { plain } else { key }
}

fn registrations(keys: &BTreeSet<Chord>, mouse: &BTreeSet<Chord>, failed: &Errors) -> Vec<Chord> {
    keys.iter()
        .copied()
        .filter(|c| c.valid() && !failed.contains_key(c))
        .flat_map(|c| {
            let count = if mouse.contains(&c) { 16 } else { 1 };
            (0..count).map(move |m| Chord {
                mods: c.mods | m,
                ..c
            })
        })
        .collect()
}

/// Track the release of the exact shortcut that started a held action.
/// Wayland cannot query global key state. Even a second press of the
/// same function key has a different activation.
#[derive(Clone)]
pub enum HeldKey {
    Function(u8),
    #[cfg(target_os = "linux")]
    Activation(crate::hotkeys::wayland::Hold),
}
impl HeldKey {
    pub fn pressed(&self) -> anyhow::Result<bool> {
        match self {
            Self::Function(k) => crate::controls::pressed(*k),
            #[cfg(target_os = "linux")]
            Self::Activation(hold) => Ok(hold.pressed()),
        }
    }
}
impl From<u8> for HeldKey {
    fn from(key: u8) -> Self {
        Self::Function(key)
    }
}

/// A held shortcut cannot outlive a registration, queue reset or dialog
/// that suspends shortcut handling, even if the same key is registered again.
pub(crate) struct DeviceHold {
    epoch: std::sync::Weak<()>,
    key: HeldKey,
}
impl DeviceHold {
    pub(crate) fn pressed(&self) -> bool {
        self.epoch.upgrade().is_some() && self.key.pressed().unwrap_or(false)
    }
}

#[derive(Default)]
pub struct Registry {
    hold_epoch: Arc<()>,
    #[cfg(target_os = "linux")]
    portal: Option<wayland::Listener>,
    #[cfg(target_os = "linux")]
    source: Option<crate::catalog::units::Unit>,
    owner: Option<platform::Owner>,
    requested: BTreeSet<Chord>,
    mouse: BTreeSet<Chord>,
    input: Option<mpsc::Receiver<Press>>,
    overflow: Arc<AtomicBool>,
    discarded_through: Option<Instant>,
    pub errors: Errors,
}
const PRESS_CAPACITY: usize = 16;
pub const TRIGGER_LIFETIME: Duration = Duration::from_millis(250);
pub(crate) const ACCESS_ENDED: &str =
    "Desktop shortcut access ended. Enable the shortcut again to reconnect.";
impl Registry {
    fn channel(&mut self, wake: &Wake) -> (Events, mpsc::Receiver<Press>) {
        let (tx, rx) = mpsc::sync_channel(PRESS_CAPACITY);
        // A late callback from a retired owner cannot interrupt a new one.
        self.overflow = Arc::default();
        (
            Events {
                wake: wake.clone(),
                tx,
                overflow: self.overflow.clone(),
            },
            rx,
        )
    }

    pub(crate) fn device_hold(&self, chord: Chord, at: PressTime) -> Option<DeviceHold> {
        if chord.mods != 0
            || !chord.valid()
            || !self.registered(chord)
            || self.overflowed()
            || self.discarded_through.is_some_and(|t| at.instant() <= t)
            || at.elapsed() >= TRIGGER_LIFETIME
        {
            return None;
        }
        let key = HeldKey::Function(chord.usage);
        #[cfg(target_os = "linux")]
        let key = if wayland::session() {
            if !self.approved(chord, wayland::Kind::Device) {
                return None;
            }
            HeldKey::Activation(self.portal_hold(chord, at.instant())?)
        } else {
            key
        };
        Some(DeviceHold {
            epoch: Arc::downgrade(&self.hold_epoch),
            key,
        })
    }

    fn cancel_holds(&mut self) {
        if Arc::weak_count(&self.hold_epoch) != 0 {
            self.hold_epoch = Arc::default();
        }
    }

    fn retire_input(&mut self) {
        self.cancel_holds();
        // A listener rebuild drops its queue, possibly including a stop
        // press. A toggle from that listener must end even if the new
        // listener immediately registers the same key.
        if self.input.take().is_some() {
            self.discarded_through = Some(Instant::now());
        }
    }

    #[cfg(target_os = "linux")]
    pub fn set_wayland_source(&mut self, source: Option<crate::catalog::units::Unit>) {
        if self.source != source {
            self.portal = None;
            self.retire_input();
            self.requested.clear();
            self.errors.clear();
            self.source = source;
        }
    }
    #[cfg(target_os = "linux")]
    pub fn wayland_source(&self) -> Option<crate::catalog::units::Unit> {
        self.source
    }
    #[cfg(target_os = "linux")]
    pub fn prepare_portal(&mut self, wake: &Wake, routes: BTreeSet<(Chord, wayland::Kind)>) {
        let keys = routes
            .into_iter()
            .filter(|(key, kind)| kind.accepts(*key))
            .collect::<BTreeMap<_, _>>();
        if self.portal.as_ref().is_some_and(|p| p.keys == keys) {
            return;
        }
        self.portal = None;
        self.retire_input();
        if !keys.is_empty() {
            let (events, rx) = self.channel(wake);
            self.portal = Some(wayland::Listener::start(keys, events, self.source));
            self.input = Some(rx);
        }
    }
    #[cfg(target_os = "linux")]
    pub fn portal_hold(&self, chord: Chord, at: Instant) -> Option<wayland::Hold> {
        self.portal.as_ref()?.hold(chord, at)
    }
    #[cfg(target_os = "linux")]
    pub fn portal(&self, chord: Chord) -> Option<wayland::Access> {
        self.portal.as_ref()?.access(chord)
    }
    #[cfg(target_os = "linux")]
    pub fn unavailable_wayland_keys(&self) -> Option<&BTreeSet<u8>> {
        self.portal.as_ref()?.unavailable()
    }
    #[cfg(target_os = "linux")]
    pub fn approved(&self, chord: Chord, kind: wayland::Kind) -> bool {
        self.portal.as_ref().is_some_and(|listener| {
            listener.keys.get(&chord) == Some(&kind)
                && listener.error(chord).is_none()
                && (!kind.playback() || listener.access(chord).is_some())
        })
    }
    pub fn set(&mut self, wake: &Wake, keys: BTreeSet<Chord>) {
        self.set_with_mouse(wake, keys, BTreeSet::new());
    }
    pub fn set_with_mouse(
        &mut self,
        wake: &Wake,
        keys: BTreeSet<Chord>,
        mut mouse: BTreeSet<Chord>,
    ) {
        mouse.retain(|c| c.mods == 0 && (104..=115).contains(&c.usage) && keys.contains(c));
        #[cfg(target_os = "linux")]
        if wayland::session() {
            self.errors = keys
                .iter()
                .filter_map(|&c| {
                    if let Some(p) = &self.portal
                        && p.keys.contains_key(&c)
                    {
                        return p.error(c).map(|e| (c, e));
                    }
                    Some((c, wayland::REQUIREMENTS.to_owned()))
                })
                .collect();
            self.requested = keys;
            return;
        }
        if self.requested == keys && self.mouse == mouse {
            #[cfg(any(windows, target_os = "linux"))]
            if self.keep_listener() {
                return;
            }
            #[cfg(target_os = "macos")]
            return;
        }
        self.owner = None;
        self.retire_input();
        self.errors.clear();
        self.requested = keys;
        self.mouse = mouse;
        loop {
            let keys = registrations(&self.requested, &self.mouse, &self.errors);
            if keys.is_empty() {
                return;
            }
            let (events, rx) = self.channel(wake);
            let (owner, errors) = match platform::Owner::new(keys, events) {
                Ok(r) => r,
                Err(e) => {
                    self.errors = self.requested.iter().map(|k| (*k, e.to_string())).collect();
                    return;
                }
            };
            // Never swallow the remaining combinations when one is taken.
            // Drop the partially registered group before restoring other keys.
            let mut retry = false;
            for (key, error) in errors {
                let base = base_chord(key, &self.mouse);
                if self.mouse.contains(&base) {
                    retry = true;
                    self.errors
                        .entry(base)
                        .or_insert_with(|| format!("{} · {error}", key.label()));
                } else {
                    self.errors.insert(key, error);
                }
            }
            if !retry {
                self.owner = Some(owner);
                self.input = Some(rx);
                return;
            }
        }
    }
    #[cfg(any(windows, target_os = "linux"))]
    fn keep_listener(&mut self) -> bool {
        match self.owner.as_ref().and_then(platform::Owner::ended) {
            None => true,
            // Rebuild the exact passive grabs after a lock mapping change.
            #[cfg(target_os = "linux")]
            Some(End::Layout) => false,
            Some(End::Lost) => {
                // Fail closed, discard queued presses and wait for explicit
                // re-enablement instead of retrying a dead connection each frame.
                self.owner = None;
                self.retire_input();
                for &key in &self.requested {
                    self.errors
                        .entry(key)
                        .or_insert_with(|| ACCESS_ENDED.into());
                }
                true
            }
        }
    }
    pub fn poll(&mut self) -> Option<Chord> {
        self.poll_press().map(|press| press.key)
    }
    pub fn overflowed(&self) -> bool {
        self.overflow.load(Ordering::Acquire)
    }
    /// Free the queue without resetting registrations or portal approvals.
    /// A listener may still be resolving a press's original window.
    pub fn discard_pending(&mut self) {
        self.cancel_holds();
        if let Some(input) = &self.input {
            for _ in input.try_iter().take(PRESS_CAPACITY) {}
        }
        self.discarded_through = Some(Instant::now());
        self.overflow.store(false, Ordering::Release);
    }
    pub fn registered(&self, key: Chord) -> bool {
        #[cfg(any(windows, target_os = "linux"))]
        if self
            .owner
            .as_ref()
            .and_then(platform::Owner::ended)
            .is_some()
        {
            return false;
        }
        self.requested.contains(&key) && !self.errors.contains_key(&key)
    }
    pub fn poll_press(&mut self) -> Option<Press> {
        match self.poll_or_stop(None)? {
            Dispatch::Press(press) => Some(press),
            Dispatch::Stop => None,
        }
    }
    /// Only the matching key after an active recording or toggle started
    /// can stop it when the UI processes that press past its deadline.
    pub fn poll_or_stop(&mut self, active: Option<(Chord, Instant)>) -> Option<Dispatch> {
        // A full queue can lose the matching stop press. Discard the
        // whole burst before allowing any new action, even if idle.
        if self.overflowed() {
            self.discard_pending();
            return Some(Dispatch::Stop);
        }
        if let (Some((_, start)), Some(cutoff)) = (active, self.discarded_through)
            && start <= cutoff
        {
            return Some(Dispatch::Stop);
        }
        // Key-repeat suppression belongs to the desktop listener, where
        // releases and repeats can be distinguished. Never replay a backlog
        // into a new foreground application after a suspended UI.
        #[cfg(any(windows, target_os = "linux"))]
        if self
            .owner
            .as_ref()
            .and_then(platform::Owner::ended)
            .is_some()
        {
            return None;
        }
        let rx = self.input.as_ref()?;
        while let Ok(press) = rx.try_recv() {
            if self
                .discarded_through
                .is_some_and(|t| press.at.instant() <= t)
            {
                continue;
            }
            if let Some(event) = press.dispatch(active) {
                return Some(event);
            }
        }
        None
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    fn press(key: Chord, at: Instant) -> Press {
        Press {
            key,
            at: at.into(),
            window: Some(125),
            #[cfg(target_os = "macos")]
            mouse_app: None,
        }
    }

    #[test]
    fn a_desktop_macro_cannot_follow_a_hotkey_into_another_window() {
        let mut p = press(
            Chord {
                usage: 104,
                mods: 0,
            },
            Instant::now(),
        );
        let mut target = crate::foreground::Target {
            window: 125,
            app: "editor.exe".into(),
        };
        assert!(p.matches_window(&target, p.at));
        assert!(p.matches_window(
            &target,
            (p.at.instant() + Duration::from_millis(249)).into()
        ));
        assert!(!p.matches_window(&target, (p.at.instant() + TRIGGER_LIFETIME).into()));
        // Even another window of the same process must not receive output.
        target.window = 126;
        assert!(!p.matches_window(&target, p.at));
        p.window = None;
        assert!(!p.matches_window(&target, p.at));
    }
    #[test]
    fn modifier_variants_only_cover_the_reserved_mouse_key() {
        let base = Chord {
            usage: 104,
            mods: 0,
        };
        let other = Chord {
            usage: 105,
            mods: 3,
        };
        let keys = BTreeSet::from([base, other]);
        let mouse = BTreeSet::from([base]);
        let expanded = registrations(&keys, &mouse, &Errors::new());
        assert_eq!(expanded.len(), 17);
        assert_eq!(base_chord(other, &mouse), other);
        for mods in 0..16 {
            let key = Chord { mods, ..base };
            assert!(expanded.contains(&key));
            assert_eq!(base_chord(key, &mouse), base);
            assert_eq!(base_chord(key, &BTreeSet::new()), key);
        }
        let failed = Errors::from([(base, "Shift + F13 is already in use".into())]);
        assert_eq!(registrations(&keys, &mouse, &failed), [other]);
        let (tx, rx) = mpsc::sync_channel(1);
        let mut registry = Registry {
            input: Some(rx),
            mouse,
            ..Default::default()
        };
        let held = Chord { mods: 3, ..base };
        tx.send(press(held, Instant::now())).unwrap();
        assert_eq!(registry.poll(), Some(held));
    }
    #[test]
    fn a_held_layer_expires_even_if_the_same_shortcut_is_reused() {
        let mut registry = Registry::default();
        let key = Chord {
            usage: 104,
            mods: 0,
        };
        let at = Instant::now();
        assert!(registry.device_hold(key, at.into()).is_none());
        registry.requested.insert(key);
        let first = Arc::downgrade(&registry.hold_epoch);
        registry.discard_pending();
        assert!(first.upgrade().is_none());
        assert!(registry.device_hold(key, at.into()).is_none());
        let second = Arc::downgrade(&registry.hold_epoch);
        registry.retire_input();
        assert!(second.upgrade().is_none());
        assert!(
            registry
                .device_hold(key, (at - TRIGGER_LIFETIME).into())
                .is_none()
        );
    }

    #[test]
    fn discarding_backlog_rejects_late_notifications_but_keeps_the_registration() {
        let key = Chord {
            usage: 104,
            mods: 0,
        };
        let (tx, rx) = mpsc::sync_channel(PRESS_CAPACITY);
        let mut registry = Registry {
            requested: BTreeSet::from([key]),
            input: Some(rx),
            ..Default::default()
        };
        let early = Instant::now();
        for _ in 0..PRESS_CAPACITY {
            tx.try_send(press(key, early)).unwrap();
        }
        registry.discard_pending();
        assert!(registry.registered(key));
        // A notification can reach the UI after cancellation even though
        // the desktop recorded the physical press before the error.
        let cutoff = registry.discarded_through.unwrap();
        for at in [early, cutoff, cutoff + Duration::from_millis(1)] {
            tx.try_send(press(key, at)).unwrap();
        }
        assert_eq!(
            registry.poll_press().unwrap().at.instant(),
            cutoff + Duration::from_millis(1)
        );
        assert_eq!(registry.poll(), None);
    }
    #[test]
    fn a_full_queue_cannot_hide_a_toggle_stop_or_replay_a_missed_start() {
        let key = Chord {
            usage: 104,
            mods: 0,
        };
        let other = Chord {
            usage: 105,
            mods: 0,
        };
        let mut registry = Registry {
            requested: BTreeSet::from([key, other]),
            ..Default::default()
        };
        let (events, rx) = registry.channel(&Wake::default());
        registry.input = Some(rx);
        let toggle = Some((key, Instant::now() - Duration::from_secs(1)));
        for active in [toggle, None] {
            for _ in 0..PRESS_CAPACITY {
                events.offer(press(other, Instant::now()));
            }
            events.offer(press(key, Instant::now()));
            assert!(registry.overflowed());
            assert!(matches!(
                registry.poll_or_stop(active),
                Some(Dispatch::Stop)
            ));
            assert!(!registry.overflowed());
            assert!(registry.poll_press().is_none());
            // Only a new deliberate press may start another action.
            let cutoff = registry.discarded_through.unwrap();
            events.offer(press(key, cutoff));
            assert!(registry.poll_press().is_none());
            events.offer(press(key, cutoff + Duration::from_millis(1)));
            assert_eq!(registry.poll(), Some(key));
        }
    }

    #[test]
    fn native_queue_delays_keep_only_the_stop_for_an_existing_action() {
        let key = Chord {
            usage: 104,
            mods: 0,
        };
        let submitted = Instant::now() - Duration::from_secs(1);
        let late = Press::new(key, submitted.into());
        assert!(late.window.is_none());
        let (tx, rx) = mpsc::sync_channel(2);
        let mut registry = Registry {
            input: Some(rx),
            ..Default::default()
        };
        tx.send(late).unwrap();
        assert!(registry.poll_or_stop(None).is_none());
        tx.send(late).unwrap();
        assert!(matches!(
            registry.poll_or_stop(Some((key, submitted - Duration::from_secs(1)))),
            Some(Dispatch::Stop)
        ));
    }

    #[test]
    fn an_expired_press_may_only_stop_its_own_earlier_toggle() {
        let (tx, rx) = mpsc::sync_channel(8);
        let key = Chord {
            usage: 104,
            mods: 0,
        };
        let other = Chord { mods: 1, ..key };
        let start = Instant::now() - Duration::from_secs(2);
        let stale = start + Duration::from_millis(500);
        let mut registry = Registry {
            requested: BTreeSet::from([key, other]),
            input: Some(rx),
            ..Default::default()
        };
        let toggle = Some((key, start));
        for (key, at) in [(key, start - Duration::from_millis(1)), (other, stale)] {
            tx.send(press(key, at)).unwrap();
            assert!(registry.poll_or_stop(toggle).is_none());
        }
        tx.send(press(key, start)).unwrap();
        assert!(matches!(
            registry.poll_or_stop(toggle),
            Some(Dispatch::Stop)
        ));
        tx.send(press(key, stale)).unwrap();
        tx.send(press(other, Instant::now())).unwrap();
        assert!(matches!(
            registry.poll_or_stop(toggle),
            Some(Dispatch::Stop)
        ));
        assert_eq!(registry.poll(), Some(other));
        tx.send(press(key, stale)).unwrap();
        assert!(registry.poll_press().is_none());
        registry.retire_input();
        assert!(registry.registered(key));
        assert!(matches!(
            registry.poll_or_stop(toggle),
            Some(Dispatch::Stop)
        ));
        assert!(registry.poll_press().is_none());
    }

    #[test]
    fn late_focus_resolution_cannot_start_an_action_or_stop_another_shortcut() {
        let key = Chord {
            usage: 104,
            mods: 0,
        };
        let other = Chord { mods: 1, ..key };
        let at = Instant::now() - TRIGGER_LIFETIME;
        let late = press(key, at);
        assert!(late.dispatch(None).is_none());
        assert!(late.dispatch(Some((other, at))).is_none());
        assert!(
            late.dispatch(Some((key, at + Duration::from_millis(1))))
                .is_none()
        );
        assert!(matches!(
            late.dispatch(Some((key, at))),
            Some(Dispatch::Stop)
        ));
        assert!(
            matches!(press(other, Instant::now()).dispatch(Some((key, at))), Some(Dispatch::Press(p)) if p.key == other)
        );
    }

    #[test]
    fn separate_taps_survive_but_old_notifications_expire() {
        let (tx, rx) = mpsc::sync_channel(4);
        let mut registry = Registry {
            input: Some(rx),
            ..Default::default()
        };
        let key = Chord { usage: 62, mods: 0 };
        assert!(!registry.registered(key));
        registry.requested.insert(key);
        assert!(registry.registered(key));
        registry.errors.insert(key, "No longer approved".into());
        assert!(!registry.registered(key));
        registry.errors.clear();
        for t in [
            Instant::now() - Duration::from_secs(1),
            Instant::now(),
            Instant::now(),
        ] {
            tx.send(press(key, t)).unwrap();
        }
        assert_eq!(registry.poll(), Some(key));
        assert_eq!(registry.poll(), Some(key));
        assert_eq!(registry.poll(), None);
    }
    #[test]
    fn printable_keys_need_a_modifier_and_debugger_key_is_reserved() {
        for (usage, mods, allowed) in [
            (4, 0, false),
            (4, 2, false),
            (30, 4, true),
            (69, 1, false),
            (104, 0, true),
            (104, 16, false),
        ] {
            assert_eq!(Chord { usage, mods }.valid(), allowed);
        }
        let key = Chord {
            usage: 104,
            mods: 3,
        };
        assert_eq!(key.label(), "Ctrl + Shift + F13");
        assert_eq!(&key.binding().encode().unwrap()[..4], &[2, 2, 3, 104]);
    }
}
