//! Inter-device bindings are ordinary function keys on the device. The
//! matching action lives in this computer's shortcut library. Only Save
//! persists it. On Wayland a proposed shortcut needs desktop approval first.
use super::*;
use crate::ui::assignment::Extra;
use eframe::egui;

#[derive(Default)]
pub(super) struct Inline {
    pub(super) panel: Option<Extra>,
    pub(super) sound: sound::Picker,
    pub(super) link: Option<Link>,
    previous: Option<Link>,
    mouse6_target: Option<u16>,
    sequence: Option<String>,
    method: Playback,
    original_macro: Option<(String, Playback)>,
    picker: Option<launch::Picker>,
    block: Option<text::Block>,
    programs: apps::Picker,
    maps: keymaps::Picker,
    slot: Option<Slot>,
    scene: Option<(crate::studio::Output, String)>,
    pub(super) error: Option<String>,
    pub(super) rejected_combo: Option<Combined>,
}

impl Inline {
    pub(super) fn pending_content(&self) -> bool {
        self.rejected_combo.is_some()
            || self.sound.changed
            || self.maps.changed()
            || self.picker.as_ref().is_some_and(launch::Picker::has_text)
            || self
                .block
                .as_ref()
                .is_some_and(|b| *b != text::Block::default())
            || self.slot.is_some()
            || self.sequence.as_ref().is_some_and(|s| {
                self.original_macro
                    .as_ref()
                    .is_none_or(|(name, method)| name != s || *method != self.method)
            })
            || self.previous.is_some()
            || self.scene.is_some()
    }
    pub(super) fn proposed(&self) -> bool {
        self.link.is_some()
    }
    // A named local macro is inert on devices with no macro bank. Never
    // persist the proposed function key before the desktop has approved it.
    fn macro_draft(&self, binding: &Binding) -> Option<crate::product::Assignment> {
        let link = self.link.as_ref()?;
        let Destination::Macro { name, method, .. } = &link.action else {
            return None;
        };
        if self.unfinished() || link.chord.binding() != *binding {
            return None;
        }
        let (kind, count) = method.pair();
        Some(crate::product::Assignment {
            binding: Binding {
                kind,
                count,
                value: 0,
                ..Default::default()
            },
            name: Some(name.clone()),
        })
    }
    pub(super) fn unfinished(&self) -> bool {
        self.panel.is_some()
            || self.picker.is_some()
            || self.block.is_some()
            || self.error.is_some()
            || self
                .link
                .as_ref()
                .is_some_and(|l| !sensitivity::can_bind(&l.action, l.chord))
    }
}
impl State {
    pub(in crate::ui) fn unapproved_macro(
        &self,
        binding: &Binding,
    ) -> Option<crate::product::Assignment> {
        self.awaiting_approval()
            .then(|| self.inline.macro_draft(binding))?
    }
}
pub(super) fn next_chord(
    links: &[Link],
    library: &Library,
    unavailable: &BTreeSet<Chord>,
    held: bool,
) -> Option<Chord> {
    choose_chord(links, library, unavailable, held, false)
}
fn choose_chord(
    links: &[Link],
    library: &Library,
    unavailable: &BTreeSet<Chord>,
    held: bool,
    reserve_all: bool,
) -> Option<Chord> {
    let mut used = BTreeSet::new();
    for b in library.profiles.iter().flat_map(|p| p.maps.values()).chain(
        library.products.values().flat_map(|set| {
            set.entries
                .values()
                .flatten()
                .flat_map(|layer| layer.values().map(|a| &a.binding))
        }),
    ) {
        if matches!(b.kind, ActionKind::Shortcut | ActionKind::TurboKey)
            && let Ok(usage) = u8::try_from(b.value)
        {
            used.insert(Chord {
                usage,
                mods: b.mods,
            });
        }
    }
    let reserved = library
        .macros
        .iter()
        .flat_map(|m| &m.steps)
        .filter_map(|step| match step {
            Step::Down(k) | Step::Up(k) => Some(*k),
            _ => None,
        })
        .collect::<BTreeSet<_>>();
    [0, 3, 5, 7]
        .into_iter()
        .flat_map(|mods| (104..=115).map(move |usage| Chord { mods, usage }))
        .filter(|key| !held || key.mods == 0)
        .find(|key| {
            !unavailable.contains(key)
                && !used.contains(key)
                && (!reserve_all || !used.iter().chain(unavailable).any(|k| k.usage == key.usage))
                && !links.iter().any(|l| l.conflicts(*key, reserve_all))
                && !reserved.contains(&key.usage)
                && crate::catalog::onboard::local::supports_key(key.usage)
        })
}

fn mouse6_conflict(links: &[Link], binding: &Binding, target: Option<u16>) -> Option<Chord> {
    if !matches!(binding.kind, ActionKind::Shortcut | ActionKind::TurboKey) {
        return None;
    }
    links.iter().find_map(|link| {
        let Destination::MouseButton6 { model } = link.action else {
            return None;
        };
        (link.enabled
            && u16::from(link.chord.usage) == binding.value
            && (target != Some(model) || *binding != link.chord.binding()))
        .then_some(link.chord)
    })
}

fn reserved_message(key: Chord) -> String {
    format!(
        "{} and its modifier combinations are reserved for Mouse Button 6. Choose a different key or disable that App Shortcut.",
        key.label()
    )
}

impl App {
    fn free_chord(&self, action: &Destination) -> Option<Chord> {
        let held = matches!(
            action,
            Destination::Text(_)
                | Destination::Keymap {
                    action: MapAction::Hold(_),
                    ..
                }
                | Destination::Combined(_)
                | Destination::MouseButton6 { .. }
                | Destination::Macro { .. }
                | Destination::Sensitivity {
                    action: Adjustment::Clutch(_) | Adjustment::OnTheFly,
                    ..
                }
        );
        let mut unavailable = self.shortcuts.unavailable.clone();
        if matches!(
            action,
            Destination::MouseButton6 { .. }
                | Destination::Sensitivity {
                    action: Adjustment::OnTheFly,
                    ..
                }
        ) {
            // Hardware can contain key assignments absent from the local library.
            for b in self
                .snap
                .bindings
                .values()
                .filter_map(Binding::from_report)
                .chain(self.product.current_button_binding())
            {
                if matches!(b.kind, ActionKind::Shortcut | ActionKind::TurboKey)
                    && let Ok(usage) = u8::try_from(b.value)
                {
                    unavailable.insert(Chord { usage, mods: 0 });
                }
            }
        }
        for output in self
            .global_links()
            .iter()
            .map(|l| &l.action)
            .chain([action])
        {
            if let Destination::Combined(c) = output {
                for mods in [0, 3, 5, 7] {
                    unavailable.insert(Chord {
                        mods,
                        usage: c.keyboard.value as u8,
                    });
                }
            }
        }
        choose_chord(
            self.global_links(),
            &self.library,
            &unavailable,
            held,
            matches!(action, Destination::MouseButton6 { .. }),
        )
    }
    pub(in crate::ui) fn reset_assignment_link(&mut self) {
        self.shortcuts.inline = Inline::default();
    }
    pub(in crate::ui) fn drop_launch_target(&mut self, files: &[std::path::PathBuf]) -> bool {
        let picker = if self.desk.assignment || self.product.assigning() {
            self.shortcuts.inline.picker.as_mut()
        } else if self.page == Screen::Shortcuts {
            self.shortcuts
                .editing
                .as_mut()
                .and_then(|d| d.picker.as_mut())
        } else {
            None
        };
        let Some(p) = picker else {
            return false;
        };
        if let [path] = files {
            p.file(path);
        } else if !files.is_empty() {
            self.info("Drop one local application.");
        }
        true
    }
    pub(super) fn shortcut_title(&self, a: &Destination) -> String {
        match a {
            Destination::Profile { model, slot, scene } => {
                let name = if *model == WIRED {
                    self.library.onboard.get(&slot.id)
                } else {
                    self.library
                        .products
                        .get(model)
                        .and_then(|p| p.onboard.get(&slot.id))
                };
                let device = games::device_name(*model);
                let profile = name.unwrap_or(&slot.label);
                if let Some((_, light)) = scene {
                    format!("{device} · {profile} + {light}")
                } else {
                    format!("{device} · {profile}")
                }
            }
            Destination::Mic(action) => tr(action.name()).into(),
            Destination::Speakers(action) => self.sound_title(*action),
            Destination::Mixer(id) => self.mixer_shortcut_name(*id),
            Destination::AudioEq(a) => format!(
                "{} · {}",
                games::device_name(a.target.pid),
                notice(a.choice.label())
            ),
            Destination::GlobalBrightness(action) => brightness::label(*action).into(),
            Destination::Combined(c) => combined::title(c),
            Destination::MouseButton6 { .. } => tr("Mouse Button 6").into(),
            Destination::Sensitivity { model, action } => sensitivity::label(*model, *action),
            Destination::Backlight { model, action } => {
                format!("{} · {}", games::device_name(*model), tr(action.name()))
            }
            Destination::Cycle { model, backward } => format!(
                "{} · {}",
                games::device_name(*model),
                if *backward {
                    tr("Cycle down")
                } else {
                    tr("Cycle up")
                }
            ),
            Destination::Room(choice) => choice.label(),
            Destination::Lighting { name, .. } => trf!("Lighting · {0}", name),
            Destination::Keymap { action, .. } => notice(action.label()),
            Destination::Macro { name, .. } => name.clone(),
            Destination::Launch(a) => a.label(),
            Destination::Text(block) => block.label(),
        }
    }
    fn button_link(&self, b: &Binding) -> Option<&Link> {
        if b.kind != ActionKind::Shortcut {
            return None;
        }
        self.global_links()
            .iter()
            .find(|l| l.enabled && l.chord.binding() == *b)
    }
    pub(in crate::ui) fn website_for_button(&self, b: &Binding) -> Option<String> {
        match &self.button_link(b)?.action {
            Destination::Launch(Launch::Website(url)) => Some(url.clone()),
            _ => None,
        }
    }
    pub(in crate::ui) fn linked_action(&self, b: &Binding) -> Option<String> {
        self.button_link(b).map(|l| self.shortcut_title(&l.action))
    }
    pub(in crate::ui) fn propose(&mut self, action: Destination) -> Option<Binding> {
        let chord = self
            .global_links()
            .iter()
            .find(|l| {
                l.enabled
                    && l.action == action
                    && !self.shortcuts.registry.errors.contains_key(&l.chord)
            })
            .map(|l| l.chord);
        self.reset_assignment_link();
        if let Some(key) = chord {
            return Some(key.binding());
        }
        if self.global_links().len() < 64
            && let Some(chord) = self.free_chord(&action)
        {
            self.shortcuts.inline.link = Some(Link {
                chord,
                action,
                enabled: true,
            });
            Some(chord.binding())
        } else {
            self.shortcuts.inline.error = Some("Choose a free key in App Shortcuts first.".into());
            None
        }
    }

