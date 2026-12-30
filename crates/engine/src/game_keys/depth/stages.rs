//! Two independent switch actions. A travel sample can cross both points
//! at once. Press shallow first, release deep first, and keep each action's
//! hysteresis separate. These rules are never flattened into the firmware's
//! single-key assignment or the four-point Dynamic Keystroke editor.
use super::*;

pub const TITLE: &str = "Dual-step actuation";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Output {
    Keyboard { key: u8, mods: u8 },
    Button(pad::Destination),
}

impl Output {
    pub fn row(self) -> Option<Row> {
        let Self::Keyboard { key, mods } = self else {
            return None;
        };
        Some(Row {
            key,
            mods,
            points: [Trigger::Hold, Trigger::Hold, Trigger::Hold, Trigger::None],
        })
    }

    pub fn target(self) -> Option<pad::Destination> {
        match self {
            Self::Button(t) => Some(t),
            _ => None,
        }
    }

    pub fn summary(self) -> String {
        match self {
            Self::Button(t) => t.name(),
            _ => self.row().unwrap().label(),
        }
    }

    fn validate(self, model: u16) -> Result<()> {
        match self {
            Self::Button(t) => {
                ensure!(!t.analog(), "Choose a digital button for this stage.");
                pad::Mapping::new(model, t).validate(model)
            }
            _ => self.row().unwrap().validate(),
        }
    }
}

// Keep the device's native units, including values between slider ticks.
// Legacy position reports are bytes expanded by 257 by the HID decoder.
// Newer boards and keypads send 16-bit samples directly.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stage {
    pub press: u16,
    pub release: u16,
    pub output: Output,
}

pub fn byte_sensor(model: u16) -> bool {
    actuation::maximum(model) == 36
}

pub fn raw(model: u16, tenths: u8) -> u16 {
    if byte_sensor(model) {
        ((u16::from(tenths.saturating_sub(15)) * 255 + 10) / 21).min(255)
    } else {
        u16::from(tenths).saturating_mul(actuation::TENTH)
    }
}

pub fn tenths(model: u16, raw: u16) -> u8 {
    if byte_sensor(model) {
        15 + ((raw.min(255) * 21 + 127) / 255) as u8
    } else {
        ((u32::from(raw) + u32::from(actuation::TENTH / 2)) / u32::from(actuation::TENTH)) as u8
    }
}

impl Stage {
    fn threshold(self, model: u16, held: bool) -> u16 {
        let n = if held { self.release } else { self.press };
        if byte_sensor(model) {
            // The first generation clamps very shallow make/break values.
            n.max(16).saturating_mul(257)
        } else {
            n.max(1)
        }
    }

    fn validate(self, model: u16) -> Result<()> {
        let valid = if byte_sensor(model) {
            self.press <= 255 && self.release <= self.press.max(12)
        } else {
            let limit = if actuation::maximum(model) == 28 {
                28 * actuation::TENTH
            } else {
                u16::MAX
            };
            (actuation::TENTH..=limit).contains(&self.press)
                && (actuation::MIN_RELEASE..=self.press).contains(&self.release)
        };
        ensure!(valid, "Choose a valid actuation point");
        self.output.validate(model)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pair {
    pub stages: [Stage; 2],
}

pub fn available(p: &Product, b: &Input) -> bool {
    p.pid == p.model
        && !p.bluetooth
        && pad::supported(p.pid)
        && sensor(p, b).is_some()
        && b.layer_editable(p, false)
        && defaults::menu(p.model, &b.id).is_some_and(|m| m.has("KEYBOARD_FUNCTION"))
        && original(p, b).is_ok()
}

impl Pair {
    pub fn new(model: u16, key: u8) -> Self {
        let levels = match actuation::maximum(model) {
            28 => [10, 23],
            36 => [18, 32],
            _ => [12, 32],
        };
        let mut stages = levels.map(|n| Stage {
            press: raw(model, n),
            release: raw(model, n - 1),
            output: Output::Keyboard { key, mods: 0 },
        });
        stages[1].output = Output::Keyboard { key: 0, mods: 0 };
        Self { stages }
    }

    pub fn targets(&self) -> impl Iterator<Item = pad::Destination> + '_ {
        self.stages.iter().filter_map(|s| s.output.target())
    }

    pub fn available(&self, p: &Product, b: &Input) -> bool {
        available(p, b) && self.targets().all(|t| t.port().available(p, b))
    }

    pub fn validate(&self, model: u16) -> Result<()> {
        let [a, b] = self.stages;
        for s in self.stages {
            s.validate(model)?;
        }
        ensure!(
            a.threshold(model, false) < b.threshold(model, false),
            "The second stage must be deeper than the first."
        );
        ensure!(
            a.output != b.output,
            "Choose a different action for each stage."
        );
        Ok(())
    }

    pub fn summary(&self) -> String {
        self.stages.map(|s| s.output.summary()).join("  →  ")
    }

    pub fn update(
        &self,
        model: u16,
        held: &mut [bool; 4],
        sample: u16,
        mut emit: impl FnMut(usize, Edge),
    ) {
        for i in [1, 0] {
            if held[i] && sample < self.stages[i].threshold(model, true) {
                held[i] = false;
                emit(i, Edge::Release);
            }
        }
        for (i, stage) in self.stages.iter().enumerate() {
            if !held[i] && sample >= stage.threshold(model, false) {
                held[i] = true;
                emit(i, Edge::Press);
            }
        }
    }
}
