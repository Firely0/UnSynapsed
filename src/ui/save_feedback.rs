//! Save results belong to the reviewed editor. Never infer a hardware
//! response from a saved profile, or let feedback trigger another write.
use super::*;
use crate::catalog::{
    Change, Control, PRODUCTS, Readback, Readings, Value, WriteEvidence, buttons, units::Unit,
};
use crate::device::{Difference, SaveResult};
use std::time::Instant;

#[derive(Default)]
pub(super) struct State {
    pending: Option<Request>,
    // A temporarily missing endpoint can return with the same identifiers.
    // Once lost, the evidence for this request cannot become valid again.
    expired: bool,
    last: Option<Receipt>,
    // The open button drawer or its follow-up review can outlive a request.
    button: Option<(buttons::Target, Scope)>,
    // Keep the same editor from a profile read through explicit confirmation.
    profile_review: Option<Scope>,
    macro_review: Option<Scope>,
    // Different edits on the same control can have identical values and timestamps.
    revision: u64,
}

#[derive(PartialEq, Eq)]
enum Editor {
    Catalog(control_target::Target),
    Dedicated {
        pid: u16,
        target: Target,
        unit: Option<Unit>,
        profile: Option<String>,
        slot_id: u8,
        slot: Option<Slot>,
        local: bool,
    },
}

struct Scope {
    editor: Editor,
    source: games::Source,
    plate: Option<u8>,
}

impl Scope {
    fn catalog(app: &App, pid: u16) -> Self {
        Self {
            editor: Editor::Catalog(app.control_target(pid)),
            source: games::Source::capture(app, PRODUCTS[&pid].model, pid),
            plate: app.hardware.plates.get(&pid).copied(),
        }
    }

    fn dedicated(app: &App, target: Target) -> Self {
        Self {
            editor: Editor::Dedicated {
                pid: app.pid,
                target,
                unit: app.hardware.arrival(app.pid),
                profile: app.editing_profile(target).map(str::to_owned),
                // A dock edit through the paired mouse is bound to the
                // reviewed mouse profile even though the dock has no slots.
                slot_id: app.snap.slot,
                slot: app.current_mouse_slot(),
                local: target == Target::Mouse && app.live_mouse(),
            },
            source: games::Source::capture(app, WIRED, app.pid),
            plate: app.hardware.plates.get(&app.pid).copied(),
        }
    }

    fn pid(&self) -> u16 {
        match &self.editor {
            Editor::Catalog(t) => t.pid,
            Editor::Dedicated { pid, .. } => *pid,
        }
    }

    fn connected_to_same_unit(&self, app: &App) -> bool {
        let pid = self.pid();
        // A receiver can remain attached while the reviewed child changes.
        let model = match self.editor {
            Editor::Catalog(_) => PRODUCTS[&pid].model,
            Editor::Dedicated { .. } => WIRED,
        };
        !app.hardware.inventory_failed()
            && games::Source::capture(app, model, pid) == self.source
            && app.hardware.plates.get(&pid).copied() == self.plate
            && match &self.editor {
                Editor::Catalog(t) => {
                    t.unit == app.hardware.arrival(pid)
                        && t.radio == app.hardware.radios.get(&pid).copied()
                }
                Editor::Dedicated { unit, .. } => {
                    pid == app.pid && *unit == app.hardware.arrival(pid)
                }
            }
    }

    fn current(&self, app: &App) -> bool {
        if !self.connected_to_same_unit(app) {
            return false;
        }
        match &self.editor {
            Editor::Catalog(t) => app.control_target(t.pid) == *t,
            Editor::Dedicated { target, .. } => Self::dedicated(app, *target).editor == self.editor,
        }
    }

    // A keyboard can answer the active bank and its level but decline
    // the optional profile header. Both backlight paths guard the bank
    // around the GET and compare the exact raw level. That confirms this
    // edit only. Reconnect still needs the full key in restore::Edit::pin.
    fn current_backlight(&self, outcome: Outcome) -> bool {
        let (Editor::Catalog(t), Outcome::Confirmed(Some((control, Value::Brightness(_))))) =
            (&self.editor, outcome)
        else {
            return false;
        };
        t.verified_unit()
            && t.identity.is_none()
            && control.keyboard_backlight(t.pid)
            && crate::catalog::onboard::spec(t.pid).is_some_and(|spec| {
                spec.slots > 1 && t.slot.is_some_and(|id| (1..=spec.slots).contains(&id))
            })
    }

