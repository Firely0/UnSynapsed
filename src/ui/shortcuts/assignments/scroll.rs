//! Horizontal scrolling and held wheel adjustment need a mouse trigger. Reserve
//! its key for the duration of the write, without publishing a global action
//! or a local function-key assignment until the mouse confirms the edit.
use super::*;
use crate::{
    catalog::{buttons, units::Unit},
    product::Profiles,
};

pub(in crate::ui::shortcuts) struct PendingScroll {
    pub(in crate::ui::shortcuts) link: Link,
    target: buttons::Target,
    pub(in crate::ui::shortcuts) unit: Unit,
    generation: u64,
    plate: Option<u8>,
    slot: Option<Slot>,
    active: Option<u8>,
    model: u16,
    revoked: bool,
    before: Option<Profiles>,
    after: Profiles,
}

impl State {
    pub(in crate::ui) fn wait_for_scroll_button(
        &mut self,
        binding: &Binding,
        unavailable: bool,
    ) -> bool {
        self.inline.waiting_for_button = unavailable && self.proposed_scroll(binding);
        self.inline.waiting_for_button
    }
    pub(in crate::ui) fn proposed_scroll(&self, binding: &Binding) -> bool {
        self.inline.link.as_ref().is_some_and(|link| {
            (matches!(link.action, Destination::HorizontalScroll { .. })
                || link.action.wheel_model().is_some())
                && link.chord.binding() == *binding
        })
    }
}

impl PendingScroll {
    pub(in crate::ui::shortcuts) fn revoke(&mut self) {
        self.revoked = true;
    }
    pub(in crate::ui::shortcuts) fn reserved(&self) -> Option<Chord> {
        (!self.revoked).then_some(self.link.chord)
    }
    fn prepare(app: &App, job: &Job, mut next: Library, key: &str) -> Option<Self> {
        let Job::Button(target, Some(edit), ..) = job else {
            return None;
        };
        let mut link = app.shortcuts.inline.link.clone()?;
        let model = match link.action {
            Destination::HorizontalScroll { model, .. } => model,
            Destination::Sensitivity {
                model,
                action: Adjustment::OnTheFly,
            } => {
                if edit.old[0] == 22 {
                    return None;
                }
                let owner = sensitivity::WheelButton::prepare(
                    app,
                    *target,
                    key,
                    &edit.profile,
                    link.chord,
                )?;
                link.action = Destination::WheelButton(Box::new(owner));
                model
            }
            _ => return None,
        };
        let p = PRODUCTS.get(&target.pid)?;
        let after = next.products.remove(&model)?;
        let assignment = after.entries.get(&after.selected)?[usize::from(target.shift)].get(key)?;
        let input = p.layout().buttons.iter().find(|b| b.id == key)?;
        let active = app.active_catalog_slot(target.pid);
        let slot = app.switching.identities.get(&target.pid).cloned();
        let slots = crate::catalog::onboard::spec(target.pid).map_or(1, |s| s.slots);
        if app.pending.is_some()
            || app.shortcuts.scroll.is_some()
            || app.closing
            || app.stopped
            || app.exit_after_io
            || app.hardware.inventory_failed()
            || app.devices.desktop_unavailable
            || app.switching_busy()
            || app.load_error.is_some()
            || !link.enabled
            || p.family != "Mouse"
            || p.model != model
            || (slots > 1
                && active.is_none_or(|id| {
                    !(1..=slots).contains(&id)
                        || (id > 1
                            && !slot
                                .as_ref()
                                .is_some_and(|s| s.id == id && s.identifies_bank()))
                        || slot.as_ref().is_some_and(|s| s.id != id)
                }))
            || buttons::physical(p, &input.input, &input.view) != Some(target.id)
            || app.hardware.selected != Some(target.pid)
            || !app.hardware.connected.contains(&target.pid)
            || !app.product.current_button(*target, edit.old)
            || app.catalog_preview(target.pid) && !app.live_catalog_profile(target.pid)
            || app.inactive_catalog_edit(job)
            || edit.profile != after.selected
            || edit.binding != link.chord.binding()
            || edit.binding != assignment.binding
            || assignment.name.is_some()
        {
            return None;
        }
        Some(Self {
            link,
            model,
            revoked: false,
            generation: app.input_generation()?,
            target: *target,
            unit: app.hardware.arrival(target.pid)?,
            plate: app.hardware.plates.get(&target.pid).copied(),
            slot,
            active,
            before: app.library.products.get(&model).cloned(),
            after,
        })
    }

