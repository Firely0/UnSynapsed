//! A port's profile stores the preset, not a running program. Start each
//! temporary effect from verified output geometry. A controller streams
//! all rows in one frame so mixing presets must preserve every active row.
use super::*;
use crate::catalog::{PRODUCTS, hanbo, oled, presets, speakers::v2, strips};
use crate::product::Preference;
use anyhow::{Context, bail};
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Live {
    pub screen: Option<Area>,
    pub rate: ambient::Rate,
    pub random: bool,
    pub argb_fps: Option<u8>,
}
#[derive(Clone, Copy, Default, Debug, PartialOrd, Ord, PartialEq, Eq)]
pub struct Area(pub [u8; 4]);
pub const SIZE_KEYS: [&str; 4] = ["Left", "Top", "Right", "Bottom"];
pub const FPS_KEY: &str = "Frame rate";
pub const ARGB_FPS_KEY: &str = "Animation frame rate";
pub const FIRE_SPEED_KEY: &str = "Fire Speed";
pub const FRAME_FIELDS: [&str; 3] = [ARGB_FPS_KEY, "Color boost", FIRE_SPEED_KEY];
pub const MAP_KEY: &str = "Map colors to LEDs";

pub fn ambient_settings<'a>(
    get: impl Fn(&str) -> Option<&'a Preference>,
) -> Result<(Area, ambient::Rate)> {
    let mut rect = [0, 0, 100, 100];
    for (value, name) in rect.iter_mut().zip(SIZE_KEYS) {
        if let Some(pref) = get(name) {
            let Preference::Number(n @ 0..=100) = *pref else {
                bail!("Choose a screen region within the display.");
            };
            *value = n as u8;
        }
    }
    let area = Area(rect);
    area.rect(100, 100)?;
    let rate = match get(FPS_KEY) {
        None => ambient::Rate::default(),
        Some(Preference::Number(n)) => ambient::Rate::from_fps(*n)?,
        Some(_) => bail!("Invalid lighting frame rate"),
    };
    Ok((area, rate))
}
pub fn handles(pid: u16) -> bool {
    strips::spec(pid).is_some() || separate_brightness(pid)
}
pub fn separate_brightness(pid: u16) -> bool {
    matches!(pid, hanbo::PID | oled::RECEIVER) || v2::lighting(pid)
}
impl Area {
    pub fn rect(self, width: u32, height: u32) -> Result<[u32; 4]> {
        let [x, y, r, b] = self.0;
        ensure!(
            x < r
                && y < b
                && r <= 100
                && b <= 100
                && width > 0
                && height > 0
                && width <= 32767
                && height <= 32767,
            "Choose a screen region with a positive width and height."
        );
        let left = u32::from(x) * width / 100;
        let top = u32::from(y) * height / 100;
        Ok([
            left,
            top,
            (u32::from(r) * width).div_ceil(100) - left,
            (u32::from(b) * height).div_ceil(100) - top,
        ])
    }
}
/// Timing shared by app-rendered Quick Effects and Aether waves.
pub fn wave_period(rate: i32) -> u32 {
    match rate {
        75 => 10000,
        55 => 6000,
        40 => 4000,
        25 => 2500,
        15 | 16 => 1500,
        _ => 4000,
    }
}

