use super::*;
use crate::catalog::strips::{Ports, TOTAL, spec};

pub(super) fn edit(ui: &mut Ui, pid: u16, value: &mut Ports) {
    let Some((_, n, limit)) = spec(pid) else {
        return;
    };
    let mut auto = *value;
    auto.configured = [0; 6];
    if let Err(e) = auto.limits(pid) {
        caption(ui, notice(e.to_string()));
        return;
    }
    let empty = (0..usize::from(n))
        .filter(|&i| value.physical[i] == 0)
        .map(|i| (i + 1).to_string())
        .collect::<Vec<_>>();
    let mut rows = |ui: &mut Ui, aligned: bool| {
        for i in 0..usize::from(n) {
            let detected = value.physical[i];
            if detected == 0 {
                continue;
            }
            let mut count = value.length(i).min(u16::from(limit)) as u8;
            let used_elsewhere = value.total() - u32::from(value.length(i));
            let left = u32::from(TOTAL)
                .saturating_sub(used_elsewhere)
                .clamp(1, u32::from(limit)) as u8;
            let mut row = |ui: &mut Ui| {
                ui.label(trf!("Port {0}", i + 1));
                if ui
                    .push_id(("manual-count", i), |ui| {
                        ui.add_sized(
                            [88., 24.],
                            DragValue::new(&mut count)
                                .range(1..=left)
                                .suffix(format!(" {}", tr("LEDs")))
                                .clamp_existing_to_range(false),
                        )
                        .changed()
                    })
                    .inner
                {
                    value.configured[i] = count;
                }
                caption(ui, trf!("{0} detected", detected));
                if detected != u16::from(count) && u16::from(left) >= detected {
                    if ui
                        .push_id(("detected-count", i), |ui| {
                            small(ui, tr("Use detected")).clicked()
                        })
                        .inner
                    {
                        value.configured[i] = detected as u8;
                    }
                } else if aligned {
                    // Keep columns aligned without drawing an inactive button.
                    ui.label("");
                }
            };
            if aligned {
                row(ui);
                ui.end_row();
            } else {
                ui.horizontal_wrapped(row);
            }
        }
    };
    // Account for translated labels before choosing the aligned grid.
    let required = text_width(ui, &trf!("Port {0}", n), 14.)
        + 100.
        + text_width(ui, &trf!("{0} detected", limit), 13.)
        + text_width(ui, tr("Use detected"), 14.)
        + 80.;
    if ui.available_width() >= required.max(500.) {
        Grid::new("detected-port-counts")
            .num_columns(4)
            .spacing(vec2(16., 6.))
            .show(ui, |ui| rows(ui, true));
    } else {
        rows(ui, false);
    }
    if !empty.is_empty() {
        caption(ui, trf!("No strip on ports {0}", empty.join(", ")))
    }
    caption(
        ui,
        trf!(
            "{0} / {1} LEDs · up to {2} per port",
            value.total(),
            TOTAL,
            limit
        ),
    );
    if let Err(e) = value.limits(pid) {
        caption(ui, notice(e.to_string()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn use_detected_is_visible_only_for_a_different_valid_count() {
        let ctx = Context::default();
        Language::English.activate();
        configure_fonts(&ctx);
        for pid in [
            crate::catalog::strips::USB,
            crate::catalog::strips::WIRELESS,
        ] {
            for width in [320., 700.] {
                for configured in [0, 12] {
                    let mut ports = Ports {
                        physical: [6, 0, 0, 0, 0, 0],
                        configured: [configured, 0, 0, 0, 0, 0],
                    };
                    let before = ports;
                    let frame = crate::ui::offscreen_frame(
                        &ctx,
                        RawInput {
                            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 500.))),
                            ..Default::default()
                        },
                        |ui| edit(ui, pid, &mut ports),
                    );
                    let shown = frame.shapes.iter().any(|s| {
                        matches!(&s.shape, Shape::Text(t) if t.galley.text() == tr("Use detected"))
                    });
                    assert_eq!(shown, configured != 0, "{pid:04X} at {width}");
                    assert_eq!(ports, before, "rendering must not stage changes");
                }
            }
        }
    }
}