    fn identified(&self) -> bool {
        match &self.editor {
            Editor::Catalog(t) => {
                t.unit.is_some_and(|u| u.pid == t.radio.unwrap_or(t.pid)) && t.verified_slot()
            }
            Editor::Dedicated {
                target, unit, slot, ..
            } => unit.is_some() && (*target == Target::Dock || slot.is_some()),
        }
    }
}

// Retain only the data needed to compare a reply. In particular no keyboard
// assignments, macro bytes, user text or complete profiles are kept here.
enum Operation {
    Inspect,
    Wheel,
    Oled,
    ReadButton,
    ProfileTransfer,
    ProfileSelection,
    MouseMacro,
    #[cfg(windows)]
    LightingController,
    Switch,
    Controls(Vec<Change>),
    Acknowledge,
    VerifiedQuick,
    StaticColor(u8),
    Button(buttons::Target, Outcome),
    StoredButton(buttons::Target, u8),
    Session,
    Rate(crate::catalog::polling::Rule, u8),
    Dedicated,
    Restore,
}

pub(super) struct Request {
    scope: Scope,
    operation: Operation,
    saved: bool,
}

impl Request {
    fn current(&self, app: &App) -> bool {
        if self.operation.attachment_only() {
            self.scope.connected_to_same_unit(app)
        } else {
            self.scope.current(app)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    Local,
    LocalInput(&'static str),
    Playback,
    AppRule,
    ActiveSlot(u8),
    Stored(u8),
    Live,
    Confirmed(Option<(Control, Value)>),
    Acknowledged,
    NoWrite,
    Unavailable,
    NotSent,
    Uncertain,
    MouseDifference(Difference),
    Different {
        control: Control,
        requested: Value,
        actual: Value,
        saved_rate: Option<(u8, u16)>,
    },
}

/// Only this fixed vocabulary may cross into a shareable device report.
/// In particular, a fresh control panel is not itself proof of a match.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Disposition {
    Discard,
    Ordinary,
    Matched,
    Stored,
    AppRule,
    Acknowledged,
    NoWrite,
    Unavailable,
    NotSent,
    Uncertain,
    Different,
}

impl Outcome {
    fn needs_review(self) -> bool {
        matches!(
            self,
            Self::Different { .. }
                | Self::MouseDifference(_)
                | Self::Uncertain
                | Self::Unavailable
                | Self::NotSent
        )
    }

    fn disposition(self) -> Disposition {
        match self {
            Self::Local | Self::LocalInput(_) | Self::Playback | Self::ActiveSlot(_) => {
                Disposition::Ordinary
            }
            Self::Confirmed(_) | Self::Live => Disposition::Matched,
            Self::Stored(_) => Disposition::Stored,
            Self::AppRule => Disposition::AppRule,
            Self::Acknowledged => Disposition::Acknowledged,
            Self::NoWrite => Disposition::NoWrite,
            Self::Unavailable => Disposition::Unavailable,
            Self::NotSent => Disposition::NotSent,
            Self::Uncertain => Disposition::Uncertain,
            Self::Different { .. } | Self::MouseDifference(_) => Disposition::Different,
        }
    }
}

struct Receipt {
    scope: Scope,
    outcome: Outcome,
    on_disk: bool,
    since: Instant,
}

impl State {
    pub(super) fn revision(&self) -> u64 {
        self.revision
    }

    pub(super) fn is_dedicated_edit(&self) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|r| matches!(r.operation, Operation::Dedicated))
    }

    pub(super) fn begin(&mut self, pending: Option<Request>) {
        if let Some(request) = &pending {
            let supersedes = match request.operation {
                Operation::Restore
                | Operation::Wheel
                | Operation::Oled
                | Operation::ReadButton
                | Operation::ProfileSelection
                | Operation::MouseMacro => false,
                Operation::ProfileTransfer => {
                    self.profile_review = None;
                    false
                }
                #[cfg(windows)]
                Operation::LightingController => false,
                Operation::Inspect => self.last.as_ref().is_some_and(|last| {
                    last.scope.pid() == request.scope.pid() && last.outcome.needs_review()
                }),
                _ => true,
            };
            if supersedes {
                self.last = None;
            }
        }
        self.expired = false;
        self.pending = pending;
    }

    fn record(&mut self, scope: Scope, outcome: Outcome, on_disk: bool) {
        self.revision = self.revision.wrapping_add(1);
        self.last = Some(Receipt {
            scope,
            outcome,
            on_disk,
            since: Instant::now(),
        });
    }
}

