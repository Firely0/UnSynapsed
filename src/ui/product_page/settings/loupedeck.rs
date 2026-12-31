//! One optional read or reviewed profile switch at a time. No controller
//! profiles, workspace IDs or companion paths become saved preferences.
use super::*;
use crate::catalog::{
    stream::companion::{self, Problem, Review},
    units::{self, Unit},
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    time::Duration,
};

pub(in crate::ui::product_page) struct Panel {
    scope: Id,
    pending: Option<Pending>,
    data: Option<Review>,
    choice: Choice,
    error: Option<Problem>,
    verified: bool,
}

struct Pending {
    canceled: Arc<AtomicBool>,
    replies: Receiver<Result<Review, Problem>>,
    switching: bool,
}
impl Drop for Pending {
    fn drop(&mut self) {
        self.canceled.store(true, Ordering::Release);
    }
}

impl Panel {
    fn new(scope: Id) -> Self {
        Self {
            scope,
            pending: None,
            data: None,
            choice: Choice::default(),
            error: None,
            verified: false,
        }
    }

    fn start(&mut self, ctx: Context, unit: Unit, index: Option<usize>) {
        if self.pending.is_some() {
            return;
        }
        let before = self.data.take();
        self.choice = Choice::default();
        self.error = None;
        self.verified = false;
        let canceled = Arc::new(AtomicBool::new(false));
        let token = canceled.clone();
        let (tx, replies) = mpsc::sync_channel(1);
        let task = std::thread::Builder::new()
            .name("controller profiles".into())
            .spawn(units::scoped(move || {
                let result = match (before.as_ref(), index) {
                    (Some(review), Some(index)) => {
                        companion::request(unit, Some((review, index)), &token)
                    }
                    (None, Some(_)) => Err(Problem::Changed),
                    (_, None) => companion::request(unit, None, &token),
                };
                let _ = tx.send(result);
                ctx.request_repaint();
            }));
        if task.is_err() {
            self.error = Some(Problem::Service);
        } else {
            self.pending = Some(Pending {
                canceled,
                replies,
                switching: index.is_some(),
            });
        }
    }

    fn poll(&mut self) {
        let Some(task) = &self.pending else { return };
        let switching = task.switching;
        let response = match task.replies.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) if switching => Err(Problem::Unconfirmed),
            Err(TryRecvError::Disconnected) => Err(Problem::Service),
        };
        self.pending = None;
        match response {
            Ok(data) => {
                self.verified = switching;
                self.data = Some(data);
            }
            Err(e) => self.error = Some(e),
        }
    }

    fn show(&mut self, ui: &mut Ui, unit: Unit, ready: bool) {
        self.poll();
        if self.pending.is_some() {
            ui.spinner();
            ui.ctx().request_repaint_after(Duration::from_millis(100));
            return;
        }
        if self.data.as_ref().is_some_and(Review::expired) {
            *self = Self::new(self.scope);
        }
        if let Some(error) = self.error {
            caption(ui, tr(error.message()));
        }
        if primary(ui, tr("Check Loupedeck"), ready) {
            self.start(ui.ctx().clone(), unit, None);
            return;
        }
        let Some(data) = &self.data else { return };
        ui.ctx().request_repaint_after(Duration::from_secs(1));
        if self.verified {
            caption(ui, tr("Loupedeck confirmed the active profile."));
        }
        if let Some(next) = self.choice.show(
            ui,
            self.scope,
            data.labels(),
            data.active(),
            data.dynamic(),
            ready,
        ) {
            self.start(ui.ctx().clone(), unit, Some(next));
        }
    }
}

