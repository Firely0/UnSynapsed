//! Compile reviewed assignments and route their switches to playback.
use super::*;
use crate::{
    bindings::{ActionKind, Sequence, key_name},
    catalog::buttons::live::Plan as ButtonPlan,
    catalog::onboard::local::desktop::assignments::{Actions, OutputBank},
    game_keys::{
        assignments::{Sources, check_source, linkable_profile, supported},
        mouse_ports, pointer,
    },
    input_mode::legacy,
    product::{Assignment, AssignmentLabel, defaults, function_row::Row as FunctionRow},
};
use anyhow::Context;
mod combine;
mod maps;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
enum Output {
    Original,
    Disabled,
    Shift,
    Program(usize),
    Navigate { id: u8, hold: bool },
    EndOfBank,
}
type Rows = BTreeMap<u8, [Option<Output>; 2]>;
#[derive(Debug, Default, Clone, PartialEq, Eq, serde::Serialize)]
pub(super) struct Table {
    actions: Actions,
    profiles: Vec<(u16, String)>,
    #[serde(skip_serializing_if = "Option::is_none")]
    legacy_macros: Option<(u16, u8)>,
    routing: Rows,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    banks: BTreeMap<u16, maps::Bank>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    interrupts: BTreeMap<u8, Vec<usize>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    layered_actions: Vec<usize>,
    labels: Vec<AssignmentLabel>,
    skipped: Vec<String>,
    // Presentation only. Keep the bytes of previously reviewed links intact.
    #[serde(skip)]
    skipped_devices: Vec<(u16, Option<String>)>,
    #[serde(skip)]
    label_models: Vec<u16>,
}
impl Table {
    fn interruptible(&mut self, p: &Product, set: &Profiles, c: &Config) -> Result<()> {
        let Some(prefs) = set.preferences.get(&set.selected) else {
            return Ok(());
        };
        let selected = crate::game_keys::interrupt::selected(p, prefs)?;
        if selected.is_empty() {
            return Ok(());
        }
        // Each cut list names only programs on this physical profile. Keep
        // the key's own macro running, including its queue and toggle mode.
        let mut macros = Vec::new();
        for (&key, row) in &self.routing {
            for out in row.iter().flatten() {
                if let Output::Program(i) = out
                    && self.actions.is_macro(*i)
                {
                    macros.push((key, *i));
                }
            }
        }
        for (_, usage, _) in selected {
            let cancel: Vec<_> = macros
                .iter()
                .filter(|(key, _)| *key != usage)
                .map(|(_, i)| *i)
                .collect();
            if !cancel.is_empty() {
                self.interrupts.insert(usage, cancel);
                // A source with no assignment passes through untouched. Keys
                // already handled by Snap Tap or switch travel retain their
                // existing route and do not acquire another platform grab.
                if !c.sources().any(|&k| k == usage) {
                    self.routing.entry(usage).or_default();
                }
            }
        }
        Ok(())
    }
    fn add(
        &mut self,
        key: u8,
        shift: bool,
        label: &str,
        a: &Assignment,
        library: &[Sequence],
        special: Option<Output>,
    ) -> Result<()> {
        let pulse = pointer::Button::pulse(key);
        check_source(pulse, a.binding.kind)?;
        let layer = usize::from(shift);
        ensure!(
            self.routing.get(&key).is_none_or(|r| r[layer].is_none()),
            "Two actions share the same source key"
        );
        let out = if let Some(out) = special {
            out
        } else if a.binding.kind == ActionKind::HyperShift {
            ensure!(!shift, "Use Standard for the Hypershift key");
            Output::Shift
        } else {
            Output::Program(self.actions.insert(a, library, pulse)?)
        };
        self.routing.entry(key).or_default()[layer] = Some(out);
        self.labels.push(AssignmentLabel {
            text: format!(
                "{}{}   →   {}",
                if shift { "Hypershift + " } else { "" },
                label,
                a.label()
            ),
            literal: a.name.is_some()
                || matches!(a.binding.kind, ActionKind::Shortcut | ActionKind::TurboKey),
        });
        Ok(())
    }
    pub(super) fn sources(&self) -> impl Iterator<Item = &u8> {
        self.routing.keys()
    }
    pub(super) fn is_empty(&self) -> bool {
        self.routing.is_empty()
    }
}
impl Config {
    /// These controls are usable only on the explicitly selected mouse or
    /// dock. The user chooses a single program for this session each time.
    pub fn physical_buttons(
        p: &Product,
        store: Option<&Profiles>,
        macros: &[Sequence],
    ) -> Result<Self> {
        Self::mouse_session(p, store, macros, MouseSession::Buttons)
    }

    fn mouse_session(
        p: &Product,
        store: Option<&Profiles>,
        macros: &[Sequence],
        session: MouseSession,
    ) -> Result<Self> {
        ensure!(
            mouse_ports::model(p),
            "No local input assignments on this device"
        );
        let mut config = Self {
            manual_mouse: Some((p.pid, session)),
            ..Default::default()
        };
        let Some(set) = store else {
            return Ok(config);
        };
        let mut table = maps::compile(p, set, |profile| {
            config.profile_table(p, set, macros, None, true, profile)
        })?;
        ensure!(
            table.sources().all(|&key| session.allows(p.pid, key)),
            "Choose a valid action for this input."
        );
        table.profiles.push((p.pid, set.selected.clone()));
        config
            .owners
            .extend(table.sources().map(|&key| (key, p.pid)));
        config.assignments = table;
        Ok(config)
    }

    pub fn requires_physical_buttons(&self) -> bool {
        matches!(self.manual_mouse, Some((_, MouseSession::Buttons)))
    }

    pub fn disabled_wheel_session(&self) -> bool {
        matches!(self.manual_mouse, Some((_, MouseSession::DisabledWheel)))
    }

    pub fn reviewed(p: &Product, store: Option<&Profiles>, macros: &[Sequence]) -> Result<Self> {
        if mouse_ports::dock(p.pid) {
            return Self::mouse_session(p, store, &[], MouseSession::DisabledWheel);
        }
        Self::compile(p, store, macros, None, false)
    }
    pub fn linked(
        p: &Product,
        store: &Profiles,
        macros: &[Sequence],
        sources: Sources<'_>,
    ) -> Result<Self> {
        Self::compile(p, Some(store), macros, Some(sources), false)
    }
    /// An explicit desktop shortcut may activate this foreground mapping.
    /// It is never permission to change a plate, arm legacy M-key mode, enter
    /// switch travel mode or send a DPI request.
    pub fn shortcut(
        p: &Product,
        store: &Profiles,
        macros: &[Sequence],
        sources: Sources<'_>,
    ) -> Result<Self> {
        let config = Self::compile(p, Some(store), macros, Some(sources), true)?;
        ensure!(
            config.live_buttons.is_none()
                && config.live_dpi.is_none()
                && config.travel.is_none()
                && config.legacy_macros().is_none(),
            "Test analogue assignments on the device page"
        );
        Ok(config)
    }
    fn compile(
        p: &Product,
        store: Option<&Profiles>,
        macros: &[Sequence],
        sources: Option<Sources<'_>>,
        software_only: bool,
    ) -> Result<Self> {
        if let Some(store) = store
            && sources.is_some()
        {
            ensure!(
                linkable_profile(p, p.family == "Mouse", store, &store.selected),
                "No local input assignments on this device"
            );
        }
        let mut config = Self::saved(p, store)?;
        let Some(set) = store.filter(|_| sources.is_some() || supported(p)) else {
            return Ok(config);
        };
        let layers = set.entries.get(&set.selected).context("Select a profile")?;
        if let Some(s) = sources
            && !software_only
        {
            config.live_buttons = ButtonPlan::for_profile(p, layers, s.plate)?;
        }
        // A mouse accessed through a receiver uses the wired layout but the
        // session still belongs to the actual connection, including in a pair.
        let pid = sources.and_then(|s| s.live).map_or(p.pid, |(pid, _)| pid);
        let mut table = maps::compile(p, set, |profile| {
            config.profile_table(p, set, macros, sources, software_only, profile)
        })?;
        table.profiles.push((pid, set.selected.clone()));
        for &key in table.sources() {
            config.owners.insert(key, pid);
        }
        #[cfg(target_os = "linux")]
        {
            if p.family != "Mouse" && !config.empty() {
                config.keyboard = Some(pid);
            }
        }
        config.assignments = table;
        Ok(config)
    }

