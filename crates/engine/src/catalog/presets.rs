//! Extended Chroma reports use hardware effect numbers, not the IDs
//! from a saved profile. Never replay a custom-frame buffer (mode 8).
use super::Value;
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};

type Rgb = [u8; 3];

const NAMES: &[(u16, &str)] = &[
    (0, "None"),
    (1, "Static"),
    (2, "Breathing"),
    (3, "Spectrum Cycling"),
    (4, "Wave"),
    (5, "Reactive"),
    (6, "Ripple"),
    (7, "Starlight"),
    (9, "Fire"),
    (12, "Wheel"),
];

/// Named hardware effects exposed by the selected connection.
pub fn names(mask: u16) -> impl Iterator<Item = &'static str> {
    NAMES
        .iter()
        .filter_map(move |&(id, name)| (mask & (1 << id) != 0).then_some(name))
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum Palette {
    Random,
    Single(Rgb),
    Pair(Rgb, Rgb),
}
impl Palette {
    pub fn colors(self) -> (Option<Rgb>, Option<Rgb>) {
        match self {
            Self::Random => (None, None),
            Self::Single(c) => (Some(c), None),
            Self::Pair(c, d) => (Some(c), Some(d)),
        }
    }
    fn count(self) -> u8 {
        match self {
            Self::Random => 0,
            Self::Single(_) => 1,
            Self::Pair(..) => 2,
        }
    }
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum Preset {
    Breathing(Palette),
    Pulse { speed: u8, palette: Palette },
    Spectrum(u8),
    Wave { direction: u8, rate: u8 },
    Reactive { duration: u8, color: Rgb },
    Ripple(Rgb),
    Starlight { duration: u8, palette: Palette },
    Fire,
    Wheel { reverse: bool },
}
impl Preset {
    pub fn name(self) -> &'static str {
        match self {
            Self::Breathing(_) | Self::Pulse { .. } => "Breathing",
            Self::Spectrum(_) => "Spectrum Cycling",
            Self::Wave { .. } => "Wave",
            Self::Reactive { .. } => "Reactive",
            Self::Ripple(_) => "Ripple",
            Self::Starlight { .. } => "Starlight",
            Self::Fire => "Fire",
            Self::Wheel { .. } => "Wheel",
        }
    }
    fn valid(self) -> bool {
        match self {
            // The one-color representation predates the extended enum.
            Self::Breathing(Palette::Single(_)) => false,
            Self::Pulse { speed, .. } | Self::Spectrum(speed) => matches!(speed, 1..=3),
            Self::Wave { direction, rate } => {
                matches!(direction, 1 | 2) && matches!(rate, 15 | 16 | 25 | 33 | 40 | 55 | 75)
            }
            Self::Reactive { duration, .. } | Self::Starlight { duration, .. } => {
                matches!(duration, 1..=3)
            }
            _ => true,
        }
    }
    fn wire(self) -> (u8, u8, u8, Palette) {
        use Palette::*;
        match self {
            Self::Breathing(p) => (2, p.count(), 0, p),
            Self::Pulse { speed, palette } => (2, 0, speed, palette),
            Self::Spectrum(speed) => (3, 0, speed, Random),
            Self::Wave { direction, rate } => (4, direction, rate, Random),
            Self::Reactive { duration, color } => (5, 0, duration, Single(color)),
            Self::Ripple(color) => (6, 0, 30, Single(color)),
            Self::Starlight { duration, palette } => (7, palette.count(), duration, palette),
            Self::Fire => (9, 0, 0, Single([255, 0, 0])),
            Self::Wheel { reverse } => (12, 1 + u8::from(reverse), 0, Random),
        }
    }
    pub fn summary(self) -> String {
        let mut s = self.name().to_owned();
        let (_, _, _, palette) = self.wire();
        let (a, b) = palette.colors();
        if matches!(
            self,
            Self::Breathing(_) | Self::Pulse { .. } | Self::Starlight { .. }
        ) && a.is_none()
        {
            s.push_str(" · Random");
        }
        for [r, g, b] in a.into_iter().chain(b) {
            s.push_str(&format!(" #{r:02X}{g:02X}{b:02X}"));
        }
        match self {
            Self::Pulse { speed, .. } | Self::Spectrum(speed) => s.push_str(match speed {
                1 => " · Fast",
                3 => " · Slow",
                _ => " · Medium",
            }),
            Self::Wave { direction, rate } => s.push_str(&format!(
                " · {} · {rate}",
                if direction == 1 { "Right" } else { "Left" }
            )),
            Self::Wheel { reverse } => s.push_str(if reverse {
                " · Counterclockwise"
            } else {
                " · Clockwise"
            }),
            Self::Starlight { duration, .. } | Self::Reactive { duration, .. } => {
                s.push_str(match duration {
                    1 => " · Short",
                    3 => " · Long",
                    _ => " · Medium",
                })
            }
            _ => {}
        }
        s
    }
}
fn wire(value: Value) -> Option<(u8, u8, u8, Palette)> {
    match value {
        Value::Effect(i @ (0 | 3), [0, 0, 0]) => Some((i, 0, 0, Palette::Random)),
        Value::Effect(i @ (1 | 2), c) => Some((i, u8::from(i == 2), 0, Palette::Single(c))),
        Value::Preset(v) if v.valid() => Some(v.wire()),
        _ => None,
    }
}
pub fn supported(mask: u16, value: Value) -> bool {
    wire(value).is_some_and(|(id, ..)| mask & (1 << id) != 0)
}
/// A region mask reports effect IDs, but does not say whether the extended
/// timing byte is supported. Never infer that from the mask alone. An
/// actual reading of the same timing format is sufficient to edit it.
pub fn supported_on(pid: u16, mask: u16, value: Value, current: Option<Value>) -> bool {
    if let Value::Preset(Preset::Wave { direction, .. }) = value
        && super::room_lights::supported(pid)
        && quick_field(pid).is_some_and(|f| direct_wave_directions(&f.directions).is_empty())
    {
        // The 030C and 030D product middleware maps both rotation choices
        // to flag 1 at the default speed (33). There is no distinct pair of
        // rotation flags. Keep the actual flag when adjusting an existing Wave.
        let expected = match current {
            Some(Value::Preset(Preset::Wave { direction, .. })) => direction,
            _ => 1,
        };
        return direction == expected && supported(mask, value);
    }
    let timing = |v: Value| match v {
        Value::Preset(Preset::Pulse { .. }) => Some(2),
        Value::Preset(Preset::Spectrum(_)) => Some(3),
        _ => None,
    };
    supported(mask, value)
        && (timing(value).is_none()
            || current.and_then(timing) == timing(value)
            || quick_field(pid).is_some_and(|f| f.effect_speed))
}