const DURATION: u32 = 120000;
fn layer<'a>(target: Output, get: impl Fn(&str) -> Option<&'a Preference>) -> Result<Layer> {
    let text = |k| {
        if let Some(Preference::Choice(v)) = get(k) {
            v.as_str()
        } else {
            ""
        }
    };
    let number = |k, def| match get(k) {
        Some(Preference::Number(i)) => *i,
        _ => def,
    };
    let rgb = |k| {
        if let Some(Preference::Color(v)) = get(k) {
            Some(*v)
        } else {
            None
        }
    };
    let effect = text("Quick Effect");
    let ambient = effect == "Ambient";
    let direction = if effect == "Wheel" {
        number("Wheel Direction", 1)
    } else {
        number("Wave Direction", 2)
    };
    let kind = match effect {
        "Static" | "Ambient" | "None" | "Off" => Kind::Static,
        "Reactive" => Kind::Reactive,
        "Ripple" => Kind::Ripple,
        "Breathing" => Kind::Breathing,
        "Spectrum Cycling" => Kind::Spectrum,
        "Wheel" => Kind::Wheel,
        "Wave" if matches!(direction, 7 | 8 | 11 | 12) => Kind::Wheel,
        "Wave" => Kind::Wave,
        "Starlight" => Kind::Starlight,
        "Tidal" => Kind::Tidal,
        "Audio Meter" => Kind::Audio,
        "Fire" => Kind::Fire,
        "" => bail!("Choose an effect."),
        _ => bail!("Unsupported port effect “{effect}”."),
    };
    let random =
        matches!(kind, Kind::Breathing | Kind::Starlight) && text("Color Mode") == "Random";
    let (screen, rate) = if ambient {
        let (area, rate) = ambient_settings(&get)?;
        (Some(area), rate)
    } else {
        (None, ambient::Rate::default())
    };
    let mut layer = Layer::new(kind, DURATION);
    layer.name = effect.into();
    layer.target = Some(target);
    layer.quick = Some(Live {
        screen,
        rate,
        random,
        argb_fps: None,
    });
    if !random
        && !ambient
        && matches!(
            kind,
            Kind::Static | Kind::Breathing | Kind::Starlight | Kind::Reactive | Kind::Ripple
        )
    {
        let a = if matches!(effect, "None" | "Off") {
            [0; 3]
        } else {
            rgb("Color").context("Choose a color.")?
        };
        let b = if text("Color Mode") == "Two colors" {
            rgb("Second Color").context("Choose a second color.")?
        } else {
            a
        };
        layer.stops = BTreeMap::from([(0, a), (500, b), (1000, a)]);
    }
    if kind == Kind::Audio {
        let a = rgb("Color").unwrap_or([0, 255, 0]);
        layer.stops = BTreeMap::from([(0, a), (1000, a)]);
        layer
            .motion
            .set_audio_gain(number("Color boost", 100).clamp(1, i32::from(MAX_AUDIO_GAIN)) as u16);
    }
    if kind == Kind::Tidal {
        let a = rgb("Color").unwrap_or([0, 255, 255]);
        layer.stops = BTreeMap::from([
            (0, a),
            (500, rgb("Second Color").unwrap_or([0, 0, 255])),
            (1000, a),
        ]);
    }
    layer.motion.period = Some(match kind {
        Kind::Wheel if effect == "Wheel" => 4000,
        Kind::Wave | Kind::Wheel => wave_period(number("Wave Rate", 33)),
        Kind::Reactive => REACTIVE_DURATIONS[(number("Duration", 2).clamp(1, 3) - 1) as usize],
        Kind::Starlight => match number("Duration", 2) {
            1 => 3000,
            3 => 10000,
            _ => 6000,
        },
        Kind::Breathing | Kind::Spectrum => {
            let (key, normal) = if kind == Kind::Breathing {
                ("Breathing Speed", 4000)
            } else {
                ("Spectrum Speed", 12000)
            };
            Playback {
                speed: u8::try_from(number(key, 0)).unwrap_or_default(),
                ..Default::default()
            }
            .period(normal)
        }
        _ => 4000,
    });
    if effect == "Wheel" {
        layer.reverse = direction == 2;
    } else if matches!(kind, Kind::Wave | Kind::Wheel) {
        layer.reverse = matches!(direction, 1 | 6 | 7 | 12);
        layer.angle = match direction {
            3 => 270,
            4 => 90,
            _ => 0,
        };
        layer.motion.split = matches!(direction, 5 | 6);
    }
    Ok(layer)
}
/// Auto affects sampling only, not the animation period. The choices
/// match the actual duration / inverse wave-rate encoding above.
pub fn argb_animation(kind: Kind) -> bool {
    matches!(
        kind,
        Kind::Wave | Kind::Wheel | Kind::Tidal | Kind::Starlight | Kind::Breathing | Kind::Spectrum
    )
}