    fn profile_table(
        &self,
        p: &Product,
        set: &Profiles,
        macros: &[Sequence],
        sources: Option<Sources<'_>>,
        software_only: bool,
        profile: maps::Profile<'_>,
    ) -> Result<Table> {
        let layers = set.entries.get(profile.name).context("Select a profile")?;
        let row = FunctionRow::for_profile(p, Some((set, profile.name)), None);
        let physical_row = p
            .controls
            .iter()
            .any(|c| matches!(c, crate::catalog::Control::FunctionRow { .. }));
        let mut table = Table::default();
        let mut details = BTreeMap::new();
        let keypad = crate::catalog::onboard::keypad::supported(p.model)
            || crate::product::keymaps::desktop(p.model)
            || self.requires_physical_buttons();
        let pad_switch = |key| {
            keypad
                && (!crate::catalog::onboard::keypad::side(p.model)
                    || !pointer::Button::source(key))
        };
        let mut modifiers = Vec::new();
        for b in &p.layout().buttons {
            // The per-device observer preserves the wheel event on Windows.
            // A separate manual review can mute just the selected directions
            // in the focused program. Never copy another action to this route.
            if self.disabled_wheel_session() {
                if let Some(a) = layers[0].get(&b.id)
                    && mouse_ports::disabled_wheel(p.pid, &b.id, a)
                {
                    let key = crate::game_keys::assignments::usage(p, b)
                        .context("Choose a valid action for this input.")?;
                    table.add(key, false, &b.label, a, &[], Some(Output::Disabled))?;
                }
                continue;
            }
            if mouse_ports::physical_only(p, b) != self.requires_physical_buttons() {
                if sources.is_some() && layers.iter().any(|layer| layer.contains_key(&b.id)) {
                    table.skipped.push(format!(
                        "{} · Open Buttons on this mouse in Customize.",
                        b.label
                    ));
                }
                continue;
            }
            // A numbered plate switch may already emit another key or
            // nothing at all. Never turn it into a keyboard-wide filter,
            // even when a particular plate or assignment is unavailable.
            if sources.is_some() && ButtonPlan::covers(p, b) {
                for (i, layer) in layers.iter().enumerate() {
                    let Some(a) = layer.get(&b.id) else { continue };
                    if row.original(p, b, i == 1, a) {
                        continue;
                    }
                    if i == 1 {
                        table.skipped.push(format!(
                            "Hypershift + {} · Only Standard is available for temporary side buttons",
                            b.label
                        ));
                    } else if !self
                        .live_buttons
                        .as_ref()
                        .is_some_and(|plan| plan.handles(b))
                    {
                        table.skipped.push(format!(
                            "{} · No temporary mapping for this action or plate",
                            b.label
                        ));
                    }
                }
                continue;
            }
            let assigned = sources.is_some()
                && layers.iter().enumerate().any(|(i, layer)| {
                    layer
                        .get(&b.id)
                        .is_some_and(|a| !row.original(p, b, i == 1, a))
                });
            let Some(key) = sources.unwrap_or_default().source(p, b, assigned)? else {
                if assigned {
                    if crate::game_keys::assignments::protected(p, b) {
                        table.skipped.push(format!("{} is reserved during local playback. Choose another key for a desktop shortcut.", b.label));
                        continue;
                    }
                    if p.family == "Keyboard"
                        && defaults::binding(p.model, &b.id, false)
                            .is_some_and(|base| base.kind == ActionKind::Shortcut && base.mods != 0)
                    {
                        details.insert(table.skipped.len(),format!(
                            "{} · This key normally sends a shortcut and cannot be identified separately.",
                            b.label
                        ));
                    }
                    table.skipped.push(format!(
                        "{} · No matching local input on this device or plate",
                        b.label
                    ));
                }
                continue;
            };
            if software_only && legacy::supports(p.pid) && legacy::USAGES.contains(&key) {
                if assigned {
                    table.skipped.push(format!(
                        "{} · No matching local input on this device or plate",
                        b.label
                    ));
                }
                continue;
            }
            if self.sources().any(|&s| s == key) {
                if layers.iter().any(|m| m.contains_key(&b.id)) {
                    table
                        .skipped
                        .push(format!("{} is already used by a keyboard rule", b.label));
                }
                continue;
            }
            let media = row.media(p, b, false);
            // On older boards the media bank is a software mapping.
            if !physical_row && let Some(label) = media {
                let result = defaults::binding(p.model, &b.id, true)
                    .map(|binding| Assignment {
                        binding,
                        name: None,
                    })
                    .filter(|a| matches!(a.binding.kind, ActionKind::Shortcut | ActionKind::Media))
                    .is_some_and(|a| table.add(key, false, &b.label, &a, macros, None).is_ok());
                if !result {
                    table
                        .skipped
                        .push(format!("{} · {label} needs a system function", b.label))
                }
            }
            // The two legacy mouse pads share the number-key backend.
            // Keep ordinary pointer buttons on their original route.
            for (i, layer) in layers.iter().enumerate() {
                let shift = i == 1;
                let Some(a) = layer.get(&b.id) else { continue };
                let standard = table.routing.get(&key).and_then(|r| r[0]);
                if self.requires_physical_buttons() && a.binding.kind == ActionKind::Disabled {
                    if !shift && mouse_ports::disabled_wheel(p.pid, &b.id, a) {
                        continue;
                    }
                    table.skipped.push(format!(
                        "{} · Choose a valid action for this input.",
                        b.label
                    ));
                    continue;
                }
                if !row.editable(p, b, shift)
                    || (pad_switch(key) && shift && standard == Some(Output::Shift))
                {
                    continue;
                }
                // An explicit native switch on the secondary layer overrides
                // a Standard action, including a keymap hold. An absent
                // assignment inherits it. Pointer codes are not HID usages.
                let pass = pad_switch(key)
                    && shift
                    && matches!(
                        standard,
                        Some(Output::Program(_) | Output::Navigate { .. } | Output::EndOfBank)
                    )
                    && a.name.is_none()
                    && a.binding.mods == 0
                    && match a.binding.kind {
                        ActionKind::Shortcut => a.binding.value == u16::from(key),
                        ActionKind::Mouse => {
                            self.requires_physical_buttons()
                                && pointer::Button::source(key)
                                && defaults::is_original(p, &b.id, false, a)
                        }
                        _ => false,
                    }
                    && a.binding.encode().is_ok();
                if !pass && row.original(p, b, shift, a) {
                    continue;
                }
                let label = if p.family == "Mouse" && !pointer::Button::source(key) {
                    format!("{} · keyboard {}", b.label, key_name(key))
                } else {
                    b.label.clone()
                };
                // Firmware processes Fn before the host receives F1–F12. Use the selected
                // bank without requiring a second modifier. Never promote a Hypershift key.
                let firmware_fn =
                    physical_row && media.is_some() && a.binding.kind != ActionKind::HyperShift;
                let target = if a.binding.kind == ActionKind::LocalKeymap {
                    match profile.navigation(shift, a) {
                        Ok(target) => Some(target),
                        Err(e) => {
                            table.skipped.push(format!("{} · {e}", b.label));
                            continue;
                        }
                    }
                } else {
                    pass.then_some(Output::Original)
                };
                if let Err(e) = table.add(key, shift && !firmware_fn, &label, a, macros, target) {
                    table.skipped.push(format!("{} · {e}", b.label));
                } else if a.binding.kind == ActionKind::HyperShift {
                    modifiers.push((key, table.labels.len() - 1));
                }
            }
        }
        if modifiers.is_empty() {
            for (&key, r) in &mut table.routing {
                if r[1].take().is_some() {
                    table.skipped.push(format!(
                        "{} · Assign a Standard key to Hypershift first",
                        if pointer::Button::source(key) {
                            "Mouse button"
                        } else {
                            key_name(key)
                        }
                    ));
                }
            }
            table.routing.retain(|_, r| r[0].is_some());
            table
                .labels
                .retain(|s| !s.text.starts_with("Hypershift + "));
        }
        if keypad {
            // Linked Games sees only the keys exposed by its input backend.
            // If every target was skipped, never swallow Space (or another
            // modifier key) for the whole foreground application.
            if !table.routing.values().any(|r| r[1].is_some()) {
                for (key, label) in modifiers.into_iter().rev() {
                    if !pad_switch(key) {
                        continue;
                    }
                    table.routing.remove(&key);
                    table.labels.remove(label);
                    table.skipped.push(format!(
                        "{} · No linked action uses Hypershift",
                        key_name(key)
                    ));
                }
            }
            for (&key, outputs) in &table.routing {
                if !pad_switch(key) || outputs[1].is_none() {
                    continue;
                }
                for out in outputs.iter().flatten() {
                    if let Output::Program(i) = out {
                        table.layered_actions.push(*i);
                    }
                }
            }
        }
        if let Some(buttons) = &self.live_buttons {
            table.labels.extend(buttons.review_labels());
        }
        // Record ownership before combining profiles. A mouse emitting an
        // F-key must never cause a keyboard mode change.
        if legacy::supports(p.pid) {
            let mask = legacy::USAGES
                .filter(|key| table.routing.contains_key(key))
                .fold(0u8, |bits, key| bits | (1 << (key - legacy::FIRST)));
            table.legacy_macros = (mask != 0).then_some((p.pid, mask));
        }
        table.interruptible(p, set, self)?;
        table.skipped_devices = (0..table.skipped.len())
            .map(|index| (p.model, details.remove(&index)))
            .collect();
        table.label_models = vec![p.model; table.labels.len()];
        Ok(table)
    }
    pub fn legacy_macros(&self) -> Option<(u16, u8)> {
        self.assignments.legacy_macros
    }
    pub fn presses(&self, key: u8) -> bool {
        self.assignments.actions.presses(key)
    }
    pub fn conflicts_with(&self, key: u8) -> bool {
        #[cfg(windows)]
        if self.block.keys().sources().any(|usage| usage == key) {
            return true;
        }
        // Legacy macro mode enables all five M keys at once. Reserve
        // F13–F17 for conflict checks without filtering unassigned keys.
        self.uses(key) || (self.legacy_macros().is_some() && legacy::USAGES.contains(&key))
    }
    pub fn includes(&self, pid: u16) -> bool {
        self.assignments.profiles.iter().any(|&(id, _)| id == pid)
    }
    pub fn warning(&self, mouse: bool) -> &'static str {
        if self.travel.is_some() && !self.needs_filter() {
            return "Controller output follows this device. Other keyboards stay active.";
        }
        #[cfg(target_os = "linux")]
        if crate::foreground::LINUX_SESSION.wayland && self.needs_filter() {
            return "Wayland temporarily routes the selected Razer inputs through evdev and /dev/uinput while this program is focused. Other controls pass through.";
        }
        if self.live_buttons.is_some() {
            "Software mappings apply to matching inputs on all devices while the program is focused. Temporary side buttons apply only to this mouse."
        } else if mouse && self.sources().any(|&key| !pointer::Button::source(key)) {
            "These mappings apply to all mice and keyboards while the program is focused. A number pad on a mouse can send the same keys as your keyboard."
        } else if mouse {
            "These mappings apply to all mice while the program is focused. Tilt requires a horizontal scroll signal."
        } else {
            "These rules apply to every keyboard while the program is focused."
        }
    }
    pub fn assigned(&self) -> &[AssignmentLabel] {
        &self.assignments.labels
    }
    pub fn assigned_by_device(&self) -> impl Iterator<Item = (u16, &AssignmentLabel)> {
        self.assignments
            .label_models
            .iter()
            .copied()
            .zip(self.assigned())
    }
    pub fn skipped(&self) -> &[String] {
        &self.assignments.skipped
    }
    pub fn skipped_by_device(&self) -> impl Iterator<Item = (u16, &str)> {
        self.assignments
            .skipped_devices
            .iter()
            .zip(self.skipped())
            .map(|((model, detail), msg)| (*model, detail.as_deref().unwrap_or(msg)))
    }
    pub fn uses(&self, u: u8) -> bool {
        self.sources().any(|&k| k == u)
    }
}
#[derive(Default)]
pub(super) struct Routing {
    interrupts: BTreeMap<u8, std::sync::Arc<[usize]>>,
    observed: BTreeSet<u8>,
    outputs: Rows,
    maps: BTreeMap<u16, maps::Cursor>,
    held: BTreeMap<u8, Option<Output>>,
    wheel_actions: [Option<Output>; 2],
    residual: [i32; 2],
    owners: BTreeMap<u8, u16>,
    shifts: BTreeMap<u16, u16>,
    layered: bool,
    playback: Option<OutputBank>,
}
impl Routing {
    fn configured(c: &Config) -> Self {
        let table = &c.assignments;
        Self {
            outputs: table.routing.clone(),
            maps: table
                .banks
                .iter()
                .map(|(&pid, bank)| (pid, maps::Cursor::new(bank)))
                .collect(),
            interrupts: table
                .interrupts
                .iter()
                .map(|(&key, indices)| (key, indices.clone().into()))
                .collect(),
            owners: c.owners.clone(),
            layered: !table.layered_actions.is_empty(),
            ..Default::default()
        }
    }
    pub(super) fn begin(target: &Target, c: &Config) -> Result<Self> {
        let table = &c.assignments;
        Ok(Self {
            playback: if !table.actions.is_empty() && !table.is_empty() {
                Some(OutputBank::start_with_sources(
                    table.actions.clone(),
                    target.clone(),
                    c.sources().copied().collect(),
                    c.layered_sources(),
                )?)
            } else {
                None
            },
            ..Self::configured(c)
        })
    }
    fn owner(&self, key: u8) -> u16 {
        self.owners.get(&key).copied().unwrap_or_default()
    }
    fn shifted(&self, key: u8) -> bool {
        self.shifts.contains_key(&self.owner(key))
    }
    fn outputs(&self, key: u8) -> Option<[Option<Output>; 2]> {
        let row = self.outputs.get(&key)?;
        Some(
            self.maps
                .get(&self.owner(key))
                .map_or(*row, |bank| bank.outputs(key)),
        )
    }
    // A native override passes through on the shifted layer, even when the
    // standard layer has an action. An absent override inherits that action.
    fn selected(&self, key: u8, [base, alternate]: [Option<Output>; 2]) -> Option<Output> {
        let target = if self.shifted(key) {
            alternate.or(base)
        } else {
            base
        };
        target.filter(|t| *t != Output::Original)
    }
    fn active_output(&self, u: u8) -> Option<Output> {
        // Held keys keep their original route. Partial wheel deltas and
        // duplicate coarse reports must follow the same route as a pulse.
        if let Some(held) = self.held.get(&u) {
            return *held;
        }
        self.outputs(u).and_then(|row| self.selected(u, row))
    }
    #[cfg(any(target_os = "linux", test))]
    pub(super) fn applies(&self, u: u8) -> bool {
        self.active_output(u).is_some()
    }
    pub(super) fn wheel_remainder(&mut self, key: u8, horizontal: bool) -> Option<&mut i32> {
        let axis = usize::from(horizontal);
        let action = self.active_output(key);
        // A fraction cannot complete a different shortcut after a layer
        // change. An inherited action keeps its own partial turn.
        if self.wheel_actions[axis] != action {
            self.wheel_actions[axis] = action;
            self.residual[axis] = 0;
        }
        action.map(|_| &mut self.residual[axis])
    }
    fn route(&mut self, usage: u8, down: bool) -> Option<(Change, Option<usize>)> {
        let outputs = self.outputs(usage)?;
        let target = if down {
            if let Some(last) = self.held.get(&usage) {
                return Some((
                    if last.is_some() {
                        Change::Consume
                    } else {
                        Change::Pass
                    },
                    None,
                ));
            }
            let current = self.selected(usage, outputs);
            self.held.insert(usage, current);
            current
        } else {
            self.held.remove(&usage).flatten()
        };
        match target {
            None | Some(Output::Original) => Some((Change::Pass, None)),
            Some(Output::Shift) => {
                let owner = self.owner(usage);
                if down {
                    *self.shifts.entry(owner).or_default() += 1;
                } else if let Some(count) = self.shifts.get_mut(&owner) {
                    *count -= 1;
                    if *count == 0 {
                        self.shifts.remove(&owner);
                    }
                }
                Some((Change::Consume, None))
            }
            Some(Output::Program(index)) => Some((Change::Consume, Some(index))),
            Some(Output::Disabled | Output::EndOfBank) => Some((Change::Consume, None)),
            Some(Output::Navigate { id, hold }) => {
                let owner = self.owner(usage);
                self.maps
                    .get_mut(&owner)?
                    .navigate(usage, down, id, hold, self.playback.as_mut());
                Some((Change::Consume, None))
            }
        }
    }
    pub(super) fn change(&mut self, key: u8, down: bool) -> Option<Change> {
        if let Some(indices) = self.interrupts.get(&key) {
            if !down {
                self.observed.remove(&key);
            } else if self.observed.insert(key)
                && let Some(bank) = self.playback.as_mut()
            {
                bank.interrupt(indices.clone());
            }
        }
        let shifted = self.shifted(key);
        let (change, index) = self.route(key, down)?;
        let owner = self.owner(key);
        if self.layered
            && shifted != self.shifted(key)
            && let Some(bank) = self.playback.as_mut()
        {
            bank.layer_changed_on(owner);
        }
        if let Some(i) = index
            && !self.playback.as_mut().is_some_and(|p| p.send(i, down))
            && down
        {
            // A worker can exit between focus checks. Pass a declined
            // press and its repeats and release through as a single unit.
            // A previously consumed press still owns its matching release.
            self.held.insert(key, None);
            return Some(Change::Pass);
        }
        Some(change)
    }
    pub(super) fn healthy(&self) -> bool {
        self.playback.as_ref().is_none_or(OutputBank::healthy)
    }
    #[cfg(windows)]
    pub(super) fn cancel(&self) {
        if let Some(p) = &self.playback {
            p.cancel();
        }
    }
    pub(super) fn finish(&mut self) -> Result<()> {
        self.playback.take().map_or(Ok(()), |mut p| p.finish())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        bindings::{Binding, Step},
        catalog::{PRODUCTS, onboard},
        game_keys::assignments::{available, board, linkable, project_mouse, usage},
    };
    fn assigned(kind: ActionKind, value: u16) -> Assignment {
        Assignment {
            binding: Binding {
                value,
                ..Binding::new(kind)
            },
            name: None,
        }
    }
    #[test]
    fn local_interrupts_track_only_the_other_macros_in_the_same_profile() -> Result<()> {
        use crate::{
            catalog::onboard::actuation::behavior::Interrupt,
            game_keys::{depth, interrupt},
        };
        let p = &PRODUCTS[&0x2eb];
        let eligible = p
            .layout()
            .buttons
            .iter()
            .filter_map(|b| {
                Some((
                    b.id.clone(),
                    depth::sensor(p, b)?,
                    depth::original(p, b).ok()?,
                ))
            })
            .take(3)
            .collect::<Vec<_>>();
        let macros = [Sequence {
            name: "Local".into(),
            steps: vec![Step::Down(27), Step::Delay(20), Step::Up(27)],
        }];
        let mut store = Profiles::default();
        let name = store.selected.clone();
        let compile = |set: &Profiles| Config::linked(p, set, &macros, Sources::default());
        for (id, _, _) in &eligible[..2] {
            let mut action = assigned(ActionKind::MacroRepeat, 1);
            action.name = Some("Local".into());
            store.entries.get_mut(&name).unwrap()[0].insert(id.to_owned(), action);
        }
        let ordinary = compile(&store)?;
        assert_eq!(ordinary.assignments.routing.len(), 2);
        assert!(ordinary.assignments.interrupts.is_empty());
        let (ref _id, scan, watch) = eligible[2];
        interrupt::save(
            p,
            store.preferences.entry(name.clone()).or_default(),
            Interrupt {
                enabled: true,
                dedicated: true,
                keys: vec![scan],
            },
        )?;
        let selected = compile(&store)?;
        assert_eq!(selected.assignments.interrupts.len(), 1);
        assert_eq!(selected.assignments.interrupts[&watch].len(), 2);
        assert_eq!(selected.assignments.routing[&watch], [None; 2]);
        let mut state = Routing {
            outputs: selected.assignments.routing.clone(),
            ..Default::default()
        };
        assert_eq!(state.change(watch, true), Some(Change::Pass));
        assert_eq!(state.change(watch, false), Some(Change::Pass));
        interrupt::save(
            p,
            store.preferences.entry(name).or_default(),
            Interrupt {
                enabled: true,
                ..Default::default()
            },
        )?;
        let all = compile(&store)?;
        for (_, _, source) in &eligible[..2] {
            let blocked = &all.assignments.interrupts[source];
            let Some(Output::Program(own)) = all.assignments.routing[source][0] else {
                panic!()
            };
            assert_eq!(blocked.len(), 1);
            assert!(!blocked.contains(&own));
        }
        assert_eq!(
            all.sources().count(),
            all.sources().collect::<BTreeSet<_>>().len()
        );
        let mut together = Table::default();
        together.add(
            111,
            false,
            "Other device",
            &assigned(ActionKind::Shortcut, 28),
            &[],
            None,
        )?;
        let scoped = Config {
            assignments: together,
            ..Default::default()
        }
        .with_keyboard(all)?;
        assert!(
            !scoped
                .assignments
                .interrupts
                .values()
                .flatten()
                .any(|i| *i == 0)
        );
        Ok(())
    }

