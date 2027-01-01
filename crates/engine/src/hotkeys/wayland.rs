//! Device shortcuts need only the GlobalShortcuts portal. A separately
//! approved RemoteDesktop session is used for playback. Clipboard text
//! and absolute pointer movement require their own capabilities.
//! An opted-in USB session has its own triggers and delivery lifetime.
//! A failed or revoked portal grant never switches to it.
use super::*;
mod clipboard;
mod device;
mod keymap;
mod native;
mod pointer;
mod sensor;
mod status;
use crate::wayland::portal as xdg;
use anyhow::{Context as _, Result, bail, ensure};
use futures_lite::{StreamExt, future};
use keymap::Keymap;
pub use sensor::Sensor;
pub use status::{DesktopCheck, InputEvent, InputKind, MappingCheck, NodeAccess};
use std::sync::{
    Arc, Mutex, OnceLock,
    atomic::{AtomicBool, Ordering},
};
pub use xdg::APP_ID;
use zbus::{
    Connection, MatchRule, Message, MessageStream, OwnedObjectPath, OwnedVariant, Variant,
    message::Type,
};

const SERVICE: &str = "org.freedesktop.portal.Desktop";
const DBUS: &str = "org.freedesktop.DBus";
pub const NOTICE: &str = "Approve shortcuts on Wayland. Playback needs input access and may follow focus between windows. Text needs the clipboard. Choose a monitor for pointer positions.";
pub const PENDING: &str = "Waiting for Wayland shortcut approval.";
pub(crate) const REQUIREMENTS: &str =
    "Choose a supported Wayland shortcut. Playback requires a function key without modifiers.";
const ROOT: &str = "/org/freedesktop/portal/desktop";
const GLOBAL: &str = "org.freedesktop.portal.GlobalShortcuts";
const REMOTE: &str = "org.freedesktop.portal.RemoteDesktop";
const SESSION: &str = "org.freedesktop.portal.Session";
const REQUEST: &str = "org.freedesktop.portal.Request";
type Options<'a> = std::collections::HashMap<&'a str, Variant<'a>>;
type Fields = std::collections::HashMap<String, OwnedVariant>;
type Path = OwnedObjectPath;

mod routes;
use crate::catalog::units::Unit;
pub use device::{FUNCTION_ONLY, trigger as usb_trigger};
pub use routes::Kind;
type Routes = BTreeMap<Chord, Kind>;