impl Operation {
    fn attachment_only(&self) -> bool {
        #[cfg(windows)]
        if matches!(self, Self::LightingController) {
            return true;
        }
        matches!(
            self,
            Self::Inspect | Self::Switch | Self::Wheel | Self::Oled
        )
    }

    fn failure(&self, write: Option<WriteEvidence>) -> Outcome {
        match (write, self) {
            (Some(WriteEvidence::NotSent | WriteEvidence::RuleStopped { sent: false }), _) => {
                Outcome::NotSent
            }
            (Some(WriteEvidence::Sent | WriteEvidence::RuleStopped { sent: true }), _) => {
                Outcome::Unavailable
            }
            (Some(WriteEvidence::Dedicated(diff)), Self::Dedicated | Self::Restore) => {
                Outcome::MouseDifference(diff)
            }
            (Some(WriteEvidence::Different(actual)), Self::Controls(edits))
                if let [c] = edits.as_slice() =>
            {
                Outcome::Different {
                    control: c.control,
                    requested: c.next,
                    actual,
                    saved_rate: None,
                }
            }
            _ => Outcome::Uncertain,
        }
    }

    fn compare(edits: &[Change], rows: &Readings) -> Outcome {
        // A partial read must never verify a multi-zone operation. A known
        // discrepancy is more useful than an unrelated unreadable zone.
        let mut unavailable = edits.is_empty();
        for &edit in edits {
            match edit.readback(rows) {
                Readback::Different { actual, saved_rate } => {
                    return Outcome::Different {
                        control: edit.control,
                        requested: edit.next,
                        actual,
                        saved_rate,
                    };
                }
                Readback::Unavailable => unavailable = true,
                Readback::AppRule if edits.len() == 1 => return Outcome::AppRule,
                Readback::AppRule => unavailable = true,
                Readback::Confirmed => {}
            }
        }
        if unavailable {
            return Outcome::Unavailable;
        }
        Outcome::Confirmed(match edits {
            [edit] => Some((edit.control, edit.next)),
            _ => None,
        })
    }

    fn result(&self, pid: u16, event: &crate::worker::Delivery) -> Option<Outcome> {
        use Reply::*;
        Some(match (self, &event.reply) {
            (Self::Controls(edits), Controls(p, Ok(rows)) | QuickLighting(p, None, Ok(rows)))
                if *p == pid =>
            {
                match Self::compare(edits, rows) {
                    Outcome::Unavailable if event.write == Some(WriteEvidence::NotSent) => {
                        Outcome::NotSent
                    }
                    Outcome::Confirmed(_) if event.write == Some(WriteEvidence::NotSent) => {
                        Outcome::NoWrite
                    }
                    result => result,
                }
            }
            (Self::VerifiedQuick, QuickLighting(p, None, Ok(_))) if *p == pid => {
                if event.write == Some(WriteEvidence::NotSent) {
                    Outcome::NoWrite
                } else {
                    Outcome::Confirmed(None)
                }
            }
            (Self::StaticColor(slot), QuickLighting(p, Some(saved), Ok(_)))
                if *p == pid && slot == saved =>
            {
                Outcome::Stored(*slot)
            }
            (
                Self::Acknowledge,
                UnverifiedLighting(p, _, Ok(_)) | StreamLevel(p, _, Ok(_)) | UsbMode(p, _),
            ) if *p == pid => Outcome::Acknowledged,
            (Self::Button(target, destination), Button(actual, Ok(_), true, _))
                if target == actual =>
            {
                *destination
            }
            (Self::StoredButton(target, expected), ButtonStored(actual, Ok(slot)))
                if target == actual && expected == slot =>
            {
                Outcome::Stored(*slot)
            }
            (Self::Session, Controls(p, Ok(_)) | LightingRule(p, Ok(true))) if *p == pid => {
                Outcome::AppRule
            }
            (Self::Rate(rule, slot), Polling(p, rows, message)) if *p == pid => {
                if message.is_empty() && polling_edit::confirmed_rule(rows, *slot, *rule) {
                    Outcome::AppRule
                } else {
                    self.failure(event.write)
                }
            }
            (Self::Dedicated | Self::Restore, Updated(s, ..) | Activated(_, s, _)) => {
                match s.save? {
                    SaveResult::Matched => Outcome::Confirmed(None),
                    SaveResult::Live => Outcome::Live,
                    SaveResult::Stored(slot) => Outcome::Stored(slot),
                    SaveResult::AppRule => Outcome::AppRule,
                    SaveResult::AppOnly => Outcome::NoWrite,
                    SaveResult::Unconfirmed => Outcome::Uncertain,
                    SaveResult::Different(diff) => Outcome::MouseDifference(diff),
                }
            }
            (
                _,
                Error(_)
                | RateStopped(_)
                | WriteFailed(_)
                | RefreshedAfterError(..)
                | UnconfirmedRate(..)
                | Controls(_, Err(_))
                | UnverifiedLighting(_, _, Err(_))
                | StreamLevel(_, _, Err(_))
                | QuickLighting(_, _, Err(_))
                | Button(_, Err(_), ..)
                | LightingRule(_, Err(_))
                | ButtonStored(_, Err(_)),
            ) => self.failure(event.write),
            // An upload request, review or intermediate reply is not a save.
            _ => return None,
        })
    }
}

