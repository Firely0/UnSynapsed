//! Legacy surface profiles. The same ten-step control addresses different
//! registers on different sensors. Names stay in the library because several
//! mats can legitimately produce exactly the same register values.
use super::super::{Control, PRODUCTS, Value};
use super::{Distances, focus};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, sync::LazyLock};
mod protocol;
pub use protocol::capture::thresholds;
pub use protocol::capture::{Handle, Request};
pub const KEY: &str = "Calibration\u{1f}Mouse Mat Surface Calibration\u{1f}Surfaces";
pub use protocol::{change, read};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
enum Engine {
    Pixart,
    Height,
    Philips,
    Smart,
    Focus,
    FocusHeight,
}

#[derive(Deserialize)]
pub struct Spec {
    engine: Engine,
    pub custom: bool,
    pub mats: Vec<String>,
    table: Option<usize>,
}
#[derive(Deserialize)]
struct Table {
    prefix: [u8; 3],
    levels: BTreeMap<String, [u8; 10]>,
}
#[derive(Deserialize)]
struct Database {
    art: Vec<String>,
    names: BTreeMap<String, String>,
    models: BTreeMap<u16, Spec>,
    tables: Vec<Table>,
    smart: [[u8; 8]; 10],
    laser: BTreeMap<String, [u16; 11]>,
}
static DB: LazyLock<Database> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../../../devices/surfaces.json"))
        .expect("Mouse mat catalog")
});

pub fn spec(model: u16) -> Option<&'static Spec> {
    DB.models.get(&model)
}

