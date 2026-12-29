//! Only a deliberate Save can authorize a physical source. Keep this record
//! in desktop preferences, separate from profiles and imported macro data.
use super::*;
use crate::product::{Profiles, keymaps};
use ring::digest::{SHA256, digest};

type Approvals = BTreeMap<String, BTreeMap<String, [u8; 32]>>;

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Automatic {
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
    fn active(map: &Approvals, set: &Profiles) -> bool {
        map.contains_key(&set.selected)
            || keymaps::member(set, &set.selected).is_some_and(|current| {
                map.keys()
                    .any(|n| keymaps::member(set, n).is_some_and(|m| m.bank == current.bank))
            })
    }
    pub fn has_shift(&self, set: &Profiles) -> bool {
        Self::active(&self.shifted, set)
    }
    pub fn requested_with(&self, set: &Profiles, linked: bool) -> bool {
        Self::active(&self.buttons, set) || (linked && self.has_shift(set))
    }
    pub fn awaits_modifier(&self, p: &Product, lib: &Library, eight: bool) -> bool {
        !self.linked()
            && keymaps::supported(p.model)
            && lib.products.get(&p.model).is_some_and(|set| {
                let active = |shift| {
                    rules_for_layer(p, set, &set.selected, &lib.macros, eight, Some(self), shift).0
                };
                self.shifted.contains_key(&set.selected)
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
