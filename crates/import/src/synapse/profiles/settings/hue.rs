//! A Hue profile has one global level or refers to separate room regions.
//! Region IDs and bridge credentials have no meaning on another installation.

use super::*;
use crate::product::hue::Brightness;

impl Settings {
    pub(super) fn hue(&mut self, data: &Value) {
        let Some(group) = data.get("brightness") else {
            return;
        };
        if group["isGlobalBrightness"] == false {
            return;
        }
        let on = group["isEnabled"].as_bool();
        let level = num::<u8>(&group["value"]).ok().filter(|n| *n <= 100);
        if group["isGlobalBrightness"] == true
            && let (Some(enabled), Some(value)) = (on, level)
        {
            Brightness { enabled, value }.save(&mut self.local);
        } else {
            self.skipped += 1;
        }
    }
}
