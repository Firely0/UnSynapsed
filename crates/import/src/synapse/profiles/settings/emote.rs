//! Seiren Emote stores both virtual audio channel levels with the display
//! profile. Keep complete pairs independently of the audio adapter.

use super::*;
use crate::catalog::{emote::reference::Level, levels::Flow};

pub(in crate::synapse::profiles) fn emote_reference(group: &Value) -> Option<Level> {
    Some(Level {
        enabled: group["isEnabled"].as_bool()?,
        percent: num::<u8>(&group["value"]).ok().filter(|n| *n <= 100)?,
    })
}

impl Settings {
    pub(super) fn emote_references(&mut self, data: &Value) {
        for (key, flow) in [("micVolume", Flow::Capture), ("volume", Flow::Playback)] {
            if let Some(group) = data.get(key) {
                if let Some(level) = emote_reference(group) {
                    level.save(&mut self.local, flow);
                } else {
                    self.skipped += 1;
                }
            }
        }
    }
}
