//! Independent activation, repetition and termination for scene layers.
//! Files contain visual selections only. An input layer is dormant until
//! a simulated press or a separately authorized live session supplies time.
use super::*;
use std::time::Instant;

mod session;
pub(super) use session::Binding;
#[cfg(windows)]
pub use session::foreground_message;
pub(crate) use session::{Buttons, Lease, Presses};
pub use session::{Focus, Monitor, Review, STOPPED};
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Edge {
    Press,
    Release,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Stop {
    /// Use the layer's repeat count. Zero repeats continuously.
    End,
    Toggle,
    Release,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Keys {
    Selected,
    Any,
    /// Conventional USB buttons only. These names never identify
    /// coordinates, movement, scrolling, modifier state or a device path.
    Mouse {
        model: u16,
        buttons: BTreeSet<MouseButton>,
    },
    /// A drawing from another layer. Never persist a path, HID control,
    /// serial number, observed key or connection handle.
    Linked {
        model: u16,
        selection: layout::Selection,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Trigger {
    Random,
    Input { keys: Keys, edge: Edge, stop: Stop },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[repr(u8)]
pub enum MouseButton {
    Left = 1,
    Right,
    Middle,
    Back,
    Forward,
}
impl MouseButton {
    pub const ALL: [Self; 5] = [
        Self::Left,
        Self::Right,
        Self::Middle,
        Self::Back,
        Self::Forward,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Left => "Left click",
            Self::Right => "Right click",
            Self::Middle => "Middle click",
            Self::Back => "Mouse Button 4",
            Self::Forward => "Mouse Button 5",
        }
    }
}

pub fn mouse_model(pid: u16) -> Option<u16> {
    let p = crate::catalog::PRODUCTS.get(&pid)?;
    (p.family == "Mouse"
        && matches!(p.variant, "Main" | "USB")
        && !p.mouse_receiver()
        // Mamba HyperFlux 0069 has a separate model but its lighting
        // manifest names 0068 as the wired device and 0069 as the dongle.
        && pid != 0x0069
        && !p.bluetooth)
        .then_some(p.model)
}

/// The catalog marks the primary click as locked for remapping. A
/// scene can still use this button's current state without blocking it.
pub fn mouse_buttons(model: u16) -> BTreeSet<MouseButton> {
    let Some(p) = crate::catalog::PRODUCTS
        .get(&model)
        .filter(|p| p.model == model && p.family == "Mouse")
    else {
        return BTreeSet::new();
    };
    p.layout()
        .buttons
        .iter()
        .filter_map(|b| {
            Some(match b.input.as_str() {
                "LeftClick" => MouseButton::Left,
                "RightClick" => MouseButton::Right,
                "ScrollButton" => MouseButton::Middle,
                "Button4" => MouseButton::Back,
                "Button5" => MouseButton::Forward,
                _ => return None,
            })
        })
        .collect()
}

pub const INPUT_REVIEW: &str =
    "Choose a USB keyboard, keypad or mouse and confirm the input source before playback.";
pub const RANDOM_REVIEW: &str = "Random starts use one phase offset per playback.";

impl Trigger {
    pub(super) fn check(&self, layer: &Layer) -> bool {
        if layer.quick.is_some()
            || layer.motion.toggle_on_keys
            || matches!(layer.kind, Kind::Audio | Kind::Battery)
        {
            return false;
        }
        match self {
            Self::Random => layer.kind != Kind::Reactive,
            Self::Input { keys, edge, stop } => {
                if *stop == Stop::Release && *edge == Edge::Release
                    || *stop == Stop::Toggle && layer.motion.cycles != 0
                    || layer.kind == Kind::Reactive && *stop == Stop::Toggle
                {
                    return false;
                }
                match keys {
                    Keys::Linked { model, selection } => linked_keys(*model, selection).is_some(),
                    Keys::Mouse { model, buttons } => {
                        !buttons.is_empty() && buttons.is_subset(&mouse_buttons(*model))
                    }
                    Keys::Selected | Keys::Any => true,
                }
            }
        }
    }
}

fn key_map(model: u16, id: u8) -> Option<&'static layout::Layout> {
    crate::catalog::PRODUCTS
        .get(&model)
        .filter(|p| p.model == model && matches!(p.family, "Keyboard" | "Keypad"))?;
    layout::find(model, id).filter(|m| m.frames)
}

/// Usages and their visible cell IDs on a supported source drawing.
/// A click on one key can cover more than one LED. Store only the IDs.
pub fn keyboard_keys(model: u16, layout: u8) -> Option<BTreeMap<u8, BTreeSet<u16>>> {
    let mut keys = BTreeMap::<_, BTreeSet<_>>::new();
    for c in key_map(model, layout)?.visible() {
        if let Some(usage) = c
            .key
            .filter(|&k| crate::catalog::onboard::output::supports(k))
        {
            keys.entry(usage).or_default().insert(c.id);
        }
    }
    (!keys.is_empty()).then_some(keys)
}

fn linked_keys(model: u16, selection: &layout::Selection) -> Option<BTreeSet<u8>> {
    let map = key_map(model, selection.layout)?;
    let mut keys = BTreeSet::new();
    if selection.cells.is_empty() || selection.cells.len() > map.cells.len() {
        return None;
    }
    for id in &selection.cells {
        let cell = map.visible().find(|c| c.id == *id)?;
        // Keep valid drawings portable, including controls that are not
        // available on the computer opening the file. Playback is stricter.
        let key = cell.key.filter(|&k| {
            crate::keycodes::codes(k)
                .iter()
                .any(|&c| c != crate::keycodes::UNAVAILABLE)
        })?;
        keys.insert(key);
    }
    Some(keys)
}

impl Layer {
    /// Outputs joining one playback use the same offset for the same layer.
    /// Keep it on the playback copy only. A new run gets a new random state.
    pub fn choose_random_start(&mut self, phases: &std::hash::RandomState) {
        use std::hash::BuildHasher;
        self.random_phase = (self.motion.trigger == Some(Trigger::Random))
            .then(|| phases.hash_one(&self.name) as u32);
    }

    pub fn button_trigger(&self) -> bool {
        matches!(self.motion.trigger, Some(Trigger::Input { .. }))
    }

    /// Convert selected visual cells into a source drawing. Non-key
    /// decorations never contribute a button or widen the selection.
    pub fn trigger_selection(&self) -> Option<Keys> {
        let Output::Product(model) = self.target? else {
            return None;
        };
        let s = self.pixels.as_ref()?;
        let map = key_map(model, s.layout)?;
        let cells: BTreeSet<_> = map
            .visible()
            .filter(|c| {
                s.cells.contains(&c.id)
                    && c.key.is_some_and(crate::catalog::onboard::output::supports)
            })
            .map(|c| c.id)
            .collect();
        if cells.is_empty() {
            return None;
        }
        Some(Keys::Linked {
            model,
            selection: layout::Selection {
                layout: s.layout,
                cells,
            },
        })
    }
    /// Resolve a source only from an exact layout. A missing key must
    /// never silently select the whole keyboard.
    pub fn trigger_keys(&self) -> Option<(u16, u8, BTreeSet<u8>)> {
        let Trigger::Input { keys, .. } = self.motion.trigger.as_ref()? else {
            return None;
        };
        let source = match keys {
            Keys::Mouse { .. } => return None,
            Keys::Selected => self.trigger_selection()?,
            Keys::Any => {
                let Output::Product(model) = self.target? else {
                    return None;
                };
                let layout = self.pixels.as_ref()?.layout;
                let keys = keyboard_keys(model, layout)?.into_keys().collect();
                return Some((model, layout, keys));
            }
            Keys::Linked { .. } => keys.clone(),
        };
        let Keys::Linked { model, selection } = source else {
            return None;
        };
        let usages = linked_keys(model, &selection)?;
        usages
            .iter()
            .copied()
            .all(crate::catalog::onboard::output::supports)
            .then_some((model, selection.layout, usages))
    }

    /// Use the trigger's own clock for this layer. A finite effect stays
    /// dark after the final cycle, even if the scene itself wraps around.
    pub(super) fn clock(&self, now: u32, length: u32) -> Result<Option<(u32, Option<Press>)>> {
        if !self.button_trigger() {
            return Ok(Some((now, None)));
        }
        let Some(pulse) = (match &self.binding {
            Some(binding) => binding.pulse()?,
            None => self.pulse,
        }) else {
            return Ok(None);
        };
        let age = pulse.age_ms;
        let local = if self.motion.cycles != 0 || self.kind == Kind::Reactive {
            age
        } else {
            age % length.max(1)
        };
        Ok(Some((
            local,
            Some(Press {
                age_ms: age.saturating_sub(self.start),
                ..pulse
            }),
        )))
    }
}

impl Timeline {
    pub fn button_triggered(&self) -> bool {
        self.layers
            .iter()
            .any(|l| l.enabled() && l.button_trigger())
    }
    /// The editor receives synthetic button edges, never keyboard events.
    pub fn simulate_buttons(&self, button: &Button, now: Instant) -> Self {
        let mut scene = self.clone();
        for layer in &mut scene.layers {
            if let Some(Trigger::Input { edge, stop, .. }) = &layer.motion.trigger {
                layer.binding = None;
                layer.pulse = button.press(*edge, *stop, now);
            }
        }
        scene
    }
}

/// A rising edge, a falling edge and the current state of a selected
/// group. Chords advance a shared layer once per sample. A held button at
/// startup must be released and pressed again before it can start a layer.
#[derive(Clone, Copy, Default)]
pub struct Button {
    pressed: Option<Instant>,
    released: Option<Instant>,
    held: bool,
    press_toggle: bool,
    release_toggle: bool,
    color: Rgb,
    released_color: Rgb,
}

impl Button {
    pub fn update(&mut self, press: bool, release: bool, held: bool, now: Instant) {
        if press {
            self.pressed = Some(now);
            self.press_toggle = !self.press_toggle;
            self.color = Press::random_color();
        }
        if release && self.pressed.is_some() {
            self.released = Some(now);
            self.release_toggle = !self.release_toggle;
            self.released_color = self.color;
        }
        self.held = held;
    }
    pub fn press(&self, edge: Edge, stop: Stop, now: Instant) -> Option<Press> {
        let (start, toggled, color) = match edge {
            Edge::Press => (self.pressed?, self.press_toggle, self.color),
            Edge::Release => (self.released?, self.release_toggle, self.released_color),
        };
        if stop == Stop::Toggle && !toggled || stop == Stop::Release && !self.held {
            return None;
        }
        let elapsed = now.saturating_duration_since(start).as_millis();
        Some(Press {
            age_ms: elapsed.min(u128::from(u32::MAX)) as u32,
            color,
        })
    }
}
