use super::*;
use crate::catalog::display::{FAST, Target};

impl App {
    pub(super) fn open_raptor(&mut self, index: usize) {
        let Some(usb) = self.hardware.raptors.usb.get(index).cloned() else {
            return;
        };
        self.switch_raptor(usb, None);
    }

    pub(super) fn switch_raptor(&mut self, target: Target, jump: Option<bool>) {
        if jump.is_none() && self.defer_assignment(assignment::Leave::Raptor(target.clone())) {
            return;
        }
        if self.pending.is_some()
            || self.confirmation.is_some()
            || self.writes.in_progress()
            || self.pair.busy()
        {
            self.info("Finish the current operation before switching monitors.");
            return;
        }
        self.desk.raptor_jump = jump;
        self.send(Job::SelectRaptor(target));
    }

    pub(super) fn raptor_selected(&mut self, target: Target) {
        // The worker has verified this exact port. Retarget before either
        // direct navigation or history can schedule another edit.
        let arrival = self.hardware.raptors.lighting_arrival(Some(&target));
        self.hardware.arrivals.remove(&FAST);
        if let Some(unit) = arrival {
            self.hardware.arrivals.insert(FAST, unit);
        }
        self.reconnect.select_raptor(arrival);
        if self.resume_raptor_jump(&target) {
            return;
        }
        if self.page == Screen::Product
            && self.product.opened(FAST)
            && self.hardware.raptor.as_ref() != Some(&target)
        {
            self.remember_location();
        }
        self.hardware.select_raptor(target);
        self.open_product(FAST);
    }
}

#[test]
fn opening_raptor_cards_preserves_the_active_profile_and_library() {
    let mut app = App::workspace(&Context::default());
    let profiles = app.library.products.entry(FAST).or_default();
    profiles
        .entries
        .insert("Evening".into(), Default::default());
    profiles.selected = "Evening".into();
    let before = app.library.clone();
    for usb in ["1-1", "1-2", "1-1"] {
        app.raptor_selected(usb.into());
        assert_eq!(app.library, before);
        assert!(app.page == Screen::Product);
        assert_eq!(app.hardware.raptor.as_ref().unwrap().usb, usb);
    }
}

#[test]
fn raptor_history_waits_for_the_original_stand_in_both_directions() {
    let mut app = App::workspace(&Context::default());
    let first = Target::from("test-a");
    let second = Target::from("test-b");
    app.hardware.raptors.usb = vec![first.clone(), second.clone()];
    app.raptor_selected(first.clone());
    app.go(Screen::Dashboard);
    app.raptor_selected(second.clone());
    for (forward, expected) in [(false, first), (true, second)] {
        app.jump(forward);
        assert_eq!(app.page, Screen::Dashboard);
        app.jump(forward);
        assert_eq!(app.page, Screen::Dashboard);
        assert!(app.pending.take().is_some());
        app.raptor_selected(expected.clone());
        assert_eq!(app.page, Screen::Product);
        assert_eq!(app.hardware.raptor.as_ref(), Some(&expected));
    }
}

#[test]
fn raptor_tab_switch_remembers_the_previous_stand() {
    let mut app = App::workspace(&Context::default());
    app.hardware.raptors.usb = vec!["test-a".into(), "test-b".into()];
    for usb in ["test-a", "test-b"] {
        app.raptor_selected(usb.into());
    }
    app.jump(false);
    assert!(app.pending.is_some());
    assert_eq!(app.page, Screen::Product);
}

#[test]
fn raptor_disconnect_invalidates_only_the_selected_stand() {
    let mut browser = hardware::Browser::default();
    let mut scan = crate::worker::Inventory {
        usb: vec![FAST],
        ..Default::default()
    };
    scan.raptors.usb = vec!["test-a".into(), "test-b".into()];
    browser.refresh(Ok(scan.clone()), false);
    browser.select_raptor("test-a".into());
    browser.received(
        FAST,
        Ok(vec![(
            crate::catalog::Control::Zone { tx: 31, zone: 5 },
            Ok(crate::catalog::Value::Brightness(123)),
        )]),
    );
    scan.raptors.usb.pop();
    browser.refresh(Ok(scan.clone()), false);
    assert_eq!(browser.readings.len(), 1);
    scan.raptors.usb = vec!["test-b".into()];
    assert_eq!(browser.lost_connections(&scan), [FAST]);
    browser.refresh(Ok(scan), false);
    assert!(browser.readings.is_empty());
    assert!(browser.connected.contains(&FAST));
}

#[test]
fn stand_selection_waits_for_unsaved_assignment() {
    let mut app = App::workspace(&Context::default());
    app.page = Screen::Customize;
    app.desk.assignment = true;
    app.desk.changes.note(&app.action, None, true, true);
    app.hardware.raptors.usb = vec!["first".into(), "second".into()];
    app.open_raptor(1);
    assert!(app.desk.changes.asking());
    assert!(app.hardware.raptor.is_none() && app.pending.is_none());
    assert!(app.assignment_pending());
}