    fn reviewed(&self, mut job: Job) -> Job {
        if let Destination::WheelButton(button) = &self.link.action
            && let Job::Button(_, _, review) = &mut job
        {
            *review = Some(button.review(self.generation));
        }
        job
    }

    fn verified(&self, app: &App, reply: &Reply) -> bool {
        let Reply::Button(target, Ok(report), true, _) = reply else {
            return false;
        };
        let pid = self.target.pid;
        target == &self.target
            && !self.revoked
            && app.input_generation() == Some(self.generation)
            && !app.closing
            && !app.stopped
            && !app.exit_after_io
            && !app.hardware.inventory_failed()
            && !app.devices.desktop_unavailable
            && !app.switching_busy()
            && app.load_error.is_none()
            && app.hardware.selected == Some(pid)
            && (!app.catalog_preview(pid) || app.live_catalog_profile(pid))
            && app.hardware.connected.contains(&pid)
            && app.hardware.arrival(pid) == Some(self.unit)
            && app.hardware.plates.get(&pid).copied() == self.plate
            && app.switching.identities.get(&pid) == self.slot.as_ref()
            && app.active_catalog_slot(pid) == self.active
            && app.library.products.get(&self.model) == self.before.as_ref()
            && !matches!(&self.link.action, Destination::WheelButton(b) if !b.current(app))
            && self
                .link
                .chord
                .binding()
                .encode()
                .is_ok_and(|expected| key_action(*report) == key_action(expected))
            && app.find_chord(&self.link.action, Some(self.link.chord)) == Some(self.link.chord)
    }

    fn proposal(self, app: &App, reply: &Reply) -> Option<(Library, Vec<Link>)> {
        if !self.verified(app, reply) {
            return None;
        }
        let mut links = app.global_links().to_vec();
        links.push(self.link);
        let mut next = app.library.clone();
        next.products.insert(self.model, self.after);
        Some((next, links))
    }

    fn publish(self, app: &mut App, reply: &Reply) -> bool {
        let wheel = self
            .link
            .action
            .wheel_model()
            .is_some()
            .then(|| (self.link.clone(), self.unit));
        #[cfg(target_os = "linux")]
        if crate::hotkeys::wayland::session()
            && let Some(kind) = self.link.action.portal_kind()
            && !app.shortcuts.registry.approved(self.link.chord, kind)
        {
            return false;
        }
        let Some((next, links)) = self.proposal(app, reply) else {
            return false;
        };
        if !app.reserve_new_links(&links) {
            return false;
        }
        if !Self::save(app, next, links, App::update_library) {
            return false;
        }
        if let Some((link, unit)) = wheel {
            app.record_wheel_read(link, unit, true, reply);
        }
        true
    }

    fn save(
        app: &mut App,
        next: Library,
        links: Vec<Link>,
        mut update: impl FnMut(&mut App, Library) -> bool,
    ) -> bool {
        // Publish last. A failed preferences save must not strand a new
        // local key. Use the normal conflict checks for rollback too.
        let before = app.library.clone();
        if !update(app, next) {
            return false;
        }
        if app.save_global_links(links) {
            return true;
        }
        if !update(app, before) {
            app.info("No shortcut was added. Check the local profile and read the mouse button before retrying.");
        }
        false
    }
}