    #[test]
    fn explicit_local_shortcuts_exclude_hardware_changes_and_detect_nested_trigger_cycles()
    -> Result<()> {
        let mut store = Profiles::default();
        let name = &store.selected;
        let first = &mut store.entries.get_mut(name).unwrap()[0];
        first.insert("KEY_A".into(), assigned(ActionKind::Shortcut, 5));
        first.insert("DKM_M_01".into(), assigned(ActionKind::Shortcut, 7));
        first.insert(
            "KEY_B".into(),
            Assignment {
                name: Some("Outer".into()),
                binding: Binding {
                    count: 1,
                    ..Binding::new(ActionKind::MacroRepeat)
                },
            },
        );
        let macros = [
            Sequence {
                name: "Outer".into(),
                steps: vec![Step::Macro("Inner".into())],
            },
            Sequence {
                name: "Inner".into(),
                steps: vec![Step::Down(6), Step::Up(6)],
            },
        ];
        let cfg = Config::shortcut(&PRODUCTS[&0x011a], &store, &macros, Sources::default())?;
        assert!(cfg.uses(4) && cfg.uses(5) && cfg.presses(5) && cfg.presses(6));
        assert!(!cfg.uses(104) && !cfg.presses(7) && cfg.legacy_macros().is_none());
        assert_eq!(cfg.skipped().len(), 1);
        let mut mouse = Profiles::default();
        mouse.entries.get_mut(&mouse.selected).unwrap()[0]
            .insert("side-2-KEY_2".into(), assigned(ActionKind::Shortcut, 33));
        let ignored = Config::shortcut(
            &PRODUCTS[&0xa7],
            &mouse,
            &[],
            Sources {
                plate: Some(6),
                live: None,
            },
        )?;
        assert!(ignored.empty() && ignored.live_buttons.is_none() && !ignored.uses(31));
        assert_eq!(ignored.skipped().len(), 1);
        Ok(())
    }

