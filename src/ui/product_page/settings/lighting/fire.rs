//! Manual, write-only Fire. Keep it out of saved effects and startup rules.
use super::*;
use crate::catalog::quick_lighting::matrix::still::fire::{self, Review};
use crate::catalog::units::Unit;

const RECOVERY: &str = "Keep UnSynapsed running for animation. Stopping can leave the last frame on the device. Choose a Quick Effect to replace it.";

fn speed_label(speed: u8) -> &'static str {
    match speed {
        1 => tr("Fast"),
        3 => tr("Slow"),
        _ => tr("Medium"),
    }
}

pub(in crate::ui) fn fire_confirmation(review: &Review) -> String {
    let pid = review.unit().pid;
    format!(
        "{} (1532:{pid:04X})\n\n{} · {} · {}\n\n{}\n\n{}",
        PRODUCTS[&pid].name,
        tr("Fire"),
        tr("Speed"),
        speed_label(review.preset().playback.speed),
        tr(
            "This replaces the device lighting. The previous effect cannot be read or restored automatically. Close other RGB apps first."
        ),
        tr(RECOVERY)
    )
}

impl App {
    fn fire_unit(&self, pid: u16) -> Option<Unit> {
        let unit = self.still_unit(pid)?;
        (fire::supported(pid)
            && self.inventory_available()
            && self.hardware.inventory_current
            && !self.hardware.lighting_excluded.contains(&unit.folder())
            && unit != unit.persistent())
        .then_some(unit)
    }

    fn fire_pending_edit(&self) -> bool {
        self.hardware.readings.iter().any(|(c, v, draft)| {
            c.device_lighting() && draft.is_some_and(|d| v.as_ref().ok() != Some(&d))
        })
    }

    pub(in crate::ui) fn fire_current(&self, review: &Review) -> bool {
        let unit = review.unit();
        self.fire_unit(unit.pid) == Some(unit)
            && !self.fire_pending_edit()
            && review.matches_levels(&self.live_rows(unit.pid))
            && self.input_generation() == Some(review.generation())
            && !self.playing_on(Output::Product(unit.pid))
            && self.pending.is_none()
    }

    pub(in crate::ui) fn fire_controls(&mut self, ui: &mut Ui, pid: u16) {
        if !fire::supported(pid) {
            return;
        }
        let output = Output::Product(pid);
        if self.scene_on_connection(output, pid) {
            ui.push_id(self.studio.playback_scope(), |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(tr("Fire"));
                    if primary(ui, tr("Stop"), self.pending.is_none()) {
                        self.stop_playing_on(output);
                    }
                });
                caption(ui, tr(RECOVERY));
            });
            return;
        }
        CollapsingHeader::new(tr("Fire"))
            .id_salt(("manual-fire", pid))
            .show(ui, |ui| {
                crate::ui::style::FeatureDisclosure::UNOFFICIAL_SOFTWARE_BETA.show(ui);
                caption(ui, tr(RECOVERY));
                let Some(unit) = self.fire_unit(pid) else {
                    caption(ui, tr("Preview only"));
                    return;
                };
                let Some(generation) = self.input_generation() else {
                    return;
                };
                let mut speed = self
                    .product
                    .fire_speed
                    .filter(|(u, _)| *u == unit)
                    .map_or(2, |(_, speed)| speed);
                ui.horizontal_wrapped(|ui| {
                    ui.label(tr("Speed"));
                    for choice in [3, 2, 1] {
                        if ui
                            .selectable_value(&mut speed, choice, speed_label(choice))
                            .changed()
                        {
                            self.product.fire_speed = Some((unit, speed));
                        }
                    }
                });
                if self.fire_pending_edit() {
                    caption(ui, tr("Apply or cancel the brightness change first."));
                    return;
                }
                match Review::new(unit, &self.live_rows(pid), speed, generation) {
                    Ok(review) => {
                        if primary(
                            ui,
                            tr("Review"),
                            self.scene_ready() && !self.playing_on(output),
                        ) {
                            self.review_fire(review);
                        }
                    }
                    Err(e) => caption(ui, notice(e.to_string())),
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::Language;
    use crate::ui::test_input::{button, frame, label};

    const PID: u16 = 0x0221;
    fn paint(ctx: &Context, app: &mut App, events: Vec<Event>) -> FullOutput {
        frame(ctx, 280., events, |ui| {
            ui.set_width(244.);
            app.fire_controls(ui, PID)
        })
    }

    fn click(ctx: &Context, app: &mut App, text: &str) {
        let pos = label(&paint(ctx, app, vec![]), text);
        for down in [true, false] {
            paint(
                ctx,
                app,
                vec![
                    Event::PointerMoved(pos),
                    button(pos, PointerButton::Primary, down),
                ],
            );
        }
    }

    #[test]
    fn fire_speed_is_local_and_an_old_review_never_moves_to_a_new_keyboard() {
        let prior = Language::current();
        for &language in Language::ALL {
            language.activate();
            let ctx = Context::default();
            ctx.global_style_mut(|style| style.animation_time = 0.);
            crate::ui::configure_fonts(&ctx);
            let mut app = App::workspace(&ctx);
            let unit = Unit::new(PID, b"keyboard", 4);
            app.hardware.inventory_current = true;
            app.hardware.selected = Some(PID);
            app.hardware.connected = vec![PID];
            app.hardware.arrivals = [(PID, unit)].into();
            app.hardware.readings = vec![(
                Control::Brightness {
                    tx: 0xff,
                    extended: false,
                    zone: 5,
                },
                Ok(Value::Brightness(64)),
                None,
            )];
            assert_eq!(app.fire_unit(PID), Some(unit));
            click(&ctx, &mut app, tr("Fire"));
            paint(&ctx, &mut app, vec![]);
            click(&ctx, &mut app, tr("Slow"));
            assert_eq!(app.product.fire_speed, Some((unit, 3)));
            assert!(app.pending.is_none() && app.confirmation.is_none());
            let drawn = paint(&ctx, &mut app, vec![]);
            for s in &drawn.shapes {
                if let Shape::Text(t) = &s.shape {
                    assert!(
                        t.galley.size().x <= 246.,
                        "{language:?} {}",
                        t.galley.text()
                    );
                }
            }
            click(&ctx, &mut app, tr("Review"));
            let Some(Job::PlayFire(review, _)) = &app.confirmation else {
                panic!("{language:?}")
            };
            assert!(app.fire_current(review));
            app.hardware.readings[0].2 = Some(Value::Brightness(63));
            assert!(!app.fire_current(review));
            app.hardware.readings[0].2 = None;
            app.hardware.readings[0].1 = Ok(Value::Brightness(65));
            assert!(!app.fire_current(review));
            app.hardware.readings[0].1 = Ok(Value::Brightness(64));
            assert!(app.fire_current(review));
            let text = fire_confirmation(review);
            for expected in [PRODUCTS[&PID].name, tr("Slow"), tr("Fire"), tr(RECOVERY)] {
                assert!(text.contains(expected));
            }
            app.resolve_confirmation(false);
            assert!(app.pending.is_none() && app.confirmation.is_none());
            click(&ctx, &mut app, tr("Review"));
            let Some(Job::PlayFire(review, _)) = &app.confirmation else {
                panic!()
            };
            app.hardware
                .arrivals
                .insert(PID, Unit::new(PID, b"keyboard", 5));
            assert!(!app.fire_current(review));
            app.resolve_confirmation(true);
            assert!(app.pending.is_none() && app.confirmation.is_none());
            assert!(!app.playing_on(Output::Product(PID)));
        }
        prior.activate();
    }
}