pub fn argb_auto_fps(kind: Kind, period: Option<u32>) -> u8 {
    match kind {
        Kind::Wave | Kind::Wheel => match period.unwrap_or(4000) {
            10000.. => 30,
            6000.. => 40,
            4001.. => 45,
            2500 => 50,
            _ => 60,
        },
        Kind::Starlight => match period.unwrap_or(6000) {
            10000.. => 30,
            6000.. => 45,
            _ => 60,
        },
        Kind::Spectrum => 30,
        _ => 60,
    }
}

pub fn argb_animation_fps(t: &Timeline) -> Option<u8> {
    let mut fps = 0;
    for layer in t.layers.iter().filter(|l| l.enabled()) {
        let quick = layer.quick?;
        if quick.screen.is_some() || layer.projection.is_some() || layer.ambient_average.is_some() {
            return None;
        }
        if argb_animation(layer.kind) {
            fps = fps.max(match quick.argb_fps {
                Some(n @ (30 | 40 | 45 | 50 | 60)) => n,
                _ => argb_auto_fps(layer.kind, layer.motion.period),
            });
        } else if layer.kind != Kind::Static {
            return None;
        }
    }
    (fps > 0).then_some(fps)
}

/// Software quick effects allowed on a verified, restorable Studio frame route.
pub const FRAME_EFFECTS: &[&str] = &[
    "None",
    "Off",
    "Static",
    "Breathing",
    "Spectrum Cycling",
    "Wave",
    "Starlight",
    "Fire",
    "Tidal",
    "Wheel",
    "Reactive",
    "Ripple",
    "Audio Meter",
];

pub fn make_frame<'a>(
    pid: u16,
    id: u8,
    map: &layout::Layout,
    get: impl Fn(&str) -> Option<&'a Preference>,
) -> Result<Program> {
    ensure!(
        !handles(pid) && map.frames,
        "Check the lighting layout and live frame support"
    );
    ensure!(
        matches!(get("Quick Effect"), Some(Preference::Choice(name)) if FRAME_EFFECTS.contains(&name.as_str())),
        "Choose a supported Studio effect"
    );
    let target = Output::Product(PRODUCTS.get(&pid).context("Unknown lighting target")?.model);
    let mut l = layer(target, &get)?;
    l.pixels = Some(layout::Selection {
        layout: id,
        cells: map.all(),
    });
    if l.kind == Kind::Fire {
        let speed = match get(FIRE_SPEED_KEY) {
            Some(Preference::Number(n @ 0..=3)) => *n as u8,
            None => 0,
            _ => bail!("Invalid lighting scene"),
        };
        l.motion.period = Some(
            Playback {
                speed,
                ..Default::default()
            }
            .period(4000),
        );
    }
    let fps = match get(ARGB_FPS_KEY) {
        None | Some(Preference::Number(0))
            if matches!(
                l.kind,
                Kind::Audio | Kind::Fire | Kind::Spectrum | Kind::Breathing
            ) =>
        {
            30
        }
        None | Some(Preference::Number(0)) => 10,
        Some(Preference::Number(n @ (10 | 15 | 20 | 30))) => *n as u8,
        _ => bail!("Invalid lighting frame rate"),
    };
    l.quick.as_mut().unwrap().argb_fps = Some(fps);
    let timeline = Timeline {
        length: DURATION,
        level: 100,
        layers: vec![l],
        ..Default::default()
    };
    timeline.validate()?;
    Ok(Program::Layers(timeline))
}