pub fn session() -> bool {
    crate::foreground::LINUX_SESSION.wayland
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn request_only_the_inputs_needed_by_bound_actions() {
        let requested = |keys: &Routes, bound: &BTreeSet<_>| Needs::routes(keys, bound).input;
        let media = Chord { usage: 58, mods: 0 };
        let mouse = Chord {
            usage: 104,
            mods: 0,
        };
        let text = Chord {
            usage: 105,
            mods: 0,
        };
        let profile = Chord {
            usage: 106,
            mods: 0,
        };
        let keys = Routes::from([
            (media, Kind::Media),
            (mouse, Kind::Mouse),
            (text, Kind::Text),
            (profile, Kind::Profile),
        ]);
        assert_eq!(requested(&keys, &BTreeSet::from([profile])), 0);
        assert_eq!(requested(&keys, &BTreeSet::from([profile, media, text])), 1);
        assert_eq!(requested(&keys, &BTreeSet::from([profile, mouse])), 2);
        assert_eq!(requested(&keys, &BTreeSet::from([text, mouse])), 3);
        assert_eq!(
            Kind::Timeline {
                text: false,
                pointer: true
            }
            .input(),
            3
        );
    }

    #[test]
    fn partial_input_approval_does_not_start_an_incompatible_timeline() {
        use crate::bindings::Step;
        use crate::catalog::levels::MicAction;
        let key = Chord {
            usage: 104,
            mods: 0,
        };
        let audio = [Step::Audio(MicAction::Toggle)];
        let keys = [Step::Down(4), Step::Up(4)];
        let pointer = [Step::HorizontalWheel(true)];
        let mixed = [Step::Down(4), Step::Wheel(true), Step::Up(4)];
        let kinds = [
            Kind::timeline(&audio),
            Kind::timeline(&keys),
            Kind::timeline(&pointer),
            Kind::timeline(&mixed),
            Kind::Scroll,
        ];
        assert_eq!(kinds.map(Kind::input), [0, 1, 2, 3, 2]);
        assert_eq!(
            kinds
                .map(|k| k.id(key))
                .into_iter()
                .collect::<BTreeSet<_>>()
                .len(),
            kinds.len()
        );
        let state = Arc::new(State::default());
        let mut access = Access::commands(&state);
        access.check_timeline(&audio).unwrap();
        assert!(access.check_timeline(&keys).is_err());
        access.input = routes::KEYBOARD;
        assert_eq!(access.unavailable(Kind::Scroll), Some(POINTER_REQUIRED));
        access.check_timeline(&keys).unwrap();
        assert!(access.check_timeline(&mixed).is_err());
        assert!(access.check_timeline(&[Step::Text("Ω".into())]).is_err());
        access.input = routes::POINTER;
        access.check_timeline(&pointer).unwrap();
        assert!(access.check_timeline(&[Step::Cursor(1, 1)]).is_err());
        access.input = routes::POINTER | routes::KEYBOARD;
        access.check_timeline(&mixed).unwrap();
        assert!(access.restrict(kinds[1]).check_timeline(&pointer).is_err());
        assert!(access.restrict(kinds[2]).check_timeline(&keys).is_err());
    }
    #[test]
    fn linked_keypad_tracks_the_approved_activation_and_session_only() {
        use crate::hotkeys::{DeviceHold, HeldKey, Registry};
        let state = Arc::new(State::default());
        let mut registry = Registry::default();
        let chord = Chord {
            usage: 104,
            mods: 0,
        };
        let first = Instant::now();
        let second = first + std::time::Duration::from_millis(1);
        let key = |at| {
            HeldKey::Activation(Hold {
                state: Arc::downgrade(&state),
                chord,
                at,
            })
        };
        assert!(state.update(chord, true, first));
        let hold = DeviceHold {
            epoch: Arc::downgrade(&registry.hold_epoch),
            key: key(first),
        };
        assert!(hold.pressed());
        assert!(!state.update(chord, false, first));
        assert!(state.update(chord, true, second));
        assert!(!hold.pressed());
        let next = DeviceHold {
            epoch: Arc::downgrade(&registry.hold_epoch),
            key: key(second),
        };
        assert!(next.pressed());
        registry.discard_pending();
        assert!(!next.pressed());
        assert!(key(second).pressed().unwrap());
        state.closed.store(true, Ordering::SeqCst);
        assert!(!key(second).pressed().unwrap());
    }

    #[test]
    fn activation_is_edge_triggered_and_release_is_independent() {
        let state = State::default();
        let update = |key, down| state.update(key, down, Instant::now());
        for usage in (58..=68).chain(104..=115) {
            let key = Chord { usage, mods: 0 };
            assert!(update(key, true));
            assert!(!update(key, true));
            assert!(update(Chord { mods: 1, ..key }, true));
        }
        assert_eq!(state.held.lock().unwrap().len(), 46);
        let key = Chord {
            usage: 104,
            mods: 0,
        };
        assert!(!update(key, false));
        assert_eq!(state.held.lock().unwrap().len(), 45);
        assert!(update(key, true));
    }

    #[test]
    fn queued_dpi_presses_require_fresh_global_access_but_not_playback_or_key_down() {
        use crate::catalog::sensitivity::Trigger;
        let state = Arc::new(State::default());
        let lease = Arc::new(());
        let press = |at: PressTime| {
            let hold = Hold {
                state: Arc::downgrade(&state),
                chord: Chord {
                    usage: 104,
                    mods: 0,
                },
                at: at.instant(),
            };
            Trigger::Portal(hold, Arc::downgrade(&lease), DevicePress::Key(at))
        };
        let at = PressTime::now();
        let fresh = press(at);
        state.playback_ended.store(true, Ordering::SeqCst);
        assert!(fresh.can_start());
        assert!(!press(at.before_suspend(Duration::from_secs(1))).can_start());
        state.closed.store(true, Ordering::SeqCst);
        assert!(!fresh.can_start());
    }

    #[test]
    fn release_and_repress_between_two_worker_polls_ends_the_original_hold() {
        let state = State::default();
        let key = Chord {
            usage: 104,
            mods: 0,
        };
        let first = Instant::now();
        let next = first + Duration::from_millis(1);
        assert!(state.update(key, true, first));
        assert!(!state.update(key, true, next));
        assert!(state.pressed(key, Some((key, first))));
        assert!(!state.pressed(key, None));
        assert!(!state.update(key, false, next));
        assert!(state.update(key, true, next));
        assert!(!state.pressed(key, Some((key, first))));
        assert!(state.pressed(key, Some((key, next))));
        state.closed.store(true, Ordering::SeqCst);
        assert!(!state.pressed(key, Some((key, next))));
    }
    #[test]
    fn require_the_approved_function_key_and_the_requested_id() {
        let keys = BTreeMap::from([(
            Chord {
                usage: 104,
                mods: 0,
            },
            Kind::Macro,
        )]);
        for (id, description, accepted) in [
            ("F13", "F13", true),
            ("F14", "F13", false),
            ("F13", "Ctrl+F13", false),
            ("F13", "", false),
        ] {
            let values = Fields::from([(
                "trigger_description".into(),
                Variant::from(description).try_to_owned().unwrap(),
            )]);
            assert_eq!(
                matching(&Keymap::default(), &keys, vec![(id.into(), values)]).len() == 1,
                accepted
            );
        }
        assert!(matching(&Keymap::default(), &keys, vec![]).is_empty());
        assert!(matches_trigger("XF86Tools", "Tools"));
        assert!(matches_trigger("XF86Launch5", "Launch (5)"));
        assert!(!matches_trigger("XF86Tools", "Ctrl+Tools"));
    }

    #[test]
    fn duplicate_or_conflicting_portal_entries_cannot_grant_a_trigger() {
        let chord = Chord {
            usage: 104,
            mods: 0,
        };
        let keys = Routes::from([(chord, Kind::Macro)]);
        let entry = |id: &str, value: &'static str| {
            let fields = Fields::from([(
                "trigger_description".into(),
                Variant::from(value).try_to_owned().unwrap(),
            )]);
            (id.to_owned(), fields)
        };
        for other in [
            entry("F13", "F13"),
            entry("F13", "F14"),
            entry("other", "f13"),
        ] {
            let list = vec![entry("F13", "F13"), other];
            assert!(matching(&Keymap::default(), &keys, list).is_empty());
        }
        let unique = vec![entry("F13", "F13"), entry("other", "Ctrl+F13")];
        assert_eq!(
            matching(&Keymap::default(), &keys, unique),
            BTreeSet::from([chord])
        );
    }

    #[test]
    fn ending_remote_control_keeps_profile_and_lighting_grants_only() {
        let profile = Chord { usage: 58, mods: 1 };
        let lighting = Chord { usage: 59, mods: 2 };
        let trigger = Chord {
            usage: 104,
            mods: 0,
        };
        let keys = Routes::from([
            (profile, Kind::Profile),
            (lighting, Kind::Lighting),
            (trigger, Kind::Macro),
        ]);
        let mut enabled = keys
            .iter()
            .map(|(&key, kind)| (kind.id(key), key))
            .collect();
        let state = Arc::new(State::default());
        let (cancel, _stop) = tokio::sync::oneshot::channel();
        *state.status.lock().unwrap() = Some(Ok(Grant {
            bound: keys.keys().copied().collect(),
            playback: Ok(None),
        }));
        let listener = Listener {
            source: None,
            keys,
            state: state.clone(),
            _cancel: cancel,
        };
        let first = Instant::now();
        for key in [profile, lighting, trigger] {
            assert!(state.update(key, true, first));
        }
        assert!(state.pressed(trigger, Some((trigger, first))));
        state.end_playback(&listener.keys, &mut enabled);
        assert!(!state.playable());
        assert!(!state.pressed(trigger, Some((trigger, first))));
        assert!(listener.error(trigger).is_some());
        assert!(!enabled.values().any(|&k| k == trigger));
        for key in [profile, lighting] {
            assert!(enabled.values().any(|&k| k == key));
            assert!(listener.error(key).is_none());
            assert!(!state.update(key, true, Instant::now()));
        }
        state.closed.store(true, Ordering::SeqCst);
        assert!(listener.error(profile).is_some());
    }

    #[test]
    fn media_shortcuts_cannot_inherit_macro_or_lighting_grants() {
        let f1 = Chord { usage: 58, mods: 0 };
        assert!(Kind::Media.accepts(f1));
        assert!(Kind::Media.remote());
        assert!(!Kind::Media.accepts(Chord { usage: 58, mods: 1 }));
        assert!(!Kind::Media.accepts(Chord {
            usage: 104,
            mods: 0
        }));
        assert!(Kind::Productivity.accepts(f1));
        assert!(Kind::Productivity.remote());
        assert!(!Kind::Productivity.accepts(Chord { usage: 68, mods: 0 }));
        assert!(!Kind::Productivity.accepts(Chord { usage: 58, mods: 1 }));
        for other in [
            Kind::Macro,
            Kind::Profile,
            Kind::Lighting,
            Kind::Productivity,
        ] {
            assert_ne!(Kind::Media.id(f1), other.id(f1));
        }
    }
    #[test]
    fn modified_shortcuts_match_exactly_across_desktop_formats() {
        let map = Keymap::default();
        let f10 = Chord { usage: 67, mods: 3 };
        let key = trigger(&map, f10).unwrap();
        assert_eq!(key, "CTRL+SHIFT+F10");
        assert!(Kind::Profile.accepts(f10) && Kind::Lighting.accepts(f10));
        assert!(!Kind::Macro.accepts(f10));
        for accepted in [
            "Ctrl+Shift+F10",
            "Shift + Control + F10",
            "<Control><Shift>F10",
        ] {
            assert!(matches_trigger(&key, accepted));
        }
        for rejected in [
            "F10",
            "Ctrl+F10",
            "Ctrl+Shift+Alt+F10",
            "Ctrl+Shift+F11",
            "Ctrl+Ctrl+Shift+F10",
            "Ctrl+Shift+Caps+F10",
        ] {
            assert!(!matches_trigger(&key, rejected));
        }
        let letter = trigger(&map, Chord { usage: 4, mods: 12 }).unwrap();
        assert_eq!(letter, "ALT+LOGO+a");
        assert!(matches_trigger(&letter, "Super+Alt+A"));
    }

    #[test]
    fn approving_a_device_shortcut_never_grants_macro_playback() {
        let profile = Chord { usage: 67, mods: 3 };
        let lighting = Chord {
            usage: 104,
            mods: 0,
        };
        let macro_key = Chord {
            usage: 105,
            mods: 0,
        };
        let keys = Routes::from([
            (profile, Kind::Profile),
            (lighting, Kind::Lighting),
            (macro_key, Kind::Macro),
        ]);
        let map = Keymap::default();
        let entry = |kind: Kind, key| {
            (
                kind.id(key),
                Fields::from([(
                    "trigger_description".into(),
                    Variant::from(trigger(&map, key).unwrap())
                        .try_to_owned()
                        .unwrap(),
                )]),
            )
        };
        let bound = matching(
            &map,
            &keys,
            vec![
                entry(Kind::Profile, profile),
                entry(Kind::Lighting, lighting),
                entry(Kind::Lighting, macro_key),
            ],
        );
        assert_eq!(bound, BTreeSet::from([profile, lighting]));
        assert_eq!(Needs::routes(&keys, &bound).input, 0);
        assert_ne!(Needs::routes(&keys, &BTreeSet::from([macro_key])).input, 0);

        let state = Arc::new(State::default());
        let (cancel, _stop) = tokio::sync::oneshot::channel();
        let registry = Registry {
            portal: Some(Listener {
                source: None,
                keys,
                state: state.clone(),
                _cancel: cancel,
            }),
            ..Default::default()
        };
        assert!(!registry.approved(profile, Kind::Profile));
        *state.status.lock().unwrap() = Some(Ok(Grant {
            bound: BTreeSet::from([profile, lighting, macro_key]),
            playback: Err("Permission denied".into()),
        }));
        assert!(registry.approved(profile, Kind::Profile));
        assert!(registry.approved(lighting, Kind::Lighting));
        assert!(!registry.approved(profile, Kind::Lighting));
        assert!(!registry.approved(macro_key, Kind::Macro));
        assert!(registry.portal(lighting).is_none());
        state.closed.store(true, Ordering::SeqCst);
        assert!(!registry.approved(profile, Kind::Profile));
    }

    #[test]
    fn portal_grants_do_not_survive_an_exit_or_restart() -> Result<()> {
        let changed = |sender: &str, name: &str, old: &str, new: &str| {
            Message::signal("/org/freedesktop/DBus", DBUS, "NameOwnerChanged")
                .sender(sender)
                .build(&(name, old, new))
        };
        let owner = ":1.2";
        for (sender, name, old, new, lost) in [
            (DBUS, SERVICE, "", owner, false),
            (DBUS, SERVICE, ":1.1", owner, false),
            (DBUS, SERVICE, owner, "", true),
            (DBUS, SERVICE, owner, ":1.3", true),
            (DBUS, "org.example.Other", owner, "", false),
            (":1.9", SERVICE, owner, "", false),
        ] {
            assert_eq!(owner_lost(&changed(sender, name, old, new)?, owner)?, lost);
        }
        Ok(())
    }

    #[test]
    fn shortcut_revocation_during_macro_approval_is_not_a_remote_only_denial() -> Result<()> {
        let key = Chord {
            usage: 104,
            mods: 0,
        };
        let review = Review {
            session: Path::try_from("/shortcuts")?,
            keys: Routes::from([(key, Kind::Profile)]),
            map: Keymap::default(),
            bound: BTreeSet::from([key]),
        };
        let closed = |path: &'static str| Message::signal(path, SESSION, "Closed").build(&());
        assert!(review.check(&closed("/remote")?).is_ok());
        assert!(review.check(&closed("/shortcuts")?).is_err());
        for (trigger, accepted) in [("F13", true), ("F14", false)] {
            let props = Fields::from([(
                "trigger_description".into(),
                Variant::from(trigger).try_to_owned()?,
            )]);
            let changed = Message::signal(ROOT, GLOBAL, "ShortcutsChanged")
                .build(&(&review.session, vec![(Kind::Profile.id(key), props)]))?;
            assert_eq!(review.check(&changed).is_ok(), accepted);
        }
        Ok(())
    }
}

