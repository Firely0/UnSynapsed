//! Linked games can switch an existing bank without importing its contents.
//! Keep discovery scoped to this dialog. Only the selected key survives it.
use super::*;
use crate::catalog::{onboard, units::Unit};

/// Count a saved association only while the local copy still represents
/// the bank that was chosen. A new UUID on the same number and label must
/// not inherit it. Direct links deliberately have no local owner.
pub(super) fn bank_name<'a>(game: &Game, library: &'a Library, model: u16) -> Option<&'a str> {
    if game.direct_slots.contains(&model) {
        return None;
    }
    let key = game.devices.get(&model)?;
    if !(1..=onboard::MODELS.get(&model)?.slots).contains(&key.id) {
        return None;
    }
    let group = if model == WIRED {
        profiles::Group::Dedicated(Target::Mouse)
    } else {
        profiles::Group::Catalog(model)
    };
    let (name, saved) = switching::saved_slot(library, group, key.id)?;
    if model == WIRED {
        if !library
            .profiles
            .iter()
            .any(|p| p.target == Target::Mouse && p.name == name)
        {
            return None;
        }
    } else if !library.products.get(&model)?.entries.contains_key(name) {
        return None;
    }
    // Catalog Bluetooth choices use the fixed slot number. A USB link
    // carrying a UUID can never match that placeholder. The dedicated
    // mouse retains its USB key on both transports.
    let bluetooth = || {
        model != WIRED
            && key == &Slot::named(key.id, &format!("Profile {}", key.id))
            && PRODUCTS
                .values()
                .any(|p| p.model == model && onboard::bluetooth(p.pid))
    };
    (key == &saved || bluetooth()).then_some(name)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Reader {
    model: u16,
    pid: u16,
    unit: Unit,
}
impl Reader {
    pub(super) fn accepts(self, key: &Slot) -> bool {
        let (capacity, controller) = if self.model == WIRED {
            (5, false)
        } else if let Some(spec) = onboard::spec(self.pid) {
            (spec.slots, spec.controller())
        } else {
            return false;
        };
        // Fixed controller presets can have only a number and name. A
        // replaceable bank on other devices needs a real profile identifier.
        (1..=capacity).contains(&key.id)
            && (key.identifies_bank() || (controller && key.identity.is_none()))
    }

    fn choice(self, slot: &Slot) -> Selection {
        Selection {
            model: self.model,
            pid: self.pid,
            name: String::new(),
            slot: slot.clone(),
            from: None,
            origin: Origin::Manual,
        }
    }
}

// Exclude duplicate connections rather than guessing which identical device
// to switch. Availability and the selected key are checked again at dispatch.
impl App {
    pub(super) fn slot_readers(&self) -> BTreeMap<u16, Reader> {
        let mut readers = BTreeMap::new();
        if self.hardware.inventory_failed() {
            return readers;
        }
        let mut ambiguous = BTreeSet::new();
        for &pid in &self.hardware.connected {
            let Some(p) = PRODUCTS.get(&pid) else {
                continue;
            };
            let model = if p.dedicated() {
                if !self.online || self.pid != pid {
                    continue;
                }
                WIRED
            } else if !p.bluetooth && onboard::spec(pid).is_some_and(|s| s.slots > 1) {
                p.model
            } else {
                continue;
            };
            let Some(unit) = self.hardware.arrival(pid).filter(|u| !u.bluetooth) else {
                continue;
            };
            if readers.insert(model, Reader { model, pid, unit }).is_some() {
                ambiguous.insert(model);
            }
        }
        readers.retain(|model, _| !ambiguous.contains(model));
        readers
    }

    pub(super) fn request_slots(&mut self, reader: Reader) {
        if !self.desk.games_open
            || self.pending.is_some()
            || self.slot_readers().get(&reader.model) != Some(&reader)
        {
            return;
        }
        self.send(Job::ReadSlots(reader.pid));
        if self.pending.is_some() {
            self.games.draft.slots.begin(reader);
        }
    }

    pub(in crate::ui) fn linked_slots_read(&mut self, pid: u16, result: Result<Vec<Slot>, String>) {
        self.msg = match &result {
            Ok(_) => "Done".into(),
            Err(reason) => reason.clone(),
        };
        if !self.desk.games_open {
            return;
        }
        let Some(reader) = self.slot_readers().into_values().find(|r| r.pid == pid) else {
            self.games.draft.slots.disconnected(pid);
            return;
        };
        self.games.draft.slots.finish(reader, result);
    }