impl App {
    pub(super) fn save_request(
        &self,
        job: &Job,
        edit: Option<&automatic::remember::ReplyCheck>,
    ) -> Option<Request> {
        use crate::catalog::onboard::Request as Memory;
        use Operation::*;
        let dedicated = |target| {
            let name = self.editing_profile(target);
            let saved =
                self.library
                    .profiles
                    .iter()
                    .find(|p| p.target == target && Some(p.name.as_str()) == name)
                    .is_some_and(|p| match job {
                        Job::Edit(_, _, _, profile, fields) => edit
                            .is_some_and(|e| e.saved_in(p, fields.sleep.then_some(profile.sleep))),
                        Job::Apply(_, profile, _) => p == profile.as_ref(),
                        Job::Assign(a, _) => {
                            p.maps.get(&a.key) == Some(&a.binding)
                                && p.macro_names.get(&a.key) == a.name.as_ref()
                        }
                        Job::Tracking(_, _, next) => p.has_tracking && p.tracking == *next,
                        _ => false,
                    });
            Some(Request {
                scope: Scope::dedicated(self, target),
                operation: Dedicated,
                saved,
            })
        };
        let (pid, operation) = match job {
            Job::Inspect(pid) => (*pid, Inspect),
            Job::Wheel(pid, _) => (*pid, Wheel),
            Job::Oled(request) => (request.pid, Oled),
            // A controller handoff belongs to the USB attachment, independent
            // of the active profile. Discard late replies after replacement.
            #[cfg(windows)]
            Job::LightingOwner(pid, _) => (*pid, LightingController),
            Job::ReadKeys(pid, _) if *pid == self.pid => {
                return Some(Request {
                    scope: Scope::dedicated(self, Target::Mouse),
                    operation: Inspect,
                    saved: false,
                });
            }
            Job::Switch(ticket) if ticket.mouse => {
                return Some(Request {
                    scope: Scope::dedicated(self, Target::Mouse),
                    operation: Switch,
                    saved: false,
                });
            }
            Job::Switch(ticket) => (ticket.pid, Switch),
            Job::ReviewOnboard(_) | Job::StoreOnboard(_) => {
                return Some(Request {
                    scope: Scope::dedicated(self, Target::Mouse),
                    operation: ProfileTransfer,
                    saved: false,
                });
            }
            // The macro library owns a separate preview for its named copies.
            Job::Memory(Memory::Review(source, ..)) if self.catalog_memory_open(source.pid) => {
                (source.pid, ProfileTransfer)
            }
            Job::Memory(Memory::Store(plan)) => (plan.source.pid, ProfileTransfer),
            Job::Memory(Memory::Inspect(pid)) | Job::SelectMap(pid, ..) => (*pid, ProfileSelection),
            Job::Memory(Memory::Activate(inv, _) | Memory::Keymaps(inv, _)) => {
                (inv.pid, ProfileSelection)
            }
            // A manual live selection can become this computer's restart
            // choice. Background actions have no selected local profile.
            Job::LiveButtons(request) if request.plan.selection().is_some() => {
                (request.plan.pid, ProfileSelection)
            }
            Job::ActivateButtons(request) => (request.plan().pid, ProfileSelection),
            Job::Import(_) | Job::PrepareDelete(_) | Job::Upload(..) | Job::Delete(_) => {
                return Some(Request {
                    scope: Scope::dedicated(self, Target::Mouse),
                    operation: MouseMacro,
                    saved: false,
                });
            }
            Job::Edit(_, _, _, p, f) if f.restoring => {
                return Some(Request {
                    scope: Scope::dedicated(self, p.target),
                    operation: Restore,
                    saved: false,
                });
            }
            Job::Edit(_, _, _, p, _) | Job::Apply(_, p, _) => return dedicated(p.target),
            Job::Assign(..) | Job::Tracking(..) | Job::Activate(..) => {
                return dedicated(Target::Mouse);
            }
            Job::ReviseRate(previous, rule) => (rule.pid, Rate(*rule, previous.slot)),
            Job::Polling(rule, slot) => (rule.pid, Rate(*rule, slot.as_ref().map_or(0, |s| s.id))),
            Job::Change(c) if matches!(c.next, Value::StreamLevel(_) | Value::UsbMode(_)) => {
                (c.pid, Acknowledge)
            }
            Job::Change(c) | Job::ManualRate(c, _) => (c.pid, Controls(vec![*c])),
            Job::QuickLighting(plan) if plan.shared_argb_native() => (plan.pid, VerifiedQuick),
            Job::QuickLighting(plan) if plan.write_only() => (plan.pid, Acknowledge),
            Job::QuickLighting(plan) => (
                plan.pid,
                match plan.storage() {
                    Some(request) => StaticColor(request.slot.id),
                    None => Controls(plan.observed_edits().to_vec()),
                },
            ),
            // A single-button read is pinned to a profile, layer and slot.
            // Unlike Inspect, it cannot discover a different active bank.
            Job::Button(t, None, _) => (t.pid, ReadButton),
            Job::Button(t, Some(edit), _) => (
                t.pid,
                Button(
                    *t,
                    if edit.touches_turn() {
                        Outcome::Stored(1)
                    } else {
                        Outcome::Live
                    },
                ),
            ),
            Job::StoreButton(e) => (e.target().pid, StoredButton(e.target(), e.slot())),
            Job::LightingRule(r) if r.target.is_some() => (r.pid, Session),
            Job::Cooling(r) if r.plan.is_some() => (r.pid, Session),
            Job::Fans(r) => {
                let (plans, before) = r.start.as_ref()?;
                plans.validate(r.pid).ok()?;
                if crate::catalog::vent::session::Request::temporary(r.pid, plans) {
                    (r.pid, Session)
                } else {
                    let mut edits = Vec::new();
                    for (&port, plan) in &plans.channels {
                        let old = *before.get(&port)?;
                        edits.push(Change {
                            pid: r.pid,
                            control: Control::Vent(port),
                            previous: Value::Vent(old),
                            next: Value::Vent(old.target(plan, None).ok()?),
                        });
                    }
                    (r.pid, Controls(edits))
                }
            }
            Job::PowerLight(r) if r.action == crate::catalog::system::follow::Action::Follow => {
                (r.pid, Session)
            }
            _ => return None,
        };
        PRODUCTS.contains_key(&pid).then(|| Request {
            scope: Scope::catalog(self, pid),
            operation,
            saved: match job {
                Job::QuickLighting(plan) => self.saved_quick_lighting(plan),
                Job::Button(t, Some(edit), None) => edit.saved_in(*t, &self.library),
                Job::StoreButton(plan) => plan.matches(&self.library),
                _ => false,
            },
        })
    }