#[derive(Default)]
struct State {
    held: Mutex<BTreeMap<Chord, Instant>>,
    unavailable: OnceLock<BTreeSet<u8>>,
    closed: AtomicBool,
    window_seen: AtomicBool,
    playback_ended: AtomicBool,
    status: Mutex<Option<Result<Grant, String>>>,
}
impl State {
    fn update(&self, key: Chord, down: bool, at: Instant) -> bool {
        let mut held = self.held.lock().unwrap();
        if down {
            if let std::collections::btree_map::Entry::Vacant(entry) = held.entry(key) {
                entry.insert(at);
                return true;
            }
        } else {
            held.remove(&key);
        }
        false
    }
    fn playable(&self) -> bool {
        !self.closed.load(Ordering::SeqCst) && !self.playback_ended.load(Ordering::SeqCst)
    }
    fn pressed(&self, key: Chord, activation: Option<(Chord, Instant)>) -> bool {
        self.playable()
            && activation.is_some_and(|(original, at)| {
                key == original && self.held.lock().unwrap().get(&key) == Some(&at)
            })
    }
    fn end_playback(&self, keys: &Routes, enabled: &mut BTreeMap<String, Chord>) {
        // RemoteDesktop can be revoked without closing GlobalShortcuts.
        // Stop existing workers and queued macro starts, preserve approved
        // device actions and their repeat suppression. Never prompt again.
        self.playback_ended.store(true, Ordering::SeqCst);
        enabled.retain(|_, key| !keys.get(key).is_some_and(|kind| kind.playback()));
        self.held
            .lock()
            .unwrap()
            .retain(|key, _| !keys.get(key).is_some_and(|kind| kind.playback()));
        if let Some(Ok(grant)) = &mut *self.status.lock().unwrap() {
            grant.playback =
                Err("Desktop access ended. Enable the shortcut again to reconnect.".into());
        }
    }
}

