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
    let mut skipped = Vec::new();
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
        let pair = if p.pid == TRINITY || paired_selectors(l, slot) {
            let Some(pair) = bank
                .verified(route, l, slot, id)
                .with_context(|| format!("Cannot verify {} in slot {slot}", b.label))?
            else {
                // A Naga X can return a fixed 1 for scroll click and a
                // fixed 0 for the verified thumb grid in the same slot.
                // Never borrow evidence across modes or invent either layer.
                skipped.push((id, &b.label));
                continue;
            };
            Some(pair)
        } else {
            None
        };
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
    if let Some(&(id, label)) = skipped.first()
        && layers.iter().all(BTreeMap::is_empty)
    {
        return Err(anyhow::anyhow!(selectors::indistinguishable(id)))
            .with_context(|| format!("Cannot verify {label} in slot {slot}"));
    }
    for (_, label) in skipped {
        warnings.push(format!(
            "Skipped {label}. The mouse did not distinguish Standard from HyperShift."
        ));
    }
    Ok(layers)
}