pub fn make<'a>(
    pid: u16,
    ids: &[u8],
    map: Option<&layout::Layout>,
    get: impl Fn(&str) -> Option<&'a Preference>,
) -> Result<Program> {
    ensure!(handles(pid), "Choose a compatible lighting device.");
    let linked = pid == oled::RECEIVER
        || get(&presets::port_key(None, presets::LINK_PORTS)) != Some(&Preference::Toggle(false));
    let output = Output::Product(PRODUCTS.get(&pid).context("Unknown lighting target")?.model);
    let mut timeline = Timeline {
        level: 100,
        length: DURATION,
        layers: Vec::new(),
        ..Default::default()
    };
    for &id in ids {
        let cells = map.map(|m| {
            m.visible()
                .filter(|c| c.region == id)
                .map(|c| c.id)
                .collect::<BTreeSet<_>>()
        });
        if cells.as_ref().is_some_and(BTreeSet::is_empty) {
            continue;
        }
        let zone =
            (!linked && get(&presets::port_key(Some(id), "Quick Effect")).is_some()).then_some(id);
        let read = |k: &str| get(&presets::port_key(zone, k));
        // Preserve the port editor's existing supported preset surface.
        ensure!(
            !matches!(read("Quick Effect"), Some(Preference::Choice(name))
            if matches!(name.as_str(), "None" | "Off" | "Reactive" | "Ripple")),
            "Unsupported port effect"
        );
        let mut l = layer(output, read)?;
        if pid == strips::USB && argb_animation(l.kind) {
            let selected = get(&presets::port_key(zone, ARGB_FPS_KEY));
            let fps = match selected {
                Some(Preference::Number(n @ (30 | 45 | 60))) => *n as u8,
                None | Some(Preference::Number(0)) => {
                    if l.name == "Wave"
                        && get(&presets::port_key(zone, "Wave Rate"))
                            == Some(&Preference::Number(40))
                    {
                        45
                    } else {
                        argb_auto_fps(l.kind, l.motion.period)
                    }
                }
                _ => bail!("Invalid lighting frame rate"),
            };
            if let Some(q) = &mut l.quick {
                q.argb_fps = Some(fps);
            }
        }
        if l.quick.is_some_and(|q| q.screen.is_some()) {
            // Stale preferences can name an effect missing from the menu.
            // Only expose a route that can relinquish live ownership.
            ensure!(
                strips::spec(pid).is_some()
                    || (pid == oled::RECEIVER && ids == [0] && map.is_none()),
                "Choose a compatible lighting device."
            );
        }
        // Existing presets and single-zone controllers keep the uniform
        // sampler. A saved checkbox alone cannot establish a strip layout.
        if let Some((_, rate)) = l.screen()
            && strips::spec(pid).is_some()
            && get(&presets::port_key(zone, MAP_KEY)) == Some(&Preference::Toggle(true))
        {
            l.projection = Some(ambient::Projection::port(
                map.context("Check the ARGB layout")?,
                id,
                linked,
                rate,
            )?);
        }
        if let Some(cells) = cells {
            l.pixels = Some(layout::Selection { layout: 0, cells });
        } else {
            l.mask.insert(id);
        }
        timeline.layers.push(l);
    }
    ensure!(
        !timeline.layers.is_empty(),
        "Choose a connected lighting zone."
    );
    timeline.validate()?;
    Ok(Program::Layers(timeline))
}
#[cfg(test)]
mod tests {
    use super::ambient::Rate;
    use super::*;
    #[test]
    fn linked_quick_effects_keep_their_own_rate_and_two_complete_pulses() -> Result<()> {
        use crate::product::Preferences;
        let map = layout::find(0x28d, 1).unwrap();
        let make = |prefs: &Preferences| make_frame(0x28d, 1, map, |k| prefs.get(k));
        let mut prefs = Preferences::from([
            (
                "Quick Effect".into(),
                Preference::Choice("Breathing".into()),
            ),
            ("Color Mode".into(), Preference::Choice("Two colors".into())),
            ("Color".into(), Preference::Color([255, 0, 0])),
            ("Second Color".into(), Preference::Color([0, 0, 255])),
        ]);
        let Program::Layers(t) = make(&prefs)? else {
            unreachable!()
        };
        assert_eq!(t.frame_interval(), Rate::new(30).interval());
        for (ms, expected) in [(1000, [255, 0, 0]), (2000, [0; 3]), (3000, [0, 0, 255])] {
            assert_eq!(t.pixel(ms, 5, map, &map.cells[0], 0.)?, expected);
        }
        prefs.insert(
            "Quick Effect".into(),
            Preference::Choice("Spectrum Cycling".into()),
        );
        for (speed, period) in [(0, 12000), (1, 6000), (2, 12000), (3, 24000)] {
            prefs.insert("Spectrum Speed".into(), Preference::Number(speed));
            let Program::Layers(t) = make(&prefs)? else {
                unreachable!()
            };
            assert_eq!(t.layers[0].motion.period, Some(period));
        }
        prefs.insert("Quick Effect".into(), Preference::Choice("Fire".into()));
        prefs.insert(ARGB_FPS_KEY.into(), Preference::Number(20));
        for (speed, period) in [(1, 2000), (2, 4000), (3, 8000)] {
            prefs.insert(FIRE_SPEED_KEY.into(), Preference::Number(speed));
            let Program::Layers(t) = make(&prefs)? else {
                unreachable!()
            };
            assert_eq!(t.frame_interval(), Rate::new(20).interval());
            assert_eq!(t.layers[0].motion.period, Some(period));
        }
        prefs.insert(FIRE_SPEED_KEY.into(), Preference::Number(4));
        assert!(make(&prefs).is_err());
        Ok(())
    }