/// A device action follows only this approved activation until release.
#[derive(Clone)]
pub struct Hold {
    state: std::sync::Weak<State>,
    chord: Chord,
    at: Instant,
}
impl Hold {
    pub(crate) fn valid(&self) -> bool {
        self.state
            .upgrade()
            .is_some_and(|s| !s.closed.load(Ordering::SeqCst))
    }
    pub(crate) fn pressed(&self) -> bool {
        self.state.upgrade().is_some_and(|s| {
            !s.closed.load(Ordering::SeqCst)
                && s.held.lock().unwrap().get(&self.chord) == Some(&self.at)
        })
    }
}

struct Grant {
    bound: BTreeSet<Chord>,
    playback: Result<Option<Access>, String>,
}

pub(super) struct Listener {
    source: Option<Unit>,
    pub(super) keys: Routes,
    state: Arc<State>,
    _cancel: tokio::sync::oneshot::Sender<()>,
}
fn portal_error(prefix: &str, error: anyhow::Error) -> String {
    if error
        .downcast_ref::<zbus::Error>()
        .is_some_and(xdg::missing)
    {
        xdg::SETUP.into()
    } else {
        format!("{prefix} {error:#}")
    }
}
fn spawn<F: Future<Output = Result<()>>>(
    state: Arc<State>,
    stop: tokio::sync::oneshot::Receiver<()>,
    wake: Wake,
    run: impl FnOnce(Arc<State>) -> F + Send + 'static,
) {
    let shared = state.clone();
    let started = std::thread::Builder::new()
        .name("Wayland shortcuts".into())
        .spawn(move || {
            let result = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(anyhow::Error::from)
                .and_then(|rt| {
                    rt.block_on(future::race(
                        async {
                            let _ = stop.await;
                            Ok(())
                        },
                        run(state.clone()),
                    ))
                });
            state.closed.store(true, Ordering::SeqCst);
            if let Err(e) = result {
                *state.status.lock().unwrap() =
                    Some(Err(portal_error("Wayland shortcut access failed.", e)));
                wake.now();
            }
        });
    if let Err(e) = started {
        shared.closed.store(true, Ordering::SeqCst);
        *shared.status.lock().unwrap() = Some(Err(e.to_string()));
    }
}

impl Listener {
    pub(super) fn start(keys: Routes, events: Events, source: Option<Unit>) -> Self {
        let (send, stop) = tokio::sync::oneshot::channel();
        let state = Arc::new(State::default());
        let listener = Self {
            source,
            keys: keys.clone(),
            state: state.clone(),
            _cancel: send,
        };
        spawn(state, stop, events.wake.clone(), move |state| async move {
            match source {
                Some(unit) => device::listen(unit, &keys, &events, &state).await,
                None => listen(&keys, &events, &state).await,
            }
        });
        listener
    }
    pub(super) fn hold(&self, chord: Chord, at: Instant) -> Option<Hold> {
        (self.keys.get(&chord) == Some(&Kind::Device) && self.error(chord).is_none()).then(|| {
            Hold {
                state: Arc::downgrade(&self.state),
                chord,
                at,
            }
        })
    }
    pub(super) fn unavailable(&self) -> Option<&BTreeSet<u8>> {
        self.state.unavailable.get()
    }
    pub(super) fn error(&self, chord: Chord) -> Option<String> {
        if self.source.is_some() && !device::trigger(chord) {
            return Some(device::FUNCTION_ONLY.into());
        }
        if self
            .unavailable()
            .is_some_and(|keys| keys.contains(&chord.usage))
        {
            return Some("No matching keyboard code on this desktop.".into());
        }
        match &*self.state.status.lock().unwrap() {
            Some(Ok(a))
                if a.bound.contains(&chord) && !self.state.closed.load(Ordering::SeqCst) =>
            {
                if self.keys.get(&chord) == Some(&Kind::Commands) {
                    if !self.state.playable() {
                        return Some(
                            "Desktop access ended. Enable the shortcut again to reconnect.".into(),
                        );
                    }
                    return (!crate::games::wayland::available())
                        .then(|| "This action needs a window-aware desktop.".into());
                }
                if self.keys.get(&chord).is_some_and(|kind| kind.remote()) {
                    match &a.playback {
                        Err(message) => Some(message.clone()),
                        Ok(None) => Some(REQUIREMENTS.into()),
                        Ok(Some(access)) => {
                            access.unavailable(self.keys[&chord]).map(str::to_owned)
                        }
                    }
                } else {
                    None
                }
            }
            Some(Ok(_)) if self.source.is_some() => Some(device::ENDED.into()),
            Some(Ok(_)) => Some(format!(
                "Assign {} in the desktop shortcut prompt.",
                chord.label()
            )),
            Some(Err(e)) => Some(e.clone()),
            None => Some(PENDING.into()),
        }
    }
    pub(super) fn access(&self, chord: Chord) -> Option<Access> {
        let status = self.state.status.lock().ok()?;
        let grant = status.as_ref()?.as_ref().ok()?;
        let kind = *self.keys.get(&chord)?;
        if kind == Kind::Commands {
            return (self.state.playable()
                && grant.bound.contains(&chord)
                && crate::games::wayland::available())
            .then(|| Access::commands(&self.state));
        }
        let access = grant.playback.as_ref().ok()?.as_ref()?;
        if !kind.remote()
            || !access.active()
            || !grant.bound.contains(&chord)
            || access.unavailable(kind).is_some()
        {
            return None;
        }
        Some(access.restrict(kind))
    }
}
impl Drop for Listener {
    fn drop(&mut self) {
        self.state.closed.store(true, Ordering::SeqCst);
    }
}

