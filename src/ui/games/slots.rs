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
        let capacity = if self.model == WIRED {
            5
        } else if let Some(spec) = onboard::spec(self.pid) {
            spec.slots
        } else {
            return false;
        };
        (1..=capacity).contains(&key.id) && onboard::can_reselect(self.pid, key)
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

fn named_choices(mut choices: Vec<Selection>, naga_ble: Option<&Library>) -> Vec<Selection> {
    // The picker, ownership and queued switches share this list. Keep
    // legacy label-only links, but never trust an erased USB identifier.
    choices.retain(|s| s.slot.identity.is_none() || s.slot.identifies_bank());
    // A paired Naga can confirm numbers only. Keep the existing USB
    // keys in its local links, never extend direct switching to BLE.
    if let Some(library) = naga_ble {
        for (&id, name) in &library.onboard {
            if let Some(slot) = library.mouse_slot(id) {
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
    // A game rule identifies only a model and bank. Two routes
    // advertising the same bank make both choices ambiguous. Bluetooth
    // numbers and full USB keys can still identify separate choices.
    let mut seen = BTreeMap::new();
    let mut unique = vec![true; choices.len()];
    for (i, s) in choices.iter().enumerate() {
        let key = (s.model, &s.name, s.slot.id, &s.slot.label, s.slot.identity);
        if let Some(other) = seen.insert(key, i) {
            unique[i] = false;
            unique[other] = false;
        }
    }
    choices
        .into_iter()
        .zip(unique)
        .filter_map(|(s, unique)| unique.then_some(s))
        .collect()
}

// Exclude duplicate connections rather than guessing which identical device
// to switch. Availability and the selected key are checked again at dispatch.
impl App {
    fn slot_reader(&self, pid: u16) -> Option<Reader> {
        let p = PRODUCTS.get(&pid)?;
        let model = if p.dedicated() {
            (self.online && self.pid == pid).then_some(WIRED)?
        } else {
            (!p.bluetooth && onboard::spec(pid)?.slots > 1).then_some(p.model)?
        };
        let unit = self.hardware.arrival(pid).filter(|u| !u.bluetooth)?;
        Some(Reader { model, pid, unit })
    }

    pub(super) fn slot_readers(&self) -> BTreeMap<u16, Reader> {
        let mut readers = BTreeMap::new();
        if self.hardware.inventory_failed() {
            return readers;
        }
        let mut ambiguous = BTreeSet::new();
        for &pid in &self.hardware.connected {
            let Some(reader) = self.slot_reader(pid) else {
                continue;
            };
            if readers.insert(reader.model, reader).is_some() {
                ambiguous.insert(reader.model);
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
        let paired = !self.online && self.hardware.connected.contains(&switching::NAGA_BLE);
        named_choices(self.stored_choices(), paired.then_some(&self.library))
    }

    pub(in crate::ui) fn interrupt_game_slot(&mut self, pid: u16) {
        let Some(p) = PRODUCTS.get(&pid) else { return };
        // Manual changes can arrive while another device's switch is
        // draining the queue, or after the game has already closed.
        if self.switching.cancel_game_switch(|s| s.pid == pid)
            || self
                .games
                .requested
                .get(&p.model)
                .is_some_and(|(_, target, _)| *target == pid)
            || self
                .games
                .held
                .get(&p.model)
                .is_some_and(|held| held.pid == pid)
            || self.game_owns_profile(pid)
        {
            self.games.manual(p.model);
        }
    }

    pub(in crate::ui) fn direct_game_slot(&self, s: &Selection) -> bool {
        matches!(s.origin, Origin::Game(_)) && s.name.is_empty() && self.queued_game_slot_current(s)
    }

    fn active_game_bank(&self, model: u16, pid: u16) -> Option<Slot> {
        if model == WIRED {
            self.current_mouse_slot()
        } else {
            self.switching.identities.get(&pid).cloned()
        }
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
        // Never leave a known bank that couldn't be restored. If the UI
        // has not observed it yet, the worker checks the live directory.
        if let Some(actual) = self.active_game_bank(model, selection.pid)
            && (!onboard::can_reselect(selection.pid, &actual)
                || actual.id == key.id && !key.matches(&actual))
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

    // Discovery drops the held bank on disconnect or replacement. Another
    // connection for the model need not hide the original, confirmed route.
    fn held_reader(&self, model: u16, held: &Held) -> Option<Reader> {
        let pid = held.pid;
        if self.switching.identities.get(&pid) != Some(&held.selected)
            || self
                .hardware
                .connected
                .iter()
                .filter(|&&p| p == pid)
                .count()
                != 1
        {
            return None;
        }
        self.slot_reader(pid).filter(|reader| reader.model == model)
    }

    // A second USB route can temporarily hide a game choice. Keep only
    // the exact request already confirmed on its original arrival. This
    // preserves the return without authorizing a new switch on either route.
    pub(super) fn held_game_slot(&self, game: &str, rule: &Game, model: u16) -> Option<Selection> {
        let (owner, pid, slot) = self.games.requested.get(&model)?;
        let held = self.games.held.get(&model)?;
        if owner != game
            || held.pid != *pid
            || rule.devices.get(&model) != Some(slot)
            || !slot.matches(&held.selected)
        {
            return None;
        }
        let reader = self.held_reader(model, held)?;
        if rule.direct_slots.contains(&model) {
            return self.game_slot(rule, model, &[], &[(model, reader)].into());
        }
        let choice = self.catalog_slot_selection(PRODUCTS.get(pid)?, slot.id)?;
        self.game_slot(rule, model, &[choice], &BTreeMap::new())
    }

    pub(super) fn next_game_slots(&mut self) -> Vec<Selection> {
        // Failed discovery temporarily hides connections. Wait until it
        // can distinguish the original arrival from a replacement.
        if self.hardware.inventory_failed() {
            return Vec::new();
        }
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
                if let Some(item) = self
                    .game_slot(rule, model, &choices, &readers)
                    .or_else(|| self.held_game_slot(game, rule, model))
                {
                    wanted.insert(model, (game.clone(), item));
                }
            }
        }
        // A newly unidentified bank breaks ownership. Treat it like a
        // manual switch, so it neither triggers a return nor re-arms the
        // same game if a later observation has a valid key again.
        let mut interrupted = Vec::new();
        for (&model, (_, pid, _)) in &self.games.requested {
            if !wanted.contains_key(&model)
                && let Some(active) = self.active_game_bank(model, *pid)
                && !onboard::can_reselect(*pid, &active)
            {
                interrupted.push(model);
            }
        }
        for model in interrupted {
            self.games.manual(model);
        }
        // The previous bank might not belong to any local profile or game.
        // Restore it only on the same arrival. The worker checks both keys.
        for (&model, held) in &self.games.held {
            if let Some(reader) = readers
                .get(&model)
                .copied()
                .filter(|r| r.pid == held.pid)
                .or_else(|| self.held_reader(model, held))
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