    pub(in crate::ui) fn back_to_assignment(&mut self) {
        let link = self.shortcuts.inline.previous.take();
        self.reset_assignment_link();
        self.shortcuts.inline.link = link;
    }
    pub(in crate::ui) fn start_extra(&mut self, action: Extra) {
        if action == Extra::Audio && self.pending.is_none() {
            self.refresh_speakers();
        }
        let mut old = std::mem::take(&mut self.shortcuts.inline);
        self.shortcuts.inline.previous = old.link.take().or(old.previous);
        let draft = &mut self.shortcuts.inline;
        draft.panel = Some(action);
        match action {
            Extra::Text => draft.block = Some(Default::default()),
            Extra::Launch => draft.picker = Some(Default::default()),
            _ => {}
        }
    }
    // The hardware binding is always a normal function key. The Clutch
    // action and its DPI are stored in the existing App Shortcuts library.
    pub(in crate::ui) fn software_clutch_default(pid: u16) -> Option<Adjustment> {
        let sensor = Sensor::new(pid)?;
        let field = crate::panels::sensitivity(sensor.model)?;
        let step = field.input_step.map(i32::from).unwrap_or(field.step).max(1);
        let dpi =
            (field.min + ((800_i32.clamp(field.min, field.max) - field.min) / step) * step) as u16;
        let action = Adjustment::Clutch([dpi; 2]);
        sensor.accepts(action).then_some(action)
    }
    fn clutch_link(model: u16, link: &Link) -> bool {
        link.enabled
            && matches!(&link.action, Destination::Sensitivity {
                model: target, action: Adjustment::Clutch(_)
            } if *target == model)
    }
    pub(in crate::ui) fn software_clutch_binding(&self, model: u16, current: &Binding) -> bool {
        self.shortcuts
            .inline
            .link
            .iter()
            .chain(self.global_links())
            .any(|link| Self::clutch_link(model, link) && link.chord.binding() == *current)
    }
    pub(super) fn fly_link(model: u16, link: &Link) -> bool {
        link.enabled
            && matches!(
                link.action,
                Destination::Sensitivity { model: target, action: Adjustment::OnTheFly }
                    if target == model
            )
    }
    pub(in crate::ui) fn software_fly_binding(&self, model: u16, current: &Binding) -> bool {
        self.shortcuts
            .inline
            .link
            .iter()
            .chain(self.global_links())
            .any(|link| Self::fly_link(model, link) && link.chord.binding() == *current)
    }
    pub(in crate::ui) fn propose_software_fly(
        &mut self,
        p: &crate::catalog::Product,
    ) -> Option<Binding> {
        if !cfg!(any(windows, target_os = "macos"))
            || !Sensor::new(p.pid).is_some_and(|sensor| {
                sensor.model == p.model && sensor.accepts(Adjustment::OnTheFly)
            })
        {
            return None;
        }
        self.propose(Destination::Sensitivity {
            model: p.model,
            action: Adjustment::OnTheFly,
        })
    }
    // Only the selected local profile is being edited. A chord assigned on
    // another profile does not make this one ready.
    fn saved_shortcut_buttons(&self, p: &crate::catalog::Product, chord: Chord) -> Vec<String> {
        let layers = self
            .library
            .products
            .get(&p.model)
            .and_then(|set| set.entries.get(&set.selected));
        let mut buttons = Vec::new();
        if let Some(layers) = layers {
            let binding = chord.binding();
            for (layer, assignments) in layers.iter().enumerate() {
                for input in &p.layout().buttons {
                    if assignments
                        .get(&input.id)
                        .is_some_and(|a| a.binding == binding)
                    {
                        buttons.push(if layer == 1 {
                            format!("{} (Hypershift)", crate::i18n::input_caption(&input.label))
                        } else {
                            crate::i18n::input_caption(&input.label)
                        });
                    }
                }
            }
        }
        buttons
    }
    pub(in crate::ui) fn software_fly_card(&mut self, ui: &mut Ui, p: &crate::catalog::Product) {
        let Some(sensor) = Sensor::new(p.pid) else {
            return;
        };
        let Some(field) = crate::panels::sensitivity(sensor.model) else {
            return;
        };
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 4.;
            let enabled = sensitivity::fly_enabled(self, p.model);
            let mut requested = enabled;
            ui.horizontal_wrapped(|ui| {
                ui.add_enabled_ui(self.scene_ready(), |ui| {
                    field_switch(ui, &mut requested, tr("ON-THE-FLY SENSITIVITY"));
                });
                crate::ui::style::FeatureDisclosure::fly().show(ui);
            });
            if requested != enabled {
                let mut next = self.library.clone();
                let profiles = next.products.entry(p.model).or_default();
                profiles.preferences.entry(profiles.selected.clone()).or_default().insert(
                    sensitivity::FLY_ENABLED.into(), crate::product::Preference::Toggle(requested),
                );
                // Changing a shortcut preference must not change the mouse.
                if self.update_library(next) && !requested {
                    #[cfg(any(windows, target_os = "macos"))]
                    self.stop_fly();
                }
            }
            let enabled = sensitivity::fly_enabled(self, p.model);
            caption(ui, tr("Hold the assigned mouse button and scroll to adjust DPI."));
            if enabled && self.fly_shared_source(sensor) {
                caption(
                    ui,
                    tr("Wheel adjustment requires one mouse input source. Disconnect other pointers or use DPI up and down."),
                );
            } else {
                caption(ui, tr(sensitivity::WHEEL_SCOPE));
            }
            ui.add_space(10.);
            ui.label(tr("DPI step"));
            let current = sensitivity::fly_step(self, p.model);
            let steps = sensitivity::fly_steps(p.model);
            let choice = ui.add_enabled_ui(enabled && !self.fly_controls_pid(p.pid), |ui| {
                crate::ui::hardware::numeric_choices(ui, &steps, 500, Some(current as u16), "DPI")
            }).inner;
            if let Some(step) = choice {
                let mut next = self.library.clone();
                let profiles = next.products.entry(p.model).or_default();
                profiles.preferences.entry(profiles.selected.clone()).or_default().insert(
                    sensitivity::FLY_STEP.into(), crate::product::Preference::Number(i32::from(step)),
                );
                self.update_library(next);
            }
            caption(ui, trf!("{0}–{1} DPI · Live adjustment only", field.min, field.max));
            ui.add_space(14.);
            self.software_fly_live_row(ui, p, true);
            ui.add_space(10.);
            ui.separator();
            ui.add_space(8.);
            let links = self.global_links().iter()
                .filter(|link| Self::fly_link(p.model, link))
                .collect::<Vec<_>>();
            let has_shortcut = !links.is_empty();
            let mut assigned = false;
            for link in links {
                ui.horizontal_wrapped(|ui| {
                    ui.label(tr("Shortcut"));
                    ui.label(RichText::new(link.chord.label()).color(GREEN));
                });
                let buttons = self.saved_shortcut_buttons(p, link.chord);
                if !buttons.is_empty() {
                    assigned = true;
                    caption(ui, trf!("Saved buttons · {0}", buttons.join(", ")));
                }
                if let Some(error) = self.shortcuts.registry.errors.get(&link.chord) {
                    ui.colored_label(Color32::LIGHT_RED, notice(error));
                }
            }
            if !assigned {
                ui.add_space(8.);
                let label = if has_shortcut { tr("No button assignments found.") } else { tr("Button assignment required") };
                ui.label(RichText::new(label).strong().color(GREEN));
                caption(ui, trf!("Select a mouse button in {0}, choose {2} under {1}, and save the assignment.", tr("Customize"), tr("Mouse Function"), tr("On-the-fly Sensitivity")));
            }
        });
    }
    pub(in crate::ui) fn fly_stage_row_available(&self, p: &crate::catalog::Product) -> bool {
        Self::software_fly_card_available(p)
            && self.hardware.readings.iter().any(|(c, result, _)| {
                matches!(c, crate::catalog::Control::Stages { .. })
                    && matches!(result, Ok(crate::catalog::Value::Stages { .. }))
            })
    }
    pub(in crate::ui) fn software_fly_live_row(
        &mut self,
        ui: &mut Ui,
        p: &crate::catalog::Product,
        stage_row: bool,
    ) {
        let Some(sensor) = Sensor::new(p.pid) else {
            return;
        };
        let Some(field) = crate::panels::sensitivity(sensor.model) else {
            return;
        };
        let enabled = sensitivity::fly_enabled(self, p.model);
        if stage_row {
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(egui::vec2(30., 30.), egui::Sense::hover());
                ui.painter()
                    .circle_filled(r.center(), 15., crate::ui::style::EDGE);
                ui.painter().text(
                    r.center(),
                    egui::Align2::CENTER_CENTER,
                    "0",
                    egui::FontId::proportional(14.),
                    crate::ui::style::INK,
                );
                ui.label(tr("DPI 0 · Live sensitivity"));
            });
        }
        let live = self.fly_live(p);
        let scope = self.sensitivity_scope(sensor);
        let separate = live.is_some_and(|[x, y]| x != y);
        let ready = enabled
            && scope.is_some()
            && live.is_some()
            && !separate
            && self.scene_ready()
            && !self.fly_controls_pid(p.pid);
        let before = live.map(|v| v[0]).unwrap_or(field.min as u16);
        // Invalidate a drag and its commit when either identity changes,
        // including a slot replaced with another profile at the same DPI.
        let identity = scope.as_ref().map(|s| {
            (
                s.unit,
                s.slot,
                &s.profile,
                s.key.as_ref().map(|k| (&k.label, k.identity)),
            )
        });
        let id = ui.id().with(("fly-live-dpi", p.pid, identity, live));
        let mut dpi = ui.data_mut(|d| d.get_temp::<u16>(id)).unwrap_or(before);
        if !ui.input(|i| i.pointer.primary_down() || i.pointer.primary_released()) {
            dpi = before;
        }
        ui.push_id(id, |ui| {
            ui.add_enabled_ui(ready, |ui| {
                crate::ui::sensitivity::preference(ui, field, &mut dpi);
            });
        });
        let commit = id.with("commit");
        if ready && ui.is_enabled() {
            ui.data_mut(|d| d.insert_temp(id, dpi));
        } else {
            ui.data_mut(|d| {
                d.remove_temp::<u16>(id);
                d.remove_temp::<(u64, u16, u16)>(commit);
            });
        }
        if ready
            && ui.is_enabled()
            && crate::ui::hardware::completed_edit(ui, commit, before, dpi).is_some()
            && let Some(scope) = scope.as_ref()
            && let Some(request) = self.fly_manual(p, scope, [before; 2], [dpi; 2])
        {
            self.send(Job::Sensitivity(request));
        }
        if let Some([x, y]) = live.filter(|_| separate) {
            caption(ui, format!("X {x} DPI · Y {y} DPI"));
        } else if live.is_none() || scope.is_none() {
            caption(ui, tr("Read controls on the same mouse first"));
            if enabled
                && self.hardware.selected == Some(p.pid)
                && self.hardware.connected.contains(&p.pid)
                && ui.is_enabled()
                && primary(
                    ui,
                    tr("Read controls"),
                    self.scene_ready() && !self.hardware.pending_read(p.pid),
                )
            {
                self.send(Job::Inspect(p.pid));
            }
        }
    }
    fn fly_live(&self, p: &crate::catalog::Product) -> Option<[u16; 2]> {
        if self.hardware.selected != Some(p.pid) || self.catalog_preview(p.pid) {
            return None;
        }
        self.hardware.readings.iter().find_map(|(c, result, _)| {
            if matches!(c, crate::catalog::Control::Dpi { .. })
                && let Ok(crate::catalog::Value::Dpi(x, y)) = result
            {
                return Some([*x, *y]);
            }
            None
        })
    }
    fn fly_manual(
        &self,
        p: &crate::catalog::Product,
        scope: &sensitivity::Scope,
        old: [u16; 2],
        target: [u16; 2],
    ) -> Option<crate::catalog::sensitivity::Request> {
        let sensor = Sensor::new(p.pid)?;
        if !self.scene_ready()
            || !sensitivity::fly_enabled(self, p.model)
            || self.fly_controls_pid(p.pid)
            || self.fly_live(p) != Some(old)
            || old[0] != old[1]
            || self.sensitivity_scope(sensor).as_ref() != Some(scope)
        {
            return None;
        }
        Some(crate::catalog::sensitivity::Request {
            sensor,
            action: Adjustment::OnTheFly,
            trigger: crate::catalog::sensitivity::Trigger::Manual(old, target),
            expected: Some(scope.slot),
            expected_key: scope.key.clone(),
        })
    }
    fn clutch_preference_key() -> String {
        crate::product::preference_key("Customize", "Sensitivity Clutch", "App Shortcut")
    }
    fn clutch_links(&self, p: &crate::catalog::Product) -> Vec<Link> {
        let Some(sensor) = Sensor::new(p.pid) else {
            return Vec::new();
        };
        self.global_links().iter().filter(|link| {
            Self::clutch_link(p.model, link)
                && matches!(link.action, Destination::Sensitivity { action, .. } if sensor.accepts(action))
        }).cloned().collect()
    }
    fn preferred_clutch(&self, p: &crate::catalog::Product, links: &[Link]) -> Option<Link> {
        let key = Self::clutch_preference_key();
        let saved = self
            .library
            .products
            .get(&p.model)
            .and_then(|profiles| profiles.preferences.get(&profiles.selected))
            .and_then(|prefs| prefs.get(&key));
        let selected = if let Some(crate::product::Preference::Number(usage)) = saved {
            links
                .iter()
                .find(|link| i32::from(link.chord.usage) == *usage)
        } else {
            None
        };
        selected.or_else(|| links.first()).cloned()
    }
    pub(in crate::ui) fn propose_software_clutch(
        &mut self,
        p: &crate::catalog::Product,
    ) -> Option<Binding> {
        let action = Self::software_clutch_default(p.pid)?;
        if let Some(link) = self.preferred_clutch(p, &self.clutch_links(p)) {
            self.reset_assignment_link();
            if let Some(error) = self.shortcuts.registry.errors.get(&link.chord) {
                self.shortcuts.inline.error = Some(error.clone());
                return None;
            }
            return Some(link.chord.binding());
        }
        self.propose(Destination::Sensitivity {
            model: p.model,
            action,
        })
    }
    pub(in crate::ui) fn software_clutch_card(&mut self, ui: &mut Ui, p: &crate::catalog::Product) {
        let Some(default) = Self::software_clutch_default(p.pid) else {
            return;
        };
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(crate::i18n::uppercase(tr("Sensitivity Clutch")))
                    .size(15.)
                    .color(GREEN),
            );
            crate::ui::style::FeatureDisclosure::UNOFFICIAL_SOFTWARE_BETA.show(ui);
            let (rect, _) = ui.allocate_exact_size(vec2(16., 16.), Sense::hover());
            help(
                ui,
                rect.center(),
                tr("Keep UnSynapsed running to use this shortcut."),
            );
        });
        caption(
            ui,
            tr(
                "Hold the assigned mouse button to temporarily change DPI. Release it to restore your previous DPI.",
            ),
        );
        ui.add_space(6.);
        let links = self.clutch_links(p);
        let mut selected = self.preferred_clutch(p, &links);
        if links.len() > 1 {
            let before = selected.clone();
            ui.label(tr("Shortcut for new assignments in this profile"));
            ComboBox::from_id_salt("clutch-shortcut")
                .width(ui.available_width().min(280.))
                .selected_text(
                    selected
                        .as_ref()
                        .map_or_else(|| tr("Select").to_string(), |l| l.chord.label()),
                )
                .show_ui(ui, |ui| {
                    for link in &links {
                        ui.selectable_value(&mut selected, Some(link.clone()), link.chord.label());
                    }
                });
            if selected != before
                && let Some(link) = &selected
            {
                let mut next = self.library.clone();
                let profiles = next.products.entry(p.model).or_default();
                profiles
                    .preferences
                    .entry(profiles.selected.clone())
                    .or_default()
                    .insert(
                        Self::clutch_preference_key(),
                        crate::product::Preference::Number(i32::from(link.chord.usage)),
                    );
                if !self.update_library(next) {
                    selected = before;
                }
            }
        }
        let original = selected.as_ref().map_or(
            Destination::Sensitivity {
                model: p.model,
                action: default,
            },
            |l| l.action.clone(),
        );
        let chord = selected
            .as_ref()
            .map(|l| l.chord)
            .or_else(|| self.free_chord(&original));
        let Some(chord) = chord else {
            caption(ui, tr("Choose a free key in App Shortcuts first."));
            return;
        };
        let profile = self
            .library
            .products
            .get(&p.model)
            .map(|s| s.selected.as_str())
            .unwrap_or("Default");
        let id = ui.make_persistent_id(("software-clutch", p.pid, profile, chord.usage));
        let mut draft = ui
            .data(|d| d.get_temp::<(Destination, Destination)>(id))
            .filter(|(saved, _)| *saved == original)
            .map_or_else(|| original.clone(), |(_, draft)| draft);
        let saved = ui.push_id(id, |ui| {
            let valid = sensitivity::card_editor(ui, &mut draft, chord)
                && matches!(draft, Destination::Sensitivity { action, .. }
                    if Sensor::new(p.pid).is_some_and(|s| s.accepts(action)));
            let enabled = valid && (selected.is_none() || draft != original);
            ui.add_space(10.);
            ui.separator();
            ui.add_space(5.);
            let buttons = self.saved_shortcut_buttons(p, chord);
            if buttons.is_empty() {
                let label = if selected.is_some() { tr("No button assignments found.") } else { tr("Button assignment required") };
                ui.label(RichText::new(label).strong().color(GREEN));
                if selected.is_some() {
                    caption(ui, trf!("Select a mouse button in {0}, choose {2} under {1}, and save the assignment.", tr("Customize"), tr("Mouse Function"), tr("DPI clutch")));
                } else {
                    caption(ui, trf!("Save the clutch settings, then select a mouse button in {0}, choose {2} under {1}, and save the assignment.", tr("Customize"), tr("Mouse Function"), tr("DPI clutch")));
                }
            } else {
                caption(ui, trf!("Saved buttons · {0}", buttons.join(", ")));
            }
            ui.add_space(6.);
            if selected.is_some() {
                caption(ui, format!("{} · {}", tr("Shortcut"), chord.label()));
                caption(ui, tr("Editing this shortcut affects every button and profile that uses it."));
            } else {
                caption(ui, trf!("Save adds {0} to App Shortcuts. Any keyboard can trigger it while UnSynapsed runs.", chord.label()));
            }
            let save_clicked = ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                primary(ui, tr("SAVE"), enabled)
            }).inner;
            if let Some(error) = self.shortcuts.registry.errors.get(&chord) {
                ui.colored_label(Color32::LIGHT_RED, notice(error));
            }
            if !valid {
                return false;
            }
            if save_clicked {
                let saved = if let Some(selected) = &selected {
                    let mut next = self.global_links().to_vec();
                    if let Some(link) = next.iter_mut().find(|l| **l == *selected) {
                        link.action = draft.clone();
                        Link::valid(&next) && self.save_global_links(next)
                    } else {
                        false
                    }
                } else {
                    let mut next = self.global_links().to_vec();
                    // Recheck the key at commit, using the actual edited action.
                    if self.free_chord(&draft) == Some(chord) {
                        next.push(Link { chord, action: draft.clone(), enabled: true });
                        self.commit_new_links(next, None)
                    } else {
                        self.info("The shortcut list changed. Choose the action again.");
                        false
                    }
                };
                if saved {
                    ui.data_mut(|d| d.remove::<(Destination, Destination)>(id));
                    return true;
                }
            }
            false
        }).inner;
        // No write on draw, slider movement, or device/profile switch.
        if !saved {
            ui.data_mut(|d| d.insert_temp(id, (original, draft)));
        }
    }
    pub(in crate::ui) fn assignment_actions(
        &mut self,
        ui: &mut Ui,
        local: bool,
        model: u16,
        current: &Binding,
        software_clutch: bool,
    ) -> Option<Binding> {
        if self
            .shortcuts
            .inline
            .link
            .as_ref()
            .is_some_and(|l| l.chord.binding() != *current)
        {
            self.reset_assignment_link();
        }
        let mut chosen = None;
        let mut binding = None;
        if let Some(panel) = self.shortcuts.panel() {
            heading(ui, tr(panel.label()));
            match panel {
                Extra::DesktopMacro => {
                    chosen = self.desktop_macro_picker(ui);
                }
                Extra::Profiles => {
                    let targets = self
                        .stored_choices()
                        .into_iter()
                        .filter(|s| s.model == model)
                        .collect::<Vec<_>>();
                    let native = !local
                        && crate::catalog::onboard::MODELS
                            .get(&model)
                            .is_some_and(|s| s.slots > 1 && s.navigation.contains('S'));
                    if targets.is_empty() {
                        caption(
                            ui,
                            tr("Store profiles on the device to choose one by name."),
                        );
                    } else {
                        let actions = self.destinations();
                        let draft = &mut self.shortcuts.inline;
                        let selected = targets.iter().find(|s| {
                            draft
                                .slot
                                .as_ref()
                                .is_some_and(|slot| slot.matches(&s.slot))
                        });
                        ComboBox::from_id_salt("profile-target")
                            .width(ui.available_width())
                            .truncate()
                            .selected_text(
                                selected.map_or(tr("Choose a profile"), |s| s.name.as_str()),
                            )
                            .show_ui(ui, |ui| {
                                for dest in &targets {
                                    let title = trf!("{0} · Slot {1}", dest.name, dest.slot.id);
                                    ui.selectable_value(
                                        &mut draft.slot,
                                        Some(dest.slot.clone()),
                                        title,
                                    );
                                }
                            });
                        with_lighting(ui, &mut draft.scene, &actions);
                        let hardware = native && draft.scene.is_none();
                        if hardware {
                            caption(
                                ui,
                                tr("This device can switch to the slot with UnSynapsed closed."),
                            );
                        } else {
                            caption(
                                ui,
                                tr("UnSynapsed must be running to activate this shortcut."),
                            );
                        }
                        let selected = targets.iter().find(|s| {
                            draft
                                .slot
                                .as_ref()
                                .is_some_and(|slot| slot.matches(&s.slot))
                        });
                        let light_ok = draft.scene.as_ref().is_none_or(|(output, title)| {
                            actions.iter().any(|(d, _)| {
                                matches!(
                                    d,
                                    Destination::Lighting { target, name }
                                        if target == output && name == title
                                )
                            })
                        });
                        if primary(ui, tr("Use profile"), light_ok && selected.is_some())
                            && let Some(target) = selected
                        {
                            if hardware {
                                let mut b = Binding::new(ActionKind::ProfileSlot);
                                b.value = target.slot.id.into();
                                binding = Some(b);
                            } else {
                                chosen = Some(Destination::Profile {
                                    model,
                                    slot: target.slot.clone(),
                                    scene: draft.scene.clone(),
                                });
                            }
                        }
                    }
                }
                Extra::App => {
                    let linked = self.preferred_application(model);
                    binding = self.shortcuts.inline.programs.show(
                        ui,
                        PRODUCTS.get(&model).is_some_and(|p| p.family == "Keyboard"),
                        &linked,
                        current,
                    );
                }
                Extra::Windows => {
                    for item in windows_choices(local) {
                        if ui
                            .selectable_label(*current == item.binding, item.label)
                            .clicked()
                        {
                            binding = Some(item.binding);
                        }
                    }
                }
                Extra::Audio => {
                    chosen = self.sound_picker(ui, current);
                }
                Extra::GlobalBrightness => {
                    caption(
                        ui,
                        tr(
                            "Adjust all available Chroma outputs. Each turn changes live brightness by 1%. Saved profiles stay unchanged.",
                        ),
                    );
                    let available = !self.brightness_targets().is_empty();
                    if !available {
                        caption(ui, tr("Connect a supported lighting device first."));
                    }
                    for action in backlight::Action::ALL {
                        if ui
                            .add_enabled(available, Button::new(brightness::label(action)))
                            .clicked()
                        {
                            chosen = Some(Destination::GlobalBrightness(action));
                        }
                    }
                }
                Extra::Brightness => {
                    for action in backlight::Action::ALL {
                        if ui.button(tr(action.name())).clicked() {
                            chosen = Some(Destination::Backlight { model, action });
                        }
                    }
                }
                Extra::Text => {
                    if let Some(mut block) = self.shortcuts.inline.block.take() {
                        block.editor(ui);
                        let conflict = self
                            .global_links()
                            .iter()
                            .any(|l| l.enabled && l.chord == playback::PASTE);
                        if conflict {
                            caption(
                                ui,
                                tr("Remove the shortcut assigned to Paste in App Shortcuts first."),
                            );
                        }
                        if primary(ui, tr("Use text"), block.valid() && !conflict) {
                            chosen = Some(Destination::Text(block));
                        } else {
                            self.shortcuts.inline.block = Some(block);
                        }
                    }
                }
                Extra::Launch => {
                    if let Some(target) = launch::choose(ui, &mut self.shortcuts.inline.picker) {
                        chosen = Some(Destination::Launch(target));
                    } else if self.shortcuts.inline.picker.is_none() {
                        self.reset_assignment_link();
                    }
                }
                Extra::Keymap => {
                    let previous = self
                        .shortcuts
                        .inline
                        .previous
                        .as_ref()
                        .or_else(|| {
                            self.global_links()
                                .iter()
                                .find(|l| l.chord.binding() == *current)
                        })
                        .map(|l| l.action.clone());
                    let profile = self
                        .library
                        .products
                        .get(&crate::catalog::onboard::joystick::PID);
                    chosen = self
                        .shortcuts
                        .inline
                        .maps
                        .show(ui, profile, previous.as_ref());
                }
                Extra::Devices | Extra::Lighting => {
                    caption(ui, tr("Choose an action. UnSynapsed must be running."));
                    let mut found = false;
                    for (action, title) in
                        self.destinations()
                            .into_iter()
                            .filter(|(action, _)| match panel {
                                Extra::Lighting => matches!(
                                    action,
                                    Destination::Lighting { .. } | Destination::Room(_)
                                ),
                                _ => !matches!(action, Destination::Macro { .. }),
                            })
                    {
                        found = true;
                        if ui.button(title).clicked() {
                            chosen = Some(action);
                        }
                    }
                    if matches!(panel, Extra::Devices) {
                        // Mouse Button 6 is offered by Mouse Function only. That
                        // picker checks the input route and reuses this model's
                        // trigger without exposing it on unrelated devices.
                        let mut available = self
                            .global_links()
                            .iter()
                            .filter(|l| {
                                l.enabled
                                    && !l.mouse6()
                                    && !self.shortcuts.registry.errors.contains_key(&l.chord)
                            })
                            .peekable();
                        if available.peek().is_some() {
                            ui.separator();
                            heading(ui, tr("APP SHORTCUTS"));
                        }
                        for l in available {
                            let title = self.shortcut_title(&l.action);
                            found = true;
                            if ui
                                .button(format!("{title} · {}", l.chord.label()))
                                .clicked()
                            {
                                binding = Some(l.chord.binding());
                            }
                        }
                    }
                    if !found {
                        caption(
                            ui,
                            match panel {
                                Extra::Lighting => tr("Save a lighting scene first."),
                                _ => tr(
                                    "Connect a device with a stored profile, or save a lighting scene.",
                                ),
                            },
                        );
                    }
                }
            }
        }
        if let Some(action) = chosen {
            binding = self.propose(action);
        } else if binding.is_some() {
            self.reset_assignment_link();
        }
        if current.kind.is_macro()
            && self.shortcuts.panel().is_none()
            && !local
            && binding.is_none()
            && small(ui, tr(Extra::DesktopMacro.label()))
                .on_hover_text(tr(
                    "Run this macro on the computer instead of using a hardware macro slot.",
                ))
                .clicked()
        {
            self.select_desktop_macro(
                if self.page == Screen::Product {
                    self.product.draft_macro()
                } else {
                    self.local_macro.clone()
                },
                Playback::from_binding(current),
            );
        }
        if matches!(current.kind, ActionKind::Profile | ActionKind::ProfileSlot)
            && self.shortcuts.panel().is_none()
            && small(ui, tr("Specific profile…")).clicked()
        {
            self.start_extra(Extra::Profiles);
        }
        let shown = binding.as_ref().unwrap_or(current);
        let hide_clutch = software_clutch
            && self.shortcuts.panel().is_none()
            && self.software_clutch_binding(model, shown);
        let hide_fly = !local
            && model != WIRED
            && self.shortcuts.panel().is_none()
            && self.software_fly_binding(model, shown);
        if !hide_clutch
            && !hide_fly
            && let Some(l) = &mut self.shortcuts.inline.link
        {
            sensitivity::editor(ui, &mut l.action, l.chord);
        }
        // Keep the drawer's route for Save, including an unsaved-changes
        // confirmation. A local-only input cannot emit the hardware trigger.
        self.shortcuts.inline.mouse6_target =
            (!local && playback::Session::supports_button6()).then_some(model);
        if hide_clutch || hide_fly {
            // The ordinary assignment drawer must not grow a second editor.
            // Keep real registration errors and the existing Save transaction.
            if hide_fly {
                caption(ui, tr("Hold a button and scroll to adjust DPI."));
                caption(ui, tr(sensitivity::WHEEL_SCOPE));
            }
            if let Some(link) = &self.shortcuts.inline.link {
                caption(
                    ui,
                    trf!(
                        "Save adds {0} to App Shortcuts. Any keyboard can trigger it while UnSynapsed runs.",
                        link.chord.label()
                    ),
                );
            } else {
                caption(
                    ui,
                    format!(
                        "{} · {}",
                        tr("Shortcut"),
                        crate::bindings::key_name(shown.value as u8)
                    ),
                );
                caption(ui, tr("Keep UnSynapsed running to use this shortcut."));
            }
            if let Some(error) = self.shortcuts.inline.error.as_ref().or_else(|| {
                self.button_link(binding.as_ref().unwrap_or(current))
                    .and_then(|l| self.shortcuts.registry.errors.get(&l.chord))
            }) {
                ui.colored_label(Color32::LIGHT_RED, notice(error));
            }
            return binding;
        }
        if let Some(l) = &self.shortcuts.inline.link {
            ui.colored_label(GREEN, self.shortcut_title(&l.action));
            #[cfg(target_os = "linux")]
            if crate::hotkeys::wayland::session()
                && l.action.portal_kind().is_some()
                && let Some(e) = self.shortcuts.registry.errors.get(&l.chord)
            {
                if e == crate::hotkeys::wayland::PENDING {
                    caption(ui, notice(e));
                } else {
                    ui.colored_label(Color32::LIGHT_RED, notice(e));
                    if small(ui, tr("Retry Wayland access")).clicked() {
                        self.shortcuts
                            .registry
                            .prepare_portal(&self.wake, BTreeSet::new());
                    }
                }
            }
            if let Destination::Launch(a) = &l.action {
                ui.add(Label::new(a.display()).wrap());
            }
            if l.mouse6() {
                caption(
                    ui,
                    trf!(
                        "Save reserves {0} with all modifiers on every keyboard while this device is connected. Keep UnSynapsed running.",
                        l.chord.label()
                    ),
                );
                #[cfg(target_os = "macos")]
                caption(
                    ui,
                    tr(
                        "Allow Accessibility and Input Monitoring in macOS settings. Games that read only hardware events may ignore it.",
                    ),
                );
                #[cfg(target_os = "linux")]
                caption(
                    ui,
                    tr(
                        "X11 reports this as button 10. Games that read only hardware events may ignore it.",
                    ),
                );
            } else {
                caption(
                    ui,
                    trf!(
                        "Save adds {0} to App Shortcuts. Any keyboard can trigger it while UnSynapsed runs.",
                        l.chord.label()
                    ),
                );
            }
        } else if let Some(key) = mouse6_conflict(
            self.global_links(),
            binding.as_ref().unwrap_or(current),
            self.shortcuts.inline.mouse6_target,
        ) {
            ui.colored_label(Color32::LIGHT_RED, reserved_message(key));
        } else if let Some(link) = self.button_link(binding.as_ref().unwrap_or(current)) {
            let title = self.shortcut_title(&link.action);
            caption(
                ui,
                trf!("App shortcut · {0} · {1}", link.chord.label(), title),
            );
            if let Destination::Launch(action) = &link.action {
                ui.add(Label::new(action.display()).wrap());
                caption(ui, tr("Keep UnSynapsed running to use this shortcut."));
            }
            if link.mouse6() {
                caption(
                    ui,
                    tr(
                        "All modifiers work with this trigger on any keyboard. Keep UnSynapsed running on macOS or X11.",
                    ),
                );
            }
            if let Some(error) = self.shortcuts.registry.errors.get(&link.chord) {
                ui.colored_label(Color32::LIGHT_RED, notice(error));
            }
        }
        if let Some(e) = &self.shortcuts.inline.error {
            ui.colored_label(Color32::LIGHT_RED, notice(e));
        }
        binding
    }
    pub(in crate::ui) fn desktop_method(&self, binding: &Binding) -> Option<Playback> {
        self.global_links().iter().find_map(|l| {
            if let Destination::Macro { method, .. } = l.action
                && l.chord.binding() == *binding
            {
                Some(method)
            } else {
                None
            }
        })
    }
    pub(in crate::ui) fn desktop_macro_name(&self, binding: &Binding) -> Option<&str> {
        if binding.kind != ActionKind::Shortcut {
            return None;
        }
        self.global_links().iter().find_map(|l| {
            if let Destination::Macro { name, .. } = &l.action
                && l.chord.binding() == *binding
            {
                return Some(name.as_str());
            }
            None
        })
    }
    pub(in crate::ui) fn allows_desktop_macro(&self, name: &str) -> bool {
        self.revisions().contains_key(name)
    }
    pub(in crate::ui) fn reopen_desktop_macro(&mut self, b: &Binding, local: Option<&str>) -> bool {
        let selected = if let Some(name) = self.desktop_macro_name(b) {
            Some((name.to_owned(), self.desktop_method(b).unwrap_or_default()))
        } else if let Some(name) = local
            && b.kind.is_macro()
            && (b.kind == ActionKind::MacroQueue
                || (self.allows_desktop_macro(name)
                    && self
                        .library
                        .macros
                        .iter()
                        .find(|s| s.name == name)
                        .is_some_and(|m| m.encode_in(&self.library.macros).is_err())))
        {
            Some((name.to_owned(), Playback::from_binding(b)))
        } else {
            None
        };
        if let Some((name, method)) = selected {
            self.reopen_macro_picker(Some(name), method);
            return true;
        }
        false
    }
    // Reopening a saved draft is not an edit. Only a new choice, a change
    // to playback or a proposed trigger should prompt when leaving.
    pub(in crate::ui) fn reopen_macro_picker(&mut self, name: Option<String>, method: Playback) {
        self.select_desktop_macro(name.clone(), method);
        self.shortcuts.inline.original_macro = name.map(|n| (n, method));
    }
    pub(in crate::ui) fn select_desktop_macro(&mut self, name: Option<String>, method: Playback) {
        self.start_extra(Extra::DesktopMacro);
        self.shortcuts.inline.sequence = name;
        self.shortcuts.inline.method = method;
    }
    fn check_macro_link(
        &self,
        name: &str,
        revision: [u8; 32],
        links: &[Link],
    ) -> anyhow::Result<()> {
        let triggers = links
            .iter()
            .filter(|l| l.enabled)
            .map(|l| l.chord)
            .collect::<Vec<_>>();
        playback::check(name, &self.library.macros, revision, &triggers)
    }
    fn desktop_macro_picker(&mut self, ui: &mut Ui) -> Option<Destination> {
        caption(
            ui,
            tr(
                "Use a saved macro with the active app. Keep UnSynapsed running. No macro slot is required.",
            ),
        );
        let mut pick = self.shortcuts.inline.sequence.take();
        let mut names = self
            .library
            .macros
            .iter()
            .map(|m| m.name.as_str())
            .collect::<Vec<_>>();
        names.sort_by_cached_key(|s| s.to_lowercase());
        if names.is_empty() {
            caption(ui, tr("Create or import a macro first."));
            return None;
        }
        ComboBox::from_id_salt("local-playback")
            .width(ui.available_width())
            .truncate()
            .selected_text(pick.as_deref().unwrap_or(tr("Choose a macro")))
            .show_ui(ui, |ui| {
                for name in names {
                    if ui
                        .selectable_label(pick.as_deref() == Some(name), name)
                        .clicked()
                    {
                        pick = Some(name.to_owned());
                    }
                }
            });
        self.shortcuts.inline.sequence.clone_from(&pick);
        let name = pick?;
        let Some(&revision) = self.revisions().get(&name) else {
            if let Err(e) = playback::revision(&name, &self.library.macros) {
                caption(ui, notice(format!("{e:#}")));
            }
            if ui.link(tr("Edit in My Macros")).clicked() {
                self.configure_macro(Some(name));
            }
            return None;
        };
        if let Some(seq) = self.library.macros.iter().find(|s| s.name == name) {
            use crate::bindings::parts::{Layout, layout};
            let can_hold = if self.page == Screen::Product {
                self.catalog_trigger_can_hold()
            } else {
                !matches!(self.selected, 9 | 10)
            };
            let method = &mut self.shortcuts.inline.method;
            match layout(&seq.steps) {
                Ok(Layout::Sequence) => {
                    *method = Playback::Once;
                    ui.colored_label(GREEN, tr("One command per press"));
                }
                Ok(Layout::Phased) => {
                    *method = Playback::Once;
                    ui.colored_label(GREEN, tr("Press, hold and release"));
                    if !can_hold {
                        caption(ui, tr("Choose a control that can be held."));
                        return None;
                    }
                }
                _ => {
                    if !can_hold && matches!(*method, Playback::Held | Playback::Toggle) {
                        *method = Playback::Once;
                    }
                    playback_editor(ui, method, can_hold, can_hold, true);
                    if *method == Playback::Queue {
                        caption(ui, tr("Queued macros run in order."));
                    }
                }
            }
            caption(
                ui,
                trf!(
                    "{0} rows · Review the shortcut again after editing this macro.",
                    seq.steps.len()
                ),
            );
        }
        #[cfg(target_os = "linux")]
        if crate::hotkeys::wayland::session() {
            caption(ui, tr(crate::hotkeys::wayland::NOTICE));
        } else {
            caption(
                ui,
                tr("Unicode text replaces the clipboard and pastes with Ctrl+V."),
            );
        }
        if ui.link(tr("Configure Macros")).clicked() {
            self.configure_macro(Some(name));
            return None;
        }
        if primary(ui, tr("Use macro"), true) {
            if let Err(e) = self.check_macro_link(&name, revision, self.global_links()) {
                self.shortcuts.inline.error = Some(e.to_string());
                return None;
            }
            return Some(Destination::Macro {
                name,
                revision,
                method: self.shortcuts.inline.method,
            });
        }
        None
    }
    pub(in crate::ui) fn commit_button_link(
        &mut self,
        binding: Option<&Binding>,
        next: Option<Library>,
    ) -> bool {
        if let Some(key) = binding.and_then(|b| {
            mouse6_conflict(self.global_links(), b, self.shortcuts.inline.mouse6_target)
        }) {
            self.info(reserved_message(key));
            return false;
        }
        let Some(link) = self
            .shortcuts
            .inline
            .link
            .clone()
            .filter(|l| Some(&l.chord.binding()) == binding)
        else {
            return next.is_none_or(|lib| self.update_library(lib));
        };
        let mut links = self.global_links().to_vec();
        links.push(link.clone());
        if !sensitivity::can_bind(&link.action, link.chord) {
            self.info(if matches!(link.action, Destination::Sensitivity {action: Adjustment::OnTheFly, ..}) {
                sensitivity::WHEEL_KEYS
            } else {
                "Check the sensitivity value and use a function key without modifiers for a clutch."
            });
            return false;
        }
        if !Link::valid(&links) || self.free_chord(&link.action) != Some(link.chord) {
            self.info("The shortcut list changed. Choose the action again.");
            return false;
        }
        #[cfg(target_os = "linux")]
        if crate::hotkeys::wayland::session()
            && let Some(kind) = link.action.portal_kind()
            && !self.shortcuts.registry.approved(link.chord, kind)
        {
            self.info("Approve the suggested Wayland shortcut before saving.");
            return false;
        }
        if let Destination::Macro { name, revision, .. } = &link.action
            && let Err(e) = self.check_macro_link(name, *revision, &links)
        {
            self.info(e.to_string());
            return false;
        }
        self.commit_new_links(links, next)
    }
    // Reserve the complete set first. A dial can need three independent
    // keys; a conflict on the last must not change either earlier input.
    pub(super) fn commit_new_links(&mut self, links: Vec<Link>, next: Option<Library>) -> bool {
        let original = self.global_links().to_vec();
        if links == original {
            return next.is_none_or(|lib| self.update_library(lib));
        }
        if !links.starts_with(&original) || !Link::valid(&links) {
            self.info("The shortcut list changed. Choose the action again.");
            return false;
        }
        let added = &links[original.len()..];
        for link in added.iter().filter(|l| l.mouse6()) {
            if let Err(e) = playback::Session::check_button6(link.chord) {
                self.info(e.to_string());
                return false;
            }
        }
        let old = self.available_chords();
        let old_mouse = Link::mouse_triggers(&original);
        let mut keys = old.clone();
        keys.extend(added.iter().map(|l| l.chord));
        self.shortcuts
            .registry
            .set_with_mouse(&self.wake, keys, Link::mouse_triggers(&links));
        if let Some((chord, e)) = added.iter().find_map(|l| {
            self.shortcuts
                .registry
                .errors
                .get(&l.chord)
                .cloned()
                .map(|e| (l.chord, e))
        }) {
            self.shortcuts
                .registry
                .set_with_mouse(&self.wake, old, old_mouse);
            self.shortcuts.unavailable.insert(chord);
            self.shortcuts.inline.error =
                Some("Choose the action again to try the next free shortcut.".into());
            self.info(format!(
                "Could not reserve {}. {e} Choose the action again to try the next free shortcut.",
                chord.label()
            ));
            return false;
        }
        if !self.save_global_links(links) {
            self.shortcuts
                .registry
                .set_with_mouse(&self.wake, old, old_mouse);
            return false;
        }
        if next.is_some_and(|lib| !self.update_library(lib)) {
            self.save_global_links(original);
            self.shortcuts
                .registry
                .set_with_mouse(&self.wake, old, old_mouse);
            return false;
        }
        self.reset_assignment_link();
        true
    }
}
pub(super) fn with_lighting(
    ui: &mut Ui,
    scene: &mut Option<(crate::studio::Output, String)>,
    all: &[(Destination, String)],
) {
    let choices = all
        .iter()
        .filter_map(|(action, title)| {
            if let Destination::Lighting { target, name } = action {
                Some(((*target, name.clone()), title))
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    if choices.is_empty() && scene.is_none() {
        return;
    }
    let mut toggle = scene.is_some();
    if ui.checkbox(&mut toggle, tr("Switch lighting")).changed() {
        *scene = if toggle {
            choices.first().map(|(v, _)| v.clone())
        } else {
            None
        };
    }
    if scene.is_none() {
        return;
    }
    let label = choices
        .iter()
        .find_map(|(v, label)| (scene.as_ref() == Some(v)).then_some(label.as_str()))
        .unwrap_or(tr("Scene unavailable"));
    ComboBox::from_id_salt("switch-lighting")
        .width(ui.available_width().min(392.))
        .truncate()
        .selected_text(label)
        .show_ui(ui, |ui| {
            for (v, name) in choices {
                ui.selectable_value(scene, Some(v), name);
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn software_clutch_uses_a_draft_keyboard_trigger_and_no_drawer_editor() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let p = &PRODUCTS[&0x67];
        let binding = app.propose_software_clutch(p).unwrap();
        assert_eq!(binding.kind, ActionKind::Shortcut);
        assert_eq!(binding.mods, 0);
        assert!(app.software_clutch_binding(p.model, &binding));
        assert!(!app.software_clutch_binding(0x91, &binding));
        assert!(binding.encode().is_ok());
        assert!(app.global_links().is_empty());
        let proposed = app.shortcuts.inline.link.clone();
        let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            assert!(
                app.assignment_actions(ui, false, p.model, &binding, true)
                    .is_none()
            );
        });
        for label in [
            "Hold for",
            "Enable X/Y",
            "Sensitivity Clutch",
            "Clutch sensitivity",
        ] {
            assert!(
                !frame.shapes.iter().any(|shape| {
                    matches!(&shape.shape, Shape::Text(t) if t.galley.text().contains(label))
                }),
                "{label}"
            );
        }
        assert!(frame.shapes.iter().any(|shape| {
            matches!(&shape.shape, Shape::Text(t) if t.galley.text().contains("Any keyboard can trigger it"))
        }));
        assert_eq!(app.shortcuts.inline.link, proposed);
        assert!(app.global_links().is_empty());
        assert!(app.pending.is_none());
        app.reset_assignment_link();
        assert!(!app.software_clutch_binding(p.model, &binding));
        let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            ui.set_width(420.);
            app.software_clutch_card(ui, p);
        });
        for label in [
            "SENSITIVITY CLUTCH",
            "Unofficial",
            "Clutch sensitivity",
            "Button assignment required",
        ] {
            assert!(
                frame.shapes.iter().any(|shape| {
                    matches!(&shape.shape, Shape::Text(t) if t.galley.text().contains(label))
                }),
                "{label}"
            );
        }
        assert!(app.global_links().is_empty());
        assert!(app.pending.is_none());
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn software_fly_uses_plain_function_key_and_does_not_save_on_render() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let p = &PRODUCTS[&0x67];
        let binding = app.propose_software_fly(p).unwrap();
        assert_eq!(binding.kind, ActionKind::Shortcut);
        assert_eq!(binding.mods, 0);
        assert!((104..=115).contains(&binding.value));
        assert!(binding.encode().is_ok());
        assert!(app.software_fly_binding(p.model, &binding));
        assert!(!app.software_clutch_binding(p.model, &binding));
        let proposed = app.shortcuts.inline.link.clone();
        let _ = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            assert!(
                app.assignment_actions(ui, false, p.model, &binding, true)
                    .is_none()
            );
        });
        assert_eq!(app.shortcuts.inline.link, proposed);
        assert!(app.global_links().is_empty());
        assert!(app.pending.is_none());
        app.reset_assignment_link();
        assert!(!app.software_fly_binding(p.model, &binding));
        let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            ui.set_width(420.);
            app.software_fly_card(ui, p);
        });
        for label in ["ON-THE-FLY SENSITIVITY", "Unofficial", "DPI step"] {
            assert!(
                frame.shapes.iter().any(|shape| {
                    matches!(&shape.shape, Shape::Text(t) if t.galley.text().contains(label))
                }),
                "{label}"
            );
        }
        assert!(app.global_links().is_empty());
        assert!(app.pending.is_none());
    }

    #[test]
    fn manual_dpi_edits_cannot_follow_a_profile_or_mouse_change() {
        use crate::catalog::{Control, Value, units::Unit};
        use crate::product::Preference;
        let mut app = App::workspace(&Context::default());
        let pid = 0xa8;
        let p = &PRODUCTS[&pid];
        let sensor = Sensor::new(pid).unwrap();
        let control = *p
            .controls
            .iter()
            .find(|c| matches!(c, Control::Dpi { .. }))
            .unwrap();
        let live = Value::Dpi(800, 800);
        let mouse = Unit::new(pid, b"mouse", 1);
        app.hardware.connected.push(pid);
        app.open_product(pid);
        app.hardware.readings = vec![(control, Ok(live), Some(live))];
        let set = app.library.products.entry(p.model).or_default();
        for name in ["Default", "Other"] {
            set.entries.entry(name.into()).or_default();
            set.preferences
                .entry(name.into())
                .or_default()
                .insert(sensitivity::FLY_ENABLED.into(), Preference::Toggle(true));
        }
        assert!(app.sensitivity_scope(sensor).is_none());
        app.hardware.arrivals.insert(pid, mouse);
        assert!(app.sensitivity_scope(sensor).is_none());
        app.switching.observed.insert(pid, 2);
        assert!(app.sensitivity_scope(sensor).is_none());
        let mut key = Slot::named(2, "A");
        key.identity = Some([1; 16]);
        app.switching.identities.insert(pid, key.clone());
        let scope = app.sensitivity_scope(sensor).unwrap();
        let edit = |app: &App| app.fly_manual(p, &scope, [800; 2], [1200; 2]);
        let request = edit(&app).unwrap();
        assert_eq!(request.expected, Some(2));
        assert_eq!(request.expected_key.as_ref(), Some(&key));
        assert!(app.fly_manual(p, &scope, [400; 2], [1200; 2]).is_none());
        app.product.preview = true;
        assert!(app.sensitivity_scope(sensor).is_none() && edit(&app).is_none());
        app.product.preview = false;
        app.library.products.get_mut(&p.model).unwrap().selected = "Other".into();
        assert!(edit(&app).is_none());
        app.library.products.get_mut(&p.model).unwrap().selected = "Default".into();
        app.switching.identities.get_mut(&pid).unwrap().identity = Some([2; 16]);
        assert!(edit(&app).is_none());
        app.switching.identities.insert(pid, key);
        assert!(edit(&app).is_some());
        app.hardware
            .arrivals
            .insert(pid, Unit::new(pid, b"mouse", 2));
        assert!(edit(&app).is_none());
        app.hardware
            .arrivals
            .insert(pid, Unit::new(0x67, b"other", 1));
        assert!(app.sensitivity_scope(sensor).is_none());
        app.hardware.arrivals.insert(pid, mouse);
        app.hardware.connected.push(pid);
        assert!(app.sensitivity_scope(sensor).is_none());
        assert!(app.pending.is_none());
    }

    #[test]
    fn manual_live_dpi_does_not_require_exclusive_wheel_ownership() {
        use crate::catalog::{Control, Value, units::Unit};
        use crate::product::Preference;
        let mut app = App::workspace(&Context::default());
        let pid = 0xcd;
        let p = &PRODUCTS[&pid];
        let dock = crate::model::DOCK;
        let sensor = Sensor::new(pid).unwrap();
        let control = *p
            .controls
            .iter()
            .find(|c| matches!(c, Control::Dpi { .. }))
            .unwrap();
        let live = Value::Dpi(2400, 2400);
        app.hardware.connected.extend([pid, dock, 0x2b4]);
        app.hardware.radios.insert(pid, dock);
        app.hardware.radios.insert(0x2b4, dock);
        app.hardware.shared_dock = true;
        app.hardware
            .arrivals
            .insert(dock, Unit::new(dock, b"dock", 1));
        app.open_product(pid);
        app.hardware.readings = vec![(control, Ok(live), Some(live))];
        app.library
            .products
            .entry(p.model)
            .or_default()
            .preferences
            .entry("Default".into())
            .or_default()
            .insert(sensitivity::FLY_ENABLED.into(), Preference::Toggle(true));
        app.switching.observed.insert(pid, 1);
        app.switching
            .identities
            .insert(pid, Slot::named(1, "Default"));
        assert!(app.fly_shared_source(sensor));
        let scope = app.sensitivity_scope(sensor).unwrap();
        assert_eq!(scope.unit.pid, dock);
        assert!(app.fly_manual(p, &scope, [2400; 2], [2500; 2]).is_some());

        app.hardware
            .arrivals
            .insert(dock, Unit::new(dock, b"dock", 2));
        assert!(app.fly_manual(p, &scope, [2400; 2], [2500; 2]).is_none());
        assert!(app.pending.is_none());
    }

    #[test]
    fn saved_shortcut_labels_follow_the_profile_and_layer() {
        let mut app = App::workspace(&Context::default());
        let p = &PRODUCTS[&0x67];
        let chord = Chord {
            usage: 104,
            mods: 0,
        };
        let button = &p.layout().buttons[0];
        let assignment = crate::product::Assignment {
            binding: chord.binding(),
            name: None,
        };
        let profiles = app.library.products.entry(p.model).or_default();
        profiles.selected = "First".into();
        let layers = profiles
            .entries
            .entry(profiles.selected.clone())
            .or_default();
        layers[0].insert(button.id.clone(), assignment.clone());
        layers[1].insert(button.id.clone(), assignment);
        let label = crate::i18n::input_caption(&button.label);
        assert_eq!(
            app.saved_shortcut_buttons(p, chord),
            [label.clone(), format!("{label} (Hypershift)")]
        );
        assert!(
            app.saved_shortcut_buttons(
                p,
                Chord {
                    usage: 105,
                    mods: 0
                }
            )
            .is_empty()
        );
        app.library.products.get_mut(&p.model).unwrap().selected = "Second".into();
        assert!(app.saved_shortcut_buttons(p, chord).is_empty());
    }

    #[test]
    fn software_clutch_preferred_shortcut_is_scoped_to_the_selected_profile() {
        let mut app = App::workspace(&Context::default());
        let p = &PRODUCTS[&0x67];
        let action = Destination::Sensitivity {
            model: p.model,
            action: App::software_clutch_default(p.pid).unwrap(),
        };
        let links = [104, 105].map(|usage| Link {
            chord: Chord { usage, mods: 0 },
            action: action.clone(),
            enabled: true,
        });
        let profiles = app.library.products.entry(p.model).or_default();
        profiles
            .preferences
            .entry("Other".into())
            .or_default()
            .insert(
                App::clutch_preference_key(),
                crate::product::Preference::Number(105),
            );
        profiles.entries.insert("Other".into(), Default::default());
        assert_eq!(app.preferred_clutch(p, &links), Some(links[0].clone()));
        app.library.products.get_mut(&p.model).unwrap().selected = "Other".into();
        assert_eq!(app.preferred_clutch(p, &links), Some(links[1].clone()));
        assert_eq!(app.preferred_clutch(p, &links[..1]), Some(links[0].clone()));
    }

    #[test]
    fn button6_reuse_needs_the_same_device_and_a_plain_hardware_key() {
        let chord = Chord {
            usage: 104,
            mods: 0,
        };
        let mut links = [Link {
            chord,
            action: Destination::MouseButton6 { model: 0xd3 },
            enabled: true,
        }];
        let plain = chord.binding();
        let target = Some(0xd3);
        assert_eq!(mouse6_conflict(&links, &plain, target), None);
        for other in [Some(WIRED), None] {
            assert_eq!(mouse6_conflict(&links, &plain, other), Some(chord));
        }
        for mods in 1..=15 {
            let modified = Chord { mods, ..chord }.binding();
            assert_eq!(mouse6_conflict(&links, &modified, target), Some(chord));
        }
        let mut turbo = chord.binding();
        turbo.kind = ActionKind::TurboKey;
        assert_eq!(mouse6_conflict(&links, &turbo, target), Some(chord));
        turbo.value += 1;
        assert_eq!(mouse6_conflict(&links, &turbo, target), None);
        links[0].enabled = false;
        assert_eq!(mouse6_conflict(&links, &plain, None), None);
        links[0].enabled = true;
        links[0].action = Destination::Cycle {
            model: WIRED,
            backward: false,
        };
        assert_eq!(mouse6_conflict(&links, &plain, None), None);
    }

    #[test]
    fn button6_reserves_a_whole_unused_key_only_after_review() {
        let mut app = App::workspace(&Context::default());
        let action = Destination::MouseButton6 { model: 0xd3 };
        let proposed = app.propose(action.clone()).unwrap();
        let link = app.shortcuts.inline.link.clone().unwrap();
        assert!(app.global_links().is_empty());
        assert_eq!(proposed.kind, ActionKind::Shortcut);
        assert_eq!(proposed.mods, 0);
        assert_eq!(link.chord.binding(), proposed);
        let links = std::slice::from_ref(&link);
        assert!(Link::valid(links));
        assert_eq!(Link::mouse_triggers(links), BTreeSet::from([link.chord]));
        let other = Link {
            action: Destination::Cycle {
                model: WIRED,
                backward: false,
            },
            chord: Chord {
                mods: 1,
                ..link.chord
            },
            enabled: true,
        };
        assert!(!Link::valid(&[other.clone(), link.clone()]));
        assert!(!Link::valid(&[Link {
            chord: other.chord,
            ..link.clone()
        }]));
        let next = choose_chord(&[other], &app.library, &BTreeSet::new(), true, true).unwrap();
        assert_ne!(next.usage, link.chord.usage);
        assert_ne!(
            next_chord(links, &app.library, &BTreeSet::new(), false)
                .unwrap()
                .usage,
            link.chord.usage
        );
        app.reset_assignment_link();
        assert!(app.shortcuts.inline.link.is_none());
        assert!(app.global_links().is_empty());
        let live = Chord {
            mods: 4,
            ..link.chord
        }
        .binding()
        .encode()
        .unwrap();
        app.snap.bindings.insert(5, live);
        assert_ne!(app.free_chord(&action), Some(link.chord));
    }
    #[test]
    fn cancel_loses_only_the_suggestion_and_conflicting_keys_are_skipped() {
        let ctx = Context::default();
        let mut a = App::workspace(&ctx);
        let action = Destination::Cycle {
            model: WIRED,
            backward: false,
        };
        let first = a.propose(action.clone()).unwrap();
        let proposed = a.shortcuts.inline.link.as_ref().unwrap().chord;
        assert_eq!(proposed.binding(), first);
        a.reset_assignment_link();
        assert!(a.shortcuts.inline.link.is_none());
        assert!(a.global_links().is_empty());
        assert!(a.shortcuts.registry.errors.is_empty());
        a.shortcuts.unavailable.insert(proposed);
        assert_ne!(a.propose(action), Some(first));
        a.shortcuts
            .unavailable
            .extend((104..=115).map(|usage| Chord { mods: 0, usage }));
        assert!(
            a.free_chord(&Destination::Sensitivity {
                model: WIRED,
                action: Adjustment::Clutch([800; 2])
            })
            .is_none()
        );
    }
    #[test]
    fn saved_macro_picker_only_flags_changes_to_the_existing_draft() {
        let mut app = App::workspace(&Context::default());
        app.reopen_macro_picker(Some("Example".into()), Playback::Multiple(3));
        let draft = &mut app.shortcuts.inline;
        assert!(!draft.pending_content());
        draft.method = Playback::Once;
        assert!(draft.pending_content());
        draft.method = Playback::Multiple(3);
        assert!(!draft.pending_content());
        draft.sequence = Some("Another".into());
        assert!(draft.pending_content());
    }
    #[test]
    fn pending_macro_keeps_the_local_name_and_playback_but_not_the_proposed_key() {
        for method in [
            Playback::Once,
            Playback::Multiple(3),
            Playback::Toggle,
            Playback::Held,
            Playback::Queue,
        ] {
            let chord = Chord {
                usage: 104,
                mods: 0,
            };
            let mut inline = Inline {
                link: Some(Link {
                    chord,
                    action: Destination::Macro {
                        name: "Example".into(),
                        revision: [0; 32],
                        method,
                    },
                    enabled: true,
                }),
                ..Default::default()
            };
            let draft = inline.macro_draft(&chord.binding()).unwrap();
            assert_eq!(draft.name.as_deref(), Some("Example"));
            assert_eq!(draft.binding.value, 0);
            assert_eq!(draft.binding.kind, method.pair().0);
            assert_eq!(Playback::from_binding(&draft.binding), method);
            let mut other = chord;
            other.usage += 1;
            assert!(inline.macro_draft(&other.binding()).is_none());
            inline.panel = Some(Extra::DesktopMacro);
            assert!(inline.macro_draft(&chord.binding()).is_none());
        }
    }
    #[test]
    fn back_retains_the_whole_macro_proposal_and_rejects_a_changed_library() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        app.library.macros.push(Sequence {
            name: "Example".into(),
            steps: vec![Step::Text("👍".into())],
        });
        let revision = playback::revision("Example", &app.library.macros).unwrap();
        let target = Destination::Macro {
            name: "Example".into(),
            revision,
            method: Playback::Once,
        };
        let binding = app.propose(target.clone()).unwrap();
        assert_eq!(binding.mods, 0);
        app.start_extra(Extra::Text);
        app.start_extra(Extra::Windows);
        app.back_to_assignment();
        assert_eq!(app.shortcuts.inline.link.as_ref().unwrap().action, target);
        app.library.macros[0].steps = vec![Step::Wheel(true)];
        assert!(!app.commit_button_link(Some(&binding), None));
        assert!(app.global_links().is_empty());
        app.shortcuts
            .unavailable
            .extend((104..=115).map(|usage| Chord { usage, mods: 0 }));
        assert_eq!(app.free_chord(&target), None);
    }
    #[test]
    fn automatic_chords_skip_existing_chords_and_macro_actions() {
        let mut library = Library::default();
        let first = next_chord(&[], &library, &BTreeSet::new(), false).unwrap();
        assert_eq!(first.usage, 104);
        let l = Link {
            chord: first,
            action: Destination::Cycle {
                model: 1,
                backward: false,
            },
            enabled: false,
        };
        let m = Sequence {
            steps: vec![Step::Down(105), Step::Up(105)],
            ..Default::default()
        };
        library.macros.push(m);
        assert_eq!(
            next_chord(&[l], &library, &BTreeSet::new(), false)
                .unwrap()
                .usage,
            106
        );
    }
}
