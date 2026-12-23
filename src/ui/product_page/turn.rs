use super::*;
use crate::{
    catalog::turn::{Game, PRESETS, Program, Rule, capable},
    ui::file_browser::Kind,
};
impl App {
    pub(in crate::ui) fn confirm_turn(
        &mut self,
        turn: crate::catalog::turn::Pending,
        target: buttons::Target,
        bytes: [u8; 7],
    ) {
        let mut next = self.library.clone();
        if PRODUCTS
            .get(&target.pid)
            .and_then(|p| next.products.get_mut(&p.model))
            .is_some_and(|set| turn.confirm(target, bytes, set))
        {
            self.update_library(next);
        } else {
            self.info("The profile or button changed while saving. Review Perfect 180 before enabling the game switch.");
        }
    }
    pub(in crate::ui) fn sync_turns(&mut self) {
        // Never arm a newly edited rule while its command is still queued.
        if self.closing || self.stopped || self.pending.is_some() {
            return;
        }
        let mut rules = Vec::new();
        for &pid in &self.hardware.connected {
            if !capable(pid) || self.catalog_inactive(pid, false) {
                continue;
            }
            let Some(set) = self.library.products.get(&PRODUCTS[&pid].model) else {
                continue;
            };
            if set.onboard.get(&1).is_some_and(|n| n != &set.selected)
                || self.active_catalog_slot(pid).is_some_and(|slot| slot != 1)
            {
                continue;
            }
            rules.extend(Rule::saved(pid, set));
        }
        if rules != self.turns {
            if self.worker.submit(Job::Turns(rules.clone())).is_err() {
                self.worker_stopped();
                return;
            }
            self.turns = rules;
        }
    }
    pub(super) fn turn_controls(
        &mut self,
        ui: &mut Ui,
        p: &Product,
        input: &Input,
        layer: usize,
    ) -> bool {
        if self.product.draft.binding.kind != ActionKind::Perfect180 {
            return true;
        }
        let mut game = self.product.turn.take().unwrap_or_else(|| {
            self.library
                .products
                .get(&p.model)
                .and_then(|s| Game::saved(s, &input.id, layer == 1))
                .cloned()
                .unwrap_or_default()
        });
        ui.separator();
        overline(ui, tr("Game"));
        let width = ui.available_width().clamp(96., 199.);
        ComboBox::from_id_salt("turn-game")
            .width(width)
            .selected_text(game.label())
            .show_ui(ui, |ui| {
                for &(id, label, _) in PRESETS {
                    ui.selectable_value(&mut game.program, Program::Preset(id.into()), label);
                }
                let mut header = false;
                for (id, g) in self.game_links() {
                    if let Some(path) = g.program.as_ref().filter(|p| !g.removed && p.is_absolute())
                    {
                        if !header {
                            ui.separator();
                            overline(ui, tr("Linked Games"));
                            header = true;
                        }
                        ui.selectable_value(
                            &mut game.program,
                            Program::File(path.clone()),
                            g.title(id),
                        )
                        .on_hover_text(path.display().to_string());
                    }
                }
            });
        if small(
            ui,
            if self.product.turn_files.kind().is_some() {
                tr("Cancel")
            } else {
                tr("Browse…")
            },
        )
        .clicked()
        {
            let origin = match &game.program {
                Program::File(p) => Some(p.as_path()),
                _ => None,
            };
            self.product.turn_files.toggle(Kind::Program, origin);
        }
        if let Some(path) = self.product.turn_files.show(ui) {
            game.program = Program::File(path);
        }
        let valid = game.valid() && self.product.turn_files.kind().is_none();
        if !game.valid() {
            caption(ui, tr("Choose a game executable."));
        }
        self.product.turn = Some(game);
        ui.add_space(6.);
        overline(ui, tr("Direction"));
        let (area, _) = ui.allocate_exact_size(vec2(width, 36.), Sense::hover());
        let b = &mut self.product.draft.binding;
        let mut direction = usize::from(b.mods);
        segments(
            ui,
            area,
            "turn-direction",
            &[tr("Right"), tr("Left")],
            &mut direction,
        );
        b.mods = direction as u8;
        overline(ui, tr("Turn amount"));
        ui.horizontal(|ui| {
            ui.add(
                DragValue::new(&mut b.value)
                    .range(100..=5000)
                    .suffix(format!(" {}", tr("reports"))),
            );
            if small(ui, tr("Reset")).clicked() {
                b.value = Binding::new(ActionKind::Perfect180).value;
            }
        });
        ui.scope(|ui| {
            ui.spacing_mut().slider_width = width;
            ui.add(Slider::new(&mut b.value, 100..=5000).show_value(false));
        });
        let wrong_slot = self.hardware.connected.contains(&p.pid)
            && self.active_catalog_slot(p.pid).is_some_and(|s| s != 1)
            && !self.catalog_preview(p.pid);
        if wrong_slot {
            caption(
                ui,
                tr("Select onboard slot 1 before saving this assignment to the mouse."),
            );
        } else {
            caption(
                ui,
                tr(
                    "Save to onboard slot 1 to turn while this game has focus. Keep UnSynapsed running to detect the game. Tune the amount to your in-game sensitivity.",
                ),
            );
        }
        valid && !wrong_slot
    }
}