    #[test]
    fn argb_startup_only_allows_non_capturing_quick_effects() -> Result<()> {
        use crate::product::Preferences;
        let target = Output::Product(strips::USB);
        let ports = strips::Ports {
            physical: [3, 0, 0, 0, 0, 0],
            configured: [3, 0, 0, 0, 0, 0],
        };
        let map = strips::Wiring::default().layout(strips::USB, Some(&ports))?;
        for (effect, allowed) in [
            ("Static", true),
            ("Wave", true),
            ("Breathing", true),
            ("Starlight", true),
            ("Tidal", true),
            ("Spectrum Cycling", true),
            ("Ambient", false),
            ("Audio Meter", false),
        ] {
            let prefs = Preferences::from([
                (
                    presets::port_key(None, "Quick Effect"),
                    Preference::Choice(effect.into()),
                ),
                (
                    presets::port_key(None, "Color"),
                    Preference::Color([1, 2, 3]),
                ),
            ]);
            let program = make(strips::USB, &[26], Some(&map), |k| prefs.get(k))?;
            assert_eq!(program.argb_startup_safe(target), allowed, "{effect}");
            assert!(!program.startup_safe(target));
            assert!(!program.argb_startup_safe(Output::Mouse));
        }
        Ok(())
    }

    #[test]
    fn argb_animation_rates_follow_speed_without_retiming_the_effect() -> Result<()> {
        use crate::product::Preferences;
        for (effect, key, setting, period, expected) in [
            ("Wave", "Wave Rate", 33, 4000, 60),
            ("Wave", "Wave Rate", 75, 10000, 30),
            ("Wave", "Wave Rate", 55, 6000, 40),
            ("Wave", "Wave Rate", 40, 4000, 45),
            ("Wave", "Wave Rate", 25, 2500, 50),
            ("Wave", "Wave Rate", 15, 1500, 60),
            ("Spectrum Cycling", "Spectrum Speed", 1, 6000, 30),
            ("Spectrum Cycling", "Spectrum Speed", 2, 12000, 30),
            ("Spectrum Cycling", "Spectrum Speed", 3, 24000, 30),
            ("Starlight", "Duration", 1, 3000, 60),
            ("Starlight", "Duration", 2, 6000, 45),
            ("Starlight", "Duration", 3, 10000, 30),
        ] {
            let mut prefs = Preferences::from([
                (
                    presets::port_key(None, "Quick Effect"),
                    Preference::Choice(effect.into()),
                ),
                (presets::port_key(None, key), Preference::Number(setting)),
                (
                    presets::port_key(None, "Color Mode"),
                    Preference::Choice("Random".into()),
                ),
            ]);
            let make_program = |p: &Preferences| make(strips::USB, &[26], None, |k| p.get(k));
            let Program::Layers(auto) = make_program(&prefs)? else {
                unreachable!()
            };
            assert_eq!(auto.layers[0].motion.period, Some(period));
            assert_eq!(argb_animation_fps(&auto), Some(expected));
            for fps in [30, 45, 60] {
                prefs.insert(
                    presets::port_key(None, ARGB_FPS_KEY),
                    Preference::Number(fps),
                );
                let Program::Layers(manual) = make_program(&prefs)? else {
                    unreachable!()
                };
                assert_eq!(manual.layers[0].motion.period, auto.layers[0].motion.period);
                assert_eq!(argb_animation_fps(&manual), Some(fps as u8));
            }
            prefs.insert(
                presets::port_key(None, ARGB_FPS_KEY),
                Preference::Number(120),
            );
            assert!(make_program(&prefs).is_err());
        }
        Ok(())
    }

