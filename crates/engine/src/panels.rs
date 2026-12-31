//! Model-specific settings observed in offline product views.
//! This registry describes controls only. It grants no hardware capabilities.
use serde::Deserialize;
use std::{collections::BTreeMap, sync::LazyLock};

pub mod layout;

/// Companion key for raw 0..=100 gate levels. An unmarked 1..=5 in
/// older UnSynapsed profiles is a five-position level, even on products
/// whose Synapse microphone editor actually overrides the shared range.
pub const GATE_SCALE: &str = "Voice Gate Scale";

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Panel {
    pub title: String,
    pub fields: Vec<Field>,
    #[serde(default)]
    pub equalizer: Option<crate::equalizer::Spec>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Field {
    pub label: String,
    pub kind: String,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default)]
    pub min: i32,
    #[serde(default = "one")]
    pub max: i32,
    #[serde(default = "one")]
    pub step: i32,
    #[serde(default)]
    pub unit: String,
    #[serde(default)]
    pub grid: Option<DpiGrid>,
    #[serde(default)]
    pub xy: Option<bool>,
    #[serde(default)]
    pub input_step: Option<u16>,
    /// Synapse 4 DeviceInfo.dpiStep when the on-the-fly wheel default
    /// differs from the slider step and fits the sensor's input grid.
    #[serde(default)]
    pub wheel_step: Option<u16>,
    /// Model UI order. Direction IDs in the imported profile can differ
    /// from the two directions of a built-in hardware wave.
    #[serde(default)]
    pub directions: Vec<u8>,
    #[serde(default)]
    pub effect_speed: bool,
}

impl Field {
    pub fn wide_gate(&self) -> bool {
        self.label == "Voice Gate Level" && (self.min, self.max, self.step) == (0, 100, 1)
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum DpiGrid {
    Standard,
    Compact,
    Extended,
}

fn one() -> i32 {
    1
}

type Registry = BTreeMap<u16, BTreeMap<String, Vec<Panel>>>;
static PANELS: LazyLock<Registry> = LazyLock::new(|| {
    crate::product::embedded_json(include_bytes!(concat!(
        env!("OUT_DIR"),
        "/panels.json.snap"
    )))
});

pub fn for_tab(model: u16, tab: &str) -> &'static [Panel] {
    PANELS
        .get(&model)
        .and_then(|tabs| tabs.iter().find(|(name, _)| name.eq_ignore_ascii_case(tab)))
        .map_or(&[], |(_, panels)| panels.as_slice())
}

#[cfg(any(test, feature = "test-support"))]
pub fn registered(model: u16) -> impl Iterator<Item = (&'static str, &'static Panel)> {
    PANELS
        .get(&model)
        .into_iter()
        .flatten()
        .flat_map(|(tab, panels)| panels.iter().map(move |panel| (tab.as_str(), panel)))
}

pub fn sensitivity(model: u16) -> Option<&'static Field> {
    for_tab(model, "Performance")
        .iter()
        .filter(|g| g.title == "Sensitivity")
        .flat_map(|g| &g.fields)
        .filter(|f| f.kind == "range" && f.unit == "DPI")
        .max_by_key(|f| f.max)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn product_tabs_are_addressable() {
        assert_eq!(PANELS.len(), 335);
        assert_eq!(PANELS.values().map(BTreeMap::len).sum::<usize>(), 1120);
        assert!(for_tab(0, "Lighting").is_empty());
        assert!(for_tab(680, "Customize").is_empty());
        assert!(for_tab(614, "Unknown").is_empty());
        assert!(std::ptr::eq(
            for_tab(614, "ACTUATION"),
            for_tab(614, "Actuation")
        ));
        assert!(!for_tab(614, "Actuation").is_empty());
    }

    #[test]
    fn covers_every_product_view_in_the_layout_catalog() {
        for (&model, layout) in crate::product::LAYOUTS.iter() {
            let expected: BTreeSet<_> = layout.tabs.iter().filter(|t| *t != "Help").collect();
            let actual: BTreeSet<_> = PANELS
                .get(&model)
                .into_iter()
                .flat_map(|tabs| tabs.keys())
                .collect();
            assert_eq!(actual, expected, "model {model}");
        }
    }

    #[test]
    fn keeps_model_specific_units_and_limits() {
        let field = |model, tab, label: &str| {
            for_tab(model, tab)
                .iter()
                .flat_map(|panel| &panel.fields)
                .find(|field| field.label == label)
                .unwrap()
        };
        let dpi = field(231, "Performance", "Sensitivity");
        assert_eq!((dpi.min, dpi.max, dpi.step), (100, 50_000, 1));
        assert_eq!(dpi.unit, "DPI");
        let dpi = field(98, "Performance", "Sensitivity");
        assert_eq!((dpi.min, dpi.max, dpi.step), (200, 7_200, 100));
        let actuation = field(614, "Actuation", "Actuation Point");
        assert_eq!(actuation.options.len(), 22);
        assert_eq!(actuation.options[0], "1.5 mm");
        assert_eq!(actuation.options[21], "3.6 mm");
    }

    #[test]
    fn port_settings_do_not_imply_connected_hardware() {
        for id in [778, 3884] {
            let port = &for_tab(id, "Customize")[0];
            assert_eq!(port.title, "ARGB Port");
            assert_eq!(port.fields[0].label, "LEDs per Fan");
            let brightness = for_tab(id, "Lighting")
                .iter()
                .find(|p| p.title == "Brightness")
                .unwrap();
            assert!(
                brightness
                    .fields
                    .iter()
                    .all(|f| !f.label.starts_with("Port 1"))
            );
        }
    }

    #[test]
    fn fields_have_unique_labels_and_usable_constraints() {
        for (&model, tabs) in PANELS.iter() {
            for (tab, panels) in tabs {
                let mut titles = BTreeSet::new();
                for panel in panels {
                    let title = &panel.title;
                    assert!(
                        !title.trim().is_empty() && titles.insert(title),
                        "{model} {tab} {title}"
                    );
                    let mut names = BTreeSet::new();
                    for field in &panel.fields {
                        let label = &field.label;
                        assert!(
                            !label.trim().is_empty() && names.insert(label),
                            "{model} {title} {label}"
                        );
                        match field.kind.as_str() {
                            "toggle" => assert!(field.options.is_empty()),
                            "range" => {
                                assert!(field.min < field.max && field.step > 0);
                                assert_eq!((field.max - field.min) % field.step, 0);
                                assert!(field.options.is_empty());
                            }
                            "choice" => {
                                let options: BTreeSet<_> = field.options.iter().collect();
                                assert_eq!(options.len(), field.options.len());
                                assert!(
                                    options.len() >= 2
                                        && options.iter().all(|s| !s.trim().is_empty())
                                );
                            }
                            _ => panic!("Unknown field kind for {model} {title} {label}"),
                        }
                    }
                }
            }
        }
    }
}
