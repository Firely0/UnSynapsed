//! Start the ordinary button assignment review from a stick setting.
//! The shortcut never writes a button or changes the selected profile.
use super::super::{App, Assignment, Product, defaults, hand, inputs};
use crate::{
    bindings::{ActionKind, Binding},
    catalog::Control,
    i18n::tr,
};
use eframe::egui::Ui;

const CLUTCH: [u16; 3] = [55, 56, 58];

fn eligible(p: &Product, i: usize) -> bool {
    p.controls
        .iter()
        .any(|c| matches!(c, Control::Gamepad(s) if s.group() == "Sensitivity Clutch"))
        && p.layout().buttons.get(i).is_some_and(|button| {
            button.layer_editable(p, false)
                && App::assignment_kinds(p, button, inputs::route(p, button))
                    .contains(&ActionKind::Controller)
        })
}

impl App {
    fn review_clutch(&mut self, p: &Product, i: usize, code: u16) -> bool {
        if !self.product.opened(p.pid)
            || self.product.assigning()
            || self.product.memory.open
            || self.pending.is_some()
            || self.confirmation.is_some()
            || !CLUTCH.contains(&code)
            || !eligible(p, i)
            || defaults::controller_name(p, code).is_none()
        {
            return false;
        }
        let profile = self
            .library
            .products
            .get(&p.model)
            .map(|set| set.selected.clone())
            .unwrap_or_else(|| "Default".into());
        let draft = Assignment {
            binding: Binding {
                value: code,
                ..Binding::new(ActionKind::Controller)
            },
            name: None,
        };
        self.open_product_assignment(p, &profile, i, false, draft)
    }

    pub(in crate::ui::product_page) fn controller_clutch_menu(&mut self, ui: &mut Ui, p: &Product) {
        let targets = p
            .layout()
            .buttons
            .iter()
            .enumerate()
            .filter(|(i, _)| eligible(p, *i))
            .collect::<Vec<_>>();
        if targets.is_empty() {
            return;
        }
        let mut choice = None;
        ui.add_enabled_ui(
            !self.product.assigning() && self.pending.is_none() && self.confirmation.is_none(),
            |ui| {
                ui.menu_button(tr("Assign a control…"), |ui| {
                    for code in CLUTCH {
                        if let Some(name) = defaults::controller_name(p, code) {
                            ui.menu_button(tr(name), |ui| {
                                for &(i, button) in &targets {
                                    if ui.button(hand::caption(p, button)).clicked() {
                                        choice = Some((i, code));
                                        ui.close();
                                    }
                                }
                            });
                        }
                    }
                });
            },
        );
        if let Some((index, code)) = choice {
            self.review_clutch(p, index, code);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{catalog::PRODUCTS, ui::Worker};
    use eframe::egui::Context;

    #[test]
    fn clutch_shortcut_opens_only_supported_controller_drafts() {
        let ctx = Context::default();
        let mut app = Box::new(App::workspace(&ctx));
        let (worker, script) = Worker::scripted();
        app.worker = worker;
        let mut routes = 0;
        for p in PRODUCTS
            .values()
            .filter(|p| matches!(p.family, "Gamepad" | "Arcade controller"))
        {
            if !p.controls.iter().any(|c| matches!(c, Control::Gamepad(_))) || p.pid == 0x1013 {
                assert!(!eligible(p, 0));
                continue;
            }
            routes += 1;
            app.open_product(p.pid);
            app.product.preview = true;
            app.product.edit_locally = true;
            let baseline = app.library.clone();
            for code in CLUTCH {
                app.open_section(p.tabs().iter().position(|s| *s == "Thumbsticks").unwrap());
                for i in 0..p.layout().buttons.len() {
                    assert!(eligible(p, i), "{:04X} {i}", p.pid);
                }
                let index = p.layout().buttons.len() - 1;
                assert!(!app.review_clutch(p, index + 1, code));
                assert!(!app.review_clutch(p, 0, 32));
                assert!(app.review_clutch(p, index, code));
                assert_eq!(p.tabs()[app.product.section], "Customize");
                assert_eq!(app.product.editing, Some(index));
                assert_eq!(app.product.layer, 0);
                assert!(app.product.preview && app.product.edit_locally);
                assert_eq!(app.product.draft.binding.kind, ActionKind::Controller);
                assert_eq!(app.product.draft.binding.value, code);
                assert!(!app.review_clutch(p, 0, code));
                app.product.close_assignment();
                assert_eq!(app.library, baseline);
                assert!(app.confirmation.is_none());
                assert!(script.next_request().is_none());
            }
        }
        assert_eq!(routes, 15);
    }
}