    #[test]
    fn argb_animation_mixed_ports_use_the_fastest_rate_but_not_capture() {
        let mut a = Layer::new(Kind::Wave, DURATION);
        a.quick = Some(Live {
            argb_fps: Some(30),
            ..Default::default()
        });
        let mut b = Layer::new(Kind::Starlight, DURATION);
        b.quick = Some(Live {
            argb_fps: Some(60),
            ..Default::default()
        });
        let mut t = Timeline {
            length: DURATION,
            layers: vec![a, b],
            ..Default::default()
        };
        assert_eq!(argb_animation_fps(&t), Some(60));
        t.layers[1].kind = Kind::Static;
        assert_eq!(argb_animation_fps(&t), Some(30));
        t.layers[1].kind = Kind::Audio;
        assert_eq!(argb_animation_fps(&t), None);
        t.layers[1].kind = Kind::Static;
        t.layers[1].quick.as_mut().unwrap().screen = Some(Area([0, 0, 100, 100]));
        assert_eq!(argb_animation_fps(&t), None);
    }

    #[test]
    fn ambient_preferences_preserve_existing_rates_and_reject_invalid_data() -> Result<()> {
        let full = Area([0, 0, 100, 100]);
        assert_eq!(ambient_settings(|_| None)?, (full, Rate::default()));
        assert_eq!(ambient_settings(|_| None)?.1.fps(), 5);
        for rate in Rate::ALL {
            let value = Preference::Number(rate.fps() as i32);
            assert_eq!(
                ambient_settings(|k| (k == FPS_KEY).then_some(&value))?,
                (full, rate)
            );
        }
        // Timelines saved with the old named presets keep their frame rate.
        let legacy = Preference::Number(2);
        assert_eq!(
            ambient_settings(|k| (k == FPS_KEY).then_some(&legacy))?,
            (full, Rate::TWO)
        );
        for invalid in [
            Preference::Number(-1),
            Preference::Number(0),
            Preference::Number(1),
            Preference::Number(31),
            Preference::Number(i32::MAX),
            Preference::Choice("10".into()),
            Preference::Toggle(true),
        ] {
            let err = ambient_settings(|k| (k == FPS_KEY).then_some(&invalid)).unwrap_err();
            assert_eq!(err.to_string(), "Invalid lighting frame rate");
        }
        for name in SIZE_KEYS {
            for invalid in [
                Preference::Number(-1),
                Preference::Number(101),
                Preference::Toggle(false),
            ] {
                assert!(ambient_settings(|k| (k == name).then_some(&invalid)).is_err());
            }
        }
        Ok(())
    }

    #[test]
    fn mapped_strip_rows_keep_physical_addresses_and_share_the_linked_canvas() -> Result<()> {
        use ambient::{Grid, TILES};
        for pid in [strips::USB, strips::WIRELESS] {
            let wired = strips::Wiring::default().layout(
                pid,
                Some(&strips::Ports {
                    physical: [12, 0, 12, 0, 0, 0],
                    configured: [0; 6],
                }),
            )?;
            let mut prefs = BTreeMap::from([(
                presets::port_key(None, "Quick Effect"),
                Preference::Choice("Ambient".into()),
            )]);
            let ids = [26, 27, 28];
            let Program::Layers(legacy) = make(pid, &ids, Some(&wired), |k| prefs.get(k))? else {
                unreachable!()
            };
            assert!(legacy.layers.iter().all(|l| l.projection.is_none()));
            prefs.insert(presets::port_key(None, MAP_KEY), Preference::Toggle(true));
            assert!(make(pid, &ids, None, |k| prefs.get(k)).is_err());
            let Program::Layers(mut t) = make(pid, &ids, Some(&wired), |k| prefs.get(k))? else {
                unreachable!()
            };
            assert_eq!(t.layers.len(), 2);
            let before = serde_json::to_vec(&t)?;
            let top = [201, 30, 12];
            let bottom = [15, 70, 234];
            let grid = Grid(std::array::from_fn(|i| {
                if i < TILES / 2 { top } else { bottom }
            }));
            for layer in &mut t.layers {
                layer.projection.as_mut().unwrap().apply(&grid);
            }
            for cell in wired.visible() {
                assert!(cell.region == 26 || cell.region == 28);
                let index = usize::from(cell.region == 28);
                assert!(
                    t.layers[index]
                        .pixels
                        .as_ref()
                        .unwrap()
                        .cells
                        .contains(&cell.id)
                );
                assert_eq!(
                    t.pixel(0, cell.region, &wired, cell, 0.)?,
                    [top, bottom][index]
                );
            }
            assert_eq!(before, serde_json::to_vec(&t)?);
        }
        Ok(())
    }