    #[test]
    fn legacy_blackwidows_use_only_local_keys_and_their_own_macro_column() -> Result<()> {
        let macros = [Sequence {
            name: "Test".into(),
            steps: vec![Step::Down(6), Step::Up(6)],
        }];
        for (pid, count) in [(0x011a, 109), (0x011b, 109), (0x011c, 87)] {
            let p = &PRODUCTS[&pid];
            let full = pid != 0x011c;
            assert!(board(p) && linkable(p, false));
            assert!(onboard::spec(pid).is_none());
            assert_eq!(p.tabs()[0], "Customize");
            assert!(p.support().contains("Local key remapping"));
            assert_eq!(p.support().contains("M1–M5"), full);
            let keys = &p.layout().buttons;
            assert_eq!(keys.len(), count);
            assert_eq!(
                keys.iter().filter(|k| k.id.starts_with("DKM_M_")).count(),
                if full { 5 } else { 0 }
            );
            // Full-size and Tournament layouts use different IDs for Escape.
            let escape_id = if full { "Esc" } else { "KEY_ESC" };
            let escape = keys
                .iter()
                .find(|k| k.id == escape_id)
                .with_context(|| format!("Missing Escape on {pid:04X}"))?;
            assert!(!escape.editable(p) && !available(p, escape));
            for key in keys.iter().filter(|k| k.editable(p)) {
                assert!(
                    available(p, key) && key.accepts_macro(p, false),
                    "{pid:04X}: {}",
                    key.id
                );
                assert!(crate::catalog::buttons::stored_address(p, key).is_none());
            }
            let mut profiles = Profiles::default();
            let name = profiles.selected.clone();
            profiles.entries.get_mut(&name).unwrap()[0]
                .insert("KEY_A".into(), assigned(ActionKind::Shortcut, 5));
            let ordinary = Config::reviewed(p, Some(&profiles), &macros)?;
            assert!(ordinary.uses(4));
            assert_eq!(ordinary.legacy_macros(), None);
            for i in 0..5 {
                let id = format!("DKM_M_0{}", i + 1);
                let mut a = assigned(ActionKind::MacroRepeat, 1);
                a.name = Some(macros[0].name.clone());
                profiles.entries.get_mut(&name).unwrap()[0].insert(id, a);
                let cfg = Config::linked(p, &profiles, &macros, Sources::default())?;
                assert_eq!(cfg.uses(104 + i), full);
                assert_eq!(cfg.legacy_macros(), full.then_some((pid, (2 << i) - 1)));
                assert_eq!(cfg, Config::reviewed(p, Some(&profiles), &macros)?);
            }
        }
        Ok(())
    }
    #[test]
    fn classic_usb_profiles_route_local_keys_and_pointer_events_without_device_actions()
    -> Result<()> {
        use crate::game_keys::pointer::Button;
        let macros = [Sequence {
            name: "Local test".into(),
            steps: vec![Step::Down(9), Step::Up(9)],
        }];
        for (pid, id, source) in [
            (0x0109, "KEY_A", 4),
            (0x0119, "KEY_B", 5),
            (0x020d, "KEY_C", 6),
            (0x021b, "KEY_D", 7),
            (0x002b, "KEY_E", 8),
            (0x010d, "KEY_A", 4),
            (0x010f, "KEY_B", 5),
            (0x0118, "KEY_C", 6),
            (0x021a, "KEY_D", 7),
            (0x021f, "KEY_E", 8),
            (0x0003, "RightClick", Button::Right as u8),
            (0x003c, "ScrollButton", Button::Middle as u8),
            (0x004e, "ScrollUp", Button::Up as u8),
            (0x000c, "ScrollDown", Button::Down as u8),
            (0x0017, "Button4", Button::Back as u8),
            (0x004d, "Button5", Button::Forward as u8),
            (0x0015, "Button4", Button::Back as u8),
            (0x003e, "Button5", Button::Forward as u8),
            (0x0043, "ScrollUp", Button::Up as u8),
            (0x0054, "RightClick", Button::Right as u8),
        ] {
            let p = &PRODUCTS[&pid];
            let mut store = Profiles::default();
            let bank = &mut store.entries.get_mut(&store.selected).unwrap()[0];
            let mut action = assigned(ActionKind::MacroRepeat, 1);
            action.name = Some(macros[0].name.clone());
            bank.insert(id.into(), action.clone());
            let cfg = Config::reviewed(p, Some(&store), &macros)?;
            assert!(
                ButtonPlan::manual(p, &store, &store.selected, None, None, &macros, false)?
                    .is_none(),
                "{pid:04X}"
            );
            assert_eq!(Config::linked(p, &store, &macros, Sources::default())?, cfg);
            let bank = &mut store.entries.get_mut(&store.selected).unwrap()[0];
            for protected in ["LeftClick", "KEY_ESC", "KEY_WINDOWS", "DKM_M_01"] {
                bank.insert(protected.into(), action.clone());
            }
            // The link review names skipped keys. They must never add a route.
            let linked = Config::linked(p, &store, &macros, Sources::default())?;
            assert!(!linked.skipped().is_empty());
            assert_eq!(linked.assignments.routing, cfg.assignments.routing);
            assert_eq!(linked.assignments.actions, cfg.assignments.actions);
            assert_eq!(
                cfg.sources().copied().collect::<Vec<_>>(),
                [source],
                "{pid:04X}"
            );
            assert!(cfg.live_dpi.is_none() && cfg.live_buttons.is_none());
            assert!(cfg.legacy_macros().is_none() && cfg.travel.is_none());
            let mut routing = Routing {
                outputs: cfg.assignments.routing,
                ..Default::default()
            };
            assert_eq!(
                routing.route(source, true),
                Some((Change::Consume, Some(0)))
            );
            assert_eq!(routing.route(source, true), Some((Change::Consume, None)));
            assert_eq!(
                routing.route(source, false),
                Some((Change::Consume, Some(0)))
            );
            assert!(routing.held.is_empty());
        }
        Ok(())
    }

    #[test]
    fn mouse_f_keys_do_not_arm_legacy_macro_keys() -> Result<()> {
        let mut mouse = crate::model::Profile::default();
        mouse.maps.insert(64, Binding::new(ActionKind::Disabled));
        let live = BTreeMap::from([(64, assigned(ActionKind::Shortcut, 104).binding.encode()?)]);
        let mouse = Config::linked(
            &PRODUCTS[&crate::model::WIRED],
            &project_mouse(&mouse),
            &[],
            Sources {
                plate: Some(12),
                live: Some((crate::model::DONGLE, &live)),
            },
        )?;
        let mut profiles = Profiles::default();
        let name = profiles.selected.clone();
        profiles.entries.get_mut(&name).unwrap()[0]
            .insert("KEY_A".into(), assigned(ActionKind::Shortcut, 5));
        let p = &PRODUCTS[&0x011a];
        let merged = Config::reviewed(p, Some(&profiles), &[])?.with_mouse(mouse.clone())?;
        assert!(merged.uses(104));
        assert_eq!(merged.legacy_macros(), None);
        profiles.entries.get_mut(&name).unwrap()[0]
            .insert("DKM_M_05".into(), assigned(ActionKind::Shortcut, 5));
        let keyboard = Config::reviewed(p, Some(&profiles), &[])?;
        assert_eq!(keyboard.legacy_macros(), Some((p.pid, 0b10000)));
        assert!(!keyboard.uses(104));
        assert!((104..=108).all(|k| keyboard.conflicts_with(k)));
        assert!(!keyboard.conflicts_with(109));
        assert!(keyboard.with_mouse(mouse).is_err());
        Ok(())
    }
    #[test]
    fn losing_playback_keeps_each_original_press_repeat_and_release_together() {
        let mut routing = Routing::default();
        routing.outputs.insert(4, [Some(Output::Program(0)), None]);
        for edge in [true, true, true, false] {
            assert_eq!(routing.change(4, edge), Some(Change::Pass));
        }
        assert!(routing.held.is_empty());
        // The action accepted the press, then the worker exited.
        assert_eq!(routing.route(4, true), Some((Change::Consume, Some(0))));
        assert_eq!(routing.change(4, true), Some(Change::Consume));
        assert_eq!(routing.change(4, false), Some(Change::Consume));
        assert!(routing.held.is_empty());
    }
    #[test]
    fn unsupported_keypad_targets_never_capture_a_linked_modifier() -> Result<()> {
        for pid in [0x22b, 0x244] {
            let p = &PRODUCTS[&pid];
            let mut set = Profiles::default();
            let layers = set.entries.get_mut(&set.selected).unwrap();
            layers[0].insert("KEY_SPACEBAR".into(), assigned(ActionKind::HyperShift, 1));
            layers[1].insert("KEY_UP_DPAD".into(), assigned(ActionKind::Shortcut, 5));
            let config = Config::linked(p, &set, &[], Sources::default())?;
            assert!(config.assignments.is_empty());
            assert!(config.assigned().is_empty());
            assert!(!config.uses(44));
            assert!(
                config
                    .skipped()
                    .iter()
                    .any(|reason| reason.ends_with("No linked action uses Hypershift"))
            );
        }
        Ok(())
    }

    #[test]
    fn a_mouse_pad_without_a_supported_shift_target_leaves_the_number_key_alone() -> Result<()> {
        for pid in [0x50, 0x53] {
            let p = &PRODUCTS[&pid];
            let mut set = Profiles::default();
            let layers = set.entries.get_mut(&set.selected).unwrap();
            layers[0].insert("KEY_1".into(), assigned(ActionKind::HyperShift, 1));
            layers[1].insert("KEY_2".into(), assigned(ActionKind::ProfileSlot, 1));
            let config = Config::linked(p, &set, &[], Sources::default())?;
            assert!(!config.uses(30) && !config.uses(31));
            assert!(config.empty() && config.assigned().is_empty());
            assert!(
                config
                    .skipped()
                    .iter()
                    .any(|reason| reason.ends_with("No linked action uses Hypershift"))
            );

            let layers = set.entries.get_mut(&set.selected).unwrap();
            layers[0].insert("KEY_2".into(), assigned(ActionKind::Shortcut, 7));
            let config = Config::linked(p, &set, &[], Sources::default())?;
            assert!(!config.uses(30) && config.uses(31));
            assert_eq!(config.assignments.routing[&31][1], None);
            let layers = set.entries.get_mut(&set.selected).unwrap();
            layers[1].insert("KEY_2".into(), assigned(ActionKind::Shortcut, 31));
            let active = Config::linked(p, &set, &[], Sources::default())?;
            assert!(active.uses(30) && active.uses(31));
            assert_eq!(active.assignments.routing[&31][1], Some(Output::Original));
        }
        Ok(())
    }