struct Wire {
    bus: Connection,
    owner: String,
    remote: Path,
}

impl Wire {
    // Only the synchronous playback worker crosses this boundary. The portal
    // listener and clipboard transfers already run on Tokio and await directly.
    fn send(
        &self,
        interface: &str,
        method: &str,
        body: &(impl serde::Serialize + zbus::DynamicType),
    ) -> zbus::Result<()> {
        zbus::block_on(self.bus.call_method(
            Some(self.owner.as_str()),
            ROOT,
            Some(interface),
            method,
            body,
        ))?;
        Ok(())
    }
}

#[derive(Clone)]
enum Transport {
    // The approved timeline only controls devices or audio. Keep its
    // activation and focus guard without acquiring input permissions.
    Commands,
    Desktop(Arc<Wire>),
    Usb(device::Output),
}
#[derive(Clone)]
pub struct Access {
    state: std::sync::Weak<State>,
    transport: Transport,
    activation: Option<(Chord, Instant)>,
    window: Option<u64>,
    input: u32,
    display: Option<pointer::Position>,
    clipboard: Option<clipboard::Offer>,
}
impl Access {
    fn commands(state: &Arc<State>) -> Self {
        Self {
            state: Arc::downgrade(state),
            transport: Transport::Commands,
            activation: None,
            window: None,
            input: 0,
            display: None,
            clipboard: None,
        }
    }
    pub(crate) fn check_timeline(&self, steps: &[crate::bindings::Step]) -> Result<()> {
        if let Some(reason) = self.unavailable(Kind::timeline(steps)) {
            bail!(reason);
        }
        Ok(())
    }
    fn restrict(&self, kind: Kind) -> Self {
        let mut approved = self.clone();
        approved.input &= kind.input();
        if !kind.text() {
            approved.clipboard = None;
        }
        if !kind.pointer() {
            approved.display = None;
        }
        approved
    }
    fn wire(&self) -> Result<&Wire> {
        let Transport::Desktop(wire) = &self.transport else {
            bail!(REQUIREMENTS)
        };
        Ok(wire)
    }
    fn unavailable(&self, kind: Kind) -> Option<&'static str> {
        if self.input & kind.input() != kind.input() {
            Some(input_required(kind.input() & !self.input))
        } else if kind.text()
            && !self
                .clipboard
                .as_ref()
                .is_some_and(clipboard::Offer::available)
        {
            Some(clipboard::DENIED)
        } else if kind.pointer()
            && !self
                .display
                .as_ref()
                .is_some_and(pointer::Position::available)
        {
            Some("Choose one monitor for pointer playback.")
        } else {
            None
        }
    }
    pub fn active(&self) -> bool {
        self.state.upgrade().is_some_and(|s| {
            s.playable()
                && ((self.activation.is_none() && self.window.is_none())
                    || ((self.window.is_some() || matches!(self.transport, Transport::Desktop(_)))
                        && s.accepts_window(self.window, crate::foreground::shortcut_window())))
        })
    }
    pub fn same(&self, other: &Self) -> bool {
        self.state.ptr_eq(&other.state)
            && self.active()
            && other.active()
            && (self.activation.is_none()
                || other.activation.is_none()
                || self.window == other.window)
    }
    /// Keep the precise activation that reached the UI. A later press of
    /// the same chord cannot turn an earlier quick tap into a held macro.
    pub fn for_press(mut self, press: Press) -> Self {
        self.activation = Some((press.key, press.at.instant()));
        self.window = press.window;
        self
    }
    pub fn has_window(&self) -> bool {
        self.window.is_some() && self.active()
    }
    pub fn pressed(&self, chord: Chord) -> bool {
        self.state
            .upgrade()
            .is_some_and(|s| s.pressed(chord, self.activation))
    }
    fn check(&self, down: bool) -> Result<()> {
        // A cancelled player must still attempt to release its own holds
        // against the original session. No new actions after revocation.
        ensure!(
            !down
                || (self.active()
                    && (!matches!(self.transport, Transport::Usb(_)) || self.has_window())),
            "Desktop access ended. Enable the shortcut again to reconnect."
        );
        Ok(())
    }
    // Called on the playback worker, never on the UI or D-Bus thread.
    fn notify(&self, method: &str, code: i32, down: bool) -> Result<()> {
        let wire = self.wire()?;
        wire.send(
            REMOTE,
            method,
            &(&wire.remote, Options::new(), code, u32::from(down)),
        )?;
        Ok(())
    }
    pub fn key(&self, code: u16, down: bool) -> Result<()> {
        ensure!(self.input & routes::KEYBOARD != 0, KEYBOARD_REQUIRED);
        self.check(down)?;
        if let Transport::Usb(out) = &self.transport {
            return out.send(|device| device.shortcut(code, down));
        }
        self.notify("NotifyKeyboardKeycode", i32::from(code), down)
    }
    pub fn mouse(&self, id: u8, down: bool) -> Result<()> {
        ensure!(self.input & routes::POINTER != 0, POINTER_REQUIRED);
        self.check(down)?;
        if !down && matches!(id, 9 | 10 | 104 | 105) {
            return Ok(());
        }
        if let Transport::Usb(out) = &self.transport {
            return out.send(|device| device.mouse(id, down));
        }
        match id {
            1..=6 => self.notify("NotifyPointerButton", 0x110 + i32::from(id - 1), down),
            9 | 10 | 104 | 105 => {
                let axis = u32::from(id >= 104);
                let steps: i32 = if matches!(id, 9 | 104) { -1 } else { 1 };
                let wire = self.wire()?;
                wire.send(
                    REMOTE,
                    "NotifyPointerAxisDiscrete",
                    &(&wire.remote, Options::new(), axis, steps),
                )?;
                Ok(())
            }
            _ => bail!("Unsupported mouse button"),
        }
    }
}
// The same connection carries the shortcut session and the optional
// RemoteDesktop prompt. Check shortcut changes even while waiting for a
// response to that second prompt.
struct Review {
    session: Path,
    keys: Routes,
    map: Keymap,
    bound: BTreeSet<Chord>,
}
impl Review {
    fn check(&self, msg: &Message) -> Result<()> {
        let hdr = msg.header();
        let member = hdr.member().map(|m| m.as_str());
        if hdr.interface().is_some_and(|i| i == SESSION)
            && hdr.path().is_some_and(|p| p == &*self.session)
            && member == Some("Closed")
        {
            bail!("Desktop shortcut access ended. Enable the shortcut again to reconnect.");
        }
        if hdr.interface().is_some_and(|i| i == GLOBAL)
            && hdr.path().is_some_and(|p| p == ROOT)
            && member == Some("ShortcutsChanged")
        {
            let (path, list): (Path, Vec<(String, Fields)>) = msg.body().deserialize()?;
            ensure!(
                path != self.session || matching(&self.map, &self.keys, list) == self.bound,
                "The desktop shortcuts changed. Review the key combinations."
            );
        }
        Ok(())
    }
}