#[derive(Default)]
struct Choice {
    selected: Option<usize>,
    reviewing: bool,
}
impl Choice {
    fn show(
        &mut self,
        ui: &mut Ui,
        scope: Id,
        names: &[String],
        current: usize,
        dynamic: bool,
        ready: bool,
    ) -> Option<usize> {
        let active = names.get(current)?;
        ui.label(format!("{} · {active}", tr("Active profile")));
        if dynamic {
            *self = Self::default();
            caption(
                ui,
                tr("Adapt to App is on. Turn it off in Loupedeck to switch profiles here."),
            );
            return None;
        }
        if !ready {
            self.reviewing = false;
        }
        if !self.reviewing {
            ComboBox::from_id_salt(scope.with("companion"))
                .selected_text(
                    self.selected
                        .and_then(|i| names.get(i))
                        .map_or(tr("Choose a profile"), String::as_str),
                )
                .width(ui.available_width().min(430.))
                .show_ui(ui, |ui| {
                    for (index, label) in names.iter().enumerate() {
                        if index != current {
                            ui.selectable_value(&mut self.selected, Some(index), label);
                        }
                    }
                });
            if primary(ui, tr("Review"), ready && self.selected.is_some()) {
                self.reviewing = true;
            }
            return None;
        }
        let index = self.selected.filter(|&i| i != current)?;
        let label = names.get(index)?;
        ui.label(format!("{active} → {label}"));
        caption(
            ui,
            tr(
                "This changes the controller’s actions. Select the previous profile to switch back.",
            ),
        );
        let mut apply = false;
        ui.horizontal_wrapped(|ui| {
            if command(ui, tr("Cancel")).clicked() {
                self.reviewing = false;
            }
            apply = primary(ui, tr("Use profile"), ready && self.reviewing);
        });
        apply.then_some(index)
    }
}

impl App {
    pub(super) fn controller_profiles(&mut self, ui: &mut Ui, p: &Product) {
        let Some(unit) = self.hardware.arrival(p.pid).filter(|u| {
            u.pid == p.pid
                && !u.bluetooth
                && self.hardware.connected.contains(&p.pid)
                && !self.product.preview
                && !self.catalog_preview(p.pid)
        }) else {
            self.product.loupedeck = None;
            caption(ui, tr(Problem::Controller.message()));
            return;
        };
        caption(
            ui,
            tr(
                "Read profiles from the running local app. Close Loupedeck to set brightness or read firmware over USB.",
            ),
        );
        let ready = self.pending.is_none()
            && self.confirmation.is_none()
            && !self.hardware.pending_read(p.pid)
            && ui.is_enabled()
            && ui.input(|i| i.focused && i.viewport().minimized != Some(true));
        let scope = self.card_scope(p);
        let panel = self
            .product
            .loupedeck
            .get_or_insert_with(|| Box::new(Panel::new(scope)));
        if panel.scope != scope {
            **panel = Panel::new(scope);
        }
        panel.show(ui, unit, ready);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn viewing_profiles_is_passive_and_navigation_discards_pending_work() {
        let ctx = Context::default();
        for pid in [0x0d06, 0x0d09] {
            let mut app = App::workspace(&ctx);
            let p = &PRODUCTS[&pid];
            assert_eq!(p.tabs().first(), Some(&"Home"));
            app.hardware.connected = vec![pid];
            app.hardware
                .arrivals
                .insert(pid, Unit::new(pid, b"controller", 1));
            app.open_product(pid);
            let draw = |app: &mut App| {
                crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                    app.controller_profiles(ui, p)
                });
            };
            draw(&mut app);
            let state = app.product.loupedeck.as_mut().unwrap();
            assert!(state.data.is_none() && state.pending.is_none());
            let canceled = Arc::new(AtomicBool::new(false));
            let (_tx, replies) = mpsc::sync_channel(1);
            state.pending = Some(Pending {
                canceled: canceled.clone(),
                replies,
                switching: false,
            });
            app.hardware
                .arrivals
                .insert(pid, Unit::new(pid, b"controller", 2));
            draw(&mut app);
            assert!(canceled.load(Ordering::Acquire));
            app.product.switch(1);
            assert!(app.product.loupedeck.is_none() && app.library.products.is_empty());
        }
    }

    #[test]
    fn only_manual_profiles_can_be_reviewed_and_explicitly_confirmed() {
        let ctx = Context::default();
        let labels = vec!["Editor · Audio".into(), "Editor · Video".into()];
        let mut choice = Choice {
            selected: Some(1),
            reviewing: false,
        };
        let confirmed = std::cell::Cell::new(None);
        let mut draw = |events| {
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    events,
                    focused: true,
                    ..Default::default()
                },
                |ui| {
                    if let Some(index) = choice.show(ui, Id::new("list"), &labels, 0, false, true) {
                        confirmed.set(Some(index));
                    }
                },
            )
        };
        super::super::tests::click_label(&mut draw, "Review");
        assert_eq!(confirmed.get(), None);
        super::super::tests::click_label(&mut draw, "Use profile");
        assert_eq!(confirmed.get(), Some(1));
        crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            assert_eq!(
                choice.show(ui, Id::new("list"), &labels, 0, true, true),
                None
            );
        });
        assert!(choice.selected.is_none() && !choice.reviewing);
    }
}
