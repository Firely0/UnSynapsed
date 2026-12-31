//! Passive visual feedback for driver values, independent of any pending
//! deadzone, mode, actuation or calibration edits.
use super::Mapped;
use crate::{i18n::tr, ui::style::*};
use eframe::egui::*;

pub(super) fn preview(ui: &mut Ui, mapped: Mapped) {
    if let Some(sticks) = mapped.sticks {
        pair(ui, sticks, stick);
    }
    if let Some(triggers) = mapped.triggers {
        pair(ui, triggers, trigger);
    }
    if let Some(directions) = mapped.dpad {
        dpad(ui, directions);
    }
}

pub(super) fn card(ui: &mut Ui, group: &str, mapped: Mapped) {
    match group {
        "Left Trigger Mode" | "Right Trigger Mode" => {
            if let Some(values) = mapped.triggers {
                let i = usize::from(group == "Right Trigger Mode");
                trigger(ui, i, values[i]);
            }
        }
        "Deadzone" => {
            if let Some(sticks) = mapped.sticks {
                pair(ui, sticks, stick);
            }
        }
        "D-pad Directions" | "SOCD Settings" => {
            if let Some(directions) = mapped.dpad {
                dpad(ui, directions);
            }
        }
        _ => (),
    }
}

fn pair<T: Copy>(ui: &mut Ui, values: [T; 2], draw: fn(&mut Ui, usize, T)) {
    if ui.available_width() >= 254. {
        ui.columns(2, |cols| {
            for (i, col) in cols.iter_mut().enumerate() {
                draw(col, i, values[i]);
            }
        });
    } else {
        for (i, value) in values.into_iter().enumerate() {
            draw(ui, i, value);
        }
    }
}

fn trigger(ui: &mut Ui, i: usize, pressure: f32) {
    caption(ui, tr(["Left Trigger", "Right Trigger"][i]));
    let (bounds, _) = ui.allocate_exact_size(vec2(ui.available_width(), 25.), Sense::hover());
    let mut bar = bounds;
    bar.max.x = (bar.right() - 58.).max(bar.left() + 1.);
    bar = bar.shrink2(vec2(0., 8.));
    ui.painter().rect_filled(bar, 3., BG);
    bar.set_width(bar.width() * pressure);
    ui.painter().rect_filled(bar, 3., GREEN);
    text(
        ui,
        bounds.right_center(),
        Align2::RIGHT_CENTER,
        format!("{:.1}%", pressure * 100.),
        13.,
        INK,
    );
}

fn signed(value: f32) -> String {
    // Don't display a minus sign for the midpoint of a 16-bit signed axis.
    let rounded = (value * 1000.).round() as i32;
    format!("{:+.1}%", rounded as f32 / 10.)
}

fn stick(ui: &mut Ui, i: usize, [x, y]: [f32; 2]) {
    ui.vertical_centered(|ui| {
        caption(ui, tr(["Left Thumbstick", "Right Thumbstick"][i]));
        let side = ui.available_width().clamp(52., 112.);
        let (bounds, _) = ui.allocate_exact_size(Vec2::splat(side), Sense::hover());
        let c = bounds.center();
        let r = side / 2. - 7.;
        let p = ui.painter();
        p.rect_filled(bounds, 4., BG);
        p.circle_stroke(c, r, Stroke::new(1., EDGE));
        for dir in [Vec2::X, Vec2::Y] {
            p.line_segment([c - dir * r, c + dir * r], Stroke::new(1., EDGE));
        }
        // Square stick modes can exceed the unit circle. Display their
        // full travel without projecting the reading onto the circle.
        let tip = c + vec2(x, -y) * r;
        p.line_segment([c, tip], Stroke::new(1.5, GREEN));
        p.circle_filled(tip, 4., GREEN);
        caption(ui, format!("X {}   Y {}", signed(x), signed(y)));
    });
}

fn dpad(ui: &mut Ui, down: [bool; 4]) {
    ui.vertical_centered(|ui| {
        caption(ui, tr("D-pad"));
        let side = ui.available_width().clamp(66., 110.);
        let (bounds, _) = ui.allocate_exact_size(Vec2::splat(side), Sense::hover());
        let c = bounds.center();
        let step = side * 0.33;
        let p = ui.painter();
        let mut axis = Vec2::ZERO;
        for (active, dir) in down.into_iter().zip([-Vec2::Y, Vec2::Y, -Vec2::X, Vec2::X]) {
            let at = c + dir * step;
            let key = Rect::from_center_size(at, Vec2::splat(step - 2.));
            p.rect_filled(key, 4., if active { GREEN } else { BG });
            p.arrow(
                at - dir * step * 0.24,
                dir * step * 0.48,
                Stroke::new(1.5, if active { BLACK } else { SOFT }),
            );
            if active {
                axis += dir;
            }
        }
        if axis == Vec2::ZERO {
            p.circle_filled(c, 3., SOFT);
        } else {
            let travel = axis.normalized() * step * 0.66;
            p.arrow(c - travel / 2., travel, Stroke::new(2., GREEN));
        }
    });
}