fn owner_lost(msg: &Message, owner: &str) -> Result<bool> {
    if msg.header().sender().is_none_or(|s| s.as_str() != DBUS) {
        return Ok(false);
    }
    let body = msg.body();
    let (name, old, new): (&str, &str, &str) = body.deserialize()?;
    Ok(name == SERVICE && old == owner && new != owner)
}

struct Portal {
    bus: Connection,
    owner: String,
    owners: MessageStream,
    stream: MessageStream,
    review: Option<Review>,
}
impl Portal {
    async fn open() -> Result<Self> {
        ensure!(
            std::env::var("DBUS_SESSION_BUS_ADDRESS")
                .is_ok_and(|s| s.starts_with("unix:") && !s.contains(';')),
            "A local session bus is required."
        );
        // Playback can still be releasing keys after the listener stops. Keep
        // the connection's I/O on the same runtime as blocking Access calls.
        let bus = tokio::task::spawn_blocking(|| {
            zbus::block_on(crate::dbus::connect(
                zbus::connection::Builder::session(),
                Duration::from_secs(3),
            ))
        })
        .await??;
        // A restarted portal can disappear without closing either session.
        // Subscribe before activation so an early owner change cannot be lost.
        let changes = MatchRule::builder()
            .msg_type(Type::Signal)
            .sender(DBUS)
            .interface(DBUS)
            .path("/org/freedesktop/DBus")
            .member("NameOwnerChanged")
            .add_arg(SERVICE)
            .build()?;
        let owners =
            MessageStream::for_match_rule(changes, &bus, std::num::NonZeroUsize::new(8)).await?;
        xdg::register(&bus).await;
        let version = bus
            .call_method(
                Some(SERVICE),
                ROOT,
                Some("org.freedesktop.DBus.Properties"),
                "Get",
                &(GLOBAL, "version"),
            )
            .await
            .context("This desktop needs the GlobalShortcuts portal")?;
        let owner = version
            .header()
            .sender()
            .context("Missing portal sender")?
            .to_string();
        // Subscribe before any requests. A portal can respond before the method returns.
        let rule = MatchRule::builder()
            .msg_type(Type::Signal)
            .sender(owner.as_str())
            .path_namespace(ROOT)
            .build()?;
        let stream =
            MessageStream::for_match_rule(rule, &bus, std::num::NonZeroUsize::new(64)).await?;
        Ok(Self {
            bus,
            owner,
            owners,
            stream,
            review: None,
        })
    }
    async fn signal(&mut self) -> Result<Message> {
        loop {
            let msg = tokio::select! {
                biased;
                event = self.owners.next() => {
                    let change = event.context("Desktop portal disconnected")??;
                    if owner_lost(&change, &self.owner)? {
                        self.review = None;
                        bail!("The desktop portal exited. Enable the shortcut again to reconnect.");
                    }
                    continue;
                }
                msg = self.stream.next() => msg.context("Desktop portal disconnected")??,
            };
            let hdr = msg.header();
            if hdr.sender().is_some_and(|s| s.as_str() == self.owner) {
                if let Some(review) = &self.review
                    && let Err(e) = review.check(&msg)
                {
                    self.review = None;
                    return Err(e);
                }
                return Ok(msg);
            }
        }
    }
    async fn response(&mut self, request: Path) -> Result<Fields> {
        loop {
            let msg = self.signal().await?;
            let hdr = msg.header();
            if hdr.interface().is_some_and(|v| v == SESSION)
                && hdr.member().is_some_and(|v| v == "Closed")
            {
                bail!("The desktop closed the session.");
            }
            if hdr.path().is_some_and(|p| p == &*request)
                && hdr.interface().is_some_and(|i| i == REQUEST)
                && hdr.member().is_some_and(|m| m == "Response")
            {
                let (result, values): (u32, Fields) = msg.body().deserialize()?;
                xdg::response(result).map_err(anyhow::Error::msg)?;
                return Ok(values);
            }
        }
    }
    async fn request<B: serde::Serialize + zbus::DynamicType>(
        &mut self,
        interface: &str,
        method: &str,
        args: &B,
    ) -> Result<Fields> {
        let reply = self
            .bus
            .call_method(
                Some(self.owner.as_str()),
                ROOT,
                Some(interface),
                method,
                args,
            )
            .await
            .with_context(|| format!("This desktop could not start {interface}.{method}"))?;
        let path = reply.body().deserialize::<Path>()?;
        tokio::time::timeout(Duration::from_secs(120), self.response(path))
            .await
            .map_err(|_| anyhow::anyhow!(xdg::TIMED_OUT))?
    }
    async fn create(&mut self, interface: &str, token: &str) -> Result<Path> {
        let options = Options::from([("session_handle_token", Variant::from(token))]);
        let mut fields = self
            .request(interface, "CreateSession", &(options,))
            .await?;
        let value = fields
            .remove("session_handle")
            .context("Missing desktop session handle")?;
        let handle = match &*value {
            Variant::Str(s) => s.to_string(),
            Variant::ObjectPath(p) => p.to_string(),
            _ => bail!("Invalid desktop session handle"),
        };
        Ok(Path::try_from(handle)?)
    }
}

