//! V1 is a positive list. In particular a local editor row can contain
//! an arbitrary command, imported JSON, a program path or typed text.
//! Omit the entire sequence, then drop callers and orphaned assignments.
mod fields;
use super::*;
use crate::{
    bindings::{combined, keymaps::Action},
    catalog,
    model::NAGA_V2,
    product::{Preference, boss, keymaps, preference_key},
};
use unsynapsed_engine::studio::Output;

pub(super) fn name(text: &str, limit: usize) -> bool {
    text.len() <= limit && !text.trim().is_empty() && !text.chars().any(char::is_control)
}

pub(super) fn macro_allowed(seq: &Sequence) -> bool {
    portable_steps(seq) && seq.validate_structure().is_ok()
}

pub(super) fn portable_steps(seq: &Sequence) -> bool {
    name(&seq.name, 99)
        && seq.steps.iter().all(|step| match step {
            Step::Media(_)
            | Step::Audio(_)
            | Step::Down(_)
            | Step::Up(_)
            | Step::Buttons(_)
            | Step::Wheel(_)
            | Step::HorizontalWheel(_)
            | Step::DoubleClick(_)
            | Step::Delay(_)
            | Step::RandomDelay(..)
            | Step::Cursor(..)
            | Step::MouseDelta(..)
            | Step::Foreground(..)
            | Step::Offset(..)
            | Step::Path(_)
            | Step::Part(_)
            | Step::LoopStart(_)
            | Step::LoopEnd
            | Step::UnassignedMouse(_)
            | Step::MouseEdge(..) => true,
            Step::Macro(target) => name(target, 99),
            Step::Text(_)
            | Step::Switch(_)
            | Step::Launch { .. }
            | Step::RunCommand(_)
            | Step::LegacyMacro(_) => false,
        })
}

// A dedicated mouse and its BLE catalog page can share a model ID while
// owning separate local profiles. Use the sole non-dedicated route in that
// case. Never guess between multiple alternate connections.
pub(super) fn product(model: u16) -> Option<&'static catalog::Product> {
    catalog::Product::catalog_editor(model)
}

pub(super) fn supported(model: u16, item: &Item) -> bool {
    match item {
        Item::Device(p) => target(model) == Some(p.target),
        Item::Controls(_) => product(model).is_some(),
    }
}

pub(super) fn unsupported_output(t: &Timeline) -> Option<u16> {
    t.layers
        .iter()
        .filter_map(|l| l.target)
        .chain(t.positions.keys().copied())
        .chain(t.extents.keys().copied())
        .chain(t.orientations.keys().copied())
        .find_map(|output| match output {
            Output::Product(id) if PRODUCTS.get(&id).is_none_or(|p| p.model != id) => Some(id),
            _ => None,
        })
}

pub(super) fn scene(title: &str, light: &Light) -> bool {
    name(title, 512) && light.valid_scene()
}

fn preference(model: u16, key: &str, value: &Preference) -> bool {
    match value {
        Preference::Choice(_)
        | Preference::Number(_)
        | Preference::Color(_)
        | Preference::Toggle(_) => fields::allowed(model, key, value),
        Preference::Wheel(w) => {
            model == NAGA_V2
                && key == crate::wheel::key()
                && w.apps.is_empty()
                && !w.high_resolution_preference
        }
        Preference::Actuation(_) => {
            key == preference_key("Actuation", "Switches", "Per-key settings")
        }
        Preference::KeyPairs(_) => {
            crate::game_keys::software_keyboard(&PRODUCTS[&model])
                && ["Customize", "Actuation"]
                    .iter()
                    .any(|s| key == crate::game_keys::field(s))
        }
        Preference::Strokes(_) => {
            key == preference_key("Customize", crate::game_keys::depth::TITLE, "Mappings")
        }
        Preference::LocalSwitches(_) => {
            key == preference_key("Actuation", "Rapid Trigger", "Local switches")
        }
        Preference::LocalInterrupt(_) => key == crate::game_keys::interrupt::FIELD,
        Preference::SystemLighting(_) => key == catalog::system::banks::key(),
        Preference::Cooling(_) => key == catalog::system::cooling::profile::key(),
        Preference::Fans(_) => key == catalog::vent::key(model),
        Preference::Surfaces(_) => key == catalog::calibration::surfaces::KEY,
        Preference::Wiring(_) => key == catalog::strips::KEY,
        Preference::BoardLayout(layout) => key == catalog::board_ports::KEY && layout.valid(model),
        Preference::CameraViews(_) => key == preference_key("Camera", "Pan & Tilt", "View presets"),
        Preference::Parametric(_) => key == "Seiren parametric EQ banks",
        Preference::Combined(action) => {
            combined::supported(model)
                && action.valid()
                && PRODUCTS[&model].layout().buttons.iter().any(|b| {
                    [false, true]
                        .into_iter()
                        .any(|shift| key == combined::Combined::key(&b.id, shift))
                })
        }
        Preference::Keymap(member) => {
            key == keymaps::FIELD
                && keymaps::supported(model)
                && (1..=8).contains(&member.id)
                && name(&member.bank, 512)
        }
        Preference::BossKey(b) => {
            model == boss::MODEL
                && boss::BUTTONS.iter().any(|id| key == boss::marker(id))
                && b.kind == crate::bindings::ActionKind::Shortcut
                && b.encode().is_ok()
        }
        // Desktop endpoints, executable paths, launch approvals and user
        // artwork stay with their originating machine.
        Preference::Turn(_)
        | Preference::AudioMixer(_)
        | Preference::SpeakerPair(_)
        | Preference::StandReview(_)
        | Preference::Emote(_)
        | Preference::Switchblade(_) => false,
    }
}