    pub(super) fn remember_button_review(&mut self, target: buttons::Target) {
        self.saves.button = Some((target, Scope::catalog(self, target.pid)));
    }

    // A reviewed macro write can outlive its read, including on a receiver
    // whose USB arrival stays unchanged while its paired mouse changes.
    pub(super) fn confirm_macro_change(&mut self, job: Job) {
        self.saves.macro_review = Some(match &job {
            Job::ActivateButtons(request) => Scope::catalog(self, request.plan().pid),
            _ => Scope::dedicated(self, Target::Mouse),
        });
        self.confirmation = Some(job);
    }

    fn recheck_macro_confirmation(&mut self) {
        let Some(scope) = &self.saves.macro_review else {
            return;
        };
        if !matches!(
            self.confirmation,
            Some(
                Job::ActivateButtons(_)
                    | Job::Activate(_, true)
                    | Job::Assign(_, true)
                    | Job::Upload(..)
                    | Job::Delete(_)
            )
        ) {
            self.saves.macro_review = None;
        } else if self.stopped || !scope.current(self) {
            self.saves.macro_review = None;
            self.confirmation = None;
            let message = "The device or profile changed. Review it again.";
            if matches!(
                self.msg.as_str(),
                "Waiting for device…" | "Review the onboard macro before deleting it."
            ) {
                self.msg = message.into();
            }
            self.info(message);
        }
    }