// XDG Shortcuts uses XKB modifier names. A desktop may display these in
// a different order, with localized or toolkit-specific labels.
fn trigger(map: &Keymap, key: Chord) -> Option<String> {
    let mut result = String::new();
    for (i, name) in ["CTRL+", "SHIFT+", "ALT+", "LOGO+"].iter().enumerate() {
        if key.mods & (1 << i) != 0 {
            result.push_str(name);
        }
    }
    let symbol = map.trigger(Chord { mods: 0, ..key })?;
    if (4..=29).contains(&key.usage) {
        result.push_str(&symbol.to_ascii_lowercase());
    } else {
        result.push_str(&symbol);
    }
    Some(result)
}

fn split_trigger(mut value: &str) -> Option<(u8, &str)> {
    let mut modifiers = 0;
    loop {
        let (name, rest) = if let Some(gtk) = value.trim().strip_prefix('<') {
            gtk.split_once('>')?
        } else if let Some(pair) = value.split_once('+') {
            pair
        } else {
            return Some((modifiers, value.trim()));
        };
        let bit = match name.trim().to_ascii_uppercase().as_str() {
            "CTRL" | "CONTROL" | "PRIMARY" => 1,
            "SHIFT" => 2,
            "ALT" => 4,
            "LOGO" | "META" | "SUPER" | "WIN" => 8,
            _ => return None,
        };
        if modifiers & bit != 0 {
            return None;
        }
        modifiers |= bit;
        value = rest;
    }
}

fn matches_trigger(expected: &str, approved: &str) -> bool {
    let (Some((requested, symbol)), Some((actual, display))) =
        (split_trigger(expected), split_trigger(approved))
    else {
        return false;
    };
    if requested != actual || display.is_empty() {
        return false;
    }
    let short = symbol.strip_prefix("XF86").unwrap_or(symbol);
    display.eq_ignore_ascii_case(symbol)
        || display.eq_ignore_ascii_case(short)
        || short
            .strip_prefix("Launch")
            .is_some_and(|n| display == format!("Launch ({n})"))
}
fn matching(map: &Keymap, keys: &Routes, entries: Vec<(String, Fields)>) -> BTreeSet<Chord> {
    let mut bound: BTreeSet<_> = keys
        .keys()
        .copied()
        .filter(|c| {
            // Both the ID and displayed combination must be unique. A
            // conflicting second entry also revokes a previous approval.
            let expected_id = keys[c].id(*c);
            let Some(expected) = trigger(map, *c) else {
                return false;
            };
            let mut accepted = false;
            for (id, props) in &entries {
                let same_id = id == &expected_id;
                let same_trigger = props
                    .get("trigger_description")
                    .and_then(|v| <&str>::try_from(v).ok())
                    .is_some_and(|s| matches_trigger(&expected, s));
                if same_id != same_trigger || (accepted && same_id) {
                    return false;
                }
                accepted |= same_id;
            }
            accepted
        })
        .collect();
    routes::require_all_modifiers(keys, &mut bound);
    bound
}

const KEYBOARD_REQUIRED: &str = "Approve keyboard input for this shortcut.";
const POINTER_REQUIRED: &str = "Approve pointer input for this shortcut.";
fn input_required(missing: u32) -> &'static str {
    match missing {
        routes::KEYBOARD => KEYBOARD_REQUIRED,
        routes::POINTER => POINTER_REQUIRED,
        _ => "Approve keyboard and pointer input for macro playback.",
    }
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
struct Needs {
    input: u32,
    text: bool,
    absolute: bool,
}

impl Needs {
    fn routes(keys: &Routes, bound: &BTreeSet<Chord>) -> Self {
        Self::new(bound.iter().filter_map(|c| keys.get(c)).copied())
    }
    fn new(kinds: impl IntoIterator<Item = Kind>) -> Self {
        let mut n = Self::default();
        for k in kinds {
            n.input |= k.input();
            n.text |= k.text();
            n.absolute |= k.pointer();
        }
        n
    }
}

async fn playback(portal: &mut Portal, state: &Arc<State>, needs: Needs) -> Result<Access> {
    let remote = portal.create(REMOTE, "playback").await?;
    // Never extend permissions from rejected or merely proposed actions.
    let Needs {
        input: requested,
        text: wants_text,
        absolute: wants_display,
    } = needs;
    let options = Options::from([("types", Variant::from(requested))]);
    portal
        .request(REMOTE, "SelectDevices", &(&remote, options))
        .await?;
    let asked = wants_text && clipboard::Offer::request(portal, &remote).await;
    if wants_display {
        pointer::Display::select(portal, &remote).await?;
    }
    let mut fields = portal
        .request(REMOTE, "Start", &(&remote, "", Options::new()))
        .await?;
    let devices = fields
        .get("devices")
        .and_then(|v| u32::try_from(v).ok())
        .unwrap_or_default();
    let input = devices & requested;
    ensure!(input != 0, input_required(requested));
    Ok(Access {
        state: Arc::downgrade(state),
        transport: Transport::Desktop(Arc::new(Wire {
            bus: portal.bus.clone(),
            owner: portal.owner.clone(),
            remote,
        })),
        activation: None,
        window: None,
        input,
        display: wants_display
            .then(|| pointer::Display::parse(&mut fields))
            .flatten()
            .map(pointer::Position::Monitor),
        clipboard: (asked
            && fields
                .get("clipboard_enabled")
                .and_then(|f| bool::try_from(f).ok())
                == Some(true))
        .then(clipboard::Offer::default),
    })
}