    #[test]
    fn an_old_mapping_preference_cannot_turn_a_headset_into_a_strip() -> Result<()> {
        let prefs = BTreeMap::from([
            (
                presets::port_key(None, "Quick Effect"),
                Preference::Choice("Ambient".into()),
            ),
            (presets::port_key(None, MAP_KEY), Preference::Toggle(true)),
        ]);
        let Program::Layers(t) = make(oled::RECEIVER, &[0], None, |k| prefs.get(k))? else {
            unreachable!()
        };
        assert!(t.layers[0].projection.is_none() && t.layers[0].pixels.is_none());
        Ok(())
    }

    #[test]
    fn a_stale_screen_effect_does_not_activate_a_cooler_or_speaker() {
        let effect = presets::port_key(None, "Quick Effect");
        let choice = Preference::Choice("Ambient".into());
        let source = |key: &str| (key == effect).then_some(&choice);
        for pid in [hanbo::PID, v2::V2, v2::PRO] {
            assert!(make(pid, &[17, 16], None, source).is_err(), "{pid:04X}");
        }
        assert!(make(oled::RECEIVER, &[17], None, source).is_err());
        assert!(make(oled::RECEIVER, &[0], None, source).unwrap().screen());
    }
    #[test]
    fn temporary_per_port_program_does_not_change_studio_files() -> Result<()> {
        let pid = strips::WIRELESS;
        let layout = strips::Wiring::default().layout(
            pid,
            Some(&strips::Ports {
                physical: [40, 20, 0, 0, 0, 0],
                configured: [0; 6],
            }),
        )?;
        let p = BTreeMap::from([
            (
                presets::port_key(None, presets::LINK_PORTS),
                Preference::Toggle(false),
            ),
            (
                presets::port_key(None, "Quick Effect"),
                Preference::Choice("Spectrum Cycling".into()),
            ),
            (
                presets::port_key(Some(26), "Quick Effect"),
                Preference::Choice("Static".into()),
            ),
            (
                presets::port_key(Some(26), "Color"),
                Preference::Color([4, 7, 2]),
            ),
            (
                presets::port_key(Some(27), "Quick Effect"),
                Preference::Choice("Ambient".into()),
            ),
        ]);
        let Program::Layers(t) = make(pid, &[26, 27, 28], Some(&layout), |k| p.get(k))? else {
            unreachable!()
        };
        assert_eq!(t.layers.len(), 2);
        assert_eq!(t.pixel(0, 26, &layout, &layout.cells[0], 0.)?, [4, 7, 2]);
        assert_eq!(
            t.layers[1].quick.unwrap().screen,
            Some(Area([0, 0, 100, 100]))
        );
        let restored: Timeline = serde_json::from_value(serde_json::to_value(t)?)?;
        assert!(restored.layers.iter().all(|l| l.quick.is_none()));
        Ok(())
    }
    #[test]
    fn screen_bounds_do_not_sample_outside_the_selected_rectangle() -> Result<()> {
        assert_eq!(
            Area([25, 50, 75, 100]).rect(2560, 1440)?,
            [640, 720, 1280, 720]
        );
        assert!(Area([75, 25, 75, 100]).rect(3840, 2160).is_err());
        assert!(Area([0, 25, 120, 100]).rect(3840, 2160).is_err());
        Ok(())
    }
}