impl App {
    pub(in crate::ui) fn start_scroll_save(
        &mut self,
        job: Option<Job>,
        next: Library,
        key: &str,
    ) -> bool {
        if let Some(Job::Button(target, Some(edit), ..)) = &job
            && self
                .shortcuts
                .inline
                .link
                .as_ref()
                .is_some_and(|l| l.action.wheel_model().is_some())
        {
            if edit.old[0] == 22 {
                self.info(buttons::WHEEL_REPLACES_TURN);
                return false;
            }
            if Sensor::new(target.pid).is_some_and(|s| self.fly_shared_source(s)) {
                self.info("This receiver can’t identify the wheel. Use the DPI slider or DPI up and down.");
                return false;
            }
        }
        let Some((pending, job)) =
            job.and_then(|job| Some((PendingScroll::prepare(self, &job, next, key)?, job)))
        else {
            self.info("Read the button on the active mouse before saving this shortcut.");
            return false;
        };
        let Some(links) = self.checked_button_link(&pending.link) else {
            return false;
        };
        if !self.reserve_new_links(&links) {
            return false;
        }
        self.send_catalog_button(pending.reviewed(job));
        if self.pending.is_none() {
            self.restore_shortcut_keys();
            return false;
        }
        self.shortcuts.scroll = Some(Box::new(pending));
        true
    }