    pub(super) fn game_choices(&self) -> Vec<Selection> {
        let mut choices = self.stored_choices();
        // A paired Naga can confirm numbers only. Keep the existing USB
        // keys in its local links, never extend direct switching to BLE.
        if !self.online && self.hardware.connected.contains(&switching::NAGA_BLE) {
            for (&id, name) in &self.library.onboard {
                if let Some(slot) = self.library.mouse_slot(id) {
                    choices.push(Selection {
                        model: WIRED,
                        pid: switching::NAGA_BLE,
                        name: name.clone(),
                        slot,
                        from: None,
                        origin: Origin::Manual,
                    });
                }
            }
        }
        choices
    }

    pub(in crate::ui) fn direct_game_slot(&self, s: &Selection) -> bool {
        matches!(s.origin, Origin::Game(_)) && s.name.is_empty() && self.queued_game_slot_current(s)
    }

    pub(super) fn game_slot(
        &self,
        rule: &Game,
        model: u16,
        choices: &[Selection],
        readers: &BTreeMap<u16, Reader>,
    ) -> Option<Selection> {
        let key = rule.devices.get(&model)?;
        // Old settings may combine a named slot and local input on the same device.
        // Keep both references editable, but never switch the slot under the input.
        if rule.uses_local_device(model) {
            return None;
        }
        let selection = if rule.direct_slots.contains(&model) {
            let mut s = readers.get(&model).filter(|r| r.accepts(key))?.choice(key);
            if model == WIRED {
                s.from = self.current_mouse_slot();
            }
            s
        } else {
            let name = bank_name(rule, &self.library, model)?;
            choices
                .iter()
                .find(|s| s.model == model && s.name == name && s.slot == *key)?
                .clone()
        };
        // A known replacement in the active bank also invalidates a direct
        // choice. The worker still verifies the complete directory on use.
        let active = if model == WIRED {
            self.current_mouse_slot()
        } else {
            self.switching.identities.get(&selection.pid).cloned()
        };
        if let Some(actual) = active
            && actual.id == key.id
            && !key.matches(&actual)
        {
            return None;
        }
        Some(selection)
    }

    // A long-running operation can delay a queued switch while the game
    // stays open. Recheck both the game rule and the saved identity.
    pub(in crate::ui) fn queued_game_slot_current(&self, s: &Selection) -> bool {
        let Origin::Game(id) = &s.origin else {
            return true;
        };
        if self.games.overridden_slot(s.model, id) {
            return false;
        }
        self.game_links()
            .get(id)
            .filter(|g| !g.removed && g.direct_slots.contains(&s.model) == s.name.is_empty())
            .and_then(|game| {
                self.game_slot(game, s.model, &self.game_choices(), &self.slot_readers())
            })
            .is_some_and(|current| {
                current.pid == s.pid && current.name == s.name && current.slot == s.slot
            })
    }

    pub(super) fn next_game_slots(&mut self) -> Vec<Selection> {
        let games = self.game_links();
        if self.games.held.is_empty()
            && !self
                .games
                .active
                .iter()
                .any(|key| games.get(key).is_some_and(|game| !game.devices.is_empty()))
        {
            return self.games.transitions(BTreeMap::new(), &[]);
        }
        let mut choices = self.game_choices();
        let readers = self.slot_readers();
        let mut wanted = BTreeMap::new();
        for game in &self.games.active {
            let Some(rule) = games.get(game).filter(|g| !g.removed) else {
                continue;
            };
            for &model in rule.devices.keys() {
                if let Some(item) = self.game_slot(rule, model, &choices, &readers) {
                    wanted.insert(model, (game.clone(), item));
                }
            }
        }
        // The previous bank might not belong to any local profile or game.
        // Restore it only on the same arrival. The worker checks both keys.
        for (&model, held) in &self.games.held {
            if let Some(reader) = readers.get(&model).filter(|r| r.pid == held.pid)
                && !choices.iter().any(|s| {
                    s.model == model && s.pid == held.pid && s.device_slot().matches(&held.original)
                })
            {
                choices.push(reader.choice(&held.original));
            }
        }
        self.games.transitions(wanted, &choices)
    }
}

#[derive(Default)]
pub(super) struct Directory {
    pending: Option<Reader>,
    results: BTreeMap<u16, (Reader, Result<Vec<Slot>, String>)>,
}

impl Directory {
    fn begin(&mut self, reader: Reader) {
        self.results.remove(&reader.model);
        self.pending = Some(reader);
    }
    fn finish(&mut self, reader: Reader, result: Result<Vec<Slot>, String>) {
        if self.pending.take() == Some(reader) {
            self.results.insert(reader.model, (reader, result));
        }
    }
    pub(super) fn disconnected(&mut self, pid: u16) {
        self.pending = self.pending.filter(|r| r.pid != pid);
        self.results.retain(|_, (r, _)| r.pid != pid);
    }

