//! Software-only Blade media defaults. Registration is a desktop-wide
//! operation, so require a local choice for this profile. Do not subscribe
//! to raw keyboard input. An existing explicit shortcut always wins.
use super::*;
use crate::{
    catalog::units::Unit,
    product::function_row::{self, Media},
};
use std::sync::mpsc;

#[derive(Default)]
pub(super) struct State {
    owner: Option<(Unit, String)>,
    pub(super) keys: BTreeSet<Chord>,
    pending: Option<mpsc::Receiver<anyhow::Result<()>>>,
}
impl State {
    fn action(&self, key: Chord) -> Option<Media> {
        let pid = self.owner.as_ref()?.0.pid;
        self.keys.contains(&key).then_some(())?;
        function_row::media_shortcut(PRODUCTS.get(&pid)?.model, key.usage)
    }

    #[cfg(target_os = "linux")]
    fn route(&self, key: Chord) -> Option<crate::hotkeys::wayland::Kind> {
        use crate::hotkeys::wayland::Kind;
        let pid = self.owner.as_ref()?.0.pid;
        Some(match self.action(key)? {
            Media::Keyboard(_) => Kind::Lighting,
            _ if PRODUCTS.get(&pid)?.family == "Keyboard" => Kind::Productivity,
            _ => Kind::Media,
        })
    }
    #[cfg(target_os = "linux")]
    pub(super) fn routes(
        &self,
    ) -> impl Iterator<Item = (Chord, crate::hotkeys::wayland::Kind)> + '_ {
        self.keys
            .iter()
            .filter_map(|&key| Some((key, self.route(key)?)))
    }
}
impl App {
    pub(in crate::ui) fn media_connection(&self, pid: u16) -> Option<Unit> {
        let p = PRODUCTS.get(&pid)?;
        let unit = self.hardware.arrival(pid)?;
        if unit.pid != pid
            || unit.bluetooth
            || !self.hardware.connected.contains(&pid)
            || !function_row::software_media(p)
        {
            return None;
        }
        if p.variant == "Receiver" {
            // The bundled receiver can stay connected with just a mouse.
            // Its own keyboard occupies the original slot, not a guest slot.
            let list = self.hardware.receiver_slots.get(&pid)?;
            if list.receiver != pid
                || !list.known()
                || !list.devices().any(|d| d.pid == pid && d.awake)
            {
                return None;
            }
        }
        Some(unit)
    }