/// The two-way 0F/02 command cannot express every Studio direction.
/// An empty result keeps the reported flag and offers speed only.
pub fn direct_wave_directions(directions: &[u8]) -> &[u8] {
    match directions {
        [3, 4] | [11, 12] => directions,
        [] | [1, 2, ..] | [.., 1, 2] => &[1, 2],
        _ => &[],
    }
}

pub fn quick_field(pid: u16) -> Option<&'static crate::panels::Field> {
    let p = super::PRODUCTS.get(&pid)?;
    crate::panels::for_tab(p.model, "Lighting")
        .iter()
        .flat_map(|g| &g.fields)
        .find(|f| f.label == "Quick Effect")
}

/// Ports with a separate link switch start independent. A stored global
/// value remains available when linking them again, but cannot leak into
/// preview, writes or onboard projections while the switch is off.
pub fn together<'a>(
    model: u16,
    level: bool,
    get: impl Fn(&str) -> Option<&'a crate::product::Preference>,
) -> bool {
    let title = if level { "Brightness" } else { "Effects" };
    crate::panels::for_tab(model, "Lighting")
        .iter()
        .filter(|p| p.title == title)
        .flat_map(|g| &g.fields)
        .filter(|f| {
            matches!(
                f.label.as_str(),
                "Adjust All Ports" | "Apply a Single Effect on All Ports" | "Apply to Both Devices"
            )
        })
        .all(|f| {
            get(&crate::product::preference_key("Lighting", title, &f.label))
                == Some(&crate::product::Preference::Toggle(true))
        })
}