    pub(super) fn recheck_profile_review(&mut self) {
        let Some(scope) = &self.saves.profile_review else {
            return;
        };
        let open = match scope.editor {
            Editor::Dedicated { .. } => self.onboard.is_some(),
            Editor::Catalog(_) => self.catalog_memory_open(scope.pid()),
        };
        if !open {
            self.saves.profile_review = None;
        } else if self.stopped || !scope.current(self) {
            match scope.editor {
                Editor::Dedicated { .. } => self.discard_mouse_review(),
                Editor::Catalog(_) => self.discard_catalog_review(scope.pid(), false),
            }
            self.saves.profile_review = None;
        }
    }

    pub(super) fn recheck_saves(&mut self) -> bool {
        self.recheck_profile_review();
        self.recheck_macro_confirmation();
        if let Some((target, scope)) = &self.saves.button
            && !scope.current(self)
        {
            self.product.forget_button(*target);
            if matches!(&self.confirmation, Some(Job::Button(t, Some(_), _)) if t == target)
                || matches!(&self.confirmation, Some(Job::StoreButton(e)) if e.target() == *target)
            {
                self.confirmation = None;
                self.resume.revision = None;
                self.info("The device or profile changed. Read controls again.");
            }
            self.saves.button = None;
        }
        if self
            .saves
            .last
            .as_ref()
            .is_some_and(|r| !r.scope.current(self))
        {
            self.saves.last = None;
        }
        if !self.saves.expired
            && let Some(request) = &self.saves.pending
        {
            self.saves.expired = self.stopped || !request.current(self);
        }
        self.saves.expired
    }

    /// Check before any handler can authorize a repeat on reconnect, advance a
    /// shortcut, or persist a revised profile. An identity can change even when
    /// the slot number stays the same.
    pub(super) fn wrong_mouse_slot(&self, reply: &Reply) -> bool {
        let Some(request) = &self.saves.pending else {
            return false;
        };
        !matches!(request.operation, Operation::Inspect)
            && matches!((&request.scope.editor, reply),
            (Editor::Dedicated { slot_id, slot, .. }, Reply::Updated(snapshot, ..) | Reply::Activated(_, snapshot, _))
                if snapshot.slot != *slot_id || slot.is_some() && *slot != snapshot.active_key())
    }

