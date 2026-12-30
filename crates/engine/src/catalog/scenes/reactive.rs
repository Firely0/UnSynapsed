//! Prefer the device's own Reactive preset. A layered scene instead needs
//! mapped keys and the live frame endpoint. Sample only current key states
//! for that scene, with no event hooks, text conversion or recording.
use super::*;
use crate::studio::{Press, REACTIVE_DURATIONS, Rgb, Timeline, layout};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub(crate) use linux::Keyboard;

impl Panel {
    pub(super) fn stream_layout(&self, t: &Timeline) -> Result<Option<u8>> {
        let saved = t.matrix_layout();
        let reactive = t.local_reactive();
        if !reactive && saved.is_none() {
            return Ok(None);
        }
        let product = PRODUCTS.get(&self.pid).context("Unknown lighting target")?;
        // Keep the exact connected edition for the stream's periodic hardware checks.
        let live = self.lighting_map().filter(|&(id, frames)| {
            frames
                // Layout IDs repeat across models. Guard the stream itself as
                // well as its caller, including offline-only preview layers.
                && t.layers.iter().all(|l| {
                    l.target.is_none_or(|out| out == Output::Product(product.model))
                })
                && saved.is_none_or(|s| layout::same_frame_map(product.model, s, id))
        });
        if !reactive {
            let (id, _) = live.context("Check the lighting layout and live frame support")?;
            return Ok(Some(id));
        }
        ensure!(
            matches!(product.family, "Keyboard" | "Mouse" | "Laptop" | "Keypad")
                && t.layers.iter().filter(|l| l.enabled()).all(|l| l
                    .target
                    .is_none_or(|out| out == Output::Product(product.model))),
            "Reactive needs a compatible mouse or keyboard"
        );
        if let Some(light) = t.native_reactive() {
            let frame = Frame::from_light(light);
            if self
                .zones
                .values()
                .filter(|r| t.uses(r.id))
                .all(|r| super::super::presets::supported_on(self.pid, r.mask, frame.color, None))
            {
                return Ok(None);
            }
        }
        let Some((id, _)) = live else {
            bail!("Layered Reactive needs a per-key lighting layout");
        };
        ensure!(
            matches!(product.family, "Keyboard" | "Keypad"),
            "Select a keyboard or keypad with a matching per-key lighting layout"
        );
        let map = layout::find(product.model, id).context("Unknown keyboard layout")?;
        keys(self, t, map, onboard::output::supports)?;
        Ok(Some(id))
    }
}

// A timeline has at most 32 layers. A single key may trigger several
// layers, and several keys can toggle one layer without storing any text.
const LAYERS: usize = 32;
struct KeyMap {
    usages: Vec<u8>,
    layers: [u32; 256],
}
struct Toggles([Option<Instant>; LAYERS]);
impl Toggles {
    fn update(&mut self, map: &KeyMap, held: &[bool; 256], down: &[bool; 256], now: Instant) {
        let mut changed = 0;
        for &usage in &map.usages {
            let i = usize::from(usage);
            if down[i] && !held[i] {
                changed |= map.layers[i];
            }
        }
        // A chord in one sample triggers a shared layer just once.
        while changed != 0 {
            let index = changed.trailing_zeros() as usize;
            self.0[index] = self.0[index].is_none().then_some(now);
            changed &= changed - 1;
        }
    }
    fn elapsed(&self, now: Instant, length: u32) -> [Option<u32>; LAYERS] {
        self.0.map(|start| {
            start.map(|s| (now.duration_since(s).as_millis() % u128::from(length.max(1))) as u32)
        })
    }
}

fn keys(
    panel: &Panel,
    t: &Timeline,
    map: &layout::Layout,
    supported: impl Fn(u8) -> bool,
) -> Result<KeyMap> {
    ensure!(
        t.layers.len() <= LAYERS,
        "Choose a duration of 0.1 to 3600 seconds and 1 to 32 layers."
    );
    let mut layers = [0; 256];
    let ids: Vec<_> = panel.zones.keys().copied().collect();
    let mut selected = std::collections::BTreeSet::new();
    for (index, layer) in t
        .layers
        .iter()
        .enumerate()
        .filter(|(_, l)| l.enabled() && l.uses_keys() && !l.button_trigger())
    {
        let mut found = false;
        for cell in &map.cells {
            if let Some(key) = cell.key
                && layer.contains(matrix::zone(cell, &ids))
                && layer
                    .pixels
                    .as_ref()
                    .is_none_or(|s| s.cells.contains(&cell.id))
                && supported(key)
            {
                if layer.motion.toggle_on_keys {
                    layers[usize::from(key)] |= 1 << index;
                }
                selected.insert(key);
                found = true;
            }
        }
        if layer.motion.toggle_on_keys {
            ensure!(
                found,
                "Select mapped keys on a keyboard or keypad to toggle this layer."
            );
        } else {
            ensure!(
                found,
                "Select a mapped keyboard key for each Reactive layer"
            );
        }
    }
    Ok(KeyMap {
        usages: selected.into_iter().collect(),
        layers,
    })
}