pub fn data(slot: u8, zone: u8, value: Value) -> Result<Vec<u8>> {
    let (id, flags, rate, palette) = wire(value).context("This effect cannot be written")?;
    let (a, b) = palette.colors();
    let mut bytes = vec![slot, zone, id, flags, rate, palette.count()];
    bytes.extend(a.into_iter().chain(b).flatten());
    Ok(bytes)
}
pub fn decode(bytes: &[u8], mask: u16, slot: u8, zone: u8) -> Result<Value> {
    let &[s, z, id, flag, rate, n, ..] = bytes else {
        bail!("Incomplete effect response")
    };
    ensure!(
        s == slot && z == zone,
        "0F/82 expected slot {slot}, zone {zone}, received slot {s}, zone {z}"
    );
    ensure!(
        id < 16 && mask & (1 << id) != 0,
        "0F/82 slot {slot}, zone {zone} reported ID {id} outside supported effects {mask:04X}"
    );
    let palette = match n {
        0 => Palette::Random,
        1 => Palette::Single(bytes.get(6..9).context("Missing color")?.try_into()?),
        2 => Palette::Pair(
            bytes.get(6..9).context("Missing color")?.try_into()?,
            bytes
                .get(9..12)
                .context("Missing second color")?
                .try_into()?,
        ),
        _ => bail!("Unknown effect palette"),
    };
    let effect = match (id, palette) {
        (8, Palette::Random) => return Ok(Value::Effect(8, [0; 3])),
        (2, _) if rate != 0 => Value::Preset(Preset::Pulse {
            speed: rate,
            palette,
        }),
        (3, Palette::Random) if rate != 0 => Value::Preset(Preset::Spectrum(rate)),
        (0 | 3, Palette::Random) => Value::Effect(id, [0; 3]),
        (1 | 2, Palette::Single(rgb)) => Value::Effect(id, rgb),
        (2, _) => Value::Preset(Preset::Breathing(palette)),
        (4, _) => Value::Preset(Preset::Wave {
            direction: flag,
            rate,
        }),
        (5, Palette::Single(color)) => Value::Preset(Preset::Reactive {
            duration: rate,
            color,
        }),
        (6, Palette::Single(color)) => Value::Preset(Preset::Ripple(color)),
        (7, _) => Value::Preset(Preset::Starlight {
            duration: rate,
            palette,
        }),
        (9, _) => Value::Preset(Preset::Fire),
        (12, _) => Value::Preset(Preset::Wheel { reverse: flag == 2 }),
        _ => {
            // rzDevice25's 0F/82 header identifies the effect separately from
            // its palette. Report only that header, never RGB or frame data.
            // A recognized ID alone cannot supply a restorable previous value.
            let name = match id {
                0 => "Off",
                1 => "Static",
                3 => "Spectrum",
                5 => "Reactive",
                6 => "Ripple",
                8 => "Custom frame",
                _ => "Unknown effect",
            };
            bail!(
                "{name} reported with an unsupported palette (0F/82 slot {slot}, zone {zone}, ID {id}, flags {flag:02X}, rate {rate}, colors {n}, {} bytes)",
                bytes.len()
            )
        }
    };
    ensure!(
        bytes.starts_with(&data(slot, zone, effect)?),
        "Unknown lighting options. Select a standard effect before replacing this zone."
    );
    Ok(effect)
}