/// Keep the normal profile exporter's mapping rules on both layers. Never
/// infer the content of an onboard macro from a matching library label.
pub(super) fn assignments(
    item: &mut Item,
    model: u16,
    linked: &BTreeSet<String>,
    omitted: &mut Omissions,
) {
    match item {
        Item::Device(p) => {
            let before = p.maps.len();
            p.maps.retain(|key, b| {
                !b.kind.is_macro()
                    || (b.value == 0 && p.macro_names.get(key).is_some_and(|n| linked.contains(n)))
            });
            p.macro_names
                .retain(|key, _| p.maps.get(key).is_some_and(|b| b.kind.is_macro()));
            omitted.assignments += before - p.maps.len();
        }
        Item::Controls(c) => {
            let Some(product) = product(model) else {
                return;
            };
            for (i, layer) in c.buttons.iter_mut().enumerate() {
                let before = layer.len();
                layer.retain(|key, b| {
                    b.name.as_ref().is_none_or(|n| linked.contains(n))
                        && (i == 0 || !catalog::switchblade::supported(model))
                        && check_assignment(product, &c.name, i == 1, key, b).is_ok()
                });
                omitted.assignments += before - layer.len();
            }
        }
    }
}

fn check_assignment(
    p: &catalog::Product,
    profile: &str,
    shift: bool,
    key: &str,
    a: &crate::product::Assignment,
) -> Result<()> {
    ensure!(
        supported_layer(p, key, shift, a),
        "Unsupported assignment layer"
    );
    Controls::check_banked_assignment(p, profile, shift, key, a)
}

fn supported_layer(
    p: &catalog::Product,
    key: &str,
    shift: bool,
    a: &crate::product::Assignment,
) -> bool {
    // A locked Gamepad layer isn't a storage bank. Other families may
    // keep inert mappings there (e.g. keyboard firmware/function rows).
    if p.family != "Gamepad" {
        return true;
    }
    p.layout()
        .buttons
        .iter()
        .find(|b| b.id == key)
        .is_some_and(|input| {
            input.layer_editable(p, shift)
                && (!a.binding.kind.is_macro() || input.accepts_macro(p, shift))
        })
}

pub(super) fn check(item: &Item, model: u16) -> Result<()> {
    item.check_on(model, product(model), check_assignment)
}

fn keymap(c: &Controls) -> Option<&keymaps::Member> {
    match c.preferences.get(keymaps::FIELD)? {
        Preference::Keymap(member) => Some(member),
        _ => None,
    }
}

pub(super) fn unknown_route(item: &Item) -> Option<u16> {
    let Item::Controls(c) = item else { return None };
    c.settings
        .keys()
        .chain(c.stages.keys())
        .copied()
        .find(|id| !PRODUCTS.contains_key(id))
}

type Orders = BTreeMap<(u16, String), Vec<u8>>;