#[cfg(not(target_os = "linux"))]
struct Keyboard;
#[cfg(not(target_os = "linux"))]
impl Keyboard {
    fn open(_pid: u16, _keys: &[u8]) -> Result<Self> {
        Ok(Self)
    }
    fn down(&mut self, keys: &[u8], state: &mut [bool; 256]) -> Result<()> {
        // Windows and macOS provide a desktop-wide down bit, so another
        // keyboard can trigger a selected key. Never inject or block input.
        for group in keys.chunks(16) {
            let bits = crate::controls::read(group, false)?.keys;
            for (index, &usage) in group.iter().enumerate() {
                state[usage as usize] = bits & (1 << index) != 0;
            }
        }
        Ok(())
    }
}

pub(super) struct Input {
    keyboard: Keyboard,
    keys: KeyMap,
    toggles: Toggles,
    fades: Fades,
    failed: Option<anyhow::Error>,
}

// A USB lighting frame may take 100 ms or longer. Sample the local state
// between frames so a normal key tap can finish before its fade is drawn.
const SAMPLE: Duration = Duration::from_millis(16);

impl Bank {
    pub fn sample_keys(&mut self) -> Option<Instant> {
        self.0
            .values_mut()
            .filter(|player| player.game.is_none())
            .filter_map(|player| {
                let input = player.stream.as_mut()?.reactive.as_mut()?;
                if input.failed.is_some() {
                    return None;
                }
                if let Err(error) = input.sample() {
                    // Let the normal frame path stop and restore this scene.
                    input.failed = Some(error);
                    return None;
                }
                Some(input.fades.now + SAMPLE)
            })
            .min()
    }
}

impl Input {
    pub(super) fn open(panel: &Panel, t: &Timeline, map: &layout::Layout) -> Result<Self> {
        #[cfg(windows)]
        let supported = |key| crate::controls::virtual_key(key).is_some();
        #[cfg(not(windows))]
        let supported = onboard::output::supports;
        let keys = keys(panel, t, map, supported)?;
        let mut keyboard = Keyboard::open(panel.pid, &keys.usages)?;
        // Check access before enabling custom frames. Keys already held
        // when playback starts must be released before the first flash.
        let mut held = [false; 256];
        keyboard.down(&keys.usages, &mut held)?;
        Ok(Self {
            keyboard,
            keys,
            toggles: Toggles([None; LAYERS]),
            fades: Fades::new(held),
            failed: None,
        })
    }

    pub(super) fn sample(&mut self) -> Result<()> {
        if let Some(error) = self.failed.take() {
            return Err(error);
        }
        if self.fades.now.elapsed() < SAMPLE {
            return Ok(());
        }
        let mut down = [false; 256];
        self.keyboard.down(&self.keys.usages, &mut down)?;
        let now = Instant::now();
        self.toggles
            .update(&self.keys, &self.fades.held, &down, now);
        self.fades.update(&self.keys.usages, down, now);
        Ok(())
    }

    pub(super) fn elapsed(&self, length: u32) -> [Option<u32>; LAYERS] {
        self.toggles.elapsed(self.fades.now, length)
    }

    pub(super) fn press(&self, key: Option<u8>) -> Option<Press> {
        self.fades.press(key?)
    }
}