    // Only called on completion of this workspace's one foreground job.
    pub(in crate::ui) fn finish_scroll_save(&mut self, reply: &Reply) -> bool {
        self.finish_wheel_read(reply);
        let Some(pending) = self.shortcuts.scroll.take() else {
            return true;
        };
        let revoked = pending.revoked;
        let saved = pending.publish(self, reply);
        if !revoked && !self.closing && !self.stopped && !self.exit_after_io {
            self.restore_shortcut_keys();
        }
        if saved {
            return true;
        }
        if matches!(reply, Reply::Button(_, Err(_), true, _)) {
            // Keep the original diagnostic, including any layer refusal.
            return true;
        }
        self.hardware.message =
            "No scroll shortcut was added. Read the button before retrying.".into();
        if self.desk.message.is_none() {
            self.info(self.hardware.message.clone());
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::product::Assignment;

    // Keep publication separate. These tests never register a desktop
    // shortcut, submit a hardware request or save to the user's library.
    fn proposed(pid: u16, id: u8) -> (App, Job, Library, &'static str) {
        let mut app = App::workspace(&Context::default());
        let model = PRODUCTS[&pid].model;
        app.open_product(pid);
        app.hardware.connected.push(pid);
        app.hardware
            .arrivals
            .insert(pid, Unit::new(pid, b"mouse", 1));
        app.hardware.plates.insert(pid, 12);
        app.switching.observed.insert(pid, 2);
        app.switching.identities.insert(
            pid,
            Slot {
                id: 2,
                label: "Example".into(),
                identity: Some([1; 16]),
            },
        );
        let target = buttons::Target {
            pid,
            id,
            shift: false,
        };
        let old = Binding {
            value: id.into(),
            ..Binding::new(ActionKind::Mouse)
        }
        .encode()
        .unwrap();
        app.receive_catalog_button(target, Ok(old), false, None);
        let binding = app
            .propose(Destination::HorizontalScroll {
                model,
                right: id == 10,
            })
            .unwrap();
        assert!(app.shortcuts.proposed_scroll(&binding));
        let key = if id == 9 { "ScrollUp" } else { "ScrollDown" };
        let mut next = app.library.clone();
        let set = next.products.entry(model).or_default();
        set.entries.get_mut(&set.selected).unwrap()[0].insert(
            key.into(),
            Assignment {
                binding: binding.clone(),
                name: None,
            },
        );
        let job = Job::Button(
            target,
            Some(buttons::Edit {
                old,
                binding,
                sequence: None,
                profile: set.selected.clone(),
                upload: None,
                overlay: None,
            }),
            None,
        );
        (app, job, next, key)
    }

    #[test]
    fn naga_scroll_requires_a_verified_write_for_the_selected_button() {
        for pid in [0x8f, 0x90] {
            for id in [9, 10] {
                let (mut app, job, next, key) = proposed(pid, id);
                let candidate = || PendingScroll::prepare(&app, &job, next.clone(), key).unwrap();
                let target = candidate().target;
                let report = candidate().link.chord.binding().encode().unwrap();
                assert_eq!(report[0], 2); // keyboard function, not a mouse action
                assert!((104..=115).contains(&report[3]));
                let same = Reply::Button(target, Ok(report), true, None);
                let (profile, links) = candidate().proposal(&app, &same).unwrap();
                assert_eq!(profile, next);
                assert_eq!(links, [candidate().link]);
                for reply in [
                    Reply::Button(
                        target,
                        Err("Cannot distinguish Standard and HyperShift".into()),
                        true,
                        None,
                    ),
                    Reply::Button(target, Ok(report), false, None),
                    Reply::Button(
                        buttons::Target {
                            shift: true,
                            ..target
                        },
                        Ok(report),
                        true,
                        None,
                    ),
                    Reply::Button(buttons::Target { id: 52, ..target }, Ok(report), true, None),
                    Reply::Button(target, Ok([2, 2, 0, 4, 0, 0, 0]), true, None),
                ] {
                    assert!(candidate().proposal(&app, &reply).is_none());
                }
                assert!(!app.start_scroll_save(None, next, key));
                assert!(app.hardware.connected.contains(&pid));
                assert!(app.shortcuts.scroll.is_none() && app.global_links().is_empty());
                assert!(app.pending.is_none() && app.library.products.is_empty());
            }
        }
    }

    #[test]
    fn an_unknown_or_blank_named_bank_cannot_authorize_a_live_button_save() {
        let pid = 0x90;
        let (mut app, job, next, key) = proposed(pid, 9);
        for identity in [None, Some([0; 16]), Some([255; 16])] {
            app.switching.identities.get_mut(&pid).unwrap().identity = identity;
            assert!(PendingScroll::prepare(&app, &job, next.clone(), key).is_none());
        }
        app.switching.observed.insert(pid, 1);
        app.switching
            .identities
            .insert(pid, Slot::named(1, "Default"));
        let saved = PendingScroll::prepare(&app, &job, next, key).unwrap();
        assert!(matches!(saved.reviewed(job), Job::Button(_, Some(_), None)));
    }

    #[test]
    fn late_scroll_reply_rechecks_arrival_slot_plate_profile_and_shortcut() {
        let pid = 0x90;
        let (mut app, job, next, key) = proposed(pid, 9);
        let candidate = |a: &App| PendingScroll::prepare(a, &job, next.clone(), key).unwrap();
        let trigger = candidate(&app).link.chord;
        let reply = Reply::Button(
            candidate(&app).target,
            Ok(trigger.binding().encode().unwrap()),
            true,
            None,
        );
        let saved = candidate(&app);
        app.hardware
            .arrivals
            .insert(pid, Unit::new(pid, b"mouse", 2));
        assert!(saved.proposal(&app, &reply).is_none());
        let saved = candidate(&app);
        app.switching.identities.insert(
            pid,
            Slot {
                id: 2,
                label: "Different".into(),
                identity: Some([2; 16]),
            },
        );
        assert!(saved.proposal(&app, &reply).is_none());
        let saved = candidate(&app);
        app.switching.observed.insert(pid, 3);
        assert!(saved.proposal(&app, &reply).is_none());
        app.switching.observed.insert(pid, 2);
        let saved = candidate(&app);
        app.hardware.plates.insert(pid, 6);
        assert!(saved.proposal(&app, &reply).is_none());
        let saved = candidate(&app);
        app.library.products.insert(0x8f, Profiles::default());
        assert!(saved.proposal(&app, &reply).is_none());
        let saved = candidate(&app);
        app.shortcuts
            .unavailable
            .insert(Chord { mods: 2, ..trigger });
        assert!(saved.proposal(&app, &reply).is_none());
        assert!(app.global_links().is_empty() && app.pending.is_none());
    }

    #[cfg(any(windows, target_os = "macos"))]
    fn wheel_proposal() -> (App, Job, Library, &'static str) {
        wheel_proposal_on(0x90)
    }
    #[cfg(any(windows, target_os = "macos"))]
    fn wheel_proposal_on(pid: u16) -> (App, Job, Library, &'static str) {
        let p = &PRODUCTS[&pid];
        let (mut app, _, _, _) = proposed(pid, 9);
        let (button, id) = p
            .layout()
            .buttons
            .iter()
            .find_map(|b| {
                let id = buttons::physical(p, &b.input, &b.view)?;
                App::wheel_button_input(p, b, false).then_some((b.id.as_str(), id))
            })
            .unwrap();
        let target = buttons::Target {
            pid,
            id,
            shift: false,
        };
        let old = Binding {
            value: 4,
            ..Binding::new(ActionKind::Mouse)
        }
        .encode()
        .unwrap();
        app.receive_catalog_button(target, Ok(old), false, None);
        let binding = app.propose_software_fly(p).unwrap();
        assert!(app.shortcuts.proposed_scroll(&binding));
        let mut next = app.library.clone();
        let set = next.products.entry(p.model).or_default();
        set.entries.get_mut(&set.selected).unwrap()[0].insert(
            button.into(),
            Assignment {
                binding: binding.clone(),
                name: None,
            },
        );
        let job = Job::Button(
            target,
            Some(buttons::Edit {
                old,
                binding,
                sequence: None,
                profile: set.selected.clone(),
                upload: None,
                overlay: None,
            }),
            None,
        );
        (app, job, next, button)
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn a_shared_receiver_revokes_the_save_and_receipt_even_between_ticks() {
        let dir = tempfile::tempdir().unwrap();
        let pid = 0xa8;
        let receiver = 0xcf;
        let unit = Unit::new(receiver, b"receiver", 1);
        let (mut app, job, next, key) = wheel_proposal_on(pid);
        app.test_desktop(&dir);
        app.hardware.connected.push(receiver);
        app.hardware.radios.insert(pid, receiver);
        app.hardware.arrivals.remove(&pid);
        app.hardware.arrivals.insert(receiver, unit);
        let scan = |app: &mut App, shared: bool| {
            let mut link = unsynapsed_engine::simulation::dock(if shared {
                [2, 1, 0, 0xa8, 0, 2, 0x5c]
            } else {
                [2, 1, 0, 0xa8, 0, 255, 255]
            });
            link.pid = receiver;
            app.hardware.receiver_slots.insert(
                receiver,
                crate::pairing::Inventory::read(&mut link).unwrap(),
            );
            app.retain_wheel_sources();
        };
        scan(&mut app, false);
        let saved = PendingScroll::prepare(&app, &job, next.clone(), key).unwrap();
        let target = saved.target;
        let link = saved.link.clone();
        let report = link.chord.binding().encode().unwrap();
        let reply = Reply::Button(target, Ok(report), true, None);
        app.shortcuts.scroll = Some(Box::new(saved));
        scan(&mut app, true);
        assert!(PendingScroll::prepare(&app, &job, next.clone(), key).is_none());
        scan(&mut app, false);
        assert!(!app.shortcuts.scroll.take().unwrap().verified(&app, &reply));

        let saved = PendingScroll::prepare(&app, &job, next, key).unwrap();
        let (after, links) = saved.proposal(&app, &reply).unwrap();
        assert!(PendingScroll::save(&mut app, after, links, |a, lib| {
            a.library = lib;
            true
        }));
        app.record_wheel_read(link.clone(), unit, true, &reply);
        assert!(app.shortcuts.wheel_readings.verified(&link, unit));
        scan(&mut app, true);
        scan(&mut app, false);
        assert!(!app.shortcuts.wheel_readings.verified(&link, unit));

        let read = Reply::Button(target, Ok(report), false, None);
        app.begin_wheel_read(&mut Job::Button(target, None, None));
        scan(&mut app, true);
        scan(&mut app, false);
        app.finish_wheel_read(&read);
        assert!(!app.shortcuts.wheel_readings.verified(&link, unit));
        app.begin_wheel_read(&mut Job::Button(target, None, None));
        app.finish_wheel_read(&read);
        assert!(app.shortcuts.wheel_readings.verified(&link, unit));
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn a_stored_turn_stops_the_wheel_proposal_before_reserving_a_key() {
        let (mut app, mut job, next, key) = wheel_proposal();
        let Job::Button(_, Some(edit), _) = &mut job else {
            unreachable!()
        };
        edit.old = [22, 4, 1, 7, 208, 0, 0];
        assert!(!app.start_scroll_save(Some(job), next, key));
        assert!(app.pending.is_none() && app.shortcuts.scroll.is_none());
        assert!(app.global_links().is_empty() && app.library.products.is_empty());
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn customize_carries_a_bank_and_generation_for_a_new_wheel_receipt() {
        let (mut app, job, next, button) = wheel_proposal();
        app.hybrid_power_changed(false, 4);
        let saved = PendingScroll::prepare(&app, &job, next, button).unwrap();
        let mut job = saved.reviewed(job);
        app.begin_wheel_read(&mut job);
        assert!(matches!(job, Job::Button(target, Some(_), Some(review))
            if review.key.as_ref() == app.switching.identities.get(&target.pid)
                && review.power_generation == 4));
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn wheel_requires_one_matching_live_write_and_an_uninterrupted_workspace() {
        let (mut app, job, next, button) = wheel_proposal();
        let pending = |app: &App| PendingScroll::prepare(app, &job, next.clone(), button);
        let saved = pending(&app).unwrap();
        let target = saved.target;
        let binding = saved.link.chord.binding();
        let report = binding.encode().unwrap();
        let reply = Reply::Button(target, Ok(report), true, None);
        assert!(matches!(saved.link.action, Destination::WheelButton(_)));
        assert!(saved.verified(&app, &reply));
        assert!(app.shortcuts.wait_for_scroll_button(&binding, true));
        assert!(!app.commit_button_link(Some(&binding), None));
        assert!(!app.start_scroll_save(None, next.clone(), button));
        assert!(!app.shortcuts.wait_for_scroll_button(&binding, false));
        for reply in [
            Reply::Button(target, Err("write failed".into()), true, None),
            Reply::Button(target, Ok(report), false, None),
            Reply::Button(
                buttons::Target {
                    shift: true,
                    ..target
                },
                Ok(report),
                true,
                None,
            ),
            Reply::Button(buttons::Target { id: 9, ..target }, Ok(report), true, None),
            Reply::Button(target, Ok([2, 2, 0, 4, 0, 0, 0]), true, None),
        ] {
            assert!(!saved.verified(&app, &reply));
        }
        app.product.preview = true;
        assert!(!saved.verified(&app, &reply) && pending(&app).is_none());
        app.product.preview = false;
        app.hardware.arrivals.remove(&target.pid);
        assert!(!saved.verified(&app, &reply) && pending(&app).is_none());
        app.hardware
            .arrivals
            .insert(target.pid, Unit::new(target.pid, b"mouse", 2));
        assert!(!saved.verified(&app, &reply));
        let saved = pending(&app).unwrap();
        app.switching
            .identities
            .get_mut(&target.pid)
            .unwrap()
            .identity = None;
        assert!(!saved.verified(&app, &reply) && pending(&app).is_none());
        app.switching
            .identities
            .get_mut(&target.pid)
            .unwrap()
            .identity = Some([2; 16]);
        assert!(!saved.verified(&app, &reply));
        let saved = pending(&app).unwrap();
        app.shortcuts.scroll = Some(Box::new(saved));
        assert!(app.available_chords().contains(&Chord {
            usage: binding.value as u8,
            mods: 0
        }));
        assert!(app.global_links().is_empty());
        app.shortcuts.suspend();
        assert!(app.available_chords().is_empty());
        assert!(!app.finish_scroll_save(&reply));
        assert!(app.shortcuts.scroll.is_none() && app.global_links().is_empty());
        assert!(app.pending.is_none() && app.library.products.is_empty());
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn a_saved_wheel_binding_follows_only_the_verified_mouse_button_and_profile() {
        use crate::product::Preference;
        let dir = tempfile::tempdir().unwrap();
        let (mut app, job, next, button) = wheel_proposal();
        app.test_desktop(&dir);
        let saved = PendingScroll::prepare(&app, &job, next, button).unwrap();
        let target = saved.target;
        let link = saved.link.clone();
        let unit = saved.unit;
        let model = saved.model;
        let reply = Reply::Button(
            target,
            Ok(link.chord.binding().encode().unwrap()),
            true,
            None,
        );
        let (after, links) = saved.proposal(&app, &reply).unwrap();
        assert!(Link::valid(&links));
        assert!(PendingScroll::save(&mut app, after, links, |a, lib| {
            a.library = lib;
            true
        }));
        app.record_wheel_read(link.clone(), unit, true, &reply);
        assert_eq!(app.available_chords().contains(&link.chord), cfg!(windows));
        let prior = app.library.clone();
        let (mut loaded, _, _, _) = wheel_proposal();
        loaded.test_desktop(&dir);
        loaded.reset_assignment_link();
        assert_eq!(loaded.global_links(), std::slice::from_ref(&link));
        assert!(!loaded.fly_link(model, &link));
        loaded.library = prior.clone();
        assert!(loaded.fly_link(model, &link));
        assert!(sensitivity::fly_enabled(&loaded, model));
        // The live edit might never have been stored onboard. Neither loading
        // nor a spontaneous/unrelated reply can authorize the saved trigger.
        let verified = Reply::Button(
            target,
            Ok(link.chord.binding().encode().unwrap()),
            false,
            None,
        );
        let read = || Job::Button(target, None, None);
        assert!(!loaded.available_chords().contains(&link.chord));
        loaded.finish_wheel_read(&verified);
        assert!(!loaded.available_chords().contains(&link.chord));
        for invalid in [
            Reply::Button(target, Err("missing button".into()), false, None),
            Reply::Button(target, Ok([2, 2, 0, 4, 0, 0, 0]), false, None),
            Reply::Button(
                buttons::Target {
                    shift: true,
                    ..target
                },
                Ok(link.chord.binding().encode().unwrap()),
                false,
                None,
            ),
            reply,
        ] {
            loaded.begin_wheel_read(&mut read());
            loaded.finish_wheel_read(&invalid);
            assert!(!loaded.available_chords().contains(&link.chord));
        }
        let mut job = read();
        loaded.begin_wheel_read(&mut job);
        assert!(matches!(job, Job::Button(_, None, Some(review))
            if review.key == loaded.sensitivity_scope(Sensor::new(target.pid).unwrap()).unwrap().key
                && Some(review.power_generation) == loaded.input_generation()));
        loaded.finish_wheel_read(&verified);
        assert_eq!(
            loaded.available_chords().contains(&link.chord),
            cfg!(windows)
        );
        let profiles = loaded.library.products.get_mut(&model).unwrap();
        let name = profiles.selected.clone();
        profiles
            .preferences
            .entry(name.clone())
            .or_default()
            .insert(sensitivity::FLY_ENABLED.into(), Preference::Toggle(false));
        assert!(!sensitivity::fly_enabled(&loaded, model));
        assert!(!loaded.available_chords().contains(&link.chord));
        let profiles = loaded.library.products.get_mut(&model).unwrap();
        profiles.selected = "Copy".into();
        profiles
            .entries
            .insert("Copy".into(), profiles.entries[&name].clone());
        assert!(!sensitivity::fly_enabled(&loaded, model));
        let profiles = loaded.library.products.get_mut(&model).unwrap();
        profiles
            .preferences
            .entry("Copy".into())
            .or_default()
            .insert(sensitivity::FLY_ENABLED.into(), Preference::Toggle(true));
        assert!(sensitivity::fly_enabled(&loaded, model));
        assert!(!loaded.available_chords().contains(&link.chord));
        loaded.library = prior.clone();
        let layers = loaded
            .library
            .products
            .get_mut(&model)
            .unwrap()
            .entries
            .get_mut(&name)
            .unwrap();
        layers.swap(0, 1);
        assert!(!loaded.fly_link(model, &link));
        loaded.library = prior.clone();
        loaded.hardware.plates.insert(target.pid, 6);
        assert!(!loaded.fly_link(model, &link));
        loaded.hardware.plates.insert(target.pid, 12);
        loaded.begin_wheel_read(&mut read());
        loaded
            .hardware
            .arrivals
            .insert(target.pid, Unit::new(target.pid, b"other", 1));
        assert!(!loaded.fly_link(model, &link));
        loaded
            .hardware
            .arrivals
            .insert(target.pid, Unit::new(target.pid, b"mouse", 2));
        assert!(loaded.fly_link(model, &link));
        loaded.finish_wheel_read(&verified);
        assert!(!loaded.available_chords().contains(&link.chord));
        loaded.begin_wheel_read(&mut read());
        loaded.finish_wheel_read(&verified);
        assert_eq!(
            loaded.available_chords().contains(&link.chord),
            cfg!(windows)
        );
        loaded
            .switching
            .identities
            .get_mut(&target.pid)
            .unwrap()
            .identity = Some([2; 16]);
        assert!(!loaded.fly_link(model, &link));
        assert_eq!(loaded.library, prior);
    }

    #[cfg(windows)]
    #[test]
    fn a_power_generation_change_revokes_active_and_in_flight_wheel_ownership() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, job, next, button) = wheel_proposal();
        app.test_desktop(&dir);
        let pending = || PendingScroll::prepare(&app, &job, next.clone(), button).unwrap();
        let saved = pending();
        let target = saved.target;
        let link = saved.link.clone();
        let unit = saved.unit;
        let report = link.chord.binding().encode().unwrap();
        let reply = Reply::Button(target, Ok(report), true, None);
        app.shortcuts.scroll = Some(Box::new(pending()));
        app.hybrid_power_changed(false, 1);
        assert!(!app.finish_scroll_save(&reply));
        assert!(app.global_links().is_empty() && app.library.products.is_empty());
        assert!(saved.proposal(&app, &reply).is_none());
        // A fresh, explicit verification in the new generation can own input.
        let saved = PendingScroll::prepare(&app, &job, next, button).unwrap();
        let (after, links) = saved.proposal(&app, &reply).unwrap();
        assert!(PendingScroll::save(&mut app, after, links, |a, lib| {
            a.library = lib;
            true
        }));
        app.record_wheel_read(link.clone(), unit, true, &reply);
        app.shortcuts.sensitivity = app.active_shortcuts().1;
        assert!(app.shortcuts.sensitivity.contains_key(&link.chord));
        app.hybrid_power_changed(false, 1);
        assert!(app.shortcuts.sensitivity.contains_key(&link.chord));
        app.hybrid_power_changed(false, 2);
        assert!(!app.shortcuts.sensitivity.contains_key(&link.chord));
        assert!(app.available_chords().is_empty());
        app.begin_wheel_read(&mut Job::Button(target, None, None));
        app.hybrid_power_changed(true, 3);
        assert!(
            app.sensitivity_scope(Sensor::new(target.pid).unwrap())
                .is_none()
        );
        app.hybrid_power_changed(false, 3);
        let read = Reply::Button(target, Ok(report), false, None);
        app.finish_wheel_read(&read);
        assert!(app.available_chords().is_empty());
        app.begin_wheel_read(&mut Job::Button(target, None, None));
        app.finish_wheel_read(&read);
        assert!(app.available_chords().contains(&link.chord));
    }

    #[test]
    fn failed_preferences_save_rolls_back_the_library_and_never_publishes_the_key() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, job, next, key) = proposed(0x90, 9);
        app.test_desktop(&dir);
        let saved = PendingScroll::prepare(&app, &job, next.clone(), key).unwrap();
        let links = vec![saved.link];
        let before = app.library.clone();
        let path = dir.path().join("desktop.json");
        std::fs::write(&path, b"unreadable").unwrap();
        let mut attempts = Vec::new();
        assert!(!PendingScroll::save(
            &mut app,
            next.clone(),
            links.clone(),
            |app, lib| {
                attempts.push(lib.clone());
                app.library = lib;
                true
            }
        ));
        assert_eq!(attempts, [next.clone(), before.clone()]);
        assert_eq!(app.library, before);
        assert!(app.global_links().is_empty());
        assert_eq!(std::fs::read(&path).unwrap(), b"unreadable");
        assert!(!PendingScroll::save(&mut app, next, links, |_, _| false));
        assert_eq!(app.library, before);
        assert!(app.global_links().is_empty());
    }
}
