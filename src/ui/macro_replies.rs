//! A request for macro upload or deletion can outlive its original editor.
//! Check that editor again before offering the user a confirmation.
use super::*;
use crate::{
    catalog::buttons,
    device::DeleteTicket,
    worker::{Assignment, profiles::Local},
};

impl App {
    pub(super) fn review_live_upload(
        &mut self,
        request: Box<buttons::live::Activation>,
        completed: bool,
        resuming: bool,
    ) {
        if completed && self.hardware.message == "Waiting for the device…" {
            self.hardware.message.clear();
        }
        if completed
            && !resuming
            && self.confirmation.is_none()
            && self.current_catalog_activation(&request)
        {
            self.confirm_macro_change(Job::ActivateButtons(request));
        } else {
            self.info("The profile changed. Select it again to review macro uploads.");
        }
    }

    pub(super) fn review_activation_upload(
        &mut self,
        request: Box<Local>,
        completed: bool,
        resuming: bool,
    ) {
        if resuming {
            self.msg = "Select the local profile to review its missing onboard macros.".into();
        } else if completed && self.current_activation(&request) && self.confirmation.is_none() {
            self.confirm_macro_change(Job::Activate(request, true));
        } else {
            self.info("The profile changed. Select it again to review macro uploads.");
        }
    }

    pub(super) fn review_catalog_upload(
        &mut self,
        target: buttons::Target,
        edit: buttons::Edit,
        completed: bool,
    ) {
        if completed && self.confirmation.is_none() && self.current_button_upload(target, &edit) {
            self.remember_button_review(target);
            self.confirmation = Some(Job::Button(target, Some(edit), None));
            self.hardware.message = "Saved locally. The device needs a new macro.".into();
        } else {
            self.info("Saved locally. The device or profile changed. Review this button again.");
        }
    }

    pub(super) fn review_assignment_upload(&mut self, request: Box<Assignment>, completed: bool) {
        if completed
            && self.ready()
            && self.confirmation.is_none()
            && self.current_assignment(&request)
        {
            self.confirm_macro_change(Job::Assign(request, true));
        } else {
            self.info("The profile or connection changed. Save the assignment again to write it.");
        }
    }

    pub(super) fn review_macro_deletion(&mut self, ticket: Box<DeleteTicket>, completed: bool) {
        if !completed || !self.ready() || self.confirmation.is_some() {
            self.msg = "Deletion cancelled. Select the onboard macro again.".into();
        } else if !self.snap.ids.contains(&ticket.id)
            || self
                .snap
                .names
                .get(&ticket.id)
                .is_some_and(|old| old != &ticket.name)
        {
            self.msg = "The onboard macro changed. Refresh the mouse before deleting.".into();
        } else {
            self.msg = "Review the onboard macro before deleting it.".into();
            self.confirm_macro_change(Job::Delete(ticket));
        }
    }

    pub(super) fn onboard_macro_imported(&mut self, id: u16, seq: Sequence) {
        self.editor.loading = false;
        let local = self
            .library
            .macros
            .iter()
            .find(|m| {
                m.name == seq.name
                    && m.resolved(&self.library.macros)
                        .is_ok_and(|s| s.matches_onboard(&seq))
            })
            .cloned();
        let saved = local.is_some();
        self.open_sequence(local.unwrap_or(seq), saved);
        self.editor.onboard = Some(id);
        self.msg = if saved {
            "Matches the local copy.".into()
        } else {
            "Loaded from the mouse. Use Save to keep a local copy.".into()
        };
    }
}