    #[test]
    fn disabled_dock_wheel_directions_are_manual_and_independent_of_extra_actions() -> Result<()> {
        use crate::{
            catalog::units::Unit,
            game_keys::pointer::Button,
            games::{Game, LocalKeys},
        };
        for pid in [0x003f, 0x0025, 0x0045] {
            let p = &PRODUCTS[&pid];
            let mut set = Profiles::default();
            let game = Game {
                program: Some(std::env::temp_dir().join("viewer.exe")),
                mouse: Some(LocalKeys {
                    model: pid,
                    profile: set.selected.clone(),
                }),
                ..Game::new_link()
            };
            let layers = set.entries.get_mut(&set.selected).unwrap();
            layers[0].insert("RightClick".into(), assigned(ActionKind::Shortcut, 8));
            layers[0].insert("ScrollButton".into(), assigned(ActionKind::Disabled, 1));
            layers[0].insert("KEY_1".into(), assigned(ActionKind::Shortcut, 7));
            layers[1].insert("ScrollDown".into(), assigned(ActionKind::Disabled, 1));
            for (up, down) in [(true, false), (false, true), (true, true), (false, false)] {
                let standard = &mut set.entries.get_mut(&set.selected).unwrap()[0];
                for (id, disabled) in [("ScrollUp", up), ("ScrollDown", down)] {
                    let action = if disabled {
                        assigned(ActionKind::Disabled, 1)
                    } else {
                        assigned(ActionKind::Shortcut, 4)
                    };
                    standard.insert(id.into(), action);
                }
                let saved = serde_json::from_slice(&serde_json::to_vec(&set)?)?;
                let wheel = Config::reviewed(p, Some(&saved), &[])?;
                let extra = Config::physical_buttons(p, Some(&saved), &[])?;
                assert_eq!(wheel.uses(Button::Up as u8), up, "{pid:04X} up");
                assert_eq!(wheel.uses(Button::Down as u8), down, "{pid:04X} down");
                assert_eq!(wheel.assigned().len(), usize::from(up) + usize::from(down));
                assert_eq!(wheel.empty(), !(up || down));
                assert!(wheel.assignments.actions.is_empty());
                assert!(wheel.live_buttons.is_none() && wheel.live_dpi.is_none());
                assert!(!wheel.requires_physical_buttons() && extra.requires_physical_buttons());
                assert_eq!(extra.uses(Button::Up as u8), !up);
                assert_eq!(extra.uses(Button::Down as u8), !down);
                assert!(extra.uses(Button::Right as u8) && !extra.uses(Button::Middle as u8));
                assert_eq!(extra.uses(30), pid == 0x003f);
                assert!(extra.sources().all(|&u| !wheel.uses(u)));
                assert!(wheel.approval(&game).is_err());
                assert!(Config::default().with_mouse(wheel.clone()).is_err());
                assert!(Config::linked(p, &saved, &[], Sources::default()).is_err());
                assert!(Config::shortcut(p, &saved, &[], Sources::default()).is_err());
                assert!(wheel.check_mouse_session(pid).is_err());
                let dock = Unit::new(pid, b"dock", 1);
                for unit in [dock, dock.persistent(), Unit::paired(pid, b"bluetooth")] {
                    let mut session = wheel.clone();
                    session.bind_input(pid, unit, None)?;
                    assert_eq!(session.check_mouse_session(pid).is_ok(), unit == dock);
                    assert!(session.check_mouse_session(0x003e).is_err());
                    #[cfg(target_os = "linux")]
                    if unit == dock {
                        let inputs = session.wayland_inputs()?;
                        assert_eq!(inputs.len(), session.assigned().len());
                        assert!(inputs.values().all(|&source| source == dock));
                    }
                }
                let mut state = State::open(
                    &wheel,
                    &Target {
                        app: "viewer".into(),
                        window: 1,
                    },
                )?;
                assert!(state.routing.playback.is_none());
                for delta in [120, -120, 1, -30, 480, -600, 0] {
                    let blocked = delta > 0 && up || delta < 0 && down;
                    assert_eq!(
                        state.scroll(false, delta, 120),
                        if blocked {
                            Change::Consume
                        } else {
                            Change::Pass
                        }
                    );
                    assert_eq!(state.scroll(true, delta, 120), Change::Pass);
                }
                assert!(state.routing.held.is_empty());
                assert_eq!(state.change(Button::Middle as u8, true), Change::Pass);
                assert_eq!(state.change(30, true), Change::Pass);
            }
        }
        Ok(())
    }
    #[test]
    fn shifted_native_dock_button_passes_without_running_its_standard_action() -> Result<()> {
        use crate::game_keys::pointer::Button;
        for pid in [0x0025, 0x003f, 0x0045] {
            let p = &PRODUCTS[&pid];
            let mut set = Profiles::default();
            let layers = set.entries.get_mut("Default").unwrap();
            layers[0].insert("Button4".into(), assigned(ActionKind::HyperShift, 1));
            layers[0].insert("RightClick".into(), assigned(ActionKind::Shortcut, 9));
            layers[1].insert("RightClick".into(), assigned(ActionKind::Mouse, 2));
            let c = Config::physical_buttons(p, Some(&set), &[])?;
            assert!(c.skipped().is_empty(), "{:?}", c.skipped());
            let mut routing = Routing::configured(&c);
            let (modifier, key) = (Button::Back as u8, Button::Right as u8);
            let shift = Some((Change::Consume, None));
            let native = Some((Change::Pass, None));
            assert_eq!(routing.route(modifier, true), shift);
            assert_eq!(routing.route(key, true), native);
            assert_eq!(routing.route(modifier, false), shift);
            assert_eq!(routing.route(key, true), native);
            assert_eq!(routing.route(key, false), native);
            for down in [true, false] {
                assert!(matches!(
                    routing.route(key, down),
                    Some((Change::Consume, Some(_)))
                ));
            }
        }
        Ok(())
    }

    #[test]
    fn shifted_native_dock_wheel_passes_every_fraction_of_a_detent() -> Result<()> {
        use crate::game_keys::pointer::Button;
        for pid in [0x0025, 0x003f, 0x0045] {
            let p = &PRODUCTS[&pid];
            let mut set = Profiles::default();
            let layers = set.entries.get_mut("Default").unwrap();
            layers[0].insert("Button4".into(), assigned(ActionKind::HyperShift, 1));
            layers[0].insert("ScrollUp".into(), assigned(ActionKind::Shortcut, 9));
            layers[1].insert("ScrollUp".into(), assigned(ActionKind::Mouse, 9));
            let c = Config::physical_buttons(p, Some(&set), &[])?;
            let (modifier, up) = (Button::Back as u8, Button::Up as u8);
            assert_eq!(c.assignments.routing[&up][1], Some(Output::Original));
            let mut state = State {
                routing: Routing::configured(&c),
                ..Default::default()
            };
            assert_eq!(state.scroll(false, 30, 120), Change::Consume);
            assert_eq!(state.change(modifier, true), Change::Consume);
            assert_eq!(state.scroll(false, 30, 120), Change::Pass);
            assert!(!state.routing.applies(up));
            assert_eq!(state.routing.residual, [0, 0]);
            assert_eq!(state.change(modifier, false), Change::Consume);
            assert!(state.routing.applies(up));
        }
        Ok(())
    }

    #[test]
    fn wheel_fractions_belong_to_the_selected_action() -> Result<()> {
        use crate::game_keys::pointer::Button;
        for pid in [0x0025, 0x003f, 0x0045] {
            let mut set = Profiles::default();
            let layers = set.entries.get_mut("Default").unwrap();
            layers[0].insert("Button4".into(), assigned(ActionKind::HyperShift, 1));
            layers[0].insert("ScrollUp".into(), assigned(ActionKind::Shortcut, 9));
            layers[1].insert("ScrollUp".into(), assigned(ActionKind::Shortcut, 10));
            layers[0].insert("ScrollDown".into(), assigned(ActionKind::Shortcut, 11));
            let c = Config::physical_buttons(&PRODUCTS[&pid], Some(&set), &[])?;
            let [Some(Output::Program(base)), Some(Output::Program(shifted))] =
                c.assignments.routing[&(Button::Up as u8)]
            else {
                panic!("expected two mapped actions")
            };
            assert_ne!(base, shifted);
            let mut s = State {
                routing: Routing::configured(&c),
                ..Default::default()
            };
            // Without an output worker, a complete pulse falls back to Pass.
            // A partial turn on Standard cannot trigger the shifted shortcut.
            let modifier = Button::Back as u8;
            assert_eq!(s.scroll(false, 90, 120), Change::Consume);
            assert_eq!(s.change(modifier, true), Change::Consume);
            assert_eq!(s.scroll(false, 30, 120), Change::Consume);
            assert_eq!(s.scroll(false, 90, 120), Change::Pass);
            assert_eq!(s.scroll(false, 30, 120), Change::Consume);
            assert_eq!(s.change(modifier, false), Change::Consume);
            assert_eq!(s.scroll(false, 90, 120), Change::Consume);
            assert_eq!(s.scroll(false, 30, 120), Change::Pass);
            // Down has no override, so both fractions belong to one action.
            assert_eq!(s.scroll(false, -90, 120), Change::Consume);
            assert_eq!(s.change(modifier, true), Change::Consume);
            assert_eq!(s.scroll(false, -30, 120), Change::Pass);
        }
        Ok(())
    }

    #[test]
    fn linked_keypad_maps_keep_native_overrides_and_modifier_releases() -> Result<()> {
        for pid in [0x22b, 0x244] {
            let p = &PRODUCTS[&pid];
            let mut set = Profiles::default();
            let layers = set.entries.get_mut(&set.selected).unwrap();
            layers[0].insert("KEY_SPACEBAR".into(), assigned(ActionKind::HyperShift, 1));
            layers[1].insert("KEY_SPACEBAR".into(), assigned(ActionKind::Shortcut, 5));
            layers[0].insert("KEY_1".into(), assigned(ActionKind::Shortcut, 9));
            layers[0].insert("KEY_2".into(), assigned(ActionKind::Shortcut, 10));
            layers[1].insert("KEY_1".into(), assigned(ActionKind::Shortcut, 30));
            let config = Config::linked(p, &set, &[], Sources::default())?;
            assert!(config.skipped().is_empty(), "{:?}", config.skipped());
            let table = config.assignments;
            let mut r = Routing {
                outputs: table.routing,
                ..Default::default()
            };
            let pass = Some((Change::Pass, None));
            let held = Some((Change::Consume, None));
            let Some((Change::Consume, Some(first))) = r.route(30, true) else {
                panic!("Standard")
            };
            assert_eq!(table.layered_actions, [first]);
            assert_eq!(r.route(30, false), Some((Change::Consume, Some(first))));
            assert_eq!(r.route(44, true), held);
            assert_eq!(r.route(30, true), pass);
            assert!(matches!(
                r.route(31, true),
                Some((Change::Consume, Some(_)))
            ));
            assert_eq!(r.route(44, false), held);
            assert_eq!(r.route(30, true), pass);
            assert_eq!(r.route(30, false), pass);
            assert_eq!(r.route(30, true), Some((Change::Consume, Some(first))));
            assert_eq!(r.outputs[&44][1], None);
        }
        Ok(())
    }

