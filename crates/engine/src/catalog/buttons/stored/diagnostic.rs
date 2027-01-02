//! Read-only layer checks for --read-controls. Print selectors and format checks
//! only. Never include actions, profile names or identifiers.
use super::{BTreeSet, PRODUCTS, Route, TRINITY, spec};
use crate::{
    catalog::{Session, firmware, onboard},
    link::ReadOnly,
};

impl Session {
    pub fn button_layer_diagnostic(self) -> Option<String> {
        let (mut link, _) = self.0?;
        if link.io.paired_receiver().is_some() && !super::selectors::v2(&link) {
            return None;
        }
        let buttons: &[u8] = match link.pid {
            0x0060 => &[1, 2, 3, 4, 5, 6, 7, 9, 10, 11, 12, 14],
            TRINITY => &[11, 12, 52, 53],
            0x008f | 0x0090 => &[3, 9, 10, 11, 12, 52, 53],
            0x0096 => &[3, 64, 65, 66, 67, 68, 69, 70, 71, 72, 73, 74, 75],
            0x00a7 | 0x00a8 => &[
                3, 4, 5, 9, 10, 14, 52, 53, 64, 65, 66, 67, 68, 69, 70, 71, 72, 73, 74, 75, 80, 81,
                82, 83, 84, 85, 96, 109,
            ],
            0x00e2 | 0x00e3 => &[3, 4, 5, 9, 10, 14, 52, 53, 57, 96, 106, 128],
            0x00ea | 0x00eb => &[3, 4, 5, 9, 10, 14, 52, 53, 57, 106, 128],
            0x0099 => &[3, 4, 5, 9, 10, 15, 52, 53, 96, 106],
            _ => return None,
        };
        link.io = Box::new(ReadOnly(link.io));
        let spec = *spec(link.pid)?;
        let route = Route::new(&PRODUCTS[&link.pid], spec).ok()?;
        let firmware = firmware::diagnostic_mouse_version(&mut link)
            .map_or_else(|| "unknown".into(), |v| v.to_string());
        let mode = match onboard::mode(&mut link, spec) {
            Ok(true) => "driver",
            Ok(false) => "standalone",
            Err(_) => "unknown",
        };
        let mut rows = vec![format!(
            "{:04X}  firmware {firmware}, mode {mode}",
            link.pid
        )];
        // Single-slot products have no active-profile register.
        let active = self.2.or_else(|| (spec.slots == 1).then_some(1));
        let Some(active) = active.filter(|_| onboard::guard(&mut link, self.2).is_ok()) else {
            rows.push("Layer check stopped. Active profile changed or unavailable".into());
            return Some(rows.join("\n"));
        };
        rows.push(format!("Active slot  {active}"));
        let Ok(ids) = route.inventory(&mut link) else {
            rows.push("Layer check stopped. Button inventory unavailable".into());
            return Some(rows.join("\n"));
        };
        // Slot 1 is the built-in profile. For mice with a live editor,
        // compare the volatile bank to the active saved one without
        // changing the selected slot or device mode.
        let mut slots = BTreeSet::from([1, active]);
        if spec.slots > 1 && super::super::mouse_dpi(&PRODUCTS[&link.pid]).is_some() {
            slots.insert(0);
        }
        for &id in buttons {
            if !ids.contains(&id) {
                rows.push(format!("Input {id} absent from button inventory"));
                continue;
            }
            let mut live = None;
            for &slot in &slots {
                let mut replies = [vec![], vec![]];
                let mut first = [None; 2];
                let result = route.observe_layers(&mut link, slot, id, |tx, layer, record| {
                    let i = usize::from(layer);
                    let previous = *first[i].get_or_insert(record);
                    let note = if previous == record {
                        ""
                    } else if previous.reported != record.reported {
                        " (echo changed)"
                    } else if previous.matches(record) {
                        " (length changed)"
                    } else if first[1 - i] == Some(record) {
                        " (other layer repeated)"
                    } else {
                        " (assignment changed)"
                    };
                    replies[i].push(format!("{tx:02X}→{}{note}", record.reported));
                    Ok(())
                });
                let status = match result.as_deref() {
                    Ok([a, b])
                        if super::selectors::bank_proof(&link, slot)
                            && a.reported == b.reported
                            && !super::selectors::different(link.pid, id, a.action, b.action) =>
                    {
                        "fixed mode, no independent difference"
                    }
                    Ok([a, b]) if a.reported == b.reported => "verified pair (fixed mode)",
                    Ok(_) => "verified",
                    Err(_) => "unverified",
                };
                if let Ok([a, b]) = result.as_deref()
                    && a.reported == b.reported
                {
                    let layers = if super::selectors::different(link.pid, id, a.action, b.action) {
                        "different actions"
                    } else {
                        "no independent difference"
                    };
                    rows.push(format!(
                        "Input {id}, slot {slot}: fixed mode {}, {layers}",
                        a.reported
                    ));
                }
                for (layer, samples) in replies.iter().enumerate() {
                    let address = [slot, id, layer as u8];
                    rows.push(format!(
                        "02/8C {address:?} {status}  TX→mode {}",
                        samples.join(", ")
                    ));
                }
                match result {
                    Ok(values) if slot == 0 => {
                        if id == 57 {
                            for (layer, value) in values.iter().enumerate() {
                                let target = super::super::Target {
                                    pid: link.pid,
                                    id,
                                    shift: layer == 1,
                                };
                                let format = if target.can_restore(&value.action) {
                                    "recognized"
                                } else {
                                    "unrecognized"
                                };
                                rows.push(format!(
                                    "Input {id} layer {layer}: live format {format}"
                                ));
                            }
                        }
                        live = Some(values);
                    }
                    Ok(values) if slot == active => {
                        if let Some(live) = &live {
                            for (layer, (a, b)) in live.iter().zip(values).enumerate() {
                                let same = crate::bindings::key_action(a.action)
                                    == crate::bindings::key_action(b.action);
                                let comparison = if same { "matches" } else { "differs from" };
                                rows.push(format!(
                                    "Input {id} layer {layer}: live {comparison} slot {slot}"
                                ));
                            }
                        }
                    }
                    Ok(_) => (),
                    Err(err) => rows.push(format!("Input {id}, slot {slot}: {err}")),
                }
            }
        }
        if route.inventory(&mut link).as_ref().ok() != Some(&ids)
            || onboard::guard(&mut link, self.2).is_err()
        {
            rows.push("Discard layer results. Button inventory or active profile changed".into());
        }
        Some(rows.join("\n"))
    }
}