/// Snapshot the numeric order before dropping profiles. A missing
/// intermediate map can otherwise make Next point somewhere new.
pub(super) fn map_order(profiles: &[(u16, Item)]) -> Orders {
    let mut banks = Orders::new();
    for (id, item) in profiles {
        let Item::Controls(c) = item else { continue };
        let Some(member) = keymap(c) else { continue };
        if keymaps::supported(*id) && (1..=8).contains(&member.id) && name(&member.bank, 512) {
            let ids = banks.entry((*id, member.bank.clone())).or_default();
            if let Err(at) = ids.binary_search(&member.id) {
                ids.insert(at, member.id);
            }
        }
    }
    banks
}

/// A skipped profile cannot make a retained keypad profile ambiguous.
pub(super) fn resolve_keymaps(
    profiles: &mut [(u16, Item)],
    original: &Orders,
    report: &mut Report,
) {
    let conflicts = duplicate_keys(profiles.iter().filter_map(|(id, item)| {
        let Item::Controls(c) = item else { return None };
        let member = keymap(c)?;
        Some((*id, member.bank.clone(), member.id))
    }));
    for (id, item) in profiles.iter_mut() {
        let Item::Controls(c) = item else { continue };
        let Some(member) = keymap(c) else { continue };
        if conflicts.contains(&(*id, member.bank.clone(), member.id)) {
            report.conflicting_keymaps.insert(member.id);
            report.omitted.settings += 1;
            c.preferences.remove(keymaps::FIELD);
        }
    }
    let banks = map_order(profiles);
    for (id, item) in profiles {
        let Item::Controls(c) = item else { continue };
        if !keymaps::supported(*id) {
            continue;
        }
        // Resolve only within this backup and this model's surviving bank.
        let group = keymap(c).and_then(|m| {
            let key = (*id, m.bank.clone());
            Some((m.id, original.get(&key)?, banks.get(&key)?))
        });
        let before = c.buttons[0].len();
        c.buttons[0].retain(|_, a| {
            Action::from_binding(&a.binding).is_none_or(|action| {
                group.is_some_and(|(active, prior, ids)| {
                    ids.len() >= 2
                        && action
                            .target(active, ids)
                            .is_ok_and(|target| action.target(active, prior).ok() == Some(target))
                })
            })
        });
        report.omitted.assignments += before - c.buttons[0].len();
    }
}

// Drop settings only for unavailable connections. A different, known
// model's settings still fail the profile check.
pub(super) fn retain_known_routes(item: &mut Item, skipped: &mut Report) {
    let Item::Controls(c) = item else { return };
    let mut known = |pid: u16, count: usize| {
        if PRODUCTS.contains_key(&pid) {
            return true;
        }
        skipped.unknown_routes.insert(pid);
        skipped.omitted.settings += count.max(1);
        false
    };
    c.settings.retain(|&pid, fields| known(pid, fields.len()));
    c.stages.retain(|&pid, _| known(pid, 1));
}

pub(super) fn settings(item: &mut Item, model: u16, omitted: &mut Omissions) {
    match item {
        Item::Device(p) => {
            if !p.games.is_empty() {
                p.games.clear();
                // An empty game filter would expand a scoped polling rule.
                p.smart = false;
                omitted.settings += 1;
            }
        }
        Item::Controls(c) => {
            let before = c.preferences.len();
            fields::protect_lighting(model, &mut c.preferences);
            c.preferences.retain(|key, value| {
                if let Preference::Wheel(w) = value
                    && (!w.apps.is_empty() || w.high_resolution_preference)
                {
                    w.apps.clear();
                    w.high_resolution_preference = false;
                    omitted.settings += 1;
                }
                preference(model, key, value)
            });
            omitted.settings += before - c.preferences.len();
        }
    }
}

/// Host-dependent device controls can be unsupported here without being
/// private data. Count only recognized, typed options as skippable in a
/// preview. The normal profile validator rejects all remaining bad values.
pub(super) fn device_settings(
    item: &mut Item,
    omitted: &mut Omissions,
    skip: impl Fn(u16, &str, Value) -> bool,
) {
    if let Item::Controls(c) = item {
        for (&pid, settings) in &mut c.settings {
            let before = settings.len();
            settings.retain(|key, value| !skip(pid, key, *value));
            omitted.settings += before - settings.len();
        }
    }
}