    #[test]
    fn a_key_releases_its_original_destination_after_layer_changes() {
        let mut r = Routing::default();
        r.outputs
            .insert(4, [Some(Output::Program(0)), Some(Output::Program(1))]);
        r.outputs.insert(5, [Some(Output::Shift), None]);
        r.outputs.insert(6, [None, Some(Output::Program(2))]);
        let press = |action| Some((Change::Consume, Some(action)));
        let pass = Some((Change::Pass, None));
        let owned = Some((Change::Consume, None));
        assert_eq!(r.route(7, true), None);
        assert_eq!(r.route(4, false), pass);
        assert_eq!(r.route(4, true), press(0));
        assert_eq!(r.route(6, true), pass);
        assert_eq!(r.route(5, true), owned);
        assert_eq!(r.route(5, true), owned);
        assert_eq!(r.route(4, true), owned);
        assert_eq!(r.route(4, false), press(0));
        assert_eq!(r.route(6, false), pass);
        assert_eq!(r.route(6, true), press(2));
        assert_eq!(r.route(4, true), press(1));
        assert_eq!(r.route(5, false), owned);
        assert_eq!(r.route(6, false), press(2));
        assert_eq!(r.route(4, false), press(1));
        assert_eq!(r.route(4, true), press(0));
        assert_eq!(r.route(4, false), press(0));
        assert!(r.held.is_empty());
        assert!(r.shifts.is_empty())
    }
    #[test]
    fn quote_and_iso_positions_survive_profile_and_layer_changes() -> Result<()> {
        for (pid, input, usage) in [
            (0x203, "KEY_QUOTE", 52),
            (0x24f, "KEY_QUOTE", 52),
            (0x24a, "KEY_QUOTE", 52),
            (0x24b, "KEY_QUOTE", 52),
            (0x256, "KEY_QUOTE", 52),
            (0x26a, "KEY_QUOTE", 52),
            (0x28c, "KEY_NON_US_BACKSLASH", 100),
        ] {
            let p = &PRODUCTS[&pid];
            let mut set = Profiles::default();
            let layers = set.entries.get_mut(&set.selected).unwrap();
            layers[0].insert("KEY_A".into(), assigned(ActionKind::HyperShift, 0));
            layers[0].insert(input.into(), assigned(ActionKind::Shortcut, 5));
            layers[1].insert(input.into(), assigned(ActionKind::Shortcut, 6));
            let loaded: Profiles = serde_json::from_slice(&serde_json::to_vec(&set)?)?;
            for cfg in [
                Config::reviewed(p, Some(&loaded), &[])?,
                Config::linked(p, &loaded, &[], Sources::default())?,
            ] {
                assert!(cfg.uses(usage), "{pid:04X} {:?}", cfg.skipped());
                assert!(!cfg.uses(49));
                let outputs = cfg.assignments.routing[&usage];
                assert!(
                    matches!(outputs,[Some(Output::Program(a)),Some(Output::Program(b))] if a!=b)
                );
                assert!(cfg.skipped().is_empty(), "{pid:04X} {:?}", cfg.skipped());
            }
        }
        Ok(())
    }
    #[test]
    fn local_profiles_cover_standard_inputs_regardless_of_onboard_memory() -> Result<()> {
        let mut coverage = BTreeMap::new();
        for p in PRODUCTS.values() {
            if !linkable(p, p.family == "Mouse") {
                continue;
            }
            let mut set = Profiles::default();
            let keys = &mut set.entries.get_mut(&set.selected).unwrap()[0];
            for b in &p.layout().buttons {
                if usage(p, b).is_some() {
                    keys.insert(b.id.clone(), assigned(ActionKind::Shortcut, 5));
                }
            }
            let cfg = Config::linked(p, &set, &[], Sources::default())?;
            assert!(!cfg.assignments.is_empty(), "{} {:04X}", p.name, p.pid);
            assert!(!cfg.uses(41));
            assert!(!cfg.uses(0));
            assert!(cfg.includes(p.pid));
            coverage
                .entry(p.family)
                .or_insert_with(std::collections::BTreeSet::new)
                .insert(p.model);
        }
        for (family, models) in [
            ("Mouse", 77),
            ("Keyboard", 70),
            ("Laptop", 41),
            ("Keypad", 3),
        ] {
            assert!(
                coverage[family].len() >= models,
                "{family}: {}",
                coverage[family].len()
            );
        }
        Ok(())
    }
    #[test]
    fn linked_mouse_uses_the_attached_plate_and_never_intercepts_a_firmware_macro() -> Result<()> {
        let p = &PRODUCTS[&crate::model::WIRED];
        let mut profile = crate::model::Profile::default();
        profile
            .maps
            .insert(64, Binding::new(ActionKind::MacroRepeat));
        profile.macro_names.insert(64, "Test".into());
        let macros = [Sequence {
            name: "Test".into(),
            steps: vec![Step::Down(6), Step::Up(6)],
        }];
        let set = project_mouse(&profile);
        let plan = |plate, live| {
            Config::linked(
                p,
                &set,
                &macros,
                Sources {
                    plate: Some(plate),
                    live,
                },
            )
        };
        assert!(plan(12, None)?.uses(30));
        assert!(plan(2, None)?.empty());
        let live = BTreeMap::from([(64, assigned(ActionKind::Shortcut, 33).binding.encode()?)]);
        let cfg = plan(12, Some((crate::model::DOCK, &live)))?;
        assert!(cfg.includes(crate::model::DOCK));
        assert!(cfg.uses(33) && !cfg.uses(30));
        let blocked = BTreeMap::from([(64, Binding::new(ActionKind::MacroRepeat).encode()?)]);
        let unsupported = plan(12, Some((crate::model::DOCK, &blocked)))?;
        assert!(unsupported.empty() && !unsupported.skipped().is_empty());
        assert!(!Config::reviewed(p, Some(&set), &macros)?.uses(30));
        Ok(())
    }
    fn numbered_plate(output: u16) -> Result<Config> {
        numbered_plate_for(0xa7, output)
    }
    fn numbered_plate_for(pid: u16, output: u16) -> Result<Config> {
        let mut set = Profiles::default();
        let layers = set.entries.get_mut(&set.selected).unwrap();
        layers[0].insert(
            "side-2-KEY_2".into(),
            assigned(ActionKind::Shortcut, output),
        );
        layers[1].insert("side-2-KEY_3".into(), assigned(ActionKind::Disabled, 0));
        Config::linked(
            &PRODUCTS[&pid],
            &set,
            &[],
            Sources {
                plate: Some(6),
                live: None,
            },
        )
    }
    #[test]
    fn linked_numbered_plate_uses_physical_buttons_and_leaves_the_keyboard_alone() -> Result<()> {
        use crate::games::{Game, LocalKeys};
        let mouse = numbered_plate(33)?;
        assert!(!mouse.empty() && !mouse.needs_filter());
        assert!(!mouse.uses(31) && !mouse.uses(32) && !mouse.uses(33));
        assert_eq!(mouse.live_buttons.as_ref().unwrap().key_count(), 1);
        assert_eq!(mouse.assigned().len(), 1);
        assert!(
            mouse
                .skipped()
                .iter()
                .any(|label| label.contains("Hypershift"))
        );
        let game = Game {
            program: Some(std::env::temp_dir().join("example")),
            mouse: Some(LocalKeys {
                model: 0xa7,
                profile: Profiles::default().selected,
            }),
            ..Default::default()
        };
        let mut changed = mouse.clone();
        changed.live_buttons = numbered_plate(34)?.live_buttons;
        assert_ne!(mouse.approval(&game)?, changed.approval(&game)?);

        // The keyboard may independently remap its own "2" in the same game.
        let mut set = Profiles::default();
        set.entries.get_mut(&set.selected).unwrap()[0]
            .insert("KEY_2".into(), assigned(ActionKind::Disabled, 0));
        let board = Config::linked(&PRODUCTS[&0x203], &set, &[], Sources::default())?;
        let both = board.with_mouse(mouse.clone())?;
        assert!(both.needs_filter() && both.uses(31));
        assert!(both.includes(0x203) && both.includes(0xa7));
        assert_eq!(both.live_buttons, mouse.live_buttons);
        Ok(())
    }
    fn simulated_link(path: &str) -> Result<Session> {
        let mut config = numbered_plate(33)?;
        config.live_dpi = Some((0xa7, [1600; 2]));
        config.bind_input(
            0xa7,
            crate::catalog::units::Unit::new(0xa7, b"mouse", 1),
            None,
        )?;
        Ok(Session {
            pid: 0xa7,
            game: "Game".into(),
            profile: "Playing".into(),
            path: std::env::temp_dir().join(path),
            activation: config.activation(false, false),
            config,
            stream: None,
            typing: false,
            active: None,
            filter_claim: None,
            legacy_host: None,
            legacy: None,
            dpi_lease: None,
            button_lease: None,
        })
    }
    #[test]
    fn a_workspace_switch_preserves_physical_leases_but_releases_a_mixed_plan() -> Result<()> {
        let mut link = simulated_link("player")?;
        link.active = Some((
            Target {
                window: 71,
                app: "player".into(),
            },
            None,
        ));
        let (_, buttons, _) = link.local_buttons().unwrap().focus.unwrap();
        let crate::catalog::sensitivity::Trigger::Focus(_, dpi, _) =
            link.local_sensitivity(None).unwrap().trigger
        else {
            panic!()
        };
        assert!(!link.config.needs_filter());
        assert!(link.suspend_desktop()? && link.active());
        assert!(buttons.upgrade().is_some() && dpi.upgrade().is_some());
        // Do not run the hardware subset of a combined approval after
        // another workspace has taken over its keyboard.
        link.config.pairs.push([4, 7]);
        let reviewed = link.config.clone();
        assert!(link.suspend_desktop()? && !link.active());
        assert!(buttons.upgrade().is_none() && dpi.upgrade().is_none());
        assert_eq!(link.config, reviewed);
        Ok(())
    }
    #[cfg(windows)]
    #[test]
    fn a_workspace_switch_reports_a_failed_release_and_revokes_leases() -> Result<()> {
        let mut link = simulated_link("player")?;
        link.config.pairs.push([4, 7]);
        link.active = Some((
            Target {
                window: 72,
                app: "player".into(),
            },
            Some(super::super::windows::Guard::failed_release()),
        ));
        let (_, buttons, _) = link.local_buttons().unwrap().focus.unwrap();
        assert_eq!(
            link.suspend_desktop().unwrap_err().to_string(),
            "Failed release"
        );
        assert!(buttons.upgrade().is_none() && !link.active());
        Ok(())
    }
    #[cfg(windows)]
    #[test]
    fn a_failed_linked_release_revokes_all_leases_before_the_next_game() -> Result<()> {
        let mut links = [
            simulated_link("one")?,
            simulated_link("two")?,
            simulated_link("three")?,
        ];
        let path = links[1].path.clone();
        for (i, session) in links.iter_mut().enumerate() {
            let guard = (i == 0).then(super::super::windows::Guard::failed_release);
            session.active = Some((
                Target {
                    window: i as u64 + 1,
                    app: "game".into(),
                },
                guard,
            ));
            session.dpi_lease = Some(std::sync::Arc::new(()));
            session.button_lease = Some(std::sync::Arc::new(std::sync::atomic::AtomicBool::new(
                true,
            )));
        }
        let error = Session::select_link(&mut links, Some(&path)).unwrap_err();
        assert_eq!(error.to_string(), "Failed release");
        assert!(
            links
                .iter()
                .all(|s| s.active.is_none() && s.dpi_lease.is_none() && s.button_lease.is_none())
        );
        assert_eq!(Session::select_link(&mut links, Some(&path))?, Some(1));
        Ok(())
    }
    #[test]
    fn alt_tab_releases_old_leases_before_switching_and_idle_never_rearms() -> Result<()> {
        let mut links = [simulated_link("a/game")?, simulated_link("b/game")?];
        let paths = links.each_ref().map(|s| s.path.clone());
        let unrelated = std::env::temp_dir().join("other/game");
        for (from, window) in [(0, 0x134), (1, (41u64 << 32) | 0x53)] {
            // Simulate an X11 window ID and an AX process/window pair.
            // The full path disambiguates two identical executable names.
            let selected = Some(paths[from].as_path());
            assert_eq!(Session::select_link(&mut links, selected)?, Some(from));
            links[from].active = Some((
                Target {
                    app: "game".into(),
                    window,
                },
                None,
            ));
            let (_, buttons, _) = links[from].local_buttons().unwrap().focus.unwrap();
            let crate::catalog::sensitivity::Trigger::Focus(_, dpi, _) =
                links[from].local_sensitivity(None).unwrap().trigger
            else {
                panic!()
            };
            for _ in 0..3 {
                assert_eq!(Session::select_link(&mut links, selected)?, Some(from));
                assert!(buttons.upgrade().is_some() && dpi.upgrade().is_some());
                assert!(links[from].local_buttons().is_none());
                assert!(links[from].local_sensitivity(None).is_none());
            }
            // Even a waiting status must not suppress cleanup.
            links[from].typing = from == 1;
            let next = 1 - from;
            assert_eq!(
                Session::select_link(&mut links, Some(&paths[next]))?,
                Some(next)
            );
            assert!(links.iter().all(|s| s.active.is_none()));
            assert!(buttons.upgrade().is_none() && dpi.upgrade().is_none());
        }
        // An unlinked application or an unavailable foreground identity
        // (e.g. a Wayland portal) must never renew the previous lease.
        for path in [Some(unrelated.as_path()), None] {
            links[0].active = Some((
                Target {
                    app: "game".into(),
                    window: 9,
                },
                None,
            ));
            let (_, previous, _) = links[0].local_buttons().unwrap().focus.unwrap();
            for _ in 0..3 {
                assert_eq!(Session::select_link(&mut links, path)?, None);
                assert!(previous.upgrade().is_none());
                assert!(links.iter_mut().all(|s| !s.active()
                    && s.local_buttons().is_none()
                    && s.local_sensitivity(None).is_none()));
            }
        }
        Ok(())
    }
    #[test]
    fn focused_mouse_requests_keep_their_source_in_a_keyboard_session() -> Result<()> {
        use crate::{
            catalog::sensitivity::Trigger, catalog::units::Unit, model::DOCK, pairing::Inventory,
        };
        let mut s = simulated_link("example")?;
        s.pid = 0x203;
        let mut keys = Profiles::default();
        keys.entries.get_mut(&keys.selected).unwrap()[0]
            .insert("KEY_A".into(), assigned(ActionKind::Disabled, 0));
        let mut board = Config::linked(&PRODUCTS[&s.pid], &keys, &[], Sources::default())?;
        board.bind_input(s.pid, Unit::new(s.pid, b"board", 1), None)?;
        let mouse = 0xa8;
        let mut config = numbered_plate_for(mouse, 33)?;
        config.live_dpi = Some((mouse, [1600; 2]));
        s.config = board.with_mouse(config)?;
        s.active = Some((
            Target {
                app: "example".into(),
                window: 1,
            },
            None,
        ));
        assert!(s.local_buttons().is_none() && s.local_sensitivity(None).is_none());
        let mut receiver = crate::simulation::dock([2, 1, 2, 0x5c, 1, 0, 0xa8]);
        let slots = Inventory::read(&mut receiver)?;
        let arrival = Unit::new(DOCK, b"receiver", 2);
        s.config.bind_input(mouse, arrival, Some((mouse, &slots)))?;
        let (_, _, buttons) = s.local_buttons().unwrap().focus.unwrap();
        let Trigger::Focus(_, _, dpi) = s.local_sensitivity(None).unwrap().trigger else {
            panic!()
        };
        assert_eq!(buttons, dpi);
        assert_eq!(dpi.arrival, arrival);
        assert_eq!(dpi.child, Some((mouse, 1, 2)));
        Ok(())
    }

