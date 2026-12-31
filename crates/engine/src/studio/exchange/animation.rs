//! Convert between a Chroma color plane and one Studio design. Import
//! creates ordinary editable layers. Export samples only deterministic
//! effects. Neither direction probes hardware or starts a live sampler.
use super::*;
use crate::chroma::{Frame, Kind as Class, animation::Animation};
use std::time::Duration;

mod import;
mod render;
#[cfg(test)]
mod tests;

const MISMATCH: &str = "Choose a matching device layout for this animation.";
const COMPLEX: &str = "This animation exceeds 32 Studio layers or 3600 seconds. Use the game lighting library to play it.";
const EMPTY: &str = "This animation has no visible colors on the selected layout.";

#[derive(Clone, Copy)]
pub struct Device {
    output: Output,
    edition: u8,
    kind: Class,
    map: &'static layout::Layout,
}

struct Light {
    index: usize,
    zone: u8,
    cell: Option<&'static layout::Cell>,
}

impl Light {
    fn id(&self) -> u16 {
        self.cell.map_or(u16::from(self.zone), |c| c.id)
    }
}

pub fn device_type(model: u16) -> Option<Class> {
    match Output::model(model) {
        Output::Mouse => Some(Class::Mouse),
        Output::Dock => Some(Class::Link),
        Output::Product(_) => crate::catalog::PRODUCTS
            .get(&model)
            .filter(|p| p.model == model)
            .map(Class::for_product),
    }
}

impl Device {
    pub fn new(model: u16, edition: u8) -> Option<Self> {
        Some(Self {
            output: Output::model(model),
            edition,
            kind: device_type(model)?,
            map: layout::design::find(model, edition)?,
        })
    }

    pub fn review(&self, title: &str, clip: &Animation) -> Result<Review> {
        let timeline = self.timeline(clip)?;
        let mut entry = Entry::new(title);
        if clip.duration() < Duration::from_millis(100) {
            entry
                .notes
                .insert("Short animations repeat to fill Studio’s minimum duration.".into());
        }
        entry.finish(Ok(timeline));
        Ok(Review {
            entries: vec![entry],
            ..Default::default()
        })
    }

    fn pixels(&self) -> bool {
        self.map.individual_lights() && matches!(self.output, Output::Product(_))
    }

    fn lights(&self) -> Vec<Light> {
        if self.pixels() {
            // Include hidden entries in the index, as in matrix::game_image.
            return self
                .map
                .cells
                .iter()
                .enumerate()
                .filter(|(_, c)| c.visible())
                .map(|(index, cell)| Light {
                    index,
                    zone: cell.region,
                    cell: Some(cell),
                })
                .collect();
        }
        let ids: BTreeSet<u8> = match self.output {
            Output::Mouse => crate::model::route(crate::model::WIRED)
                .model
                .zones
                .iter()
                .map(|z| z.0)
                .collect(),
            Output::Dock => BTreeSet::from([crate::model::DOCK_ZONE]),
            Output::Product(_) => self.map.visible().map(|c| c.region).collect(),
        };
        ids.into_iter()
            .enumerate()
            .map(|(index, zone)| Light {
                index,
                zone,
                cell: None,
            })
            .collect()
    }

    fn color(&self, frame: &Frame, light: &Light, count: usize) -> Rgb {
        if let Some(cell) = light.cell {
            frame.cell(self.map, cell, light.index)
        } else {
            frame.zone(light.zone, light.index, count)
        }
    }
}
