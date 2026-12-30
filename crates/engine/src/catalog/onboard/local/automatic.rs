//! Only a deliberate Save can authorize a physical source. Keep this record
//! in desktop preferences, separate from profiles and imported macro data.
use super::*;
use crate::product::{Profiles, keymaps};
use ring::digest::{SHA256, digest};

type Approvals = BTreeMap<String, BTreeMap<String, [u8; 32]>>;

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Automatic {
    // The selected editor tab can be a preview. Remember only a deliberate
    // activation or a saved assignment here, outside portable profiles.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    selection: Option<String>,
    // Profile -> physical input ID -> compiled output, including nested macros.
    buttons: Approvals,
    // Saving one layer must not authorize a different or imported command
    // on the same physical input. Keep existing Standard stamps valid.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    shifted: Approvals,
    pub paused: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mouse_shift: Option<mouse_shift::Link>,
    // Rebuilt from the user's current App Shortcuts. Never take a modifier
    // from an imported profile or store a second copy in approvals.
    #[serde(skip)]
    pub(super) shortcuts: BTreeSet<Chord>,
    #[serde(skip)]
    pub(super) mouse_hold: Option<mouse_shift::Hold>,
}

fn stamp(p: &Product, id: &str, shift: bool, program: &Program) -> Result<[u8; 32]> {
    let bytes = serde_json::to_vec(&(
        if shift {
            "local-input-shift-v1"
        } else {
            "local-input-v1"
        },
        std::env::consts::OS,
        p.pid,
        p.model,
        id,
        program,
    ))?;
    Ok(digest(&SHA256, &bytes).as_ref().try_into()?)
}

