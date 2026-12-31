//! Inter-device bindings are ordinary function keys on the device. The
//! matching action lives in this computer's shortcut library. Only Save
//! persists it. On Wayland a proposed shortcut needs desktop approval first.
use super::*;
use crate::ui::assignment::Extra;
use eframe::egui;
mod scroll;
mod slider;
pub(super) use scroll::PendingScroll;

#[derive(Default)]
pub(super) struct Inline {
    pub(super) panel: Option<Extra>,
    pub(super) sound: sound::Picker,
    pub(super) link: Option<Link>,
    pub(super) waiting_for_button: bool,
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
            || self.waiting_for_button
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
impl Destination {
    // Use a dedicated function key when the physical press and release
    // matter. Never automatically put another action on a modified variant.
    fn plain_trigger(&self) -> bool {
        matches!(
            self,
            Destination::Text(_)
                | Destination::Hypershift { .. }
                | Destination::Keymap {
                    action: MapAction::Hold(_),
                    ..
                }
                | Destination::Combined(_)
                | Destination::HorizontalScroll { .. }
                | Destination::WheelButton(_)
                | Destination::MouseButton6 { .. }
                | Destination::Macro { .. }
                | Destination::Sensitivity {
                    action: Adjustment::Clutch(_) | Adjustment::OnTheFly,
                    ..
                }
        )
    }
}

#[cfg(target_os = "linux")]
fn skip_unmapped(unavailable: &mut BTreeSet<Chord>, reserved: &BTreeSet<u8>) {
    // An unusable physical key cannot be recovered by adding modifiers.
    for &usage in reserved.range(104..=115) {
        unavailable.extend((0..16).map(|mods| Chord { usage, mods }));
    }
}

pub(super) fn next_chord(
    links: &[Link],
    library: &Library,
    unavailable: &BTreeSet<Chord>,
    held: bool,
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
            // USB bindings keep left and right modifiers separate. Global
            // shortcuts match either side of each modifier.
            used.insert(Chord {
                usage,
                mods: (b.mods & 15) | (b.mods >> 4),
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
                && (!held || !used.iter().chain(unavailable).any(|k| k.usage == key.usage))
                && !links
                    .iter()
                    .any(|l| l.conflicts(*key, held || l.action.plain_trigger()))
                && !reserved.contains(&key.usage)
                && crate::catalog::onboard::local::supports_key(key.usage)
        })
}

// A direct key follows the physical button's hold and release. Offer
// this as an explicit edit only for a single tap. Never simplify a sequence,
// change its timing, or choose another registered shortcut as the output.
fn single_key(steps: &[Step], method: Playback, links: &[Link]) -> Option<Binding> {
    let (&key, &up) = match steps {
        [Step::Down(k), Step::Up(u)] | [Step::Down(k), Step::Delay(_), Step::Up(u)] => (k, u),
        _ => return None,
    };
    if method != Playback::Once
        || key != up
        || !crate::game_keys::assignments::ordinary_key(key)
        || links.iter().any(|l| l.chord.usage == key)
    {
        return None;
    }
    Some(
        Chord {
            usage: key,
            mods: 0,
        }
        .binding(),
    )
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

impl App {
    fn usb_hint(&self, chord: Chord) -> Option<String> {
        #[cfg(target_os = "linux")]
        if self.shortcuts.registry.wayland_source().is_some() {
            return Some(trf!(
                "Only the selected USB device can trigger {0} in this session.",
                chord.label()
            ));
        }
        let _ = chord;
        None
    }
    fn save_hint(&self, chord: Chord, verify_mouse: bool) -> String {
        if let Some(hint) = self.usb_hint(chord) {
            return hint;
        }
        if verify_mouse {
            trf!(
                "Save adds {0} to App Shortcuts after the mouse confirms it. Any keyboard can trigger it while this mouse is connected.",
                chord.label()
            )
        } else {
            trf!(
                "Save adds {0} to App Shortcuts. Any keyboard can trigger it while UnSynapsed runs.",
                chord.label()
            )
        }
    }
}

fn reserved_message(key: Chord) -> String {
    format!(
        "{} and its modifier combinations are reserved for Mouse Button 6. Choose a different key or disable that App Shortcut.",
        key.label()
    )
}

impl App {
    fn free_chord(&self, action: &Destination) -> Option<Chord> {
        self.find_chord(action, None)
    }
    pub(super) fn unavailable_chords(&self) -> BTreeSet<Chord> {
        let mut unavailable = self.shortcuts.unavailable.clone();
        unavailable.extend(self.record_reservations().into_iter().flatten());
        #[cfg(target_os = "linux")]
        if let Some(keys) = self.shortcuts.registry.unavailable_wayland_keys() {
            skip_unmapped(&mut unavailable, keys);
        }
        unavailable
    }
    fn find_chord(&self, action: &Destination, only: Option<Chord>) -> Option<Chord> {
        let held = action.plain_trigger();
        #[cfg(target_os = "linux")]
        let held = held || self.shortcuts.registry.wayland_source().is_some();
        let mut unavailable = self.unavailable_chords();
        // A previously occupied, earlier key can become available during a
        // write. Recheck the chosen trigger, never substitute a different one.
        if let Some(chord) = only {
            unavailable.extend(
                (104..=115)
                    .filter(|&usage| usage != chord.usage)
                    .map(|usage| Chord { usage, mods: 0 }),
            );
        }
        if let Some(pending) = &self.shortcuts.scroll {
            unavailable.insert(pending.link.chord);
        }
        if held {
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
        next_chord(self.global_links(), &self.library, &unavailable, held)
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
            Destination::Local(target) => local::title(
                target,
                self.game_links().iter().find_map(|(id, game)| {
                    (game.shortcut_id() == Some(target.program)).then(|| game.title(id))
                }),
            ),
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
            Destination::NextPad { blade } => pad::title(*blade),
            Destination::CameraView(a) => camera::title(a),
            Destination::AudioEq(a) => format!(
                "{} · {}",
                games::device_name(a.target.pid),
                notice(a.choice.label())
            ),
            Destination::GlobalBrightness(action) => brightness::label(*action).into(),
            Destination::Combined(c) => combined::title(c),
            Destination::MouseButton6 { .. } => tr("Mouse Button 6").into(),
            Destination::HorizontalScroll { right, .. } => assignment::scroll_label(*right),
            Destination::Sensitivity { model, action } => sensitivity::label(*model, *action),
            Destination::WheelButton(button) => button.label(),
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
            Destination::Hypershift { pid } => shift_title(*pid),
            Destination::LocalKeymap { pid, action } => local_map_title(*pid, *action),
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
        self.global_links().iter().find(|l| {
            l.enabled
                && l.chord.binding() == *b
                && l.action
                    .wheel_model()
                    .is_none_or(|model| self.fly_link(model, l))
        })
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
    pub(in crate::ui) fn software_fly_binding(&self, model: u16, current: &Binding) -> bool {
        self.shortcuts
            .inline
            .link
            .iter()
            .chain(self.global_links())
            .any(|link| self.fly_link(model, link) && link.chord.binding() == *current)
    }
    pub(in crate::ui) fn propose_software_fly(
        &mut self,
        p: &crate::catalog::Product,
    ) -> Option<Binding> {
        if !Sensor::new(p.pid)
            .is_some_and(|sensor| sensor.model == p.model && sensor.accepts(Adjustment::OnTheFly))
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
    fn dedicated_fly_buttons(
        &self,
        p: &crate::catalog::Product,
        sensor: Sensor,
        chord: Chord,
    ) -> Vec<String> {
        if self.sensitivity_scope(sensor).is_none() {
            return Vec::new();
        }
        p.layout()
            .buttons
            .iter()
            .flat_map(|input| {
                let id = crate::catalog::buttons::mouse_id(p, &input.input, &input.view);
                [false, true].into_iter().filter_map(move |shift| {
                    let key = u16::from(id?) + 256 * u16::from(shift);
                    let binding = Binding::from_report(self.snap.bindings.get(&key)?)?;
                    (binding == chord.binding()).then(|| {
                        let name = crate::i18n::input_caption(&input.label);
                        if shift {
                            format!("{name} (Hypershift)")
                        } else {
                            name
                        }
                    })
                })
            })
            .collect()
    }

    fn fly_sensor(&self, p: &crate::catalog::Product) -> Option<Sensor> {
        if p.dedicated() {
            let sensor = Sensor::new(self.pid)?;
            if p.model == sensor.model && Self::dedicated_fly_available(sensor.pid) {
                return Some(sensor);
            }
            return None;
        }
        Sensor::new(p.pid)
    }

    /// The dedicated editor can reuse an explicitly configured global
    /// shortcut. Do not publish a new wheel link before a hardware write.
    pub(in crate::ui) fn dedicated_fly_bindings(&self, key: u16) -> Vec<(String, Binding)> {
        if !Self::dedicated_fly_available(self.pid)
            || !route(self.pid).model.has_key(key as u8)
            || matches!(key as u8, 1 | 9 | 10)
            || !assignment::mouse_kind(key, ActionKind::Shortcut)
        {
            return Vec::new();
        }
        let Some(sensor) = Sensor::new(self.pid) else {
            return Vec::new();
        };
        // The global shortcut can outlive this profile's opt-out. Offering
        // it here would put a plain function key on the mouse with no action.
        if !sensitivity::fly_enabled(self, sensor.model) {
            return Vec::new();
        }
        self.global_links()
            .iter()
            .filter(|link| {
                link.enabled
                    && link.action
                        == (Destination::Sensitivity {
                            model: sensor.model,
                            action: Adjustment::OnTheFly,
                        })
                    && sensitivity::can_bind(&link.action, link.chord)
            })
            .map(|link| (link.chord.label(), link.chord.binding()))
            .collect()
    }

    pub(in crate::ui) fn software_fly_card(&mut self, ui: &mut Ui, p: &crate::catalog::Product) {
        let Some(sensor) = self.fly_sensor(p) else {
            return;
        };
        let Some(field) = crate::panels::sensitivity(sensor.model) else {
            return;
        };
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 4.;
            let enabled = sensitivity::fly_enabled(self, p.model);
            let mut requested = enabled;
            crate::ui::style::header_row(ui, |ui| {
                ui.add_enabled_ui(self.scene_ready(), |ui| {
                    field_switch(ui, &mut requested, tr("ON-THE-FLY SENSITIVITY"));
                });
                crate::ui::style::FeatureDisclosure::fly().show_inline(ui);
            });
            if requested != enabled {
                let mut next = self.library.clone();
                let profiles = next.products.entry(p.model).or_default();
                profiles.preferences.entry(profiles.selected.clone()).or_default().insert(
                    sensitivity::FLY_ENABLED.into(), crate::product::Preference::Toggle(requested),
                );
                // Changing a shortcut preference must not change the mouse.
                if self.update_library(next) && !requested {
                    self.stop_fly();
                }
            }
            let enabled = sensitivity::fly_enabled(self, p.model);
            let dedicated = p.dedicated();
            let mappable = dedicated || p.layout().buttons.iter().any(|b| {
                crate::catalog::buttons::physical(p, &b.input, &b.view).is_some()
                    && App::wheel_button_input(p, b, false)
            });
            caption(ui, tr(if mappable {
                "Hold the assigned mouse button and scroll to adjust DPI."
            } else {
                sensitivity::HOLD_KEY
            }));
            if enabled && self.fly_shared_source(sensor) {
                caption(
                    ui,
                    tr("This receiver can’t identify the wheel. Use the DPI slider or DPI up and down."),
                );
            }
            ui.add_space(10.);
            ui.label(tr("DPI step"));
            let current = sensitivity::fly_step(self, p.model);
            let steps = sensitivity::fly_steps(p.model);
            let choice = ui.add_enabled_ui(enabled && !self.fly_controls_pid(sensor.pid), |ui| {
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
            ui.add_space(8.);
            // Keep the live row on the card's own background and inset,
            // so its shared catalog rail aligns with the main DPI rail.
            ui.scope(|ui| {
                ui.set_min_width(ui.available_width());
                let range = trf!("{0}–{1} DPI", field.min, field.max);
                let width = ui.available_width();
                let title = tr("Live sensitivity");
                let measure = |text: &str| ui.painter().layout_no_wrap(
                    text.to_owned(), egui::FontId::proportional(14.), ui.visuals().text_color(),
                ).size().x;
                if measure(title) + measure(&range) + 24. <= width {
                    ui.allocate_ui_with_layout(egui::vec2(width, 22.), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.label(title);
                        ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 22.), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            caption(ui, range);
                        });
                    });
                } else {
                    ui.label(title);
                    caption(ui, range);
                }
                self.software_fly_live_row(ui, p, true);
            });
            ui.add_space(10.);
            ui.separator();
            ui.add_space(8.);
            let links = self.global_links().iter()
                .filter(|link| self.fly_link(p.model, link))
                .cloned()
                .collect::<Vec<_>>();
            let has_shortcut = !links.is_empty();
            let mut assigned = false;
            for link in links {
                let buttons = if dedicated {
                    self.dedicated_fly_buttons(p, sensor, link.chord)
                } else {
                    self.saved_shortcut_buttons(p, link.chord)
                };
                ui.horizontal_wrapped(|ui| {
                    ui.label(tr("Shortcut"));
                    ui.label(RichText::new(link.chord.label()).color(GREEN));
                    if !buttons.is_empty() {
                        caption(ui, trf!("Saved buttons · {0}", buttons.join(", ")));
                    }
                });
                ui.push_id(("wheel-read", link.chord.usage), |ui| self.wheel_read_option(ui, &link));
                #[cfg(any(target_os = "macos", target_os = "linux"))]
                ui.push_id(link.chord.usage, |ui| self.wheel_access_option(ui, &link));
                if !buttons.is_empty() {
                    assigned = true;
                }
                if let Some(error) = self.shortcuts.registry.errors.get(&link.chord) {
                    ui.colored_label(Color32::LIGHT_RED, notice(error));
                }
            }
            if dedicated && !has_shortcut {
                if ui.link(tr("Edit app shortcuts")).clicked() {
                    self.go(Screen::Shortcuts);
                }
                caption(ui, tr(sensitivity::HOLD_KEY));
            } else if !assigned && !mappable {
                caption(ui, tr("This mouse has no verified button mapping. Use a function key in App Shortcuts."));
            } else if !assigned {
                ui.add_space(8.);
                let label = if has_shortcut { tr("No button assignments found.") } else { tr("Button assignment required") };
                ui.label(RichText::new(label).strong().color(GREEN));
                caption(ui, trf!("Select a mouse button in {0}, choose {1} from the action list, and save the assignment.", tr("Customize"), tr("On-the-fly Sensitivity")));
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
        let Some(sensor) = self.fly_sensor(p) else {
            return;
        };
        let Some(field) = crate::panels::sensitivity(sensor.model) else {
            return;
        };
        let enabled = sensitivity::fly_enabled(self, p.model);
        let live = self.fly_live(p);
        let scope = self.sensitivity_scope(sensor);
        let separate = live.is_some_and(|[x, y]| x != y);
        let ready = enabled
            && scope.is_some()
            && live.is_some()
            && !separate
            && self.scene_ready()
            && !self.fly_controls_pid(sensor.pid);
        let before = live.map(|v| v[0]).unwrap_or(field.min as u16);
        // Invalidate a drag and its commit when either identity changes,
        // including a slot replaced with another profile at the same DPI.
        let identity = scope.as_ref().map(|s| {
            (
                s.unit,
                s.plate,
                s.generation,
                s.slot,
                &s.profile,
                s.key.as_ref().map(|k| (&k.label, k.identity)),
            )
        });
        let id = ui.id().with(("fly-live-dpi", sensor.pid, identity, live));
        if let Some(dpi) = slider::live_dpi(ui, id, field, before, ready, live.is_some(), stage_row)
            && let Some(scope) = scope.as_ref()
            && let Some(request) = self.fly_manual(p, scope, [before; 2], [dpi; 2])
        {
            self.send(Job::Sensitivity(request));
        }
        if let Some([x, y]) = live.filter(|_| separate) {
            caption(ui, format!("X {x} DPI · Y {y} DPI"));
        } else if live.is_none() || scope.is_none() {
            caption(ui, tr("Read controls on the same mouse first"));
            if !p.dedicated()
                && enabled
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
        if p.dedicated() {
            let sensor = self.fly_sensor(p)?;
            self.sensitivity_scope(sensor)?;
            let field = crate::panels::sensitivity(sensor.model)?;
            return self
                .snap
                .dpi
                .iter()
                .all(|dpi| (field.min..=field.max).contains(&i32::from(*dpi)))
                .then_some(self.snap.dpi);
        }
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
        let sensor = self.fly_sensor(p)?;
        if !self.scene_ready()
            || !sensitivity::fly_enabled(self, p.model)
            || self.fly_controls_pid(sensor.pid)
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
            power_generation: scope.generation,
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
                    caption(ui, trf!("Select a mouse button in {0}, choose {1} from the action list, and save the assignment.", tr("Customize"), tr("DPI clutch")));
                } else {
                    caption(ui, trf!("Save the clutch settings, then select a mouse button in {0}, choose {1} from the action list, and save the assignment.", tr("Customize"), tr("DPI clutch")));
                }
            } else {
                caption(ui, trf!("Saved buttons · {0}", buttons.join(", ")));
            }
            ui.add_space(6.);
            if selected.is_some() {
                caption(ui, format!("{} · {}", tr("Shortcut"), chord.label()));
                caption(ui, tr("Editing this shortcut affects every button and profile that uses it."));
            } else {
                caption(ui, self.save_hint(chord, false));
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
                    if !local
                        && chosen.is_none()
                        && self.trigger_can_hold()
                        && (self.page != Screen::Product || self.catalog_key_allowed())
                        && let Some(name) = self.shortcuts.inline.sequence.as_deref()
                        && self.revisions().contains_key(name)
                        && let Some(seq) = self.library.macros.iter().find(|s| s.name == name)
                        && let Some(single) = single_key(
                            &seq.steps,
                            self.shortcuts.inline.method,
                            self.global_links(),
                        )
                    {
                        let key = crate::bindings::key_name(single.value as u8);
                        ui.separator();
                        caption(
                            ui,
                            tr(
                                "For a single key, hold the button to hold the key. This replaces the macro assignment and its timing on Save.",
                            ),
                        );
                        if ui
                            .button(trf!("Use keyboard function · {0}", key))
                            .clicked()
                        {
                            binding = Some(single);
                        }
                    }
                }
                Extra::Profiles => {
                    if let Some(target) = self.switch_profile_picker(ui, model) {
                        chosen = Some(Destination::Local(target));
                    }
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
                    let available = !self.brightness_targets().is_empty() || self.has_live_light();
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
                Extra::Sensitivity => {
                    caption(ui, tr("Choose an action. UnSynapsed must be running."));
                    // Resolve the same device as App Shortcuts. Never substitute a
                    // second mouse for an absent or ambiguous sensor. Wheel motion
                    // needs a verified live button, unavailable on these inputs.
                    if let Some(sensor) = self.shortcut_sensor(model) {
                        for action in sensitivity::choices(sensor, self.trigger_can_hold(), false) {
                            if ui.button(notice(action.label())).clicked() {
                                chosen = Some(Destination::Sensitivity { model, action });
                            }
                        }
                        if sensor.accepts(Adjustment::OnTheFly) {
                            caption(
                                ui,
                                tr(
                                    "For on-the-fly sensitivity, assign a key in App Shortcuts and hold it while scrolling.",
                                ),
                            );
                        }
                    } else {
                        caption(
                            ui,
                            tr("Connect one mouse of this model to choose a sensitivity action."),
                        );
                    }
                }
                Extra::Devices | Extra::Lighting => {
                    caption(ui, tr("Choose an action. UnSynapsed must be running."));
                    let mut found = false;
                    if matches!(panel, Extra::Devices)
                        && let Some(target) = self.switch_profile_picker(ui, model)
                    {
                        chosen = Some(Destination::Local(target));
                    }
                    for (action, title) in
                        self.destinations()
                            .into_iter()
                            .filter(|(action, _)| match panel {
                                Extra::Lighting => matches!(
                                    action,
                                    Destination::Lighting { .. } | Destination::Room(_)
                                ),
                                // New mouse-wheel triggers are created only
                                // from a held mouse button. Explicit global
                                // shortcuts remain available below.
                                _ => {
                                    (!matches!(
                                        action,
                                        Destination::Hypershift { .. }
                                            | Destination::Sensitivity {
                                                action: Adjustment::Clutch(_),
                                                ..
                                            }
                                    ) || self.trigger_can_hold())
                                        && !matches!(action, Destination::Macro { .. })
                                        && action.wheel_model().is_none()
                                }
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
                                    && (!matches!(l.action, Destination::Hypershift { .. })
                                        || self.trigger_can_hold())
                                    && !matches!(
                                        l.action,
                                        Destination::WheelButton(_)
                                            | Destination::NextPad { .. }
                                            | Destination::CameraView(_)
                                    )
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
                caption(ui, self.save_hint(link.chord, hide_fly));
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
            self.shortcut_output_preview(ui, l);
            #[cfg(target_os = "linux")]
            if crate::hotkeys::wayland::session()
                && !self.shortcuts.inline.waiting_for_button
                && l.action.portal_kind().is_some()
                && let Some(e) = self.shortcuts.registry.errors.get(&l.chord)
            {
                if e == crate::hotkeys::wayland::PENDING {
                    caption(ui, notice(e));
                } else {
                    ui.colored_label(Color32::LIGHT_RED, notice(e));
                    if self
                        .shortcuts
                        .registry
                        .unavailable_wayland_keys()
                        .is_some_and(|keys| keys.contains(&l.chord.usage))
                    {
                        // Only an explicit click changes this draft. The new
                        // shortcut still needs approval and a separate Save.
                        if let Some(chord) = self.free_chord(&l.action) {
                            if small(ui, tr("Try another shortcut")).clicked() {
                                self.shortcuts.inline.link = Some(Link { chord, ..l.clone() });
                                return Some(chord.binding());
                            }
                        } else {
                            caption(ui, tr("Choose a free key in App Shortcuts first."));
                        }
                    }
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
                caption(ui,self.usb_hint(l.chord).unwrap_or_else(|| trf!(
                        "Save reserves {0} with all modifiers on every keyboard while this device is connected. Keep UnSynapsed running.",
                        l.chord.label()
                    )));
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
                    if crate::hotkeys::wayland::session() {
                        tr(
                            "Wayland sends the Forward button. Games that read only hardware events may ignore it.",
                        )
                    } else {
                        tr(
                            "X11 reports this as button 10. Games that read only hardware events may ignore it.",
                        )
                    },
                );
            } else {
                let verify_mouse = self.page == Screen::Product
                    && matches!(l.action, Destination::HorizontalScroll { .. })
                    && PRODUCTS.get(&model).is_some_and(|p| p.family == "Mouse");
                caption(ui, self.save_hint(l.chord, verify_mouse));
            }
        } else if let Some(key) = mouse6_conflict(
            self.global_links(),
            binding.as_ref().unwrap_or(current),
            self.shortcuts.inline.mouse6_target,
        ) {
            ui.colored_label(Color32::LIGHT_RED, reserved_message(key));
        } else if let Some(link) = self.button_link(binding.as_ref().unwrap_or(current)) {
            let title = self.shortcut_title(&link.action);
            if matches!(link.action, Destination::Hypershift { .. }) {
                caption(
                    ui,
                    tr(
                        "Save Hypershift assignments on this device. This shortcut holds that layer during local playback.",
                    ),
                );
            }
            caption(
                ui,
                trf!("App shortcut · {0} · {1}", link.chord.label(), title),
            );
            if let Destination::Launch(action) = &link.action {
                ui.add(Label::new(action.display()).wrap());
                caption(ui, tr("Keep UnSynapsed running to use this shortcut."));
            }
            if link.mouse6() {
                caption(ui,self.usb_hint(link.chord).unwrap_or_else(||tr("All modifiers work with this trigger on any keyboard. Keep UnSynapsed running.").to_owned()));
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
    fn trigger_can_hold(&self) -> bool {
        if self.page == Screen::Product {
            self.catalog_trigger_can_hold()
        } else {
            !matches!(self.selected, 9 | 10)
        }
    }
    fn desktop_macro_picker(&mut self, ui: &mut Ui) -> Option<Destination> {
        macro_notice(ui);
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
            let can_hold = self.trigger_can_hold();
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
        }
        if self.macro_uses_text(&name) {
            caption(ui, text_route(true));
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
        if link.action.wheel_model().is_some() {
            // A wheel assignment must complete through the verified mouse
            // button transaction. Never promote an offline draft to global.
            self.info("Read the button on the active mouse before saving this shortcut.");
            return false;
        }
        let Some(links) = self.checked_button_link(&link) else {
            return false;
        };
        self.commit_new_links(links, next)
    }
    fn checked_button_link(&mut self, link: &Link) -> Option<Vec<Link>> {
        let mut links = self.global_links().to_vec();
        links.push(link.clone());
        if !sensitivity::can_bind(&link.action, link.chord) {
            self.info(if link.action.wheel_model().is_some() {
                sensitivity::WHEEL_KEYS
            } else {
                "Check the sensitivity value and use a function key without modifiers for a clutch."
            });
            return None;
        }
        if !Link::valid(&links) || self.free_chord(&link.action) != Some(link.chord) {
            self.info("The shortcut list changed. Choose the action again.");
            return None;
        }
        #[cfg(target_os = "linux")]
        if crate::hotkeys::wayland::session()
            && link.action.portal_kind().is_some()
            && !self
                .portal_route(&link.action)
                .is_some_and(|kind| self.shortcuts.registry.approved(link.chord, kind))
        {
            self.info("Approve the suggested Wayland shortcut before saving.");
            return None;
        }
        if let Destination::Local(local) = &link.action
            && let Err(e) = self.check_local_profile(local, Some(link.chord))
        {
            self.info(format!("{e:#}"));
            return None;
        }
        if let Destination::Macro { name, revision, .. } = &link.action
            && let Err(e) = self.check_macro_link(name, *revision, &links)
        {
            self.info(e.to_string());
            return None;
        }
        Some(links)
    }
    // Reserve the complete set first. A dial can need three independent
    // keys; a conflict on the last must not change either earlier input.
    pub(super) fn commit_new_links(&mut self, links: Vec<Link>, next: Option<Library>) -> bool {
        let original = self.global_links().to_vec();
        if links == original {
            return next.is_none_or(|lib| self.update_library(lib));
        }
        if !self.reserve_new_links(&links) {
            return false;
        }
        if !self.save_global_links(links) {
            self.restore_shortcut_keys();
            return false;
        }
        if next.is_some_and(|lib| !self.update_library(lib)) {
            self.save_global_links(original);
            self.restore_shortcut_keys();
            return false;
        }
        self.reset_assignment_link();
        true
    }
    fn restore_shortcut_keys(&mut self) {
        let keys = self.available_chords();
        let mouse = Link::mouse_triggers(self.global_links());
        self.shortcuts
            .registry
            .set_with_mouse(&self.wake, keys, mouse);
    }
    fn reserve_new_links(&mut self, links: &[Link]) -> bool {
        let original = self.global_links();
        if !links.starts_with(original) || !Link::valid(links) {
            self.info("The shortcut list changed. Choose the action again.");
            return false;
        }
        let added = &links[original.len()..];
        if !self.check_recording_reservation(links) {
            return false;
        }
        for link in added.iter().filter(|l| l.mouse6()) {
            if let Err(e) = playback::Session::check_button6(link.chord) {
                self.info(e.to_string());
                return false;
            }
        }
        let mut keys = self.available_chords();
        keys.extend(added.iter().map(|l| l.chord));
        self.shortcuts
            .registry
            .set_with_mouse(&self.wake, keys, Link::mouse_triggers(links));
        if let Some((chord, e)) = added.iter().find_map(|l| {
            self.shortcuts
                .registry
                .errors
                .get(&l.chord)
                .cloned()
                .map(|e| (l.chord, e))
        }) {
            self.restore_shortcut_keys();
            self.shortcuts.unavailable.insert(chord);
            self.shortcuts.inline.error =
                Some("Choose the action again to try the next free shortcut.".into());
            self.info(format!(
                "Could not reserve {}. {e} Choose the action again to try the next free shortcut.",
                chord.label()
            ));
            return false;
        }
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
    fn dedicated_fly_uses_verified_route_snapshot_and_existing_shortcut() {
        use crate::catalog::units::Unit;
        use crate::product::Preference;
        let dir = tempfile::tempdir().unwrap();
        let mut app = App::workspace(&Context::default());
        app.test_desktop(&dir);
        let p = &PRODUCTS[&WIRED];
        let chord = Chord {
            usage: 104,
            mods: 0,
        };
        let link = Link {
            enabled: true,
            chord,
            action: Destination::Sensitivity {
                model: WIRED,
                action: Adjustment::OnTheFly,
            },
        };
        let profiles = app.library.products.entry(WIRED).or_default();
        profiles
            .preferences
            .entry(profiles.selected.clone())
            .or_default()
            .insert(sensitivity::FLY_ENABLED.into(), Preference::Toggle(true));
        assert!(app.save_global_links(vec![link]));
        for route in ROUTES {
            assert!(App::dedicated_fly_available(route.id));
            app.pid = route.id;
            app.online = true;
            app.p.name = "On mouse".into();
            app.snap.slot = 1;
            app.snap.dpi = [800; 2];
            app.hardware.arrivals.clear();
            app.hardware
                .arrivals
                .insert(route.id, Unit::new(route.id, b"mouse", 1));
            let sensor = Sensor::new(route.id).unwrap();
            assert_eq!(app.fly_sensor(p), Some(sensor));
            assert_eq!(app.fly_live(p), Some([800; 2]));
            let scope = app.sensitivity_scope(sensor).unwrap();
            let request = app.fly_manual(p, &scope, [800; 2], [1200; 2]).unwrap();
            assert_eq!(request.sensor, sensor);
            assert_eq!(request.expected, Some(1));
            assert_eq!(request.expected_key, app.snap.active_key());
            assert!(
                app.dedicated_fly_bindings(4)
                    .iter()
                    .any(|(_, b)| *b == chord.binding())
            );
            assert!(app.dedicated_fly_bindings(1).is_empty());
            assert!(app.dedicated_fly_bindings(9).is_empty());
            app.snap.dpi = [900; 2];
            assert!(app.fly_manual(p, &scope, [800; 2], [1200; 2]).is_none());
            app.snap.dpi = [800; 2];
            app.hardware
                .arrivals
                .insert(route.id, Unit::new(route.id, b"mouse", 2));
            assert!(app.fly_manual(p, &scope, [800; 2], [1200; 2]).is_none());
            app.online = false;
            assert!(app.fly_live(p).is_none());
            assert!(app.pending.is_none());
        }
        assert!(!App::dedicated_fly_available(0x2b3));
        app.pid = WIRED;
        app.online = true;
        let profiles = app.library.products.get_mut(&WIRED).unwrap();
        profiles
            .preferences
            .get_mut(&profiles.selected)
            .unwrap()
            .insert(sensitivity::FLY_ENABLED.into(), Preference::Toggle(false));
        assert!(app.dedicated_fly_bindings(4).is_empty());
        assert_eq!(app.global_links().len(), 1);
    }

    #[test]
    fn fly_disclosure_wraps_before_the_card_help_button_in_all_languages() {
        let old = Language::current();
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        crate::ui::configure_fonts(&ctx);
        for scale in [1., 1.5] {
            ctx.set_pixels_per_point(scale);
            for &language in Language::ALL {
                language.activate();
                for width in [330., 472.] {
                    let mut help = Rect::NOTHING;
                    let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                        ui.set_width(width);
                        let right = ui.max_rect().right();
                        crate::ui::style::begin_card_header(ui);
                        app.software_fly_card(ui, &PRODUCTS[&0x59]);
                        let y = crate::ui::style::finish_card_header(ui).unwrap();
                        help = Rect::from_center_size(pos2(right - 10., y), Vec2::splat(20.));
                    });
                    let mut labels = Vec::new();
                    for shape in frame.shapes {
                        if let Shape::Text(t) = shape.shape {
                            if [tr("Unofficial"), tr("Software-based")].contains(&t.galley.text()) {
                                labels.push(t.visual_bounding_rect().center().y);
                            }
                            assert!(
                                !t.visual_bounding_rect().intersects(help),
                                "{language:?} {width} {}",
                                t.galley.text()
                            );
                        }
                    }
                    assert_eq!(labels.len(), 2, "{language:?} {width}");
                    if width >= 472. {
                        assert!(
                            (labels[1] - labels[0]).abs() < 6.,
                            "{language:?} {labels:?}"
                        );
                    }
                }
            }
        }
        old.activate();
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
    fn one_key_alternative_never_flattens_a_macro_or_triggers_another_shortcut() {
        use Step::*;
        let tap = [Down(91), Delay(20), Up(91)];
        let before = tap.clone();
        let key = single_key(&tap, Playback::Once, &[]).unwrap();
        assert_eq!(key.encode().unwrap(), [2, 2, 0, 91, 0, 0, 0]);
        assert_eq!(tap, before);
        for method in [
            Playback::Held,
            Playback::Toggle,
            Playback::Multiple(2),
            Playback::Queue,
        ] {
            assert!(single_key(&tap, method, &[]).is_none());
        }
        for steps in [
            vec![Down(4), Up(5)],
            vec![Down(4), Up(4), Down(5), Up(5)],
            vec![Down(226), Down(4), Up(4), Up(226)],
            vec![Down(226), Up(226)],
            vec![Down(4), RandomDelay(20, 30), Up(4)],
            vec![Text("a".into())],
        ] {
            assert!(single_key(&steps, Playback::Once, &[]).is_none());
        }
        let trigger = Link {
            enabled: true,
            chord: Chord {
                usage: 104,
                mods: 0,
            },
            action: Destination::Macro {
                name: "test".into(),
                revision: [5; 32],
                method: Playback::Once,
            },
        };
        assert!(single_key(&[Down(104), Up(104)], Playback::Once, &[trigger]).is_none());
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
    fn local_scroll_review_needs_a_free_function_key_and_matching_device() {
        let mut app = App::workspace(&Context::default());
        for right in [false, true] {
            let action = assignment::LocalMouse::Scroll(right).action(0x8f);
            let proposed = app.propose(action.clone()).unwrap();
            let link = app.shortcuts.inline.link.as_ref().unwrap().clone();
            assert_eq!(link.action, action);
            assert_eq!(proposed.kind, ActionKind::Shortcut);
            assert_eq!(proposed.mods, 0);
            assert!((104..=115).contains(&proposed.value));
            assert_eq!(link.chord.binding(), proposed);
            assert!(Link::valid(std::slice::from_ref(&link)));
            assert!(Link::mouse_triggers(std::slice::from_ref(&link)).is_empty());
            assert!(App::dispatch_ready(&action, true, false));
            assert!(!action.must_wait(true, false, false));
            assert!(!Link::valid(&[Link {
                chord: Chord {
                    mods: 1,
                    ..link.chord
                },
                ..link.clone()
            }]));
            assert!(!Link::valid(&[Link {
                chord: Chord {
                    usage: 4,
                    ..link.chord
                },
                ..link.clone()
            }]));
            #[cfg(target_os = "linux")]
            assert_eq!(
                link.action.portal_kind(),
                Some(crate::hotkeys::wayland::Kind::Scroll)
            );
            assert!(!app.shortcut_model_online(0x8f));
            app.hardware.connected.push(0x90);
            assert!(app.shortcut_model_online(0x8f));
            app.hardware.connected.clear();
            app.reset_assignment_link();
            assert!(app.global_links().is_empty());
        }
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
        let next = next_chord(&[other], &app.library, &BTreeSet::new(), true).unwrap();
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
    fn automatic_triggers_leave_the_record_key_available_for_the_editor() {
        let mut app = App::workspace(&Context::default());
        let first = Chord {
            usage: 104,
            mods: 0,
        };
        let next = Chord {
            usage: 105,
            mods: 0,
        };
        for method in [Playback::Held, Playback::Queue] {
            let action = Destination::Macro {
                name: "Example".into(),
                revision: [7; 32],
                method,
            };
            for mods in [0, 3] {
                app.editor.record.shortcut = Some(Chord { mods, ..first });
                // A held trigger must also be free of modified chords. The
                // original proposal cannot be silently substituted on save.
                assert_eq!(app.free_chord(&action), Some(next));
                assert_eq!(app.find_chord(&action, Some(first)), None);
            }
            app.editor.record.shortcut = None;
            assert_eq!(app.free_chord(&action), Some(first));
        }
        app.editor.record.shortcut = Some(first);
        app.shortcuts
            .unavailable
            .extend((105..=115).map(|usage| Chord { usage, mods: 0 }));
        assert_eq!(
            app.free_chord(&Destination::MouseButton6 { model: WIRED }),
            None
        );
        assert_eq!(
            app.free_chord(&Destination::HorizontalScroll {
                model: WIRED,
                right: true
            }),
            None
        );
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
    #[cfg(target_os = "linux")]
    #[test]
    fn wayland_suggestions_exclude_system_keys_even_after_plain_keys_run_out() {
        let mut app = App::workspace(&Context::default());
        let action = Destination::Macro {
            name: "Example".into(),
            revision: [7; 32],
            method: Playback::Once,
        };
        let original = app.propose(action.clone()).unwrap();
        let mut reserved: BTreeSet<_> = (104..=114).collect();
        skip_unmapped(&mut app.shortcuts.unavailable, &reserved);
        let last = Chord {
            usage: 115,
            mods: 0,
        };
        assert_eq!(app.free_chord(&action), Some(last));
        assert_eq!(
            app.shortcuts.inline.link.as_ref().unwrap().chord.binding(),
            original
        );
        reserved.insert(115);
        skip_unmapped(&mut app.shortcuts.unavailable, &reserved);
        assert_eq!(app.free_chord(&action), None);
        assert_eq!(
            app.free_chord(&Destination::Cycle {
                model: WIRED,
                backward: false
            }),
            None
        );
        assert_eq!(
            app.shortcuts.inline.link.as_ref().unwrap().chord.binding(),
            original
        );
        assert!(app.global_links().is_empty());
    }

    #[test]
    fn suggested_triggers_avoid_live_keys_and_other_actions_on_their_modifier_variants() {
        let mut app = App::workspace(&Context::default());
        let action = Destination::Macro {
            name: "Example".into(),
            revision: [7; 32],
            method: Playback::Once,
        };
        let first = Chord {
            usage: 104,
            mods: 0,
        };
        app.snap
            .bindings
            .insert(4, first.binding().encode().unwrap());
        // The other assignment is not in our local profiles.
        assert_eq!(app.free_chord(&action).unwrap().usage, 105);
        app.shortcuts.unavailable.insert(Chord {
            usage: 105,
            mods: 2,
        });
        assert_eq!(app.free_chord(&action).unwrap().usage, 106);
        let modified = Link {
            enabled: true,
            chord: Chord {
                usage: 104,
                mods: 2,
            },
            action: Destination::Cycle {
                model: WIRED,
                backward: false,
            },
        };
        assert_eq!(
            next_chord(&[modified], &app.library, &BTreeSet::new(), true)
                .unwrap()
                .usage,
            105
        );
        // Filling the plain range may offer modified shortcuts, but never
        // the variants of a key already used to start a local macro.
        let plain = (104..=115).map(|usage| Chord { usage, mods: 0 }).collect();
        let assigned = Link {
            enabled: true,
            chord: first,
            action,
        };
        assert_eq!(
            next_chord(&[assigned], &app.library, &plain, false)
                .unwrap()
                .usage,
            105
        );
    }

    #[test]
    fn suggested_chords_recognize_right_hand_modifiers_without_changing_bindings() {
        let mut library = Library::default();
        let mut profile = crate::model::Profile::default();
        let mut binding = Chord {
            usage: 104,
            mods: 0,
        }
        .binding();
        binding.mods = 0x30;
        profile.maps.insert(4, binding);
        library.profiles.push(profile);
        let all_plain = (104..=115).map(|usage| Chord { usage, mods: 0 }).collect();
        assert_eq!(
            next_chord(&[], &library, &all_plain, false),
            Some(Chord {
                usage: 105,
                mods: 3
            })
        );
        assert_eq!(library.profiles[0].maps[&4].mods, 0x30);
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