fn proposals(keys: &Routes, map: &Keymap, state: &State) -> Vec<(String, String, String)> {
    // Keep the unavailable physical keys for this proposal only. The user
    // can ask for another key without cycling through known system actions.
    let unavailable = (58..=68)
        .chain(104..=115)
        .chain(keys.keys().map(|key| key.usage))
        .filter(|&usage| map.trigger(Chord { usage, mods: 0 }).is_none())
        .collect();
    let _ = state.unavailable.set(unavailable);
    keys.iter()
        .filter_map(|(c, kind)| {
            Some((
                kind.id(*c),
                format!("UnSynapsed {} · {}", kind.description(), c.label()),
                trigger(map, *c)?,
            ))
        })
        .collect()
}

async fn listen(keys: &Routes, events: &Events, state: &Arc<State>) -> Result<()> {
    ensure!(keys.iter().all(|(&c, kind)| kind.accepts(c)), REQUIREMENTS);
    let expanded = routes::expanded(keys)?;
    let keys = &expanded;
    let map = Keymap::current().await;
    let labels = proposals(keys, &map, state);
    if labels.is_empty() {
        events.wake.now();
        return Ok(());
    }
    let mut portal = Portal::open().await?;
    let session = portal.create(GLOBAL, "shortcuts").await?;
    let shortcuts = labels
        .iter()
        .map(|(key, label, symbol)| {
            (
                key.as_str(),
                Options::from([
                    ("description", Variant::from(label.as_str())),
                    ("preferred_trigger", Variant::from(symbol.as_str())),
                ]),
            )
        })
        .collect::<Vec<_>>();
    let mut fields = portal
        .request(
            GLOBAL,
            "BindShortcuts",
            &(&session, shortcuts, "", Options::new()),
        )
        .await?;
    let list = fields
        .remove("shortcuts")
        .context("Missing approved shortcuts")?;
    let bound = matching(&map, keys, Vec::<(String, Fields)>::try_from(list)?);
    ensure!(
        !bound.is_empty(),
        "Approve the requested shortcuts unchanged in the desktop shortcut prompt."
    );
    // Request focus tracking as soon as the desktop accepts a windowed
    // shortcut. A playback prompt can be the last window change before the
    // first press. Never look up a replacement target after that press.
    if bound.iter().any(|k| keys[k].windowed()) && crate::games::wayland::available() {
        crate::foreground::shortcut_window();
    }
    let needs = Needs::routes(keys, &bound);
    portal.review = Some(Review {
        session,
        map,
        keys: keys.clone(),
        bound,
    });
    let playback = if needs.input != 0 {
        playback(&mut portal, state, needs)
            .await
            .map(Some)
            .map_err(|e| portal_error("Wayland macro access failed.", e))
    } else {
        Ok(None)
    };
    // RemoteDesktop denial alone leaves device shortcuts usable. A
    // revoked or changed GlobalShortcuts grant invalidates all triggers.
    let review = portal
        .review
        .as_ref()
        .context("Desktop shortcuts changed during approval. Review the key combinations.")?;
    let access = playback.as_ref().ok().and_then(|p| p.as_ref());
    let remote = access.and_then(|a| a.wire().ok()).map(|w| w.remote.clone());
    let mut enabled: BTreeMap<_, _> = review
        .bound
        .iter()
        .filter(|&&c| {
            !keys[&c].remote() || access.is_some_and(|a| a.unavailable(keys[&c]).is_none())
        })
        .map(|&c| (keys[&c].id(c), keys[&c].primary(c)))
        .collect();
    let watch = enabled.values().any(|key| keys[key].windowed());
    let transfers = access.filter(|a| a.clipboard.is_some()).cloned();
    *state.status.lock().unwrap() = Some(Ok(Grant {
        bound: review.bound.clone(),
        playback,
    }));
    events.wake.now();
    let dispatch = async {
        loop {
            let msg = portal.signal().await?;
            if let Some(transfer) = &transfers
                && let Some(clipboard) = &transfer.clipboard
            {
                clipboard.signal(&msg, transfer)?;
            }
            let hdr = msg.header();
            let member = hdr.member().map(|m| m.as_str());
            if hdr.interface().is_some_and(|i| i == SESSION)
                && hdr
                    .path()
                    .is_some_and(|p| remote.as_ref().is_some_and(|r| p == &**r))
                && member == Some("Closed")
            {
                state.end_playback(keys, &mut enabled);
                events.wake.now();
                continue;
            }
            if hdr.interface().is_none_or(|i| i != GLOBAL) || hdr.path().is_none_or(|p| p != ROOT) {
                continue;
            }
            if matches!(member, Some("Activated" | "Deactivated")) {
                let (path, id, _, _): (Path, String, u64, Fields) = msg.body().deserialize()?;
                // The portal timestamp has an unspecified clock origin. Use
                // one local timestamp for the state transition and queued press.
                let at = PressTime::now();
                if portal.review.as_ref().is_some_and(|r| path == r.session)
                    && let Some(&key) = enabled.get(&id)
                    && state.update(key, member == Some("Activated"), at.instant())
                {
                    events.notify_at(key, at);
                }
            }
        }
    };
    if watch && crate::games::wayland::available() {
        // Keep native focus warm between shortcut activations. A desktop
        // without a helper can still grant the usual portal-only access.
        future::race(dispatch, async {
            loop {
                if crate::foreground::shortcut_window().is_some() {
                    state.window_seen.store(true, Ordering::Release);
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        })
        .await
    } else {
        dispatch.await
    }
}
