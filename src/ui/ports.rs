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
    let mut empty = Vec::new();
    for i in 0..usize::from(n) {
        let detected = value.physical[i];
        if detected == 0 {
            empty.push((i + 1).to_string());
            continue;
        }
        let mut count = value.length(i).min(u16::from(limit)) as u8;
        let used_elsewhere = value.total() - u32::from(value.length(i));
        let left = u32::from(TOTAL)
            .saturating_sub(used_elsewhere)
            .clamp(1, u32::from(limit)) as u8;
        ui.push_id(i, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(trf!("Port {0}", i + 1));
                if ui
                    .add(
                        DragValue::new(&mut count)
                            .range(1..=left)
                            .suffix(format!(" {}", tr("LEDs")))
                            .clamp_existing_to_range(false),
                    )
                    .changed()
                {
                    value.configured[i] = count;
                }
                caption(ui, trf!("{0} detected", detected));
                if detected != u16::from(count)
                    && u16::from(left) >= detected
                    && small(ui, tr("Use detected")).clicked()
                {
                    value.configured[i] = detected as u8;
                }
            });
        });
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