/// Project only explicitly chosen color and effect values. Missing colors
/// must never turn into a green write when a saved profile is imported.
pub fn from_preferences<'a>(
    get: impl Fn(&str) -> Option<&'a crate::product::Preference>,
) -> Result<Option<Value>> {
    use crate::product::Preference;
    let Some(Preference::Choice(choice)) = get("Quick Effect") else {
        return Ok(None);
    };
    let color = |label| match get(label) {
        Some(Preference::Color(c)) => Some(*c),
        _ => None,
    };
    let first = || color("Color").context("Choose a color for this effect");
    let palette = || -> Result<Palette> {
        let mode = match get("Color Mode") {
            Some(Preference::Choice(v)) => Some(v.as_str()),
            _ => None,
        };
        if mode == Some("Random") {
            return Ok(Palette::Random);
        }
        let a = first()?;
        match (mode, color("Second Color")) {
            (Some("One color"), _) => Ok(Palette::Single(a)),
            (Some("Two colors"), Some(b)) => Ok(Palette::Pair(a, b)),
            (None, Some(b)) if b != a => Ok(Palette::Pair(a, b)),
            (None, _) => Ok(Palette::Single(a)),
            _ => bail!("Choose the second color"),
        }
    };
    let number = |name, fallback| match get(name) {
        Some(Preference::Number(v)) => u8::try_from(*v).context("Invalid lighting setting"),
        None => Ok(fallback),
        _ => bail!("Invalid lighting setting"),
    };
    let value = match choice.as_str() {
        "None" | "Off" => Value::Effect(0, [0; 3]),
        "Static" => Value::Effect(1, first()?),
        "Breathing" if number("Breathing Speed", 0)? != 0 => Value::Preset(Preset::Pulse {
            speed: number("Breathing Speed", 0)?,
            palette: palette()?,
        }),
        "Breathing" => match palette()? {
            Palette::Single(c) => Value::Effect(2, c),
            p => Value::Preset(Preset::Breathing(p)),
        },
        "Spectrum Cycling" if number("Spectrum Speed", 0)? != 0 => {
            Value::Preset(Preset::Spectrum(number("Spectrum Speed", 0)?))
        }
        "Spectrum Cycling" => Value::Effect(3, [0; 3]),
        "Wave" => Value::Preset(Preset::Wave {
            direction: match number("Wave Direction", 2)? {
                // The profile uses distinct direction IDs for each layout.
                // The standard two-way 0F/02 wave always uses a single flag.
                // Split waves and multi-axis Wi-Fi effects stay with their
                // own renderers, never collapse them into a two-way effect.
                1 | 3 | 11 => 2,
                2 | 4 | 12 => 1,
                _ => bail!("Unknown wave direction"),
            },
            rate: number("Wave Rate", 33)?,
        }),
        "Reactive" => Value::Preset(Preset::Reactive {
            color: first()?,
            duration: number("Duration", 2)?,
        }),
        "Ripple" => Value::Preset(Preset::Ripple(first()?)),
        "Starlight" => Value::Preset(Preset::Starlight {
            duration: number("Duration", 2)?,
            palette: palette()?,
        }),
        "Fire" => Value::Preset(Preset::Fire),
        "Wheel" => Value::Preset(Preset::Wheel {
            reverse: match number("Wheel Direction", 1)? {
                1 => false,
                2 => true,
                _ => bail!("Unknown rotation direction"),
            },
        }),
        _ => bail!("{choice} has no hardware preset on this connection"),
    };
    ensure!(supported(u16::MAX, value), "Invalid preset options");
    Ok(Some(value))
}
pub const LINK_PORTS: &str = "Apply a Single Effect on All Ports";
pub fn port_key(zone: Option<u8>, label: &str) -> String {
    crate::product::preference_key(
        "Lighting",
        "Effects",
        &zone.map_or_else(|| label.to_string(), |id| format!("Port {id} {label}")),
    )
}
pub const FIELDS: [&str; 10] = [
    "Quick Effect",
    "Color",
    "Second Color",
    "Color Mode",
    "Duration",
    "Wave Direction",
    "Wave Rate",
    "Wheel Direction",
    "Breathing Speed",
    "Spectrum Speed",
];
/// Translate a two-way wave readback (or an old left/right preference)
/// into the equivalent option on the device's lighting panel.
pub fn wave_option(code: i32, directions: &[u8]) -> i32 {
    match (code, directions) {
        (1, [3, 4] | [11, 12]) => directions[0].into(),
        (2, [3, 4] | [11, 12]) => directions[1].into(),
        _ => code,
    }
}
pub fn show_effect(
    value: Value,
    directions: &[u8],
    mut set: impl FnMut(&'static str, crate::product::Preference),
) {
    use crate::product::Preference::*;
    let name = match value {
        Value::Effect(0, _) => "None",
        Value::Effect(1, _) => "Static",
        Value::Effect(2, _) => "Breathing",
        Value::Effect(3, _) => "Spectrum Cycling",
        Value::Preset(p) => p.name(),
        _ => return,
    };
    set("Quick Effect", Choice(name.into()));
    match value {
        Value::Effect(1, c) | Value::Preset(Preset::Ripple(c)) => set("Color", Color(c)),
        Value::Preset(Preset::Reactive { duration, color }) => {
            set("Duration", Number(duration.into()));
            set("Color", Color(color));
        }
        Value::Effect(3, _) => set("Spectrum Speed", Number(0)),
        Value::Preset(Preset::Spectrum(n)) => set("Spectrum Speed", Number(n.into())),
        Value::Effect(2, _)
        | Value::Preset(Preset::Breathing(_) | Preset::Pulse { .. } | Preset::Starlight { .. }) => {
            let palette = match value {
                Value::Effect(2, c) => {
                    set("Breathing Speed", Number(0));
                    Palette::Single(c)
                }
                Value::Preset(Preset::Breathing(p)) => {
                    set("Breathing Speed", Number(0));
                    p
                }
                Value::Preset(Preset::Pulse { speed, palette }) => {
                    set("Breathing Speed", Number(speed.into()));
                    palette
                }
                Value::Preset(Preset::Starlight { duration, palette }) => {
                    set("Duration", Number(duration.into()));
                    palette
                }
                _ => return,
            };
            set(
                "Color Mode",
                Choice(
                    match palette {
                        Palette::Random => "Random",
                        Palette::Single(_) => "One color",
                        Palette::Pair(..) => "Two colors",
                    }
                    .into(),
                ),
            );
            let (a, b) = palette.colors();
            if let Some(c) = a {
                set("Color", Color(c));
            }
            if let Some(c) = b {
                set("Second Color", Color(c));
            }
        }
        Value::Preset(Preset::Wave { direction, rate }) => {
            set(
                "Wave Direction",
                Number(wave_option(if direction == 1 { 2 } else { 1 }, directions)),
            );
            set("Wave Rate", Number(rate.into()));
        }
        Value::Preset(Preset::Wheel { reverse }) => {
            set("Wheel Direction", Number(if reverse { 2 } else { 1 }))
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wave_directions_keep_the_panel_axis_and_round_trip_the_hardware_flag() {
        use crate::product::Preference;
        for (pid, codes) in [(0x0c04, [11, 12]), (0x0086, [3, 4]), (0x0099, [11, 12])] {
            let directions = &quick_field(pid).unwrap().directions;
            assert_eq!(directions.as_slice(), codes);
            for (code, flag) in codes.into_iter().zip([2, 1]) {
                let raw = [0, 0, 4, flag, 33, 0];
                let wave = decode(&raw, 1 << 4, 0, 0).unwrap();
                let mut prefs = std::collections::BTreeMap::new();
                show_effect(wave, directions, |key, pref| {
                    prefs.insert(key, pref);
                });
                assert_eq!(prefs["Wave Direction"], Preference::Number(code.into()));
                let next = from_preferences(|k| prefs.get(k)).unwrap().unwrap();
                assert_eq!(data(0, 0, next).unwrap(), raw);
            }
        }
        for unsupported in [0, 5, 6, 7, 8, 9, 10, 13] {
            let choice = Preference::Choice("Wave".into());
            let dir = Preference::Number(unsupported);
            assert!(
                from_preferences(|k| match k {
                    "Quick Effect" => Some(&choice),
                    "Wave Direction" => Some(&dir),
                    _ => None,
                })
                .is_err()
            );
        }
    }

    #[test]
    fn palette_diagnostics_name_only_a_matching_advertised_effect() {
        for (id, name) in [
            (0, "Off"),
            (1, "Static"),
            (3, "Spectrum"),
            (5, "Reactive"),
            (6, "Ripple"),
            (8, "Custom frame"),
        ] {
            let report = [2, 17, id, 0xab, 42, 2, 201, 202, 203, 204, 205, 206];
            let mask = 1 << id;
            let message = decode(&report, mask, 2, 17).unwrap_err().to_string();
            assert!(message.starts_with(name));
            assert!(message.contains("flags AB, rate 42, colors 2, 12 bytes"));
            for (mask, slot, zone) in [(0, 2, 17), (mask, 1, 17), (mask, 2, 4)] {
                let error = decode(&report, mask, slot, zone).unwrap_err();
                assert!(!error.to_string().contains(name));
            }
            assert!(decode(&report[..11], mask, 2, 17).is_err());
        }
    }

    #[test]
    fn known_live_and_stored_effects_round_trip_only_with_an_advertised_id() -> Result<()> {
        use Palette::*;
        use Preset::*;
        for (p, id, flag, rate, colors) in [
            (Breathing(Random), 2, 0, 0, 0),
            (
                Pulse {
                    speed: 3,
                    palette: Pair([1; 3], [2; 3]),
                },
                2,
                0,
                3,
                2,
            ),
            (Spectrum(2), 3, 0, 2, 0),
            (Breathing(Pair([1, 2, 3], [4, 5, 6])), 2, 2, 0, 2),
            (
                Reactive {
                    duration: 1,
                    color: [43; 3],
                },
                5,
                0,
                1,
                1,
            ),
            (Ripple([0; 3]), 6, 0, 30, 1),
            (
                Starlight {
                    duration: 3,
                    palette: Random,
                },
                7,
                0,
                3,
                0,
            ),
            (
                Starlight {
                    duration: 2,
                    palette: Single([42; 3]),
                },
                7,
                1,
                2,
                1,
            ),
            (
                Wave {
                    direction: 2,
                    rate: 55,
                },
                4,
                2,
                55,
                0,
            ),
            (Fire, 9, 0, 0, 1),
            (Wheel { reverse: false }, 12, 1, 0, 0),
        ] {
            for slot in [0, 3] {
                let v = Value::Preset(p);
                let mut fields = std::collections::BTreeMap::new();
                show_effect(v, &[], |key, pref| {
                    fields.insert(key.to_string(), pref);
                });
                assert_eq!(from_preferences(|k| fields.get(k))?, Some(v));
                let raw = data(slot, 4, v)?;
                assert_eq!(&raw[..6], &[slot, 4, id, flag, rate, colors]);
                assert!(supported(1 << id, v));
                assert_eq!(decode(&raw, 1 << id, slot, 4)?, v);
                assert!(decode(&raw, 1 << 8, slot, 4).is_err());
                assert!(decode(&raw, 1 << id, slot, 5).is_err());
                for len in 0..raw.len() {
                    assert!(decode(&raw[..len], 1 << id, slot, 4).is_err());
                }
            }
        }
        assert!(!supported(u16::MAX, Value::Effect(8, [0; 3])));
        assert!(
            data(
                0,
                1,
                Value::Preset(Wave {
                    direction: 0,
                    rate: 44
                })
            )
            .is_err()
        );
        Ok(())
    }
}