    /// Background messages have no request ID and cannot complete a
    /// pending save. Drop obsolete editor replies before updating the UI.
    pub(super) fn finish_save(
        &mut self,
        completed: bool,
        event: &crate::worker::Delivery,
    ) -> Disposition {
        use crate::catalog::onboard::Response::Preview;
        use Disposition::{Discard, Ordinary};
        use Reply::*;
        let panel = matches!(
            &event.reply,
            Controls(..)
                | StreamLevel(..)
                | QuickLighting(..)
                | UnverifiedLighting(..)
                | RefreshedAfterError(..)
                | UnconfirmedRate(..)
        );
        if !completed {
            if matches!(
                event.reply,
                OnboardReview(..)
                    | OnboardStored(..)
                    | Wheel(..)
                    | Oled(..)
                    | Memory(..)
                    | Imported(..)
                    | DeleteReady(..)
                    | AssignmentUpload(..)
                    | LiveButtonUpload(..)
                    | ActivationUpload(..)
            ) {
                return Discard;
            }
            return if event.completed.is_none()
                || !(panel
                    || matches!(
                        &event.reply,
                        Polling(..) | LightingRule(..) | Updated(..) | Activated(..)
                    ))
            {
                Ordinary
            } else {
                Discard
            };
        }
        let wrong_slot = self.wrong_mouse_slot(&event.reply);
        let Some(request) = self.saves.pending.take() else {
            return Ordinary;
        };
        let expired = self.saves.expired || !request.current(self);
        let Request {
            scope,
            operation,
            saved,
        } = request;
        let pid = scope.pid();
        // Retire the waiting message even when we drop the reply. Keep
        // feedback from a newly selected panel or a replacement device.
        if expired
            && matches!(scope.editor, Editor::Catalog(_))
            && self.hardware.selected == Some(pid)
            && self.hardware.message == "Waiting for the device…"
        {
            self.hardware.message = "The device or profile changed. Read controls again.".into();
        }
        if self.saves.expired
            && matches!(scope.editor, Editor::Dedicated { .. })
            && matches!(
                self.msg.as_str(),
                "Waiting for device…"
                    | "Checking the onboard macro and assignments before deletion…"
                    | "Reading onboard profiles and checking macros…"
                    | "Saving and verifying the onboard profile. Keep the mouse connected."
                    | "Checking onboard macros and button assignments. Scanning all profiles can take a minute."
                    | "Reading both layers. Close other Razer software if button reads stall."
            )
        {
            self.msg = "The device or profile changed. Read controls again.".into();
        }
        // These operations discover a bank or apply to the whole attachment.
        if operation.attachment_only() {
            if !expired {
                return Ordinary;
            }
            if matches!(operation, Operation::Switch) {
                if matches!(event.reply, Switched(Err(_))) {
                    return Ordinary;
                }
                self.switched(Err(
                    "The device or profile changed. Read controls again.".into()
                ));
            } else if matches!(operation, Operation::Inspect)
                && matches!(scope.editor, Editor::Catalog(_))
            {
                self.hardware.discard_read(pid);
            } else if matches!(operation, Operation::Oled) {
                self.hardware.oled_progress = None;
                self.hardware.oled_profile = None;
            }
            return Discard;
        }
        if expired {
            if matches!(operation, Operation::MouseMacro) {
                self.editor.loading = false;
                return Discard;
            }
            let profile = matches!(
                operation,
                Operation::ProfileTransfer | Operation::ProfileSelection
            );
            if profile {
                match scope.editor {
                    Editor::Dedicated { .. } => self.discard_mouse_review(),
                    Editor::Catalog(_) => {
                        self.discard_profile_cycle(event.completed);
                        self.discard_catalog_review(pid, true);
                    }
                }
            }
            // A late failure can clear a new mouse's polling state or replace
            // its message just as a late success can replace its settings.
            if matches!(scope.editor, Editor::Dedicated { .. }) {
                return Discard;
            }
            // Rate changes can fail with a preflight Error before Polling.
            // Keep the error path for a failed upload or stored assignment.
            return if panel
                || profile
                || matches!((&operation, &event.reply), (Operation::Rate(..), Error(_)))
                || matches!(
                    &event.reply,
                    Button(..)
                        | ButtonStored(_, Ok(_))
                        | LightingRule(..)
                        | Polling(..)
                        | UsbMode(..)
                        | CatalogUpload(..)
                ) {
                Discard
            } else {
                Ordinary
            };
        }
        if wrong_slot {
            // A partial assignment is not a new slot snapshot. The worker
            // refreshes the active slot on its regular identity check.
            self.writes = Default::default();
            self.msg = "The device or profile changed. Read controls again.".into();
            return Discard;
        }
        if matches!(operation, Operation::ProfileTransfer) {
            if matches!(event.reply, OnboardReview(..) | Memory(_, Ok(Preview(..)))) {
                self.saves.profile_review = Some(scope);
            }
            // The transfer dialog records its own verified slot link.
            return Ordinary;
        }
        if matches!(
            operation,
            Operation::ReadButton | Operation::ProfileSelection | Operation::MouseMacro
        ) {
            // These editors own their read or selection results.
            return Ordinary;
        }
        let Some(mut outcome) = operation.result(pid, event) else {
            return Ordinary;
        };
        // Identity-poor transports can still report results in the legacy
        // editor. Do not add a scoped confirmation to those results.
        if !scope.identified()
            && !scope.current_backlight(outcome)
            && matches!(
                outcome,
                Outcome::Confirmed(_) | Outcome::Live | Outcome::Stored(_)
            )
        {
            outcome = Outcome::Unavailable;
        }
        if let Operation::Controls(edits) = &operation
            && let [edit] = edits.as_slice()
            && matches!(edit.control, Control::BluetoothEq(_))
            && matches!(outcome, Outcome::Confirmed(_))
            && let Controls(_, Ok(rows)) = &event.reply
        {
            self.remember_bluetooth_eq(*edit, rows);
        }
        let on_disk = saved
            || match &operation {
                Operation::Controls(edits) => self
                    .library
                    .products
                    .get(&PRODUCTS[&pid].model)
                    .and_then(|p| p.settings.get(&p.selected)?.get(&pid))
                    .is_some_and(|saved| {
                        !edits.is_empty()
                            && edits.iter().all(|c| {
                                saved.get(&crate::catalog::saved::setting_key(c.control))
                                    == Some(&c.next)
                            })
                    }),
                _ => false,
            };
        // A background restore still needs validation and a diagnostic result.
        // Do not replace the user's last receipt for a routine successful replay.
        let quiet = matches!(operation, Operation::Restore)
            || matches!(operation, Operation::Dedicated) && self.writes.in_progress();
        if !quiet || outcome.needs_review() {
            self.saves.record(scope, outcome, on_disk);
        }
        outcome.disposition()
    }

