//! Explain a reviewed assignment from sysfs metadata only. Reuse the
//! actual source selection rules. The live filter still has to verify
//! each descriptor, capabilities, held keys and exclusive access.
use super::{identity::NodeId, *};

pub(crate) struct Review {
    unit: units::Unit,
    requested: Vec<u8>,
    nodes: Vec<Option<NodeId>>,
    caps: Vec<Caps>,
    types: Vec<Vec<u16>>,
}

fn codes(text: &str) -> Option<Vec<u16>> {
    let mut result = Vec::new();
    for (i, word) in text.split_ascii_whitespace().rev().enumerate() {
        let mut bits = usize::from_str_radix(word, 16).ok()?;
        while bits != 0 {
            let bit = i * usize::BITS as usize + bits.trailing_zeros() as usize;
            result.push(u16::try_from(bit).ok()?);
            bits &= bits - 1;
        }
    }
    Some(result)
}

impl Review {
    pub(crate) fn new(unit: units::Unit, requested: Vec<u8>) -> Self {
        Self {
            unit,
            requested,
            nodes: Vec::new(),
            caps: Vec::new(),
            types: Vec::new(),
        }
    }

    pub(crate) fn include(&mut self, path: &Path, dir: &Path, keys: &str, rel: &str) -> bool {
        let interface = selection::interface(self.unit, dir);
        let caps = Caps {
            interface,
            tilt_buttons: interface == Some(0) && selection::tilt_buttons(self.unit, dir),
            key: codes(keys).unwrap_or_default(),
            rel: codes(rel).unwrap_or_default(),
            abs: Vec::new(),
            msc: Vec::new(),
        };
        if !self
            .requested
            .iter()
            .any(|&u| selection::candidate(&caps, self.unit.pid, u).is_some())
        {
            return false;
        }
        let id = path
            .symlink_metadata()
            .ok()
            .filter(|m| m.file_type().is_char_device())
            .map(|m| NodeId::metadata(&m));
        // EV_ABS is already excluded by allowed() based on the type mask.
        let types = fs::read_to_string(dir.join("ev"))
            .ok()
            .and_then(|s| codes(&s))
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| vec![u16::MAX]);
        self.nodes.push(id);
        self.caps.push(caps);
        self.types.push(types);
        true
    }

    pub(crate) fn issues(&self, pairs: &[[u8; 2]]) -> Vec<(u8, String)> {
        let preference = keyboard::preferred(self.unit, &self.nodes);
        let mut frames = BTreeMap::<usize, Frame>::new();
        let mut failed = Vec::new();
        for &u in &self.requested {
            let check = selection::choose(&self.caps, self.unit.pid, u, preference).and_then(
                |(index, source)| {
                    ensure!(
                        selection::allowed(&self.caps[index], &self.types[index]),
                        "This Linux input also controls an unsupported device."
                    );
                    frames.entry(index).or_default().configure(source, u)
                },
            );
            if let Err(error) = check {
                failed.push((u, error.to_string()));
            }
        }
        for &[a, b] in pairs {
            if self.requested.contains(&a)
                && !failed.iter().any(|(u, _)| *u == a || *u == b)
                && !frames.values().any(|frame| {
                    let assigned = |key| frame.keys.values().any(|&u| u == key);
                    assigned(a) && assigned(b)
                })
            {
                failed.push((a, "Paired keys must share a Linux input interface".into()));
            }
        }
        failed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assignment_review_identifies_missing_split_duplicate_and_unsupported_sources() -> Result<()>
    {
        let mut review = Review::new(units::Unit::new(0x203, b"test", 1), vec![4, 7, 8]);
        let temp = tempfile::tempdir()?;
        let dir = temp.path();
        let source = &dir.join("event10");
        fs::write(dir.join("ev"), "3")?;
        assert!(!review.include(source, dir, "0", "0"));
        assert!(review.include(source, dir, "40000000", "0")); // KEY_A
        assert!(!review.include(source, dir, "1", "0"));
        let key_d = if usize::BITS == 64 {
            "100000000"
        } else {
            "1 0"
        };
        assert!(review.include(source, dir, key_d, "0"));
        assert_eq!(
            review.issues(&[[4, 7]]),
            [
                (
                    8,
                    "Linux did not expose all selected controls on this device.".to_owned()
                ),
                (
                    4,
                    "Paired keys must share a Linux input interface".to_owned()
                )
            ]
        );
        assert!(review.include(source, dir, key_d, "0"));
        fs::write(dir.join("ev"), "b")?;
        assert!(review.include(source, dir, "40000", "0")); // KEY_E with EV_ABS
        assert_eq!(
            review.issues(&[]),
            [
                (
                    7,
                    "More than one Linux input interface matches this control.".to_owned()
                ),
                (
                    8,
                    "This Linux input also controls an unsupported device.".to_owned()
                )
            ]
        );
        assert!(codes("7 ?").is_none());
        Ok(())
    }
}
