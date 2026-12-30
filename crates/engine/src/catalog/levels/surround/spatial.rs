//! Opt-in local headphone monitoring. All processing happens between
//! the selected playback monitor and a separate physical playback device.
use crate::{catalog::PRODUCTS, panels};
pub fn field(label: &str) -> String {
    crate::product::preference_key("Calibration", CALIBRATION, label)
}
pub const CALIBRATION: &str = "Spatial Audio Modes";
pub fn supported(pid: u16) -> bool {
    PRODUCTS.get(&pid).is_some_and(|p| {
        panels::for_tab(p.model, "Demo")
            .iter()
            .any(|e| e.title == "THX Spatial Audio")
    })
}
pub fn height(pid: u16) -> bool {
    PRODUCTS.get(&pid).is_some_and(|p| {
        panels::for_tab(p.model, "Calibration")
            .iter()
            .any(|e| e.title == CALIBRATION)
    })
}

#[derive(Clone, Copy)]
pub struct Position {
    pub code: &'static str,
    pub name: &'static str,
    pub short: &'static str,
    pub azimuth: i16,
    pub min: i16,
    pub max: i16,
}
const fn point(
    code: &'static str,
    name: &'static str,
    short: &'static str,
    azimuth: i16,
    min: i16,
    max: i16,
) -> Position {
    Position {
        code,
        name,
        short,
        azimuth,
        min,
        max,
    }
}
// Clockwise from the centre. The fourth (subwoofer) channel is
// nondirectional so it is not exposed as a draggable speaker.
pub const POINTS: [Position; 11] = [
    point("A2", "Center", "C", 0, -15, 15),
    point("A0", "Front right", "FR", 30, 15, 60),
    point("A5", "Side right", "SR", 90, 60, 120),
    point("A3", "Back right", "BR", 145, 120, 180),
    point("A4", "Back left", "BL", -145, -180, -120),
    point("A6", "Side left", "SL", -90, -120, -60),
    point("A1", "Front left", "FL", -30, -60, -15),
    point("A8", "Top front right", "TFR", 45, 40, 55),
    point("A10", "Top back right", "TBR", 135, 125, 150),
    point("A11", "Top back left", "TBL", -135, -150, -125),
    point("A9", "Top front left", "TFL", -45, -55, -40),
];
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Plan {
    pub angles: [i16; 11],
    /// Per-channel attenuation, including the nondirectional LFE. The same
    /// canonical order as system::CHANNELS. Never boost a calibrated source.
    pub levels: [u8; 8],
    /// Keep old profiles' eight-element bed intact. The four optional
    /// height channels are top front L/R and top back L/R, in that order.
    pub height_levels: [u8; 4],
    pub distance: u8,
    pub enabled: bool,
    pub competitive: bool,
    pub eq: [i8; 10],
    pub bass: u8,
    pub voice: u8,
    pub normalize: u8,
}
impl Default for Plan {
    fn default() -> Self {
        Self {
            angles: POINTS.map(|p| p.azimuth),
            levels: [100; 8],
            height_levels: [100; 4],
            distance: 50,
            enabled: true,
            competitive: false,
            eq: [0; 10],
            bass: 0,
            voice: 0,
            normalize: 0,
        }
    }
}
impl Plan {
    pub(super) fn gains(&self) -> [u8; 12] {
        let mut result = [0; 12];
        result[..8].copy_from_slice(&self.levels);
        result[8..].copy_from_slice(&self.height_levels);
        result
    }
    pub fn gain_mut(&mut self, channel: usize) -> Option<&mut u8> {
        match channel {
            0..8 => self.levels.get_mut(channel),
            _ => self.height_levels.get_mut(channel - 8),
        }
    }
    pub fn valid(&self) -> bool {
        self.angles
            .iter()
            .zip(POINTS)
            .all(|(a, p)| (p.min..=p.max).contains(a))
            && self.gains().into_iter().all(|gain| gain <= 100)
            && (1..=100).contains(&self.distance)
            && self.eq.iter().all(|v| (-12..=12).contains(v))
            && [self.bass, self.voice, self.normalize]
                .into_iter()
                .all(|v| v <= 100)
    }
    pub fn order(&self) -> [usize; 11] {
        let mut order = std::array::from_fn(|i| i);
        order.sort_unstable_by_key(|&i| (self.angles[i].rem_euclid(360), i));
        order
    }
}

#[test]
fn height_gains_are_independent_and_older_eight_channel_profiles_remain_readable() {
    let mut plan: Plan =
        serde_json::from_value(serde_json::json!({"levels":[1,2,3,4,5,6,7,8]})).unwrap();
    assert!(plan.valid());
    assert_eq!(plan.height_levels, [100; 4]);
    for i in 8..12 {
        *plan.gain_mut(i).unwrap() = i as u8 + 1;
    }
    assert_eq!(plan.gains(), [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]);
    assert!(plan.gain_mut(12).is_none());
    assert_eq!(
        serde_json::from_value::<Plan>(serde_json::to_value(plan).unwrap()).unwrap(),
        plan
    );
    plan.height_levels[2] = 101;
    assert!(!plan.valid());
}