    fn media_owner(&self) -> Option<(Unit, String)> {
        if !self.shortcut_session_allowed() {
            return None;
        }
        let mut candidates = self.hardware.connected.iter().filter_map(|pid| {
            let p = PRODUCTS.get(pid)?;
            let profile = &self.library.products.get(&p.model)?.selected;
            if !self.media_approved(p.pid, profile) || !self.function_row(p, None).multimedia {
                return None;
            }
            Some((p, profile, self.media_connection(p.pid)?))
        });
        let (p, profile, unit) = candidates.next()?;
        if candidates.next().is_some()
            || self.foreground_inputs(p.pid)
            || p.family == "Laptop"
                && self.hardware.connected.iter().any(|&id| {
                    id != p.pid
                        && PRODUCTS
                            .get(&id)
                            .is_some_and(|other| other.family == "Laptop")
                })
        {
            return None;
        }
        Some((unit, profile.clone()))
    }
    pub(super) fn refresh_media_row(&mut self) {
        if let Some(rx) = self.shortcuts.media_row.pending.as_ref() {
            match rx.try_recv() {
                Ok(result) => {
                    self.shortcuts.media_row.pending = None;
                    if let Err(e) = result {
                        self.info(notice(e.to_string()));
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.shortcuts.media_row.pending = None;
                    self.info(tr("Multimedia shortcut unavailable."));
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        let owner = self.media_owner();
        let mut keys = BTreeSet::new();
        if let Some((unit, _)) = &owner {
            let recording = self.record_reservations();
            let model = PRODUCTS[&unit.pid].model;
            for usage in 58..=68 {
                let k = Chord { usage, mods: 0 };
                if self.assigned_shortcut(k)
                    || recording.contains(&Some(k))
                    || self
                        .shortcuts
                        .inline
                        .link
                        .as_ref()
                        .is_some_and(|l| l.chord == k)
                    || self
                        .shortcuts
                        .scroll
                        .as_ref()
                        .is_some_and(|s| s.link.chord == k)
                {
                    continue;
                }
                if let Some(action) = function_row::media_shortcut(model, usage)
                    && (!matches!(action, Media::Keyboard(_))
                        || (self.hardware.allows_lighting(unit.pid)
                            && self.backlight_pid(unit.pid) == Some(unit.pid)))
                {
                    keys.insert(k);
                }
            }
        }
        if self.shortcuts.media_row.owner != owner || self.shortcuts.media_row.keys != keys {
            // Never reinterpret a queued press after a profile or USB change.
            self.shortcuts.registry.discard_pending();
            self.shortcuts.waiting.retain(|w| w.media_owner.is_none());
            self.shortcuts.media_row.keys = keys;
            self.shortcuts.media_row.owner = owner;
        }
    }

    pub(super) fn current_media_backlight(&self, owner: &(Unit, String), link: &Link) -> bool {
        let pid = owner.0.pid;
        self.shortcuts.media_row.owner.as_ref() == Some(owner)
            && self.media_owner().as_ref() == Some(owner)
            && self.hardware.allows_lighting(pid)
            && self.backlight_pid(pid) == Some(pid)
            && !self.assigned_shortcut(link.chord)
            && matches!(
                self.shortcuts.media_row.action(link.chord),
                Some(Media::Keyboard(action))
                    if link.action == Destination::Backlight { model: pid, action }
            )
    }

    fn media_backlight(
        &mut self,
        ctx: &Context,
        key: Chord,
        at: std::time::Instant,
        owner: (Unit, String),
        action: backlight::Action,
    ) {
        // A panel refresh can still be reading the preceding key's result.
        // Use the same short-lived, arrival-checked queue as device links.
        let model = owner.0.pid;
        let action = Destination::Backlight { model, action };
        if !self.hardware.allows_lighting(model) {
            return;
        }
        if self.scene_ready() && self.shortcuts.waiting.is_empty() {
            self.run_shortcut(ctx, key, action, at, None);
        } else if self.shortcuts.waiting.len() < 16 {
            self.shortcuts.waiting.push_back(Waiting {
                at,
                link: Link {
                    chord: key,
                    enabled: true,
                    action,
                },
                targets: Targets::capture(self),
                media_owner: Some(owner),
            });
        }
    }

    /// A saved preference alone does not mean the row is active.
    pub(in crate::ui) fn media_unavailable(&self, pid: u16) -> Option<Vec<String>> {
        let row = &self.shortcuts.media_row;
        if row.owner.as_ref()?.0.pid != pid {
            return None;
        }
        Some(
            (58..=68)
                .filter(|&usage| {
                    function_row::media_shortcut(PRODUCTS[&pid].model, usage).is_some()
                })
                .map(|usage| Chord { usage, mods: 0 })
                .filter(|k| !row.keys.contains(k) || self.shortcuts.registry.errors.contains_key(k))
                .map(|k| k.label())
                .collect(),
        )
    }
    pub(super) fn run_media_shortcut(&mut self, ctx: &Context, key: Chord, at: std::time::Instant) {
        let row = &self.shortcuts.media_row;
        let Some(action) = row.action(key) else {
            return;
        };
        let Some(owner) = &row.owner else { return };
        let pid = owner.0.pid;
        if self.media_owner() != row.owner
            || !self.shortcuts.registry.registered(key)
            || at.elapsed() > crate::hotkeys::TRIGGER_LIFETIME
        {
            return;
        }
        #[cfg(target_os = "linux")]
        let portal = {
            use crate::hotkeys::wayland;
            let Some(kind) = row.route(key) else { return };
            if wayland::session() && !self.shortcuts.registry.approved(key, kind) {
                return;
            }
            self.shortcuts.registry.portal(key)
        };
        if let Media::Keyboard(action) = action {
            self.media_backlight(ctx, key, at, owner.clone(), action);
            return;
        }
        if row.pending.is_some() {
            return;
        }
        let wake = self.wake.clone();
        let (tx, rx) = mpsc::channel();
        // WMI and portal calls can block. Keep only one action in flight
        // and never queue a delayed shortcut into the next application.
        let result = std::thread::Builder::new()
            .name("media-row".into())
            .spawn(move || {
                let result = if at.elapsed() <= crate::hotkeys::TRIGGER_LIFETIME {
                    playback::multimedia(
                        pid,
                        key.usage,
                        #[cfg(target_os = "linux")]
                        portal,
                    )
                } else {
                    Ok(())
                };
                let _ = tx.send(result);
                wake.now();
            });
        if result.is_ok() {
            self.shortcuts.media_row.pending = Some(rx);
        } else {
            self.info(tr("Multimedia shortcut unavailable."));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::product::{Preference, preference_key};

    #[test]
    fn pro_type_requires_explicit_route_approval_an_awake_keyboard_and_no_competing_row()
    -> anyhow::Result<()> {
        use crate::product::function_row::DesktopKey;
        let dir = tempfile::tempdir()?;
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        app.test_desktop(&dir);
        app.hardware.inventory_current = true;
        let wired = 0x277;
        let receiver = 0x27b;
        let blade = 0x2b7;
        let mut preference = |pid| {
            let set = app.library.products.entry(pid).or_default();
            let name = set.selected.clone();
            let label = "Function Key Primary";
            set.preferences.entry(name.clone()).or_default().insert(
                preference_key("Customize", label, label),
                Preference::Choice("Multimedia Keys".into()),
            );
            name
        };
        let profile = preference(wired);
        let blade_profile = preference(blade);
        for pid in [wired, receiver, blade] {
            app.hardware
                .arrivals
                .insert(pid, Unit::new(pid, b"keyboard", 1));
        }
        app.hardware.connected = vec![wired, blade];
        app.refresh_media_row();
        assert!(app.shortcuts.media_row.keys.is_empty());
        assert!(app.approve_media(wired, profile.clone(), true));
        app.refresh_media_row();
        assert_eq!(app.shortcuts.media_row.keys.len(), 10);
        let f4 = Chord { usage: 61, mods: 0 };
        assert_eq!(
            app.shortcuts.media_row.action(f4),
            Some(Media::Desktop(DesktopKey::Mail))
        );
        #[cfg(target_os = "linux")]
        assert_eq!(
            app.shortcuts.media_row.route(f4),
            Some(crate::hotkeys::wayland::Kind::Productivity)
        );
        assert_eq!(app.media_unavailable(wired), Some(vec![]));
        assert!(app.approve_media(blade, blade_profile, true));
        app.refresh_media_row();
        assert!(app.shortcuts.media_row.keys.is_empty());
        app.hardware.connected = vec![receiver];
        let slots = |awake| {
            crate::pairing::Inventory::read(&mut unsynapsed_engine::simulation::receiver(
                receiver,
                [2, 1, 0, 0x9a, awake, 2, 0x7b],
            ))
        };
        app.hardware.receiver_slots.insert(receiver, slots(1)?);
        app.refresh_media_row();
        assert!(app.shortcuts.media_row.keys.is_empty());
        assert!(app.approve_media(receiver, profile, true));
        app.refresh_media_row();
        assert_eq!(
            app.shortcuts.media_row.action(f4),
            Some(Media::Desktop(DesktopKey::Mail))
        );
        app.hardware.receiver_slots.insert(receiver, slots(0)?);
        app.refresh_media_row();
        assert!(app.shortcuts.media_row.keys.is_empty());
        app.hardware.connected.push(wired);
        app.refresh_media_row();
        assert_eq!(app.shortcuts.media_row.owner.as_ref().unwrap().0.pid, wired);
        app.hardware.receiver_slots.insert(receiver, slots(1)?);
        app.refresh_media_row();
        assert!(app.shortcuts.media_row.keys.is_empty());
        app.hardware.connected = vec![receiver];
        app.hardware.receiver_slots.clear();
        app.refresh_media_row();
        assert!(app.shortcuts.media_row.keys.is_empty());
        Ok(())
    }

    #[test]
    fn only_an_explicit_choice_reserves_media_keys_on_a_live_blade() -> anyhow::Result<()> {
        let pid = 0x2b7;
        let dir = tempfile::tempdir()?;
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        app.test_desktop(&dir);
        let profile = app.library.products.entry(pid).or_default();
        let name = profile.selected.clone();
        let label = "Function Key Primary";
        let k = preference_key("Customize", label, label);
        profile
            .preferences
            .entry(name.clone())
            .or_default()
            .insert(k.clone(), Preference::Choice("Multimedia Keys".into()));
        app.hardware.connected = vec![pid];
        app.hardware.inventory_current = true;
        let unit = Unit::new(pid, b"internal", 1);
        app.hardware.arrivals.insert(pid, unit);
        app.refresh_media_row();
        assert!(app.shortcuts.media_row.keys.is_empty());
        assert!(app.approve_media(pid, name.clone(), true));
        app.refresh_media_row();
        assert_eq!(app.shortcuts.media_row.keys.len(), 11);
        let key = |n: u8| Chord {
            usage: 57 + n,
            mods: 0,
        };
        assert_eq!(
            app.shortcuts.media_row.action(key(1)),
            Some(Media::Consumer(226))
        );
        assert_eq!(
            app.shortcuts.media_row.action(key(8)),
            Some(Media::Screen(false))
        );
        assert_eq!(
            app.shortcuts.media_row.action(key(11)),
            Some(Media::Keyboard(backlight::Action::Up))
        );
        assert!(!app.shortcuts.media_row.keys.contains(&key(12)));

        // Use the idle test worker's no-op ID to simulate a pending read.
        // No system shortcuts are registered and no control is opened.
        app.pending = Some(app.worker.submit(Job::StopPairing)?);
        app.media_backlight(
            &ctx,
            key(11),
            std::time::Instant::now(),
            (unit, name.clone()),
            backlight::Action::Up,
        );
        app.pending = None;
        let waiting = app.shortcuts.waiting.front().unwrap();
        assert!(waiting.still_assigned(&app));
        assert!(app.global_links().is_empty());
        assert!(!app.current_media_backlight(&(unit, "Another profile".into()), &waiting.link));
        app.hardware
            .arrivals
            .insert(pid, Unit::new(pid, b"internal", 2));
        assert!(!waiting.still_assigned(&app));
        app.refresh_media_row();
        assert!(app.shortcuts.waiting.is_empty());

        app.hardware.arrivals.insert(pid, unit);
        app.hardware.lighting_excluded.insert(unit.folder());
        app.refresh_media_row();
        assert_eq!(app.shortcuts.media_row.keys.len(), 9);
        assert_eq!(
            app.shortcuts.media_row.action(key(9)),
            Some(Media::Screen(true))
        );
        assert_eq!(app.shortcuts.media_row.action(key(10)), None);
        app.hardware.lighting_excluded.clear();
        #[cfg(windows)]
        {
            use crate::catalog::dynamic_lighting::Owner;
            for owner in [Owner::Windows, Owner::Unverified] {
                app.hardware.owners.insert(pid, owner);
                app.refresh_media_row();
                assert_eq!(app.shortcuts.media_row.keys.len(), 9);
                assert_eq!(app.shortcuts.media_row.action(key(11)), None);
            }
            app.hardware.owners.insert(pid, Owner::App);
        }
        app.refresh_media_row();
        assert_eq!(app.shortcuts.media_row.keys.len(), 11);

        assert!(app.save_global_links(vec![Link {
            chord: key(2),
            action: Destination::Cycle {
                model: WIRED,
                backward: false
            },
            enabled: true,
        }]));
        app.hardware.lighting_disabled = true;
        app.refresh_media_row();
        assert_eq!(app.shortcuts.media_row.keys.len(), 8);
        assert_eq!(app.shortcuts.media_row.action(key(2)), None);
        assert_eq!(app.shortcuts.media_row.action(key(10)), None);
        assert!(app.shortcut_requests(&ctx, false).0.contains(&key(1)));
        app.hardware.arrivals.clear();
        app.refresh_media_row();
        assert!(app.shortcuts.media_row.keys.is_empty());
        assert!(app.media_unavailable(pid).is_none());
        app.hardware.arrivals.insert(pid, unit);
        app.refresh_media_row();
        assert_eq!(app.media_unavailable(pid).unwrap().len(), 3);
        app.library
            .products
            .get_mut(&pid)
            .unwrap()
            .preferences
            .get_mut(&name)
            .unwrap()
            .insert(k, Preference::Choice("Function Keys".into()));
        app.refresh_media_row();
        assert!(app.shortcuts.media_row.keys.is_empty());
        let mut reopened = App::workspace(&ctx);
        reopened.test_desktop(&dir);
        assert!(reopened.media_approved(pid, &name));
        assert!(!reopened.media_approved(pid, "Another profile"));
        assert!(reopened.approve_media(pid, name.clone(), false));
        assert!(!reopened.media_approved(pid, &name));
        Ok(())
    }
}
