//! A Pod EQ shortcut belongs to a specific USB speaker endpoint. Only
//! products with a separate, verified bank selector are eligible.
use super::{Control, Curve, Link, Result, Value, ensure};
use crate::catalog::{PRODUCTS, Session, game_audio, levels::outputs};
use anyhow::Context;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Speaker {
    pub pid: u16,
    pub key: outputs::Key,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Bank {
    Default,
    Game,
    Movie,
    Music,
    Custom,
}
impl Bank {
    pub fn label(self) -> &'static str {
        match self {
            Self::Default => "Default",
            Self::Game => "Game",
            Self::Movie => "Movie",
            Self::Music => "Music",
            Self::Custom => "Custom",
        }
    }
    pub(super) fn index(self) -> u8 {
        match self {
            Self::Default => 0,
            Self::Game => 1,
            Self::Music => 2,
            Self::Movie => 3,
            Self::Custom => 16,
        }
    }
}

pub fn banks(pid: u16) -> &'static [Bank] {
    use Bank::*;
    match pid {
        0x570 | 0x5a2 | 0xf66 => &[Game, Movie, Music, Custom],
        super::v2::PRO | 0x5ab | 0x5ad => &[Default, Game, Movie, Music, Custom],
        _ => &[],
    }
}
impl Speaker {
    pub fn resolve(self, list: &outputs::List) -> bool {
        !banks(self.pid).is_empty()
            && self.key != [0; 32]
            && list
                .available
                .iter()
                .any(|o| o.key == self.key && o.pid == Some(self.pid))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Choice {
    Up,
    Down,
    Specific(Bank),
}
impl Choice {
    pub fn label(self) -> String {
        match self {
            Self::Up => "Cycle up audio EQ".into(),
            Self::Down => "Cycle down audio EQ".into(),
            Self::Specific(b) => format!("Audio EQ · {}", b.label()),
        }
    }
    fn next(self, pid: u16, from: u8) -> Option<Bank> {
        let presets = banks(pid);
        let current = presets.iter().position(|p| p.index() == from);
        match self {
            Self::Up => Some(presets[(current? + presets.len() - 1) % presets.len()]),
            Self::Down => Some(presets[(current? + 1) % presets.len()]),
            Self::Specific(bank) => (current.is_some() && presets.contains(&bank)).then_some(bank),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Action {
    pub target: Speaker,
    pub choice: Choice,
}
impl Action {
    pub fn valid(self) -> bool {
        let options = banks(self.target.pid);
        self.target.key != [0; 32]
            && !options.is_empty()
            && match self.choice {
                Choice::Specific(bank) => options.contains(&bank),
                _ => true,
            }
    }
    pub fn run(self) -> Result<Value> {
        ensure!(self.valid(), "Choose a supported USB speaker and preset.");
        let product = PRODUCTS
            .get(&self.target.pid)
            .context("Speaker unavailable.")?;
        ensure!(
            product.controls.contains(&Control::PlaybackEq),
            "No speaker EQ controls."
        );
        let mut link = product.open_controls()?;
        ensure!(
            self.target.resolve(&outputs::run(None)?),
            "Reconnect the speaker selected for this shortcut."
        );
        self.switch(&mut link)
    }
    // A shortcut uses its own link. Keep the matching editor's EQ in sync
    // with the verified readback, revoking only that control on failure.
    pub fn finish(
        self,
        editor: &mut Session,
        result: Result<Value, String>,
    ) -> Result<Value, String> {
        let report = game_audio::Report {
            pid: self.target.pid,
            control: Control::PlaybackEq,
            result,
        };
        report.refresh(editor);
        report.result
    }
    pub(in crate::catalog) fn switch(self, link: &mut Link) -> Result<Value> {
        ensure!(
            self.valid() && self.target.pid == link.pid,
            "Unexpected speaker."
        );
        let c = Control::PlaybackEq;
        let current = c.read(link)?;
        let index = |v| match v {
            Value::SpeakerEq(curve) => Some(curve.preset()),
            Value::NommoEq(eq) => Some(eq.preset.index()),
            Value::BandEq(b) => Some(b.index),
            _ => None,
        };
        let start = index(current).context("No preset selector.")?;
        let next = self
            .choice
            .next(link.pid, start)
            .context("Unavailable preset.")?;
        if start == next.index() {
            return Ok(current);
        }
        let value = match current {
            Value::SpeakerEq(_) => Value::SpeakerEq(match next {
                Bank::Default => anyhow::bail!("No Default bank on this speaker."),
                Bank::Game => Curve::Game,
                Bank::Movie => Curve::Movie,
                Bank::Music => Curve::Music,
                Bank::Custom => Curve::RecallCustom,
            }),
            Value::BandEq(mut b) => {
                b.index = next.index();
                Value::BandEq(b.selection())
            }
            Value::NommoEq(mut eq) if link.pid == super::v2::PRO => {
                eq.preset = next;
                Value::NommoEq(eq)
            }
            _ => anyhow::bail!("Unknown speaker equalizer."),
        };
        c.change(link, current, value)?;
        let result = c.read(link)?;
        ensure!(
            index(result) == Some(next.index()),
            "Speaker preset changed again. Refresh the device."
        );
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preset_order_uses_menu_order_and_excludes_unsupported_default() {
        for pid in [super::super::v2::PRO, 0x570, 0x5a2, 0xf66, 0x5ab, 0x5ad] {
            assert!(PRODUCTS[&pid].controls.contains(&Control::PlaybackEq));
            assert_eq!(Choice::Down.next(pid, 1), Some(Bank::Movie));
            assert_eq!(Choice::Up.next(pid, 2), Some(Bank::Movie));
            let first = banks(pid)[0];
            assert_eq!(Choice::Up.next(pid, first.index()), Some(Bank::Custom));
            assert_eq!(Choice::Down.next(pid, 16), Some(first));
            assert!(Choice::Down.next(pid, 255).is_none());
        }
        assert!(Choice::Specific(Bank::Default).next(0x570, 1).is_none());
        for pid in [0x55b, 0x55c, 0x55d, 0x55e] {
            assert!(Choice::Up.next(pid, 1).is_none());
        }
    }
    #[test]
    fn pro_default_can_be_recalled_and_cycled_from_the_pod() {
        let pid = super::super::v2::PRO;
        let from = Bank::Default.index();
        for &bank in banks(pid) {
            assert_eq!(Choice::Specific(bank).next(pid, from), Some(bank));
            assert_eq!(Choice::Specific(bank).next(pid, 255), None);
        }
        assert_eq!(Choice::Up.next(pid, from), Some(Bank::Custom));
        assert_eq!(Choice::Down.next(pid, from), Some(Bank::Game));
        assert_eq!(
            Choice::Specific(Bank::Default).next(pid, 1),
            Some(Bank::Default)
        );
        assert_eq!(Choice::Specific(Bank::Music).next(0x570, from), None);
    }
}