impl Automatic {
    pub fn selection(&self) -> Option<&str> {
        self.selection.as_deref()
    }
    /// Reserve even paused or unavailable sources when restoring a backup.
    pub fn references(&self, name: &str) -> bool {
        self.selection() == Some(name)
            || self.buttons.contains_key(name)
            || self.shifted.contains_key(name)
    }
    /// An activation never grants permissions or clears an explicit pause.
    pub fn select(&mut self, name: &str) {
        self.selection = Some(name.to_owned());
    }
    pub fn target<'a>(&'a self, set: &'a Profiles) -> &'a str {
        // Older desktop preferences did not distinguish the two choices.
        // The UI preserves their original selection before changing editors.
        self.selection().unwrap_or(&set.selected)
    }
    pub fn stick_mode(&self, p: &Product, set: &Profiles) -> bool {
        inputs::stick_preference_for(p, set, self.target(set)).unwrap_or(false)
    }
    /// A startup choice must still have at least one independently
    /// approved action. This is a pure check and does not open an input.
    pub fn can_resume(&self, p: &Product, lib: &Library) -> bool {
        !self.paused
            && lib.products.get(&p.model).is_some_and(|set| {
                self.requested(set)
                    && !selected_rules(p, lib, self.stick_mode(p, set), Some(self))
                        .0
                        .is_empty()
            })
    }
    pub(super) fn same_approval(&self, other: &Self) -> bool {
        self.selection == other.selection
            && self.buttons == other.buttons
            && self.shifted == other.shifted
            && self.mouse_shift == other.mouse_shift
            && !other.paused
    }
    pub fn empty(&self) -> bool {
        self.buttons.is_empty() && self.shifted.is_empty()
    }
    fn layer(&self, shift: bool) -> &Approvals {
        if shift { &self.shifted } else { &self.buttons }
    }
    fn layer_mut(&mut self, shift: bool) -> &mut Approvals {
        if shift {
            &mut self.shifted
        } else {
            &mut self.buttons
        }
    }
    pub fn follow(&mut self, old: &str, new: Option<&str>) {
        if self.selection() == Some(old) {
            // None is a legacy choice that follows the editor. Remember a
            // deletion explicitly, even if a new map later reuses this name
            // in a bank with independently approved controls.
            self.select(new.unwrap_or_default());
        }
        for map in [&mut self.buttons, &mut self.shifted] {
            let previous = map.remove(old);
            if let Some(name) = new {
                map.remove(name);
                if let Some(saved) = previous {
                    map.insert(name.into(), saved);
                }
            }
        }
    }
    pub fn forget(&mut self, name: &str, ids: &[&str]) {
        for shift in [false, true] {
            self.forget_layer(name, ids, shift);
        }
    }
    pub fn forget_layer(&mut self, name: &str, ids: &[&str], shift: bool) {
        let map = self.layer_mut(shift);
        if let Some(saved) = map.get_mut(name) {
            for &id in ids {
                saved.remove(id);
            }
            if saved.is_empty() {
                map.remove(name);
            }
        }
    }
    // A dormant secondary layer alone must not start the input listener.
    pub fn with_links(&self, shortcuts: BTreeSet<Chord>, mouse: Option<mouse_shift::Hold>) -> Self {
        Self {
            shortcuts,
            mouse_hold: mouse.filter(|h| self.mouse_shift.is_some_and(|link| h.matches(link))),
            ..self.clone()
        }
    }
    pub(super) fn linked(&self) -> bool {
        !self.shortcuts.is_empty() || self.mouse_hold.is_some()
    }
    pub fn requested(&self, set: &Profiles) -> bool {
        self.requested_with(set, self.linked())
    }
    fn active(&self, map: &Approvals, set: &Profiles) -> bool {
        self.active_where(map, set, |_| true)
    }
    fn active_where(
        &self,
        map: &Approvals,
        set: &Profiles,
        matches: impl Fn(&str) -> bool,
    ) -> bool {
        let name = self.target(set);
        !name.is_empty()
            && set.entries.contains_key(name)
            && (map.contains_key(name) && matches(name)
                || keymaps::member(set, name).is_some_and(|current| {
                    map.keys().any(|n| {
                        n != name
                            && keymaps::member(set, n).is_some_and(|m| m.bank == current.bank)
                            && matches(n)
                    })
                }))
    }
    pub fn has_shift(&self, set: &Profiles) -> bool {
        self.active(&self.shifted, set)
    }
    pub fn requested_with(&self, set: &Profiles, linked: bool) -> bool {
        self.active(&self.buttons, set) || (linked && self.has_shift(set))
    }
    /// A saved modifier by itself waits for a target. Don't turn this into
    /// a playback error that blocks a cross-map link when it returns.
    pub fn awaits_target(&self, p: &Product, set: &Profiles, linked: bool) -> bool {
        if !self.active(&self.buttons, set) {
            return false;
        }
        let modifier = |name: &str, id: &str| {
            set.entries
                .get(name)
                .and_then(|layers| layers[0].get(id))
                .is_some_and(|a| a.binding.kind == crate::bindings::ActionKind::HyperShift)
        };
        if self.active_where(&self.buttons, set, |name| {
            self.buttons[name].keys().any(|id| {
                !modifier(name, id) || !self.matches(p, name, id, false, &Program::Modifier)
            })
        }) {
            return false;
        }
        !self.active_where(&self.shifted, set, |name| {
            (linked || self.buttons.contains_key(name))
                && self.shifted[name].keys().any(|id| !modifier(name, id))
        })
    }
    pub fn awaits_standard(&self, p: &Product, lib: &Library, ids: &[&str]) -> bool {
        let Some(set) = lib.products.get(&p.model) else {
            return false;
        };
        let name = self.target(set);
        if !set.entries.contains_key(name) {
            return false;
        }
        // These private keys do not depend on the thumbstick direction mode.
        let approved =
            |shift| rules_for_layer(p, set, name, &lib.macros, false, Some(self), shift).0;
        let standard = approved(false);
        approved(true).iter().any(|r| {
            matches!(r.trigger, Trigger::Special(code)
                if ids.iter().any(|id| reports::code(p.model,id) == Some(code)))
                && !standard.iter().any(|s| s.trigger == r.trigger)
                && maps::standard(p.model, r.trigger).is_none()
        })
    }
    pub fn awaits_modifier(&self, p: &Product, lib: &Library, eight: bool) -> bool {
        !self.linked()
            && inputs::layer_target(p.model)
            && lib.products.get(&p.model).is_some_and(|set| {
                let name = self.target(set);
                let active =
                    |shift| rules_for_layer(p, set, name, &lib.macros, eight, Some(self), shift).0;
                set.entries.contains_key(name)
                    && self.shifted.contains_key(name)
                    && !active(true).is_empty()
                    && !active(false).iter().any(|r| r.program == Program::Modifier)
            })
    }
    pub(super) fn contains(&self, name: &str, id: &str, shift: bool) -> bool {
        self.layer(shift)
            .get(name)
            .is_some_and(|b| b.contains_key(id))
    }
    pub(super) fn matches(
        &self,
        p: &Product,
        name: &str,
        id: &str,
        shift: bool,
        program: &Program,
    ) -> bool {
        self.layer(shift)
            .get(name)
            .and_then(|b| b.get(id))
            .is_some_and(|expected| {
                stamp(p, id, shift, program).is_ok_and(|actual| actual == *expected)
            })
    }
    /// Called after the local save has succeeded. An empty or cleared source
    /// must lose its approval even if a future import uses the same ID.
    pub fn record(&mut self, p: &Product, lib: &Library, eight: bool, ids: &[&str]) -> Result<()> {
        self.record_layer(p, lib, eight, ids, false)
    }
    pub fn record_layer(
        &mut self,
        p: &Product,
        lib: &Library,
        eight: bool,
        ids: &[&str],
        shift: bool,
    ) -> Result<()> {
        let set = lib
            .products
            .get(&p.model)
            .context("Choose a local profile first.")?;
        let name = &set.selected;
        let (raw, _) = rules_for_layer(p, set, name, &lib.macros, eight, None, shift);
        let mut approved = false;
        let map = self.layer_mut(shift);
        let saved = map.entry(name.clone()).or_default();
        for &id in ids {
            saved.remove(id);
            if let Some(input) = p
                .layout()
                .buttons
                .iter()
                .find(|b| b.id == id && b.assignment_allowed(p))
                && let Some((_, source)) = trigger(p, input, eight)
                && let Some(rule) = raw.iter().find(|r| r.trigger == source)
            {
                saved.insert(id.to_owned(), stamp(p, id, shift, &rule.program)?);
                approved = true;
            }
        }
        map.retain(|_, rows| !rows.is_empty());
        if approved {
            self.select(name);
            self.paused = false;
        }
        Ok(())
    }
}