    #[test]
    fn focus_grants_one_button_and_dpi_lease_until_release() -> Result<()> {
        let mut s = simulated_link("example")?;
        let target = Target {
            app: "example".into(),
            window: 10,
        };
        assert!(s.local_buttons().is_none());
        s.active = Some((target.clone(), None));
        let (owner, buttons, _) = s.local_buttons().unwrap().focus.unwrap();
        assert_eq!(owner, target);
        let crate::catalog::sensitivity::Trigger::Focus(_, dpi, _) =
            s.local_sensitivity(None).unwrap().trigger
        else {
            panic!()
        };
        assert!(buttons.upgrade().is_some() && dpi.upgrade().is_some());
        assert!(s.local_buttons().is_none() && s.local_sensitivity(None).is_none());
        buttons
            .upgrade()
            .unwrap()
            .store(false, std::sync::atomic::Ordering::Release);
        let (_, refocused, _) = s.local_buttons().unwrap().focus.unwrap();
        assert!(refocused.upgrade().is_some() && buttons.upgrade().is_none());
        s.release_focus()?;
        assert!(refocused.upgrade().is_none() && dpi.upgrade().is_none());
        s.active = Some((target, None));
        let (_, next, _) = s.local_buttons().unwrap().focus.unwrap();
        assert!(next.upgrade().is_some() && buttons.upgrade().is_none());
        s.stop()?;
        assert!(next.upgrade().is_none());
        Ok(())
    }
    #[test]
    fn reviewed_host_keys_exclude_onboard_and_protected_switches() -> Result<()> {
        let mut models = 0;
        for p in PRODUCTS.values().filter(|p| p.pid == p.model) {
            let mut set = Profiles::default();
            let keys = &mut set.entries.get_mut(&set.selected).unwrap()[0];
            keys.insert("KEY_A".into(), assigned(ActionKind::Shortcut, 5));
            keys.insert("KEY_ESCAPE".into(), assigned(ActionKind::Disabled, 0));
            let cfg = Config::reviewed(p, Some(&set), &[])?;
            assert!(!cfg.uses(41));
            if board(p) {
                let key = p.layout().buttons.iter().find(|b| b.id == "KEY_A").unwrap();
                assert!(available(p, key), "{}", p.name);
                assert!(cfg.uses(4), "{}", p.name);
                assert!(key.accepts_macro(p, false), "{}", p.name);
                models += 1;
            } else {
                assert!(cfg.assignments.is_empty());
            }
            assert!(cfg.assignments.actions.is_empty() || board(p));
        }
        assert!(models >= 70, "{models} boards");
        Ok(())
    }
    #[test]
    fn macro_content_is_part_of_review_and_unreachable_assignments_do_not_intercept() -> Result<()>
    {
        let p = &PRODUCTS[&0x203];
        let mut set = Profiles::default();
        let keys = set.entries.get_mut(&set.selected).unwrap();
        let mut a = assigned(ActionKind::MacroRepeat, 1);
        a.name = Some("Custom".into());
        keys[0].insert("KEY_A".into(), a);
        keys[1].insert("KEY_D".into(), assigned(ActionKind::Shortcut, 5));
        keys[0].insert("KEY_B".into(), assigned(ActionKind::Shortcut, 5));
        let empty = Config::reviewed(p, Some(&set), &[])?;
        assert!(empty.empty());
        assert_eq!(empty.skipped().len(), 2);
        let seq = |u| Sequence {
            name: "Custom".into(),
            steps: vec![Step::Down(u), Step::Up(u)],
        };
        let cfg = Config::reviewed(p, Some(&set), &[seq(6)])?;
        assert!(cfg.uses(4));
        assert!(!cfg.uses(5) && !cfg.uses(7));
        assert_ne!(cfg, Config::reviewed(p, Some(&set), &[seq(7)])?);
        let entry = &cfg.assigned()[0];
        assert!(entry.literal && entry.text.ends_with("Custom"));
        assert_eq!(
            serde_json::to_vec(cfg.assigned())?,
            serde_json::to_vec(&[&entry.text])?
        );
        Ok(())
    }
    #[test]
    fn a_hardware_fn_switch_dispatches_only_the_selected_f_key_bank() -> Result<()> {
        for pid in [0x02c2, 0x02c4] {
            let p = &PRODUCTS[&pid];
            let mut set = Profiles::default();
            let name = set.selected.clone();
            let keys = set.entries.get_mut(&name).unwrap();
            for n in 1..=12 {
                let id = format!("KEY_F{n}");
                keys[0].insert(id.clone(), assigned(ActionKind::Shortcut, 5));
                keys[1].insert(id, assigned(ActionKind::Shortcut, 6));
            }
            for function in [false, true] {
                if function {
                    set.settings
                        .entry(name.clone())
                        .or_default()
                        .entry(pid)
                        .or_default()
                        .insert(
                            "Function Key Primary".into(),
                            crate::catalog::Value::Toggle(true),
                        );
                }
                let config = Config::linked(p, &set, &[], Sources::default())?;
                assert_eq!(config.assigned().len(), 12);
                assert!(config.skipped().is_empty());
                assert_eq!(config.presses(5), function);
                assert_eq!(config.presses(6), !function);
                for key in 58..=69 {
                    assert!(matches!(
                        config.assignments.routing[&key],
                        [Some(Output::Program(_)), None]
                    ));
                }
            }
            set.settings.clear();
            set.entries.get_mut(&name).unwrap()[1]
                .insert("KEY_F1".into(), assigned(ActionKind::HyperShift, 0));
            let config = Config::linked(p, &set, &[], Sources::default())?;
            assert!(!config.uses(58));
            assert_eq!(config.skipped().len(), 1);
        }
        Ok(())
    }

    #[test]
    fn legacy_function_row_keeps_native_and_custom_banks_separate() -> Result<()> {
        let p = &PRODUCTS[&0x233];
        let mut set = Profiles::default();
        let name = set.selected.clone();
        let keys = set.entries.get_mut(&name).unwrap();
        keys[0].insert("KEY_D".into(), assigned(ActionKind::HyperShift, 0));
        keys[0].insert("KEY_F2".into(), assigned(ActionKind::Shortcut, 5));
        keys[1].insert("KEY_F2".into(), assigned(ActionKind::Shortcut, 6));
        let first = Config::reviewed(p, Some(&set), &[])?;
        assert_eq!(first.assignments.routing.get(&59).unwrap()[1], None);
        let title = "Function Key Primary";
        set.preferences.entry(name).or_default().insert(
            preference_key("Customize", title, title),
            Preference::Choice("Multimedia Keys".into()),
        );
        let second = Config::reviewed(p, Some(&set), &[])?;
        assert!(
            second
                .assignments
                .routing
                .get(&59)
                .unwrap()
                .iter()
                .all(Option::is_some)
        );
        assert!(
            second
                .assigned()
                .iter()
                .any(|label| label.text.starts_with("Hypershift + F2"))
        );
        assert!(
            second
                .assigned()
                .iter()
                .any(|label| label.text.starts_with("F2"))
        );
        Ok(())
    }
}