// Keep the setting key and wire-independent value used by existing profiles.
// The Basilisk V3 X uses the same single-byte lift setting as the Cobra.
pub fn control(model: u16) -> Control {
    match model {
        0xb9 => Control::SurfaceTracking,
        _ if spec(model).is_some_and(Spec::focus) => Control::Tracking,
        _ => Control::Surface,
    }
}
pub fn art(key: &str) -> Option<u16> {
    DB.art.iter().position(|s| s == key).map(|n| 1 + n as u16)
}
pub fn name(key: &str) -> &str {
    DB.names.get(key).map_or(key, String::as_str)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Setting {
    Automatic,
    Focus(focus::Profile),
    Optical([u8; 8]),
    Laser {
        coefficients: [u32; 12],
        threshold: u16,
    },
}
impl Setting {
    fn height(n: u8) -> Self {
        Self::Optical([n, 0, 0, 0, 0, 0, 0, 0])
    }
    pub(crate) fn from_lift(level: Option<u8>) -> Self {
        level.map_or(Self::Automatic, Self::height)
    }
    pub fn profile_value(self, model: u16) -> Option<Value> {
        let s = spec(model)?;
        if !s.valid(self) {
            return None;
        }
        Some(match control(model) {
            Control::SurfaceTracking => Value::SurfaceTracking(s.lift_level(self)),
            Control::Tracking => match self {
                Self::Focus(v) => Value::Tracking(Distances::Surface(v)),
                _ => return None,
            },
            _ => Value::Mat(self),
        })
    }
    pub fn from_value(value: Value) -> Option<Self> {
        match value {
            Value::Mat(v) => Some(v),
            Value::SurfaceTracking(level) => Some(Self::from_lift(level)),
            Value::Tracking(Distances::Surface(v)) => Some(Self::Focus(v)),
            Value::Tracking(_) => Some(Self::Automatic),
            _ => None,
        }
    }
    pub fn accepts(self, pid: u16) -> bool {
        PRODUCTS
            .get(&pid)
            .and_then(|p| spec(p.model))
            .is_some_and(|s| s.valid(self))
    }
    pub fn description(self) -> &'static str {
        match self {
            Self::Automatic => "No Calibration",
            Self::Optical(_) | Self::Laser { .. } | Self::Focus(_) => "Calibrated surface",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Sample {
    Focus([u8; 2]),
    Optical {
        shutter: [u8; 2],
        quality: u8,
    },
    Laser {
        base: [u32; 12],
        mean: i32,
        thresholds: [u16; 10],
    },
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mat {
    pub key: String,
    pub level: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub landing: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample: Option<Sample>,
}
#[derive(Default, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bank {
    pub mats: Vec<Mat>,
    pub selected: Option<usize>,
    /// PixArt 3349 can use a lift-off level without a named surface.
    /// Neither a selection nor a manual level means Default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manual: Option<u8>,
    /// Last universal distance, kept when a mat temporarily takes its place.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tracking: Option<Distances>,
}
impl Bank {
    pub fn current(&self) -> Option<&Mat> {
        self.mats.get(self.selected?)
    }
    pub fn select(&mut self, index: Option<usize>) {
        self.selected = index;
        self.manual = None;
    }
    fn setting(&self, s: &Spec) -> Result<Setting> {
        match (self.selected, self.manual) {
            (None, None) => Ok(Setting::Automatic),
            (None, Some(n @ 1..=10)) if s.direct_lift() => Ok(Setting::height(n)),
            (Some(_), None) => s.setting(self.current().context("Invalid surface selection")?),
            _ => anyhow::bail!("Invalid lift-off setting for this mouse"),
        }
    }
    pub fn remove(&mut self, i: usize) {
        if i >= self.mats.len() {
            return;
        }
        self.mats.remove(i);
        self.selected = self
            .selected
            .and_then(|n| (n != i).then(|| n - usize::from(n > i)));
    }
    pub fn validate(&self, model: u16) -> Result<Setting> {
        let s = spec(model).context("No mat sensor on this model")?;
        if let Some(d) = self.tracking {
            ensure!(
                s.focus()
                    && !matches!(d, Distances::Surface(_))
                    && super::Family::model(model).is_some_and(|f| f.supports(d)),
                "Unsupported tracking distance for this mouse"
            );
        }
        ensure!(self.mats.len() <= 64, "Too many saved surfaces");
        for mat in &self.mats {
            s.setting(mat)?;
        }
        self.setting(s)
    }
}
impl Spec {
    pub fn focus(&self) -> bool {
        matches!(self.engine, Engine::Focus | Engine::FocusHeight)
    }
    pub fn separate_landing(&self) -> bool {
        self.engine == Engine::Focus
    }
    // The 3349 engine sends only liftOff in parameter 0. On the Viper Mini
    // the preset and level select a threshold in parameter 7 instead.
    pub fn direct_lift(&self) -> bool {
        self.engine == Engine::Height
    }
    pub fn lift_level(&self, setting: Setting) -> Option<u8> {
        match setting {
            Setting::Optical([n @ 1..=10, 0, 0, 0, 0, 0, 0, 0]) if self.direct_lift() => Some(n),
            _ => None,
        }
    }
    pub fn smart(&self) -> bool {
        self.engine == Engine::Smart
    }
    pub fn laser(&self) -> bool {
        self.engine == Engine::Philips
    }
    fn valid(&self, setting: Setting) -> bool {
        if let Setting::Focus(v) = setting {
            return self.focus() && v.fits(self.custom, self.separate_landing()) && v.valid();
        }
        let Setting::Optical(v) = setting else {
            return setting == Setting::Automatic
                || (self.laser()
                    && matches!(
                        setting,
                        Setting::Laser {
                            threshold: 1..=2000,
                            ..
                        }
                    ));
        };
        match self.engine {
            Engine::Philips | Engine::Focus | Engine::FocusHeight => false,
            Engine::Smart => DB.smart.contains(&v),
            Engine::Height => self.lift_level(setting).is_some(),
            Engine::Pixart => {
                let Some(table) = self.table.and_then(|i| DB.tables.get(i)) else {
                    return false;
                };
                (v[..3] == table.prefix
                    && v[3..7] == [0; 4]
                    && self.mats.iter().any(|k| table.levels[k].contains(&v[7])))
                    || (self.custom
                        && matches!(
                            v,
                            [_, _, 2, 0, 0, 0, 0, 16] | [10, 16, 131, 0, 0, 0, 0, 3..=255]
                        ))
            }
        }
    }
    pub fn setting(&self, mat: &Mat) -> Result<Setting> {
        let Mat {
            key,
            level,
            sample,
            landing,
        } = mat;
        ensure!(
            landing.is_none() || self.separate_landing(),
            "Unsupported distance configuration"
        );
        ensure!(
            (1..=10).contains(level),
            "Choose a lift-off value from 1 to 10"
        );
        let row = *level as usize - 1;
        let preset = self.mats.contains(key);
        ensure!(
            preset
                || (self.custom
                    && key.trim() == key
                    && !key.is_empty()
                    && key.chars().count() <= 48
                    && !key.chars().any(char::is_control)
                    && art(key).is_none()),
            "Unknown mouse mat"
        );
        ensure!(
            sample.is_some() == (self.laser() || !preset),
            "Calibrate the mouse on this surface first"
        );
        let value = match (self.engine, *sample) {
            (Engine::Focus | Engine::FocusHeight, None) => {
                return Ok(Setting::Focus(focus::Profile::new(*level, *landing, None)?));
            }
            (Engine::Focus, Some(Sample::Focus(ab))) if self.custom => {
                return Ok(Setting::Focus(focus::Profile::new(
                    *level,
                    *landing,
                    Some(ab),
                )?));
            }
            (Engine::Smart, None) => DB.smart[row],
            (Engine::Height, None) => return Ok(Setting::height(*level)),
            (Engine::Pixart, None) => {
                let t = self
                    .table
                    .and_then(|i| DB.tables.get(i))
                    .context("No calibration table for this sensor")?;
                let [a, b, c] = t.prefix;
                [
                    a,
                    b,
                    c,
                    0,
                    0,
                    0,
                    0,
                    t.levels
                        .get(key)
                        .context("No lift settings for this surface")?[row],
                ]
            }
            (
                Engine::Pixart,
                Some(Sample::Optical {
                    shutter: [a, b],
                    quality,
                }),
            ) if self.custom => {
                ensure!(quality != 0, "Empty calibration sample");
                if row == 0 {
                    [a, b, 2, 0, 0, 0, 0, 16]
                } else {
                    let scaled = (u16::from(quality) * (10 - row as u16) + 5) / 10;
                    [10, 16, 131, 0, 0, 0, 0, scaled.max(3) as u8]
                }
            }
            (
                Engine::Philips,
                Some(Sample::Laser {
                    base,
                    mean,
                    thresholds,
                }),
            ) => {
                let (adjust, threshold) = if preset {
                    let values = DB
                        .laser
                        .get(key)
                        .context("Missing laser surface distance")?;
                    (
                        mean.checked_sub(5 * i32::from(values[0]))
                            .context("Invalid reference distance")?,
                        values[row + 1],
                    )
                } else {
                    (mean, thresholds[row])
                };
                ensure!(
                    (1..=2000).contains(&threshold) && base != [0; 12],
                    "Invalid laser calibration"
                );
                let mut coefficients = base;
                for i in [3, 4, 10, 11] {
                    coefficients[i] = base[i].wrapping_add_signed(adjust);
                }
                return Ok(Setting::Laser {
                    coefficients,
                    threshold,
                });
            }
            _ => anyhow::bail!("Incompatible surface sample"),
        };
        Ok(Setting::Optical(value))
    }
}

#[cfg(test)]
mod tests;
