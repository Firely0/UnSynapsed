//! Exceptions to ordinary stored keyboard assignments. Match the product and
//! layout IDs first. In particular the wheel on a keyboard isn't mouse key 9.
use super::{Layers, Product, cooling, knob, pod};
use crate::product::{Input, Preference, Profiles, preference_key};

/// A verified software mode does not imply profile storage. Older USB
/// keyboards use their own transaction IDs and never acquire memory slots.
pub(crate) fn mode_tx(pid: u16) -> Option<u8> {
    let p = super::PRODUCTS.get(&pid)?;
    if p.bluetooth || p.interface.is_none() {
        return None;
    }
    match pid {
        0x02c5..=0x02c7 | 0x02e0 | 0x02e1 | 0x0f59 | 0x0f5c => Some(0),
        0x0046 | 0x203 | 0x221 | 0x25e => Some(0xff),
        0x005c | 0x25d => Some(0x3f),
        0x28f | 0x293 | 0x2a1 | 0x2a3 => Some(0x1f),
        _ => super::spec(pid)
            .filter(|s| {
                matches!(s.protocol, "rz25" | "oled") && matches!(p.family, "Keyboard" | "Keypad")
            })
            .map(|s| s.tx),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    Paired,
    Volume(bool),
    Special(u8),
    Cooling(cooling::Button),
    Pod(pod::Gesture),
    Keypad(u8),
    StickGroup,
    Stick(bool),
    Fixed,
}

impl Route {
    // A volume wheel sends consumer usages in standalone mode. Replaying
    // the same action in software would unnecessarily take it out of that
    // mode, where some keyboards report both directions as mouse scroll.
    pub fn native_volume(self, binding: &crate::bindings::Binding) -> bool {
        let Self::Volume(increment) = self else {
            return false;
        };
        binding.kind == crate::bindings::ActionKind::Media
            && binding.value == if increment { 0xe9 } else { 0xea }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Paired => "The command dial stores one preset for both directions.",
            Self::Volume(_) => "Volume wheel · local playback",
            Self::Special(_) => "Special key · local playback",
            Self::Cooling(_) => "Short press · local playback",
            Self::Pod(_) => "Control Pod gesture · local playback",
            Self::Keypad(_) => "Button · local playback",
            Self::StickGroup => "Choose a direction to assign on the Standard layer.",
            Self::Stick(false) => "4-way thumbstick · local playback",
            Self::Stick(true) => "8-way thumbstick · local playback",
            Self::Fixed => "Reserved device function. This control cannot be reassigned.",
        }
    }
    pub fn local(self) -> bool {
        !matches!(self, Self::Fixed | Self::Paired | Self::StickGroup)
    }
    /// These controls have an independent state in a private snapshot or pad.
    /// A pulse can be a target, but it cannot hold a layer.
    pub fn local_layers(self, model: u16) -> bool {
        match self {
            Self::Keypad(_) => super::keypad::supported(model),
            Self::Stick(_) => matches!(model, 0x22b | 0x244 | 0x2eb),
            Self::Special(code) => special_keys(model).any(|(key, _)| key == code),
            _ => false,
        }
    }
    pub fn local_modifier(self, model: u16) -> bool {
        // 02EB has two independent axes in 4-way mode, but exactly one
        // direction in 8-way mode. Its other keys run on the device.
        self.local_layers(model)
            && !self.pulse()
            && match self {
                Self::Special(code) => special_keys(model).any(|(other, _)| other != code),
                Self::Stick(true) => model != 0x2eb,
                _ => true,
            }
    }
    /// Suppressing these native actions is the only part of local playback
    /// that needs per-collection filtering on Windows.
    pub fn windows_filter(self, pid: u16) -> bool {
        match self {
            Self::Volume(_) => true,
            Self::Keypad(_) | Self::Stick(_) => super::keypad::supported(pid),
            _ => false,
        }
    }
    pub fn pulse(self) -> bool {
        matches!(
            self,
            Self::Volume(_)
                | Self::Cooling(_)
                | Self::Pod(_)
                | Self::Keypad(super::keypad::UP | super::keypad::DOWN)
        )
    }
}