    pub(super) fn mouse_review(&self) -> Option<Target> {
        let receipt = self.saves.last.as_ref()?;
        let Editor::Dedicated { target, .. } = receipt.scope.editor else {
            return None;
        };
        (self.desk.message.as_deref() == Some(&self.msg)
            && receipt.outcome.needs_review()
            && receipt.scope.current(self)
            && receipt.scope.identified())
        .then_some(target)
    }

    // The normal mouse/dock toast can include an independent warning.
    // Keep it and add only the storage detail that the worker cannot know.
    pub(super) fn saved_message(&self, message: String, result: Option<SaveResult>) -> String {
        let Some(r) = self.saves.last.as_ref() else {
            return message;
        };
        if !matches!(r.scope.editor, Editor::Dedicated { .. }) || !r.scope.current(self) {
            return message;
        }
        if result.is_some() {
            // A typed result supersedes the worker's generic confirmation.
            // Preserve an independent warning even for an unrelated edit.
            return if message.ends_with(crate::worker::POLLING_STOPPED) {
                format!("{}\n{}", r.summary(), tr(crate::worker::POLLING_STOPPED))
            } else {
                r.summary()
            };
        }
        if r.outcome.needs_review() {
            format!("{}\n{}", notice(&message), r.summary())
        } else {
            message
        }
    }

    pub(super) fn saved_input_draft(&mut self, pid: u16, panel: &'static str) {
        // This is guidance only. Never dismiss a device discrepancy to show it.
        if self
            .saves
            .last
            .as_ref()
            .is_some_and(|r| r.outcome.needs_review())
        {
            return;
        }
        self.saves
            .record(Scope::catalog(self, pid), Outcome::LocalInput(panel), true);
    }

    pub(super) fn saved_locally(&mut self, pid: u16, playback: bool) {
        self.saves.record(
            Scope::catalog(self, pid),
            if playback {
                Outcome::Playback
            } else {
                Outcome::Local
            },
            true,
        );
    }

    pub(super) fn saved_mouse_draft(&mut self, target: Target) {
        self.saves
            .record(Scope::dedicated(self, target), Outcome::Local, true);
    }

    pub(super) fn selected_slot(&mut self, pid: u16, mouse: bool, slot: u8) {
        let scope = if mouse {
            Scope::dedicated(self, Target::Mouse)
        } else {
            Scope::catalog(self, pid)
        };
        self.saves.record(scope, Outcome::ActiveSlot(slot), false);
    }

    pub(super) fn activation_unconfirmed(&mut self, failed: SaveResult) {
        let scope = Scope::dedicated(self, Target::Mouse);
        let outcome = match failed {
            SaveResult::Different(diff) => Outcome::MouseDifference(diff),
            _ => Outcome::Uncertain,
        };
        self.saves.record(scope, outcome, false);
        let message = self.saved_message(failed.message().unwrap_or_default().into(), Some(failed));
        self.info(&message);
        self.msg = message;
    }

    pub(super) fn activated_local(&mut self, pid: u16, mouse: bool) {
        let scope = if mouse {
            Scope::dedicated(self, Target::Mouse)
        } else {
            Scope::catalog(self, pid)
        };
        self.saves.record(scope, Outcome::Live, false);
    }

    // Only this locally rendered summary may include a control value. It is
    // never a source for copied report fields, logs or persisted preferences.
    pub(super) fn mismatched_control(&self, pid: u16) -> Option<Control> {
        let receipt = self.saves.last.as_ref()?;
        if receipt.scope.pid() == pid
            && receipt.scope.current(self)
            && let Outcome::Different { control, .. } = receipt.outcome
        {
            return Some(control);
        }
        None
    }

    pub(super) fn last_save_summary(&self, pid: u16, target: Option<Target>) -> Option<String> {
        let r = self.saves.last.as_ref()?;
        let same = match &r.scope.editor {
            Editor::Catalog(t) => t.pid == pid && target.is_none(),
            Editor::Dedicated {
                target: selected, ..
            } => {
                Some(*selected) == target
                    && (if *selected == Target::Dock {
                        pid == DOCK
                    } else {
                        pid == self.pid || pid == route(self.pid).pid
                    })
            }
        };
        (same && r.scope.current(self)).then(|| r.summary())
    }
}

mod presentation;

#[cfg(test)]
mod tests;