    #[cfg(test)]
    pub(super) fn show(
        &self,
        ui: &mut Ui,
        rule: &mut Game,
        choices: &[Selection],
        readers: &BTreeMap<u16, Reader>,
        busy: bool,
    ) -> Option<Reader> {
        let models = readers
            .keys()
            .copied()
            .chain(choices.iter().map(|s| s.model))
            .chain(rule.devices.keys().copied())
            .collect::<BTreeSet<_>>();
        if models.is_empty() {
            caption(
                ui,
                tr("Connect a supported device with multiple onboard profiles to see its slots."),
            );
            return None;
        }
        caption(
            ui,
            tr(
                "Optional. Select an existing slot and restore the previous one afterward unless you switch manually.",
            ),
        );
        let mut read = None;
        for model in models {
            if let Some(reader) = self.show_model(ui, rule, choices, readers, busy, model) {
                read = Some(reader);
            }
        }
        read
    }

    pub(super) fn show_model(
        &self,
        ui: &mut Ui,
        rule: &mut Game,
        choices: &[Selection],
        readers: &BTreeMap<u16, Reader>,
        busy: bool,
        model: u16,
    ) -> Option<Reader> {
        let mut read = None;

        let reader = readers.get(&model).copied();
        let result = self
            .results
            .get(&model)
            .filter(|(r, _)| Some(*r) == reader)
            .map(|(_, result)| result);
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("Onboard profiles"));
            if let Some(r) = reader {
                let title = if self.pending == Some(r) {
                    tr("Reading…")
                } else {
                    tr("Read onboard slots")
                };
                if ui.add_enabled(!busy, Button::new(title)).clicked() {
                    read = Some(r);
                }
            }
        });
        if let Some(Err(reason)) = result {
            ui.colored_label(Color32::LIGHT_RED, notice(reason));
        }
        let listed = result.and_then(|r| r.as_ref().ok());
        let local: Vec<_> = choices.iter().filter(|s| s.model == model).collect();
        let entries = options(rule, model, &local, reader, listed.map(Vec::as_slice));
        if listed.is_some_and(|items| items.len() > entries.len()) {
            caption(ui, tr("Slots without a stable profile ID can’t be linked."));
        }
        if entries.is_empty() && !rule.devices.contains_key(&model) {
            return read;
        }
        let mut pick = rule
            .devices
            .get(&model)
            .map(|s| (s.clone(), rule.direct_slots.contains(&model)));
        let selected = pick.as_ref().map_or_else(
            || tr("None").into(),
            |(key, direct)| {
                entries
                    .iter()
                    .find(|s| s.name.is_empty() == *direct && key == &s.slot)
                    .map_or_else(|| trf!("Slot {0} · Unavailable", key.id), label)
            },
        );
        ComboBox::from_id_salt(("game-profile", model))
            .width(ui.available_width().max(1.))
            .truncate()
            .selected_text(selected)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut pick, None, tr("None"));
                for c in &entries {
                    if rule.uses_local_device(model) {
                        continue;
                    }
                    ui.selectable_value(
                        &mut pick,
                        Some((c.slot.clone(), c.name.is_empty())),
                        label(c),
                    );
                }
            });
        update(rule, model, pick);
        read
    }
}

fn label(s: &Selection) -> String {
    let name = if s.name.is_empty() {
        &s.slot.label
    } else {
        &s.name
    };
    trf!("{0} · Slot {1}", name, s.slot.id)
}

fn update(rule: &mut Game, model: u16, pick: Option<(Slot, bool)>) {
    rule.direct_slots.remove(&model);
    if let Some((slot, direct)) = pick {
        rule.devices.insert(model, slot);
        if direct {
            rule.direct_slots.insert(model);
        }
    } else {
        rule.devices.remove(&model);
    }
}

fn options(
    rule: &Game,
    model: u16,
    local: &[&Selection],
    reader: Option<Reader>,
    listed: Option<&[Slot]>,
) -> Vec<Selection> {
    let direct = rule
        .devices
        .get(&model)
        .filter(|_| rule.direct_slots.contains(&model));
    if let (Some(reader), Some(list)) = (reader, listed) {
        return list
            .iter()
            .filter_map(|key| {
                // A local name alone never proves that a slot still belongs
                // to that profile. Keep a saved direct link independent.
                if direct != Some(key)
                    && let Some(saved) =
                        local.iter().find(|s| s.pid == reader.pid && s.slot == *key)
                {
                    Some((*saved).clone())
                } else {
                    reader.accepts(key).then(|| reader.choice(key))
                }
            })
            .collect();
    }
    let mut entries: Vec<_> = local.iter().copied().cloned().collect();
    if let (Some(reader), Some(key)) = (reader, direct)
        && reader.accepts(key)
    {
        entries.retain(|entry| entry.slot.id != key.id);
        entries.push(reader.choice(key));
        entries.sort_by_key(|s| s.slot.id);
    }
    entries
}

#[cfg(test)]
mod tests;
