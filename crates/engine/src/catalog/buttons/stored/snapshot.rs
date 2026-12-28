//! Export assignments only for physical addresses supported by the same
//! product's storage writer. Never infer a key from its screen position.
use super::*;
use crate::{bindings::Binding, catalog::onboard::inputs};

pub(crate) fn snapshot_keys(l: &mut Link, slot: u8, warnings: &mut Vec<String>) -> Result<Layers> {
    let p = &PRODUCTS[&l.pid];
    let s = *spec(l.pid).context("No profile storage")?;
    ensure!((1..=s.slots).contains(&slot), "Invalid profile slot");
    let route = Route::new(p, s)?;
    let ids = route.inventory(l)?;
    let mut layers = Layers::default();
    let mut seen = BTreeSet::new();
    let mut bank = selectors::BankCheck::default();
    if route.op == ANALOG {
        warnings.push("Analog actuation thresholds are excluded.".into());
    }
    for b in &p.layout().buttons {
        if !b.editable(p) || inputs::route(p, b).is_some() {
            continue;
        }
        let Some(id) = physical(p, s, b).filter(|id| ids.contains(id)) else {
            continue;
        };
        if !seen.insert(id) {
            continue;
        }
        let pair = (p.pid == TRINITY || paired_selectors(l, slot))
            .then(|| bank.read(route, l, slot, id))
            .transpose()
            .with_context(|| format!("Cannot verify {} in slot {slot}", b.label))?;
        for (layer, entries) in layers.iter_mut().enumerate() {
            let shift = layer == 1;
            if shift
                && !(route.has_shift(id)
                    && s.feature("hyperShiftGroup")
                    && b.layer_editable(p, true))
            {
                continue;
            }
            let mut raw = match &pair {
                Some(pair) => pair[layer].action,
                None => {
                    route
                        .read(l, [slot, id, layer as u8])
                        .with_context(|| format!("Cannot verify {} in slot {slot}", b.label))?
                        .action
                }
            };
            route.media_order(&mut raw);
            let action = Binding::from_report(&raw)
                .filter(|v| {
                    crate::product::defaults::allows_extra(&PRODUCTS[&p.model], &b.id, shift, v)
                })
                .map(|binding| Assignment {
                    binding,
                    name: None,
                })
                .filter(|a| {
                    supported(p, s, a)
                        || matches!(
                            a.binding.kind,
                            ActionKind::NativeDefault | ActionKind::Perfect180
                        )
                });
            if let Some(a) = action {
                entries.insert(b.id.clone(), a);
            } else {
                let layer = if shift { "HyperShift" } else { "Standard" };
                warnings.push(format!(
                    "Skipped {layer} · {} · unsupported action {}",
                    b.label, raw[0]
                ));
            }
        }
    }
    if route.op == MOUSE && !route.controller {
        ensure!(
            ids == route.inventory(l)?,
            "The button inventory changed during export"
        );
    }
    Ok(layers)
}