/// Ability to follow a held local shortcut is independent of keymap banks.
pub fn layer_target(model: u16) -> bool {
    super::keypad::supported(model) || model == 0x2eb || special_keys(model).next().is_some()
}

/// Only a private multi-key report may drive a local layer. Final
/// validation checks the actual connection and report width before use.
pub(super) fn special_keys(model: u16) -> impl Iterator<Item = (u8, &'static str)> {
    use std::{collections::BTreeMap, sync::LazyLock};
    type LayerKeys = BTreeMap<u16, Vec<(u8, &'static str)>>;
    // Consult the same physical inventory and menu table as the drawer once.
    // An active editor can query eligibility for every key on every frame.
    static KEYS: LazyLock<LayerKeys> = LazyLock::new(|| {
        let mut index = LayerKeys::new();
        for p in super::PRODUCTS.values().filter(|p| {
            p.pid == p.model
                && matches!(p.family, "Keyboard" | "Laptop" | "Mouse")
                && !crate::catalog::switchblade::supported(p.model)
        }) {
            for b in &p.layout().buttons {
                if let Some(code) = super::reports::code(p.model, &b.id)
                    && b.editable(p)
                    && let Some(menu) = crate::product::defaults::menu(p.model, &b.id)
                    && !menu.locked
                    && menu.offers(crate::bindings::ActionKind::HyperShift)
                {
                    index
                        .entry(p.model)
                        .or_default()
                        .push((code, b.id.as_str()));
                }
            }
        }
        index
    });
    KEYS.get(&model).into_iter().flatten().copied()
}

/// Exactly one physical wheel with two independently assignable directions.
pub fn volume_wheel(p: &Product) -> Option<[&'static str; 2]> {
    if p.family != "Keyboard" {
        return None;
    }
    let mut directions = [None; 2];
    for b in &p.layout().buttons {
        if let Some(Route::Volume(up)) = route(p, b)
            && directions[usize::from(up)].replace(b.id.as_str()).is_some()
        {
            return None;
        }
    }
    Some([directions[0]?, directions[1]?])
}

// Models with a reversed rotation in the product's button list must still
// respond to the logical VOLUME_INCREMENT/DECREMENT usages.
pub fn route(p: &Product, b: &Input) -> Option<Route> {
    use Route::*;
    let id = b.id.as_str();
    match (p.model, id) {
        (pod::PID, _) => pod::Gesture::assignable(id).map(Pod),
        (cooling::PID, "CycleChromaLighting") => Some(Cooling(cooling::Button::Lighting)),
        (cooling::PID, "CycleFanSpeedMode") => Some(Cooling(cooling::Button::Fan)),
        (0x244, "Joystick") => Some(StickGroup),
        (0x28d | 0x2c4, "ScrollLeft" | "ScrollRight") => Some(Paired),
        (0x2c4, "DKM_SB_65" | "DKM_SB_67" | "DKM_SB_68" | "DKM_SB_69")
        | (0x2cc, "DKM_SB_65" | "DKM_SB_66" | "DKM_SB_67" | "KEY_FN")
        | (0x2f0, "DKM_KB_XBOX") => Some(Fixed),
        (
            0x22b | 0x244 | 0x2eb,
            "KEY_UP_ARROW" | "KEY_DOWN_ARROW" | "KEY_LEFT_ARROW" | "KEY_RIGHT_ARROW",
        ) => Some(Stick(false)),
        (
            0x22b | 0x244 | 0x2eb,
            "KEY_UP_DPAD"
            | "KEY_DOWN_DPAD"
            | "KEY_LEFT_DPAD"
            | "KEY_RIGHT_DPAD"
            | "KEY_UP_LEFT_ARROW"
            | "KEY_UP_RIGHT_ARROW"
            | "KEY_DOWN_LEFT_ARROW"
            | "KEY_DOWN_RIGHT_ARROW",
        ) => Some(Stick(true)),
        (
            0x226 | 0x228 | 0x24e | 0x25a | 0x25d | 0x266 | 0x26c | 0x287 | 0x28d | 0x292 | 0x293
            | 0x295 | 0x298 | 0x2a5 | 0x2a6 | 0x2a7 | 0x2b3 | 0x2c4 | 0x2cc | 0x2cf | 0x2d0 | 0x2d4
            | 0x2d7 | 0x2d8 | 0x2e6 | 0x2f0 | 0x2f4,
            "ScrollUp" | "ScrollDown" | "DIAL_LEFT_ROTATION" | "DIAL_RIGHT_ROTATION",
        ) => Some(Volume(
            (b.input == "ScrollUp") ^ matches!(p.model, 0x2b3 | 0x2cc | 0x2d4 | 0x2d7 | 0x2f4),
        )),
        _ if super::keypad::supported(p.model) => super::keypad::position(p.model, id).map(Keypad),
        _ => super::reports::code(p.model, id).map(Special),
    }
}

pub fn direction_key() -> String {
    preference_key("Customize", "Local playback", "Thumbstick directions")
}

/// A local direction choice survives a profile switch and is independent of
/// the mode we restore when playback stops. Honor older saved mappings too.
pub fn stick_preference(p: &Product, set: &Profiles) -> Option<bool> {
    stick_preference_for(p, set, &set.selected)
}
pub fn stick_preference_for(p: &Product, set: &Profiles, name: &str) -> Option<bool> {
    if p.family != "Keypad" {
        return None;
    }
    if let Some(prefs) = set.preferences.get(name) {
        for key in [
            direction_key(),
            preference_key("Customize", "Thumbstick Input Mode", "Mode"),
        ] {
            if let Some(Preference::Choice(mode)) = prefs.get(&key) {
                match mode.as_str() {
                    "4-Way" => return Some(false),
                    "8-Way" => return Some(true),
                    _ => {}
                }
            }
        }
    }
    let assigned = set.entries.get(name)?;
    let analog = set
        .preferences
        .get(name)
        .and_then(crate::game_keys::depth::Mappings::get);
    let mut modes = [false; 2];
    for b in &p.layout().buttons {
        if let Some(route @ Route::Stick(eight)) = route(p, b)
            && (assigned[0].contains_key(&b.id)
                || route.local_layers(p.model) && assigned[1].contains_key(&b.id)
                || analog.is_some_and(|m| m.0.contains_key(&b.id)))
        {
            modes[eight as usize] = true;
        }
    }
    (modes[0] != modes[1]).then_some(modes[1])
}

pub fn set_stick_preference(set: &mut Profiles, eight: bool) {
    set.preferences
        .entry(set.selected.clone())
        .or_default()
        .insert(
            direction_key(),
            Preference::Choice(if eight { "8-Way" } else { "4-Way" }.into()),
        );
}

/// Digital playback replaces the complete stick. The local fallback is
/// keyboard navigation. Synapse can fill missing directions with axes on
/// these layouts, so the importer offers that conversion explicitly.
pub fn stick_defaults(
    p: &Product,
    b: &Input,
    eight: bool,
) -> Option<(u8, Option<crate::game_keys::pad::Direction>)> {
    use crate::game_keys::pad::{Direction::*, Port};
    if route(p, b) != Some(Route::Stick(eight)) {
        return None;
    }
    let key = super::stick::navigation(&b.id)?;
    let axis = if (eight || p.model == super::joystick::PID) && Port::Joystick.available(p, b) {
        match b.id.as_str() {
            "KEY_UP_ARROW" | "KEY_UP_DPAD" => Some(Up),
            "KEY_DOWN_ARROW" | "KEY_DOWN_DPAD" => Some(Down),
            "KEY_LEFT_ARROW" | "KEY_LEFT_DPAD" => Some(Left),
            "KEY_RIGHT_ARROW" | "KEY_RIGHT_DPAD" => Some(Right),
            "KEY_UP_LEFT_ARROW" => Some(Nw),
            "KEY_UP_RIGHT_ARROW" => Some(Ne),
            "KEY_DOWN_LEFT_ARROW" => Some(Sw),
            "KEY_DOWN_RIGHT_ARROW" => Some(Se),
            _ => None,
        }
    } else {
        None
    };
    Some((key, axis))
}

fn dial_key() -> String {
    preference_key("Customize", "Command dial", "Preset")
}

pub fn preset(p: &Product, set: &Profiles) -> Option<u8> {
    let Preference::Choice(label) = set.preferences.get(&set.selected)?.get(&dial_key())? else {
        return None;
    };
    knob::model(p.model)?
        .modes
        .iter()
        .position(|&s| s == label)
        .map(|v| v as u8)
}

pub fn set_preset(set: &mut Profiles, label: Option<&str>) {
    let prefs = set.preferences.entry(set.selected.clone()).or_default();
    if let Some(s) = label {
        prefs.insert(dial_key(), Preference::Choice(s.into()));
    } else {
        prefs.remove(&dial_key());
    }
}

/// Function-row swap is device-wide on these boards. A slot can hold
/// both key banks, but a profile edit only owns its visible F-key bank.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct FunctionBank {
    control: crate::catalog::Control,
    function: bool,
}
impl FunctionBank {
    pub(super) fn read(
        l: &mut crate::link::Link,
        source: &super::Source,
    ) -> anyhow::Result<Option<Self>> {
        use crate::catalog::{Control, Value};
        let p = &super::PRODUCTS[&l.pid];
        let Some(&control) = p
            .controls
            .iter()
            .find(|c| matches!(c, Control::FunctionRow { selector: None, .. }))
        else {
            return Ok(None);
        };
        if !source
            .layers
            .iter()
            .flat_map(|layer| layer.keys())
            .any(|id| {
                p.layout()
                    .buttons
                    .iter()
                    .any(|b| b.id == *id && crate::product::function_row::alternate(p, b))
            })
        {
            return Ok(None);
        }
        let Value::Toggle(function) = control.read(l)? else {
            anyhow::bail!("Could not read Function Key Primary")
        };
        if let Some(Value::Toggle(expected)) = source.settings.get(control.label()) {
            anyhow::ensure!(
                *expected == function,
                "Match Function Key Primary on the keyboard before saving these keys."
            );
        }
        Ok(Some(Self { control, function }))
    }
    pub(super) fn check(self, l: &mut crate::link::Link) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.control.read(l)? == crate::catalog::Value::Toggle(self.function),
            "Function Key Primary changed. Review the keyboard again."
        );
        Ok(())
    }
    pub(super) fn hidden(self, p: &Product, b: &Input, shift: bool) -> bool {
        self.function == shift && crate::product::function_row::alternate(p, b)
    }
}
pub(super) fn partition(
    p: &Product,
    layers: &Layers,
    bank: Option<FunctionBank>,
) -> (Layers, Vec<String>) {
    let mut stored = layers.clone();
    let mut skipped = Vec::new();
    for (layer, entries) in stored.iter_mut().enumerate() {
        entries.retain(|key, a| {
            let Some(b) = p.layout().buttons.iter().find(|b| b.id == *key) else {
                return true;
            };
            let reason = if bank.is_some_and(|v| v.hidden(p, b, layer == 1)) {
                "Reserved by Function Key Primary"
            } else if let Some(route) = route(p, b) {
                route.description()
            } else {
                return true;
            };
            let layer = if layer == 1 { "HyperShift" } else { "Standard" };
            skipped.push(format!(
                "{layer} · {} → {} · {}",
                b.label,
                a.label(),
                reason
            ));
            false
        });
    }
    (stored, skipped)
}
