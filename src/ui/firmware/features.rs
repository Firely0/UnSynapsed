//! Feature eligibility depends on the active component and connection.
//! A listing, an installed version or a minimum alone cannot unlock a rate.
use super::*;
use crate::catalog::{firmware::publication::Minimum, polling};
use std::collections::{BTreeMap, BTreeSet};

fn requirements(selected: Target, shared_dock: bool) -> BTreeMap<(u16, Version), BTreeSet<u16>> {
    let mut requirements = BTreeMap::<_, BTreeSet<_>>::new();
    let Some(product) = PRODUCTS.get(&selected.pid).filter(|p| p.family == "Mouse") else {
        return requirements;
    };
    if !selected.fields().device {
        return requirements;
    }
    if let Some(receiver) = selected.via {
        // With an active pairing, never suggest another route's minimum.
        if let Some(key) = polling::mouse_requirement(selected.pid, Some(receiver), shared_dock) {
            requirements.entry(key).or_default().insert(receiver);
        }
    } else {
        // The same listing also appears when reading the mouse by cable.
        // Name the actual compatible receiver IDs, not the wired endpoint.
        for p in PRODUCTS.values().filter(|p| p.model == product.model) {
            if let Some(key) = polling::mouse_requirement(p.pid, None, false) {
                requirements.entry(key).or_default().insert(p.pid);
            }
            for &(receiver, _) in crate::pairing::RECEIVERS {
                if let Some(key) = polling::mouse_requirement(p.pid, Some(receiver), false) {
                    requirements.entry(key).or_default().insert(receiver);
                }
            }
        }
    }
    requirements
}

pub(super) fn notes(
    selected: Target,
    shared_dock: bool,
    current: Option<Version>,
    listing: Option<&Publication>,
) -> Vec<String> {
    let mut notes = vec![];
    match listing.and_then(|entry| entry.minimum) {
        Some(Minimum::SynapseSupport(floor)) if selected.pid == 0x1013 => {
            notes.push(trf!(
                "Synapse marks device firmware below {0} as unsupported.",
                floor
            ));
        }
        Some(Minimum::Unconfirmed) => {
            notes.push(tr("This listing includes other firmware requirements. Check your exact model on Razer Support.").into());
        }
        _ => {}
    }
    if current.is_none() && listing.is_none() {
        return notes;
    }
    for ((hz, required), receivers) in requirements(selected, shared_dock) {
        let below = listing
            .and_then(|entry| entry.device)
            .is_some_and(|v| v < required);
        if !below && current.is_some_and(|v| v >= required) {
            continue;
        }
        if hz == 2000 {
            notes.push(trf!(
                "With two devices paired, 2,000 Hz requires a live rate reading and mouse firmware {0} or later.",
                required
            ));
        } else {
            let list = receivers
                .into_iter()
                .map(|id| format!("{id:04X}"))
                .collect::<Vec<_>>()
                .join(&format!(" {} ", tr("or")));
            notes.push(trf!(
                "8,000 Hz requires mouse firmware {0} or later and one device paired to receiver {1}.",
                required, list
            ));
        }
        if below {
            notes.push(tr("Razer’s listed version is below this feature minimum.").into());
        }
    }
    notes
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn viper_listing_match_cannot_confirm_high_speed_or_change_the_firmware_source() {
        let listed = Publication {
            device: Version::reported([1, 4, 1, 0]),
            receiver: Version::reported([8, 0, 0, 0]),
            ..Default::default()
        };
        for target in [
            Target {
                pid: 0xa5,
                via: None,
            },
            Target {
                pid: 0xa6,
                via: None,
            },
            Target {
                pid: 0xa6,
                via: Some(0xb3),
            },
        ] {
            let lines = notes(target, false, listed.device, Some(&listed)).join("\n");
            assert!(lines.contains("2.0.2.0") && lines.contains("00B3"));
            assert!(lines.contains("below this feature minimum"));
            assert!(!lines.contains("00A4") && !lines.contains("00CF"));
            assert!(!lines.contains("Update available"));
            let offline = notes(target, false, listed.device, None);
            assert_eq!(offline.len(), 1);
            assert!(notes(target, false, Version::reported([2, 0, 2, 0]), None).is_empty());
        }
        for (via, shared) in [(0xcf, false), (crate::model::DOCK, true)] {
            assert!(
                notes(
                    Target {
                        pid: 0xa6,
                        via: Some(via)
                    },
                    shared,
                    listed.device,
                    Some(&listed)
                )
                .is_empty()
            );
        }
    }

    #[test]
    fn sharing_the_dock_changes_the_rate_and_mouse_requirement() {
        let target = Target {
            pid: 0xab,
            via: Some(crate::model::DOCK),
        };
        let old = Version::reported([1, 0, 0, 0]);
        let single = notes(target, false, old, None).join(" ");
        let shared = notes(target, true, old, None).join(" ");
        assert!(single.contains("8,000 Hz") && single.contains("2.0.2.0"));
        assert!(shared.contains("2,000 Hz") && shared.contains("3.0.1.0"));
        assert!(!shared.contains("8,000 Hz"));
    }

    #[test]
    fn synapse_support_minimum_is_scoped_to_the_confirmed_controller() {
        let floor = Version::reported([3, 0, 0, 0]).unwrap();
        let listing = Publication {
            minimum: Some(Minimum::SynapseSupport(floor)),
            ..Default::default()
        };
        let warning =
            |pid, listing| notes(Target { pid, via: None }, false, None, Some(listing)).join(" ");
        assert!(warning(0x1013, &listing).contains("below 3.0.0.0"));
        assert!(warning(0x1012, &listing).is_empty());
        let unconfirmed = Publication {
            minimum: Some(Minimum::Unconfirmed),
            ..Default::default()
        };
        let blade = warning(0x2c6, &unconfirmed);
        assert!(blade.contains("other firmware requirements") && !blade.contains("3.0.0.0"));
    }
}