struct Fades {
    held: [bool; 256],
    active: BTreeMap<u8, (Instant, Rgb)>,
    now: Instant,
}
impl Fades {
    fn new(held: [bool; 256]) -> Self {
        Self {
            held,
            active: BTreeMap::new(),
            now: Instant::now(),
        }
    }
    fn update(&mut self, keys: &[u8], down: [bool; 256], now: Instant) {
        self.now = now;
        let max = Duration::from_millis(u64::from(REACTIVE_DURATIONS[2]));
        self.active
            .retain(|_, (start, _)| now.duration_since(*start) < max);
        for &key in keys {
            let i = key as usize;
            if down[i] && !self.held[i] {
                self.active.insert(key, (now, Press::random_color()));
            }
        }
        self.held = down;
    }
    fn press(&self, key: u8) -> Option<Press> {
        let &(at, color) = self.active.get(&key)?;
        Some(Press {
            age_ms: self.now.duration_since(at).as_millis() as u32,
            color,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio::Layer;

    #[test]
    fn selected_keys_toggle_once_per_press_across_frames_and_restart_dark() {
        let mut map = KeyMap {
            usages: vec![4, 57],
            layers: [0; 256],
        };
        map.layers[57] = 1 | (1 << 31);
        map.layers[4] = 1;
        let mut toggles = Toggles([None; LAYERS]);
        let mut held = [false; 256];
        held[57] = true;
        let start = Instant::now();
        let mut sample = |pressed: &[u8], ms| {
            let mut down = [false; 256];
            for &k in pressed {
                down[usize::from(k)] = true;
            }
            let now = start + Duration::from_millis(ms);
            toggles.update(&map, &held, &down, now);
            held = down;
            let times = toggles.elapsed(now, 4000);
            (times[0], times[31])
        };
        assert_eq!(sample(&[57], 0), (None, None));
        assert_eq!(sample(&[10], 16), (None, None));
        assert_eq!(sample(&[57], 32), (Some(0), Some(0)));
        assert_eq!(sample(&[57], 64), (Some(32), Some(32)));
        assert_eq!(sample(&[], 4100), (Some(68), Some(68)));
        assert_eq!(sample(&[4], 4132), (None, Some(100)));
        assert_eq!(sample(&[], 4150), (None, Some(118)));
        assert_eq!(sample(&[4, 57], 4200), (Some(0), None));
        assert_eq!(sample(&[], 4216), (Some(16), None));
        assert_eq!(sample(&[4], 4232), (None, None));
    }

    #[test]
    fn reactive_preserves_a_short_tap_even_if_released_before_the_next_frame() {
        let mut state = [false; 256];
        let mut fades = Fades::new(state);
        let at = Instant::now();
        state[5] = true;
        fades.update(&[5], state, at + SAMPLE);
        state[5] = false;
        fades.update(&[5], state, at + SAMPLE * 3);
        fades.update(&[5], state, at + Duration::from_millis(100));
        assert_eq!(fades.press(5).unwrap().age_ms, 84);
        assert!(!fades.held[5]);
    }
    #[test]
    fn reactive_edges_ignore_existing_holds_repeat_independently_and_expire() {
        let mut state = [false; 256];
        state[4] = true;
        let mut fades = Fades::new(state);
        let at = Instant::now();
        let keys = [4, 5];
        fades.update(&keys, state, at);
        assert!(fades.press(4).is_none());
        state[4] = false;
        state[5] = true;
        fades.update(&keys, state, at);
        let first = fades.press(5).unwrap();
        assert_eq!(first.age_ms, 0);
        state[4] = true;
        fades.update(&keys, state, at + Duration::from_millis(100));
        assert_eq!(fades.press(5).unwrap().age_ms, 100);
        assert_eq!(fades.press(5).unwrap().color, first.color);
        assert_eq!(fades.press(4).unwrap().age_ms, 0);
        state[4] = false;
        fades.update(&keys, state, at + Duration::from_millis(200));
        assert_eq!(fades.press(4).unwrap().age_ms, 100);
        state[4] = true;
        fades.update(&keys, state, at + Duration::from_millis(300));
        assert_eq!(fades.press(4).unwrap().age_ms, 0);
        fades.update(&keys, state, at + Duration::from_secs(2));
        assert!(fades.press(5).is_none());
        assert_eq!(fades.press(4).unwrap().age_ms, 1700);
        fades.update(&keys, state, at + Duration::from_secs(3));
        assert!(fades.active.is_empty());
    }

    #[test]
    fn reactive_can_use_mapped_keys_on_every_keyboard_and_keypad_frame_layout() -> Result<()> {
        let mut seen = std::collections::BTreeSet::new();
        for (&pid, p) in PRODUCTS.iter() {
            if !matches!(p.family, "Keyboard" | "Keypad") || !candidate(pid) {
                continue;
            }
            for (id, map) in layout::variants(p.model).filter(|(_, m)| m.frames) {
                let Some(key) = map
                    .visible()
                    .find(|c| c.key.is_some_and(onboard::output::supports))
                else {
                    continue;
                };
                let mut layer = Layer::new(Kind::Reactive, 4000);
                layer.target = Some(Output::Product(p.model));
                layer.pixels = Some(layout::Selection {
                    layout: id,
                    cells: [key.id].into(),
                });
                let t = Timeline {
                    layers: vec![layer],
                    ..Default::default()
                };
                let mut panel = Panel {
                    pid,
                    receiver: None,
                    slot: None,
                    wiring: None,
                    map: Some(matrix::Map {
                        id,
                        frames: Ok(matrix::Coverage::Full),
                        ports: None,
                    }),
                    zones: [(5, Region::new(0x1f, 5, 1 << 8))].into(),
                };
                assert_eq!(panel.stream_layout(&t)?, Some(id), "{pid:04X}.{id}");
                let mut toggle = t.clone();
                toggle.layers[0].change(Kind::Wave);
                toggle.layers[0].motion.toggle_on_keys = true;
                toggle.validate()?;
                let input = keys(&panel, &toggle, map, onboard::output::supports)?;
                assert_eq!(input.usages, [key.key.unwrap()]);
                assert_eq!(input.layers[usize::from(key.key.unwrap())], 1);
                assert!(panel.supports(&Program::Layers(toggle)), "{pid:04X}.{id}");
                let program = Program::Layers(t);
                assert!(panel.supports(&program), "{pid:04X}.{id}");
                for (edition, other) in layout::variants(p.model) {
                    panel.map.as_mut().unwrap().id = edition;
                    assert_eq!(
                        panel.supports(&program),
                        std::ptr::eq(map, other),
                        "{pid:04X}.{id} on {edition}"
                    );
                }
                panel.map = None;
                assert!(!panel.supports(&program));
                seen.insert(p.model);
            }
        }
        for model in [0x295, 0x22b, 0x2eb] {
            assert!(seen.contains(&model), "Missing model {model:04X}");
        }
        Ok(())
    }

    #[test]
    fn reactive_chooses_native_then_verified_matrix_and_never_an_unrelated_device() -> Result<()> {
        let mut panel = Panel {
            pid: 0x295,
            receiver: None,
            slot: None,
            wiring: None,
            map: None,
            zones: [(5, Region::new(0x1f, 5, 1 << 5))].into(),
        };
        let mut t = Timeline {
            layers: vec![Layer::new(Kind::Reactive, 4000)],
            ..Default::default()
        };
        assert_eq!(panel.stream_layout(&t)?, None);
        assert!(panel.supports(&Program::Layers(t.clone())));
        t.layers[0].target = Some(Output::Product(0x290));
        assert!(!panel.supports(&Program::Layers(t.clone())));
        t.layers[0].target = Some(Output::Product(0x295));
        panel.zones.get_mut(&5).unwrap().mask = 2 | (1 << 8);
        assert!(!panel.supports(&Program::Layers(t.clone())));
        panel.map = Some(matrix::Map {
            id: 1,
            frames: Ok(matrix::Coverage::Full),
            ports: None,
        });
        assert_eq!(panel.stream_layout(&t)?, Some(1));
        t.layers.push(Layer::new(Kind::Static, 4000));
        panel.zones.get_mut(&5).unwrap().mask |= 1 << 5;
        assert_eq!(panel.stream_layout(&t)?, Some(1));
        let map = layout::find(0x295, 1).unwrap();
        let a = map.visible().find(|c| c.key == Some(4)).unwrap();
        t.layers[0].pixels = Some(layout::Selection {
            layout: 1,
            cells: [a.id].into(),
        });
        assert_eq!(
            keys(&panel, &t, map, onboard::output::supports)?.usages,
            [4]
        );
        assert!(keys(&panel, &t, map, |_| false).is_err());
        assert!(panel.supports(&Program::Layers(t.clone())));
        panel.map.as_mut().unwrap().frames = Err(FrameIssue::NoCustomFrame);
        assert!(!panel.supports(&Program::Layers(t)));
        Ok(())
    }
}