#[cfg(test)]
mod wheels {
    use super::*;
    use crate::{
        bindings::Binding,
        catalog::PRODUCTS,
        game_keys::{assignments::validate, pointer::Button},
    };
    #[test]
    fn pulse_guard_distinguishes_wheels_from_buttons() -> Result<()> {
        let a = Assignment {
            binding: Binding::new(ActionKind::HyperShift),
            name: None,
        };
        let p = &PRODUCTS[&0x50];
        let held = crate::catalog::onboard::local::desktop::held_chord(&Sequence {
            name: "Hold".into(),
            steps: vec![crate::bindings::Step::Buttons(3)],
        })
        .unwrap();
        let macro_action = Assignment {
            binding: Binding::new(ActionKind::MacroRepeat),
            name: Some(held.name.clone()),
        };
        for (id, valid) in [
            ("RightClick", true),
            ("ScrollButton", true),
            ("ScrollUp", false),
            ("RepeatScrollRight", false),
        ] {
            let b = p.layout().buttons.iter().find(|b| b.id == id).unwrap();
            assert_eq!(validate(p, b, false, &a, &[]).is_ok(), valid);
            assert!(validate(p, b, true, &a, &[]).is_err());
            assert_eq!(
                validate(p, b, false, &macro_action, std::slice::from_ref(&held)).is_ok(),
                valid
            );
        }
        let mut table = Table::default();
        assert!(
            table
                .add(Button::Up as u8, false, "Up", &macro_action, &[held], None)
                .is_err()
        );
        assert!(table.is_empty() && table.actions.is_empty());
        let mut s = State::default();
        s.routing
            .outputs
            .insert(Button::Up as u8, [Some(Output::Program(0)), None]);
        assert_eq!(s.scroll(false, 30, 120), Change::Consume);
        assert_eq!(s.routing.residual, [30, 0]);
        assert_eq!(s.scroll(true, 120, 120), Change::Pass);
        assert_eq!(s.routing.residual, [30, 0]);
        assert_eq!(s.scroll(false, -30, 120), Change::Pass);
        assert_eq!(s.routing.residual, [0, 0]);
        assert_eq!(s.scroll(false, 90, 120), Change::Consume);
        assert_eq!(s.scroll(false, 30, 120), Change::Pass); // Worker absent. Let the native action through.
        assert!(s.routing.held.is_empty());
        assert_eq!(s.routing.residual, [0, 0]);
        Ok(())
    }
}

#[cfg(test)]
mod linked_inputs {
    use super::*;
    use crate::{bindings::Binding, catalog::PRODUCTS};
    fn using(id: &str) -> Profiles {
        let mut set = Profiles::default();
        set.entries.get_mut(&set.selected).unwrap()[0].insert(
            id.into(),
            Assignment {
                binding: Binding::new(ActionKind::Disabled),
                name: None,
            },
        );
        set
    }
    #[test]
    fn keyboard_keypad_and_mouse_share_a_player_only_with_unique_sources() -> Result<()> {
        let board =
            |pid, key| Config::linked(&PRODUCTS[&pid], &using(key), &[], Sources::default());
        let keyboard = board(0x203, "KEY_A")?;
        let keypad = board(0x22b, "KEY_2")?;
        let mouse = board(0x53, "KEY_1")?;
        let combined = keyboard
            .clone()
            .with_keyboard(keypad.clone())?
            .with_mouse(mouse.clone())?;
        for (index, (usage, pid)) in [(4, 0x203), (31, 0x22b), (30, 0x53)]
            .into_iter()
            .enumerate()
        {
            assert!(combined.includes(pid));
            assert_eq!(combined.owners.get(&usage), Some(&pid));
            assert_eq!(
                combined.assignments.routing[&usage][0],
                Some(Output::Program(index))
            );
        }
        assert_eq!(combined.assigned().len(), 3);
        assert_eq!(
            combined
                .assigned_by_device()
                .map(|(model, _)| model)
                .collect::<Vec<_>>(),
            [0x203, 0x22b, 0x53].map(|pid| PRODUCTS[&pid].model),
        );
        assert!(combined.travel.is_none() && combined.live_dpi.is_none());
        assert!(
            keyboard
                .clone()
                .with_keyboard(board(0x203, "KEY_B")?)
                .is_err()
        );
        assert!(
            keyboard
                .clone()
                .with_keyboard(board(0x22b, "KEY_1")?)?
                .with_mouse(mouse)
                .is_err()
        );
        assert!(board(0x203, "KEY_2")?.with_keyboard(keypad).is_err());
        let empty = Config::linked(
            &PRODUCTS[&0x22b],
            &Profiles::default(),
            &[],
            Sources::default(),
        )?;
        let only = keyboard.with_keyboard(empty)?;
        assert!(!only.includes(0x22b));
        Ok(())
    }

    #[test]
    fn input_approval_tracks_ports_and_slots_and_running_plan_tracks_replugs() -> Result<()> {
        use crate::{
            catalog::units::Unit,
            games::{Game, LocalKeys},
            model::DOCK,
            pairing::Inventory,
        };
        let pid = 0xe8;
        let game = Game {
            mouse: Some(LocalKeys {
                model: PRODUCTS[&pid].model,
                profile: "Default".into(),
            }),
            local_dpi: true,
            program: Some(std::env::temp_dir().join("app.exe")),
            ..Game::new_link()
        };
        let mut plan = Config {
            live_dpi: Some((pid, [1600; 2])),
            ..Default::default()
        };
        plan.assignments.profiles.push((pid, "Default".into()));
        let via = |location: &[u8], arrival, slots| -> Result<Config> {
            let mut config = plan.clone();
            let mut radio = crate::simulation::dock(slots);
            let inventory = Inventory::read(&mut radio)?;
            config.bind_input(
                pid,
                Unit::new(DOCK, location, arrival),
                Some((pid, &inventory)),
            )?;
            Ok(config)
        };
        let awake = [2, 1, 0, 0xe8, 0, 255, 255];
        let first = via(b"left", 1, awake)?;
        let replugged = via(b"left", 2, awake)?;
        let approval = first.approval(&game)?;
        let mut packaged = game.clone();
        let full_name = "Fixture.Collection_1.2.3.4_x64__8abcdefgh1234";
        packaged.program = Some(std::env::temp_dir().join(full_name).join("app.exe"));
        let plain = first.approval(&packaged)?;
        packaged.package = Some(crate::games::installed::PackageApp {
            aumid: "Fixture.Collection_8abcdefgh1234!Game".into(),
            full_name: full_name.into(),
        });
        let reviewed = first.approval(&packaged)?;
        assert_ne!(plain, reviewed);
        packaged.package.as_mut().unwrap().aumid.push('B');
        assert_ne!(reviewed, first.approval(&packaged)?);
        assert_ne!(first, replugged);
        assert_eq!(approval, replugged.approval(&game)?);
        assert_ne!(approval, plan.approval(&game)?);
        assert_ne!(approval, via(b"right", 1, awake)?.approval(&game)?);
        assert_ne!(
            approval,
            via(b"left", 1, [2, 0, 255, 255, 1, 0, 0xe8])?.approval(&game)?
        );
        assert!(via(b"left", 1, [2, 0, 0, 0xe8, 0, 255, 255]).is_err());
        assert!(
            plan.bind_input(pid, Unit::new(0x203, b"board", 1), None)
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn two_keypads_change_layers_and_release_held_actions_independently() -> Result<()> {
        let keypad = |pid: u16, modifier: &str, target: &str| {
            let mut set = using(target);
            let rows = set.entries.get_mut("Default").unwrap();
            rows[0].insert(
                modifier.to_owned(),
                Assignment {
                    binding: Binding::new(ActionKind::HyperShift),
                    name: None,
                },
            );
            let mut binding = Binding::new(ActionKind::Shortcut);
            binding.value = 9;
            rows[1].insert(
                target.to_owned(),
                Assignment {
                    binding,
                    name: None,
                },
            );
            Config::linked(&PRODUCTS[&pid], &set, &[], Sources::default())
        };
        let config =
            keypad(0x22b, "KEY_1", "KEY_2")?.with_keyboard(keypad(0x244, "KEY_3", "KEY_4")?)?;
        let layered = config.layered_sources();
        let mut r = Routing {
            outputs: config.assignments.routing,
            owners: config.owners,
            ..Default::default()
        };
        let command = |u, i| {
            let Some(Output::Program(id)) = r.outputs[&u][i] else {
                panic!("Expected action")
            };
            id
        };
        let (a, b, c, d) = (
            command(31, 0),
            command(31, 1),
            command(33, 0),
            command(33, 1),
        );
        assert_eq!(
            layered,
            BTreeMap::from([(a, 0x22b), (b, 0x22b), (c, 0x244), (d, 0x244)])
        );
        let press = |index| Some((Change::Consume, Some(index)));
        let held = Some((Change::Consume, None));
        assert_eq!(r.route(30, true), held);
        assert_eq!(r.route(31, true), press(b));
        assert_eq!(r.route(33, true), press(c));
        assert_eq!(r.route(32, true), held);
        assert_eq!(r.route(30, false), held);
        assert_eq!(r.route(31, false), press(b));
        assert_eq!(r.route(33, false), press(c));
        assert_eq!(r.route(31, true), press(a));
        assert_eq!(r.route(33, true), press(d));
        assert_eq!(r.route(32, false), held);
        assert_eq!(r.route(31, false), press(a));
        assert_eq!(r.route(33, false), press(d));
        assert!(r.held.is_empty() && r.shifts.is_empty());
        Ok(())
    }

    #[test]
    fn multiple_snap_tap_rules_cannot_change_their_activation_conditions() -> Result<()> {
        let pair = |pair, gaming_only| Config {
            pairs: vec![pair],
            gaming_only,
            ..Default::default()
        };
        let a = pair([4, 7], None);
        let b = pair([20, 8], None);
        assert_eq!(a.clone().with_keyboard(b)?.pairs, [[4, 7], [20, 8]]);
        assert!(a.clone().with_keyboard(pair([4, 8], None)).is_err());
        assert!(a.with_keyboard(pair([20, 8], Some(0x203))).is_err());
        Ok(())
    }

    #[test]
    fn mixed_review_separates_input_paths_and_rejects_shared_keys() -> Result<()> {
        let board = |key| Config::reviewed(&PRODUCTS[&0x203], Some(&using(key)), &[]);
        let pad = Config::reviewed(&PRODUCTS[&0x53], Some(&using("KEY_1")), &[])?;
        assert!(board("KEY_1")?.with_mouse(pad.clone()).is_err());
        let both = board("KEY_A")?.with_mouse(pad)?;
        assert!(both.includes(0x203) && both.includes(0x53));
        assert!(both.uses(4) && both.uses(30));
        if super::super::device_scoped() {
            assert!(both.warning(true).contains("/dev/uinput"));
            #[cfg(target_os = "linux")]
            {
                assert_eq!(both.owners.get(&4), Some(&0x203));
                assert_eq!(both.owners.get(&30), Some(&0x53));
            }
        } else {
            assert!(both.warning(true).contains("keyboards"));
        }
        assert_eq!(both.assignments.routing[&30][0], Some(Output::Program(1)));
        Ok(())
    }
}
