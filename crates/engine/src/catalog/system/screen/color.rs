//! ICC associations and the operating system's color mode are independent
//! of a factory preset. A file named "Native.icm" proves only its filename.
use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    Standard,
    Wide,
    Hdr,
    Advanced,
}
impl Signal {
    pub fn label(self) -> &'static str {
        match self {
            Self::Standard => "SDR",
            Self::Wide => "Wide color gamut",
            Self::Hdr => "HDR",
            Self::Advanced => "Advanced Color",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profiles {
    pub names: Vec<String>,
    pub current: String,
    pub read_only: Option<&'static str>,
}

impl Profiles {
    pub(super) fn normalize(mut self) -> Result<Self, String> {
        const NO_LIST: &str = "No selectable color profiles are associated with this panel.";
        if self.current.is_empty() {
            return Err(NO_LIST.into());
        }
        self.names.sort();
        self.names.dedup();
        if !self.names.contains(&self.current) {
            self.names = vec![self.current.clone()];
            self.read_only.get_or_insert(NO_LIST);
        }
        Ok(self)
    }
}

pub(super) const PENDING: &str = "ICC change unconfirmed. Waiting for the original display before restoring its previous profile.";
const CHECK: &str =
    "Could not verify the original display and ICC profile. Check system color settings.";

pub(super) struct Rollback {
    pub(super) pid: u16,
    pub(super) next: Instant,
    panel: Panel,
    original: String,
    sent: bool,
    attempts: u8,
}

impl Service {
    pub(super) fn set_color(&mut self, h: &impl Host, mut before: View, i: usize) -> Result<View> {
        let profiles = before
            .panel
            .colors
            .as_ref()
            .ok()
            .context("No color profiles")?;
        if let Some(reason) = profiles.read_only {
            bail!("{reason}");
        }
        let name = profiles.names.get(i).context("Unknown profile")?;
        ensure!(name != &profiles.current, "This profile is already active");
        h.set_profile(&before.panel, name)?;
        if let Ok(after) = self.fresh(h)
            && let Ok(active) = &after.panel.colors
        {
            ensure!(
                active.current == *name,
                "The system did not confirm the default profile"
            );
            self.panel = Some(after.clone());
            return Ok(after);
        }
        // The API accepted the change, but a hotplug, mode change or lost
        // read interrupted confirmation. Retain only the expected result and
        // old selection. Never retry the user's unconfirmed write.
        let target = name.clone();
        let expected = before.panel.colors.as_mut().unwrap();
        let original = std::mem::replace(&mut expected.current, target);
        self.color_rollback = Some(Rollback {
            pid: before.pid,
            next: Instant::now(),
            panel: before.panel,
            original,
            sent: false,
            attempts: 12,
        });
        bail!(PENDING)
    }

    pub(super) fn undo_color(&mut self, h: &impl Host) -> Result<View> {
        let mut undo = self.color_rollback.take().context(CHECK)?;
        loop {
            let found = h.panel().and_then(Panel::normalize).ok().filter(|p| {
                p.key == undo.panel.key && p.signal == undo.panel.signal && p.colors.is_ok()
            });
            let Some(panel) = found else {
                if undo.attempts > 0 {
                    undo.attempts -= 1;
                    undo.next = Instant::now() + Duration::from_millis(350);
                    self.color_rollback = Some(undo);
                    bail!(PENDING);
                }
                bail!(CHECK);
            };
            if panel
                .colors
                .as_ref()
                .is_ok_and(|c| c.current == undo.original)
            {
                // Refresh only the same live view. Don't revive a forgotten
                // device or take ownership of a separately changed rate.
                let current = self
                    .panel
                    .as_mut()
                    .filter(|v| {
                        v.pid == undo.pid
                            && v.panel.same_screen(&panel)
                            && v.panel.rate == panel.rate
                    })
                    .context("Display settings changed. Read controls again.")?;
                current.panel = panel;
                return Ok(current.clone());
            }
            // The exact old association list and our own selection must
            // still be in effect. A new default belongs to somebody else.
            ensure!(!undo.sent && panel.colors == undo.panel.colors, CHECK);
            undo.sent = true;
            h.set_profile(&panel, &undo.original)?;
        }
    }

    pub(super) fn finish_color(&mut self, h: &impl Host) -> Option<Result<View>> {
        self.color_rollback.as_ref()?;
        let mut result = self.undo_color(h);
        for _ in 0..3 {
            if self.color_rollback.is_none() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
            result = self.undo_color(h);
        }
        Some(result)
    }
}