impl Control {
    pub(super) fn automatic(mask: u32) -> Self {
        Self {
            automatic: mask,
            ..Default::default()
        }
    }

    pub(super) fn available(&self) -> u32 {
        self.inactive.get().map_or(self.automatic, |groups| {
            groups
                .iter()
                .fold(self.automatic, |mask, (skip, _)| mask & !skip)
        })
    }

    // Preflight only independent keyboard sources on Windows, before
    // claiming a filter or changing modes. Never retry a failed capture
    // with a subset. Manual tests and grouped devices stay all-or-nothing.
    #[cfg(any(windows, test))]
    pub(super) fn open_inputs<T>(
        &self,
        pid: u16,
        rules: &[Rule],
        missing_filter: impl FnOnce(u16) -> Result<Option<&'static str>>,
        open: impl FnOnce(Vec<Trigger>) -> Result<T>,
        missing_key: impl Fn(&T, u8) -> Option<&'static str>,
    ) -> Result<T> {
        if self.automatic == 0
            || PRODUCTS[&pid].family != "Keyboard"
            || !rules
                .iter()
                .all(|r| matches!(r.trigger, Trigger::Volume { .. } | Trigger::Special(_)))
        {
            return open(rules.iter().map(|r| r.trigger).collect());
        }
        let mut inactive = Vec::new();
        let mut selected = self.automatic;
        let wheels = replacement::wheel_mask(rules) & selected;
        if wheels != 0
            && let Some(reason) = missing_filter(pid).context("Keyboard wheel")?
        {
            inactive.push((wheels, reason));
            selected &= !wheels;
        }
        let summary = |groups: &[(u32, &str)]| {
            groups
                .iter()
                .map(|(mask, why)| {
                    let inputs = rules
                        .iter()
                        .enumerate()
                        .filter_map(|(i, r)| (mask & (1 << i) != 0).then_some(r.input))
                        .collect::<Vec<_>>()
                        .join(", ");
                    format!("{inputs}\n{why}")
                })
                .collect::<Vec<_>>()
                .join("\n")
        };
        ensure!(selected != 0, "{}", summary(&inactive));
        let triggers = rules
            .iter()
            .enumerate()
            .filter_map(|(i, r)| (selected & (1 << i) != 0).then_some(r.trigger))
            .collect();
        let device = match open(triggers) {
            Err(e) if !inactive.is_empty() => return Err(e.context(summary(&inactive))),
            result => result?,
        };
        for (i, r) in rules.iter().enumerate() {
            let bit = 1 << i;
            if selected & bit != 0
                && let Trigger::Special(code) = r.trigger
                && let Some(reason) = missing_key(&device, code)
            {
                if let Some((mask, _)) = inactive.iter_mut().find(|(_, text)| text == &reason) {
                    *mask |= bit;
                } else {
                    inactive.push((bit, reason));
                }
                selected &= !bit;
            }
        }
        // Removing a modifier or its last target changes the meaning of
        // other keys. Do not arm half of a layer after a failed preflight.
        if rules.iter().enumerate().any(|(i, r)| {
            self.automatic & (1 << i) != 0
                && selected & (1 << i) == 0
                && matches!(r.program, Program::Modifier | Program::Layers(_))
        }) {
            anyhow::bail!("{}", summary(&inactive));
        }
        ensure!(selected != 0, "{}", summary(&inactive));
        ensure!(
            self.inactive.set(inactive).is_ok(),
            "The selected controls changed"
        );
        Ok(device)
    }
    // An isolated source can start immediately. For keyboards exposing
    // both volume and scroll reports, learn the route from a real detent.
    pub(super) fn select_auto(&self, wheels: u32, media: Option<bool>) {
        let active = self.available();
        if active == 0 {
            return;
        }
        let wheels = wheels & active;
        if wheels != 0 {
            let Some(media) = media else {
                self.identifying.store(true, Ordering::Release);
                return;
            };
            let source = if media { &self.media } else { &self.pulses };
            source.store(wheels, Ordering::Release);
        }
        self.identifying.store(false, Ordering::Release);
        self.replace.store(active, Ordering::Release);
    }
    pub(super) fn activate_auto(&self) {
        let active = self.available();
        if active != 0
            && self.isolated.load(Ordering::Acquire)
            && self.replace.load(Ordering::Acquire) == active
            && !self.cancel.load(Ordering::Acquire)
        {
            self.armed.store(active, Ordering::Release);
        }
    }
}
