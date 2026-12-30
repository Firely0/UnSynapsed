//! Sampling rate belongs to the selected USB capture path. A profile stores
//! the rate alone. Endpoints, supported formats and connection IDs are live.
use super::*;
pub const TITLE: &str = "Sampling Rate";
pub fn rates(pid: u16) -> &'static [u32] {
    match pid {
        1346 | 1386 | 1391 => &[44100, 48000, 96000],
        1347 => &[44100, 48000],
        1422 | 1446 => &[48000, 96000],
        _ => &[],
    }
}
pub fn label(n: u32) -> String {
    format!("{} kHz", n as f64 / 1000.)
}
pub fn choice(pid: u16, n: u32) -> String {
    if matches!(pid, 1422 | 1446) {
        (n / 1000).to_string()
    } else {
        label(n)
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Format {
    pub id: String,
    pub name: String,
    pub hz: u32,
    pub supported: Vec<u32>,
    // Opaque, in-memory only. Don't let an edit restore a different channel
    // layout or bit depth that another application changed in the meantime.
    pub signature: Vec<u8>,
}
#[derive(Clone, Debug)]
pub struct Edit {
    pub before: Format,
    pub next: u32,
}
#[derive(Clone, Debug)]
pub struct Request {
    pub pid: u16,
    pub edit: Option<Box<Edit>>,
}
pub type Reply = std::result::Result<Format, String>;
impl Request {
    pub fn run(&self) -> Result<Format> {
        self.execute(|change| backend::sampling(self.pid, change))
    }
    fn execute(&self, mut visit: impl FnMut(Option<&Edit>) -> Result<Format>) -> Result<Format> {
        ensure!(!rates(self.pid).is_empty(), "Unknown microphone format");
        let before = visit(None)?;
        ensure!(
            !before.id.is_empty()
                && before.hz > 0
                && before.supported.iter().all(|v| rates(self.pid).contains(v)),
            "Check the connected microphone."
        );
        let Some(edit) = &self.edit else {
            return Ok(before);
        };
        ensure!(
            before == edit.before,
            "Microphone format changed. Refresh before applying."
        );
        ensure!(
            edit.next != before.hz && before.supported.contains(&edit.next),
            "Choose a supported rate."
        );
        let current = visit(Some(edit))?;
        ensure!(
            current.id == before.id && current.hz == edit.next,
            "The operating system did not confirm the new microphone rate. Refresh first."
        );
        Ok(current)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn microphone_rates_follow_each_catalog_and_do_not_assume_96k() {
        let mut n = 0;
        for p in PRODUCTS.values() {
            if let Some(field) = crate::panels::for_tab(p.model, "Mic")
                .iter()
                .flat_map(|g| &g.fields)
                .find(|f| f.label == TITLE)
            {
                let options = rates(p.pid)
                    .iter()
                    .map(|&hz| choice(p.pid, hz))
                    .collect::<Vec<_>>();
                assert_eq!(field.options, options, "{}", p.name);
                n += 1;
            }
        }
        assert_eq!(n, 6);
        for pid in [0x58e, 0x5a6] {
            assert!(PRODUCTS[&pid].tabs().contains(&"Mic"));
            assert_eq!(rates(pid), [48_000, 96_000]);
            assert_eq!(choice(pid, 96_000), "96");
        }
    }
    #[test]
    fn changing_a_rate_requires_the_same_format_and_endpoint_and_explicit_readback() -> Result<()> {
        let initial = Format {
            id: "capture1".into(),
            name: "Mic".into(),
            hz: 48000,
            supported: vec![44100, 48000],
            signature: vec![16, 2],
        };
        let mut op = Request {
            pid: 1347,
            edit: None,
        };
        let mut writes = 0;
        assert_eq!(
            op.execute(|e| {
                assert!(e.is_none());
                Ok(initial.clone())
            })?,
            initial
        );
        for next in [48000, 96000, 44100] {
            op.edit = Some(Box::new(Edit {
                before: initial.clone(),
                next,
            }));
            for wrong in 0..3 {
                let mut state = initial.clone();
                if wrong == 0 {
                    state.signature[0] = 24;
                }
                if wrong == 1 {
                    state.id = "capture2".into()
                }
                let result = op.execute(|e| {
                    if let Some(e) = e {
                        writes += 1;
                        state.hz = e.next;
                    }
                    Ok(state.clone())
                });
                assert_eq!(result.is_ok(), wrong == 2 && next == 44100)
            }
        }
        assert_eq!(writes, 1);
        assert!(op.execute(|_| Ok(initial.clone())).is_err());
        let mut attempts = 0;
        assert!(
            op.execute(|change| {
                if change.is_some() {
                    attempts += 1;
                    anyhow::bail!("busy");
                }
                Ok(initial.clone())
            })
            .is_err()
        );
        assert_eq!(attempts, 1);
        Ok(())
    }
}
