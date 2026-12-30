//! Display the fields the selected transport can read. A published number,
//! an alternate USB route and a cached reading are independent evidence.
use super::*;
use crate::catalog::firmware::Fields;

#[derive(Clone, Copy)]
enum Part {
    Device,
    Receiver,
}

impl Part {
    fn readable(self, fields: Fields) -> bool {
        match self {
            Self::Device => fields.device || fields.stream,
            Self::Receiver => fields.receiver,
        }
    }

    fn alternatives(self, selected: Target) -> Vec<String> {
        let Some(p) = PRODUCTS.get(&selected.pid) else {
            return vec![];
        };
        PRODUCTS
            .values()
            .filter(|other| other.model == p.model)
            .map(|other| Target {
                pid: other.pid,
                via: None,
            })
            .filter(|route| *route != selected && self.readable(route.fields()))
            .map(|route| format!("{:04X}", route.pid))
            .collect()
    }
}

#[derive(Default, Debug)]
pub(super) struct Row {
    pub line: Option<String>,
    pub notes: Vec<String>,
}

pub(super) fn rows(
    selected: Target,
    read: Option<&Installed>,
    listing: Option<&Publication>,
    compare: bool,
) -> Vec<Row> {
    let fields = selected.fields();
    let mut rows = vec![];
    for part in [Part::Device, Part::Receiver] {
        let (label, now, listed, unsupported, stream) = match part {
            Part::Device => (
                tr(selected.device_label()),
                read.and_then(|r| r.device),
                listing.and_then(|v| v.device),
                listing.is_some_and(|v| v.unsupported_device),
                read.and_then(|r| r.stream),
            ),
            Part::Receiver => (
                tr("Receiver"),
                read.and_then(|r| r.receiver),
                listing.and_then(|v| v.receiver),
                listing.is_some_and(|v| v.unsupported_receiver),
                None,
            ),
        };
        let supported = part.readable(fields);
        let three = matches!(part, Part::Device) && (fields.stream || stream.is_some());
        let mut row = Row::default();
        if let Some([a, b, c]) = stream {
            let current = format!("{a}.{b}.{c}");
            row.line = Some(match listed {
                Some(version) => trf!("{0} {1}  ·  Razer lists {2}", label, current, version),
                None => format!("{label} {current}"),
            });
        } else {
            row.line = comparison(
                label,
                now,
                listed,
                compare && supported && !three && !unsupported,
            );
        }
        let mut explain = |reason: &str| row.notes.push(format!("{label} · {reason}"));
        if !supported {
            let other = part.alternatives(selected);
            if !other.is_empty() {
                explain(&trf!(
                    "Use USB connection {0} to read this version.",
                    other.join(&format!(" {} ", tr("or")))
                ));
            } else if now.is_some()
                || listed.is_some()
                || matches!(part, Part::Receiver) && selected.has_receiver()
                || matches!(part, Part::Device) && fields.receiver
            {
                explain(tr("No supported firmware read for this component."));
            }
        } else if read.is_some() && now.is_none() && stream.is_none() {
            explain(tr("No version returned for this component."));
        }
        if three && (stream.is_some() || listed.is_some()) {
            explain(tr("Three-part and four-part versions cannot be compared."));
        }
        if unsupported {
            explain(tr("The listed version has an unsupported format."));
        } else if listed.is_none()
            && supported
            && listing.is_some_and(|p| p.device.is_some() || p.receiver.is_some())
        {
            explain(tr("No version listed for this component."));
        }
        if row.line.is_some() || !row.notes.is_empty() {
            rows.push(row);
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(target: Target, value: &Installed, listing: &Publication) -> String {
        rows(target, Some(value), Some(listing), true)
            .into_iter()
            .flat_map(|row| row.line.into_iter().chain(row.notes))
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn direct(pid: u16) -> Target {
        Target { pid, via: None }
    }

    #[test]
    fn incompatible_and_missing_reads_are_never_promoted_to_live_matches() {
        let old = Version::reported([1, 0, 0, 0]);
        let new = Version::reported([2, 0, 0, 0]);
        let listed = Publication {
            device: new,
            receiver: new,
            ..Default::default()
        };
        let both = Installed {
            device: old,
            receiver: old,
            stream: None,
        };
        for (pid, expected) in [
            (0x056b, "Use USB connection 056C"),
            (0x056c, "Use USB connection 056B"),
            (0x101e, "Device · No supported firmware read"),
            (0x0570, "Receiver · No supported firmware read"),
            (0x0f66, "Receiver · No supported firmware read"),
        ] {
            let rendered = text(direct(pid), &both, &listed);
            assert_eq!(
                rendered.matches("Update available").count(),
                1,
                "{pid:04X} {rendered}"
            );
            assert!(rendered.contains(expected), "{pid:04X} {rendered}");
        }
        let via = Target {
            pid: 0x00a7,
            via: Some(0x00cf),
        };
        let rendered = text(via, &both, &listed);
        assert_eq!(rendered.matches("Update available").count(), 1);
        assert!(rendered.contains("Receiver · Use USB connection 00A8"));
        let stream = Installed {
            stream: Some([1, 2, 3]),
            ..Default::default()
        };
        for pid in [0x0d06, 0x0d09] {
            let rendered = text(direct(pid), &stream, &listed);
            assert!(rendered.contains("Device 1.2.3") && rendered.contains("Razer lists 2.0.0.0"));
            assert!(
                rendered.contains("cannot be compared") && !rendered.contains("Update available")
            );
        }
    }

    #[test]
    fn distinguish_unlisted_unsupported_and_unreported_versions() {
        let version = Version::reported([1, 2, 3, 4]);
        let mut listed = Publication {
            device: version,
            ..Default::default()
        };
        let value = Installed {
            receiver: version,
            ..Default::default()
        };
        let rendered = text(direct(0x0f45), &value, &listed);
        assert!(rendered.contains("Device · No version returned for this component."));
        assert!(rendered.contains("Receiver · No version listed for this component."));
        listed.unsupported_receiver = true;
        let malformed = text(direct(0x0f45), &value, &listed);
        assert!(malformed.contains("Receiver · The listed version has an unsupported format."));
        assert!(!malformed.contains("No version listed"));
        let listing = Publication {
            device: version,
            ..Default::default()
        };
        let value = Installed {
            device: version,
            ..Default::default()
        };
        let receiver = text(direct(0x0a61), &value, &listing);
        assert!(receiver.contains("USB receiver 1.2.3.4  ·  Matches Razer’s listing"));
        let ble = text(direct(0x0a62), &value, &listing);
        assert!(ble.contains("USB receiver · Use USB connection 0A61"));
        assert!(!ble.contains("Matches Razer"));
    }

    #[test]
    fn each_direct_endpoint_compares_only_its_declared_fields() {
        let v = Version::reported([1, 2, 3, 4]);
        let value = Installed {
            device: v,
            receiver: v,
            stream: None,
        };
        let listed = Publication {
            device: v,
            receiver: v,
            ..Default::default()
        };
        for &pid in PRODUCTS.keys() {
            let target = direct(pid);
            let fields = target.fields();
            let rendered = text(target, &value, &listed);
            assert_eq!(
                rendered.matches("Matches Razer").count(),
                usize::from(fields.device) + usize::from(fields.receiver),
                "{pid:04X} {rendered}"
            );
        }
    }
}
