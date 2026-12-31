//! The game list is shared. Each product independently chooses sound and
//! haptics. A later-running game wins only the columns it actually links.
mod device;
mod title;
use super::{Control, PRODUCTS, Product};
use crate::{games::Games, panels};
pub use device::{Bank, Report, Request, commands};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
pub use title::{Curves, Style};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Field {
    Output,
    Haptics,
}
pub use Field::{Haptics, Output};
impl Field {
    pub const ALL: [Self; 2] = [Self::Output, Self::Haptics];
    pub fn for_title(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|field| field.title() == s)
    }
    pub fn title(self) -> &'static str {
        match self {
            Output => "Game Profiles",
            Haptics => "Haptic Game Profiles",
        }
    }
    pub fn column(self) -> &'static str {
        match self {
            Output => "Audio Output",
            Haptics => "Audio-to-Haptics Profile",
        }
    }
    fn section(self) -> &'static str {
        match self {
            Output => "Sound",
            Haptics => "Haptics",
        }
    }
    pub fn available(self, model: u16) -> bool {
        // Clio and Soma route a front/rear pair from the Surround page.
        // They have no device preset selector on the Sound page.
        if self == Output && super::levels::surround::supported(model) {
            return true;
        }
        panels::layout::plan(model, self.section())
            .is_some_and(|p| p.names().any(|n| n == self.title()))
    }
    fn control(self) -> Control {
        match self {
            Output => Control::PlaybackEq,
            Haptics => Control::HapticProfile,
        }
    }
    pub fn native(self, p: &Product) -> bool {
        // Linked games can only use reversible selectors. The Nommo V2
        // family saves EQ changes and the X can erase the custom bands.
        self.available(p.model)
            && p.controls.contains(&self.control())
            && !(self == Output
                && (super::speakers::v2::supported(p.pid)
                    || super::levels::surround::supported(p.pid)))
    }
    pub fn choices(self, p: &Product) -> Vec<Mode> {
        if !self.available(p.model) {
            return vec![];
        }
        let mut out = vec![Mode::Current];
        if self == Haptics {
            if self.native(p) {
                out.extend(
                    ["Controlled", "Balanced", "Dynamic", "Custom"]
                        .map(|s| Mode::Preset(s.to_string())),
                );
            }
            return out;
        }
        if super::levels::surround::supported(p.pid) {
            return out;
        }
        if let Some((_, panel)) = equalizer(p.model)
            && let Some(spec) = &panel.equalizer
        {
            for (title, _) in spec.modes.iter().flat_map(|m| &m.curves) {
                let item = Mode::Preset(title.clone());
                if !out.contains(&item) && (!self.native(p) || device::has_preset(p.pid, title)) {
                    out.push(item);
                }
            }
        }
        // These are local binaural renders, independent of any licensed
        // per-game tuning packs. Speakers use stereo EQ only.
        if super::levels::surround::spatial::supported(p.pid) {
            out.extend([Mode::Immersive, Mode::Competitive]);
        }
        out
    }
}
pub fn equalizer(model: u16) -> Option<(&'static str, &'static panels::Panel)> {
    ["Sound", "EQ"].into_iter().find_map(|section| {
        panels::for_tab(model, section)
            .iter()
            .find(|p| p.title == "Audio Equalizer")
            .map(|p| (section, p))
    })
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode {
    Current,
    Preset(String),
    Immersive,
    Competitive,
    Title(Style),
}
impl Mode {
    pub fn label(&self) -> &str {
        match self {
            Self::Current => "Use current settings",
            Self::Preset(t) => t,
            Self::Immersive => "Immersive",
            Self::Competitive => "Competitive",
            Self::Title(Style::Immersive) => "Title EQ · Immersive",
            Self::Title(Style::Competitive) => "Title EQ · Competitive",
        }
    }
}
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Profiles {
    output: Option<Mode>,
    haptics: Option<Mode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    curves: Option<Curves>,
}
impl Profiles {
    pub fn get(&self, field: Field) -> Option<&Mode> {
        match field {
            Output => self.output.as_ref(),
            Haptics => self.haptics.as_ref(),
        }
    }
    pub fn set(&mut self, field: Field, mode: Option<Mode>) {
        match field {
            Output => {
                if mode.is_none() {
                    self.curves = None;
                }
                self.output = mode;
            }
            Haptics => self.haptics = mode,
        }
    }
    pub fn choices(&self, field: Field, p: &Product) -> Vec<Mode> {
        let mut options = field.choices(p);
        if !options.is_empty() && field == Output && self.curves.is_some() {
            options.extend(Style::ALL.map(Mode::Title));
        }
        options
    }
    pub fn curves(&self) -> Option<&Curves> {
        self.curves.as_ref()
    }
    pub fn select_curves(&mut self, curves: Curves, style: Style) -> bool {
        if self.output.is_none() || !curves.valid() {
            return false;
        }
        self.curves = Some(curves);
        self.output = Some(Mode::Title(style));
        true
    }
    pub fn empty(&self) -> bool {
        self.output.is_none() && self.haptics.is_none()
    }
    pub fn valid(&self, model: u16) -> bool {
        PRODUCTS.get(&model).is_some_and(|p| {
            p.model == model
                && !self.empty()
                && self
                    .curves
                    .as_ref()
                    .is_none_or(|v| self.output.is_some() && v.valid())
                && Field::ALL.into_iter().all(|field| {
                    self.get(field)
                        .is_none_or(|choice| self.choices(field, p).contains(choice))
                })
        })
    }
}
pub type Rules = BTreeMap<u16, Profiles>;
pub fn wanted(games: &Games, running: &[String]) -> Rules {
    let mut requested = Rules::new();
    for game in running
        .iter()
        .filter_map(|name| games.get(name))
        .filter(|g| !g.removed)
    {
        for (&model, tuning) in &game.audio {
            for field in Field::ALL {
                if let Some(mode) = tuning.get(field) {
                    let target = requested.entry(model).or_default();
                    target.set(field, Some(mode.clone()));
                    if field == Output {
                        target.curves = tuning.curves.clone();
                    }
                }
            }
        }
    }
    requested
}

#[cfg(test)]
mod tests;
