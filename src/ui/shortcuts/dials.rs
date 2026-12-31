//! Multi-function dial and roller presets are one edit, with one ordinary
//! assignment per affected input. Resolve positions using the default HID
//! action: the reported identifiers are reversed on several keyboards.
use super::*;
use crate::catalog::speakers::presets;
use crate::{
    catalog::{
        Product,
        onboard::{inputs, local, pod},
    },
    product::{Assignment, Input, defaults},
};
use anyhow::{Context as _, Result, ensure};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) enum Mode {
    Volume,
    Microphone,
    Multimedia,
    Vertical,
    Horizontal,
    Switch,
    Magnifier,
    Zoom,
    Brightness,
    GlobalBrightness,
    Lighting,
    Equalizer(Option<presets::Speaker>),
    Playback,
}
impl Mode {
    fn name(self) -> &'static str {
        match self {
            Self::Volume => tr("Volume"),
            Self::Microphone => tr("Microphone"),
            Self::Multimedia => tr("Multimedia"),
            Self::Vertical => tr("Scroll up / down"),
            Self::Horizontal => tr("Scroll left / right"),
            Self::Switch => tr("Switch apps"),
            Self::Magnifier => tr("Windows zoom"),
            Self::Zoom => tr("Office zoom"),
            Self::Brightness => tr("Device brightness"),
            Self::GlobalBrightness => tr("Global brightness"),
            Self::Equalizer(_) => tr("Switch audio EQ"),
            Self::Lighting => tr("Switch lighting effect"),
            Self::Playback => tr("Switch playback device"),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(in crate::ui) struct Wheel {
    pub roller: bool,
    down: &'static Input,
    up: &'static Input,
    click: Option<&'static Input>,
}
#[derive(Clone, Debug)]
struct Preview {
    rows: Vec<(&'static Input, Binding)>,
    links: Vec<Link>,
    local: bool,
    onboard: bool,
}

impl Preview {
    fn replaces_volume_turns(&self, p: &Product) -> bool {
        self.rows.iter().any(|(input, binding)| {
            inputs::route(p, input)
                .is_some_and(|r| matches!(r, inputs::Route::Volume(_)) && !r.native_volume(binding))
        })
    }
}

impl Wheel {
    pub(in crate::ui) fn detect(p: &Product, source: &Input) -> Option<Self> {
        let menu = defaults::menu(p.model, &source.id)?;
        let roller = menu.has("ROLLER_FUNCTION");
        let category = if roller {
            "ROLLER_FUNCTION"
        } else if menu.has("DIAL_MULTI_FUNCTION") {
            "DIAL_MULTI_FUNCTION"
        } else {
            return None;
        };
        let (mut down, mut up, mut click) = (None, None, None);
        for b in p
            .layout()
            .buttons
            .iter()
            .filter(|b| defaults::menu(p.model, &b.id).is_some_and(|m| m.has(category)))
        {
            let cell = match inputs::route(p, b) {
                Some(inputs::Route::Pod(pod::Gesture::Clockwise)) => &mut up,
                Some(inputs::Route::Pod(pod::Gesture::Counterclockwise)) => &mut down,
                _ => match defaults::binding(p.model, &b.id, false) {
                    Some(Binding {
                        kind: ActionKind::Media,
                        value: 0xe9,
                        ..
                    }) => &mut up,
                    Some(Binding {
                        kind: ActionKind::Media,
                        value: 0xea,
                        ..
                    }) => &mut down,
                    Some(Binding {
                        kind: ActionKind::Media,
                        value: 0xe2,
                        ..
                    }) if !roller => &mut click,
                    _ => match inputs::route(p, b) {
                        Some(inputs::Route::Volume(true)) => &mut up,
                        Some(inputs::Route::Volume(false)) => &mut down,
                        _ => return None,
                    },
                },
            };
            if !b.assignment_allowed(p) || cell.replace(b).is_some() {
                return None;
            }
        }
        Some(Self {
            roller,
            down: down?,
            up: up?,
            click,
        })
    }

    fn modes(self, p: &Product) -> Vec<Mode> {
        use Mode::*;
        let mut modes = if self.roller {
            if p.model == 0x02d7 {
                vec![
                    Volume, Zoom, Magnifier, Brightness, Vertical, Horizontal, Microphone, Switch,
                ]
            } else {
                vec![
                    Volume, Microphone, Vertical, Horizontal, Switch, Magnifier, Zoom, Brightness,
                ]
            }
        } else {
            vec![
                Volume, Microphone, Multimedia, Vertical, Brightness, Switch, Magnifier, Zoom,
            ]
        };
        if defaults::menu(p.model, &self.up.id).is_some_and(|m| m.has("GLOBAL_BRIGHTNESS")) {
            modes.splice(3..3, [Playback, GlobalBrightness, Lighting]);
        }
        modes.retain(|&m| m != Brightness || backlight::models().contains(&p.model));
        modes
    }

    // Kept in logical decrease, click, increase order. A missing entry
    // preserves its original action, including any custom center binding.
    fn bindings(self, model: u16, mode: Mode) -> [Option<Action>; 3] {
        use Mode::*;
        let direct = |kind, value, mods| {
            Some(Action::Direct(Binding {
                value,
                mods,
                ..Binding::new(kind)
            }))
        };
        let media = |value| direct(ActionKind::Media, value, 0);
        let mouse = |value| direct(ActionKind::Mouse, value, 0);
        let key = |mods, key| direct(ActionKind::Shortcut, key, mods);
        let light = |action| Some(Action::Link(Destination::Backlight { model, action }));
        let mic = |action| Some(Action::Link(Destination::Mic(action)));
        use crate::catalog::levels::MicAction;
        match mode {
            Microphone => [
                mic(MicAction::Down),
                mic(MicAction::Toggle),
                mic(MicAction::Up),
            ],
            Volume => [media(0xea), media(0xe2), media(0xe9)],
            Multimedia => [media(0xb6), media(0xcd), media(0xb5)],
            Vertical => [mouse(10), mouse(3), mouse(9)],
            Horizontal => [mouse(105), None, mouse(104)],
            Switch if self.click.is_some() => [None, key(4, 43), None],
            Switch => [key(6, 43), None, key(4, 43)],
            // The keyboard roller lists increase first. Three-way dials
            // and the control pod specify zoom in on the first rotation.
            Zoom | Magnifier => {
                let modifier = if mode == Magnifier { 8 } else { 1 };
                let (down, up) = if self.roller { (45, 46) } else { (46, 45) };
                [key(modifier, down), None, key(modifier, up)]
            }
            Equalizer(target) => {
                let eq = |choice| {
                    target.map(|target| {
                        Action::Link(Destination::AudioEq(presets::Action { target, choice }))
                    })
                };
                [eq(presets::Choice::Up), None, eq(presets::Choice::Down)]
            }
            Lighting => [
                Some(Action::Link(Destination::Room(studio::Choose::Down))),
                None,
                Some(Action::Link(Destination::Room(studio::Choose::Up))),
            ],
            Playback => [
                Some(Action::Link(Destination::Speakers(sound::CYCLE[0]))),
                None,
                Some(Action::Link(Destination::Speakers(sound::CYCLE[1]))),
            ],
            GlobalBrightness => [
                backlight::Action::Down,
                backlight::Action::Toggle,
                backlight::Action::Up,
            ]
            .map(|a| Some(Action::Link(Destination::GlobalBrightness(a)))),
            Brightness => [
                light(backlight::Action::Down),
                light(backlight::Action::Toggle),
                light(backlight::Action::Up),
            ],
        }
    }

    fn rows(self, model: u16, mode: Mode) -> impl Iterator<Item = (&'static Input, Action)> {
        [Some(self.down), self.click, Some(self.up)]
            .into_iter()
            .zip(self.bindings(model, mode))
            .filter_map(|(input, action)| input.zip(action))
    }
}

enum Action {
    Direct(Binding),
    Link(Destination),
}

impl App {
    fn wheel_preview(&self, p: &Product, wheel: Wheel, mode: Mode) -> Result<Preview> {
        let mut links = self.global_links().to_vec();
        let unavailable = self.unavailable_chords();
        let mut rows = Vec::new();
        let mut local = false;
        let mut onboard = false;
        for (input, action) in wheel.rows(p.model, mode) {
            let binding = match action {
                Action::Direct(b) => b,
                Action::Link(action) => {
                    if let Some(key) = links.iter().find(|l| {
                        l.action == action
                            && l.enabled
                            && !self.shortcuts.registry.errors.contains_key(&l.chord)
                    }) {
                        key.chord.binding()
                    } else {
                        let chord = assignments::next_chord(
                            &links,
                            &self.library,
                            &unavailable,
                            false,
                        )
                        .context(
                            "No free shortcut for this preset. Free a key in App Shortcuts.",
                        )?;
                        links.push(Link {
                            chord,
                            action,
                            enabled: true,
                        });
                        chord.binding()
                    }
                }
            };
            if let Some(r) = inputs::route(p, input) {
                ensure!(r.local(), "This input is reserved");
                local::validate(
                    r,
                    &Assignment {
                        binding: binding.clone(),
                        name: None,
                    },
                    &self.library.macros,
                )?;
                local = true;
            } else {
                ensure!(
                    defaults::allows_extra(p, &input.id, false, &binding),
                    "{} cannot store this action.",
                    input.label
                );
                onboard = true;
            }
            rows.push((input, binding));
        }
        ensure!(
            !rows.is_empty() && Link::valid(&links),
            "Free a shortcut in App Shortcuts to use this preset."
        );
        Ok(Preview {
            rows,
            links,
            local,
            onboard,
        })
    }
    fn wheel_matches(&self, p: &Product, preview: &Preview) -> bool {
        let profiles = self.library.products.get(&p.model);
        preview.links == self.global_links()
            && preview.rows.iter().all(|(b, expected)| {
                let current = profiles.and_then(|s| s.entries[&s.selected][0].get(&b.id));
                if let Some(a) = current {
                    a.binding == *expected && a.name.is_none()
                } else {
                    inputs::route(p, b).is_some_and(|r| r.native_volume(expected))
                        || defaults::binding(p.model, &b.id, false).as_ref() == Some(expected)
                }
            })
    }

    pub(in crate::ui) fn wheel_mode(&self, p: &Product, wheel: Wheel) -> Mode {
        let mut modes = wheel.modes(p);
        if modes.contains(&Mode::Playback) {
            for link in self.global_links() {
                if let Destination::AudioEq(a) = link.action
                    && link.enabled
                {
                    modes.push(Mode::Equalizer(Some(a.target)));
                }
            }
        }
        modes
            .iter()
            .copied()
            .find(|&m| {
                self.wheel_preview(p, wheel, m)
                    .is_ok_and(|v| self.wheel_matches(p, &v))
            })
            .unwrap_or(modes[0])
    }

    fn save_wheel(&mut self, p: &Product, preview: Preview) -> bool {
        let mut library = self.library.clone();
        let profiles = library.products.entry(p.model).or_default();
        let layer = &mut profiles.entries.get_mut(&profiles.selected).unwrap()[0];
        let mut local = Vec::new();
        for (input, binding) in preview.rows {
            if inputs::route(p, input).is_some_and(inputs::Route::local) {
                local.push(input.id.as_str());
            }
            if inputs::route(p, input).is_some_and(|r| {
                r.native_volume(&binding)
                    || defaults::binding(p.model, &input.id, false).as_ref() == Some(&binding)
            }) {
                layer.remove(&input.id);
            } else {
                layer.insert(
                    input.id.clone(),
                    Assignment {
                        binding,
                        name: None,
                    },
                );
            }
        }
        if !self.commit_new_links(preview.links, Some(library)) {
            return false;
        }
        if local.is_empty() {
            self.hardware.message = "Grouped assignments saved to this local profile.".into();
        } else {
            self.saved_local_inputs(p, &local);
        }
        true
    }

    pub(in crate::ui) fn wheel_editor(
        &mut self,
        ui: &mut Ui,
        footer: &mut Ui,
        p: &Product,
        wheel: Wheel,
        mut mode: Mode,
    ) -> bool {
        overline(
            ui,
            if wheel.roller {
                tr("Roller function")
            } else {
                tr("Multi-function dial")
            },
        );
        ComboBox::from_id_salt("wheel-preset")
            .height((ui.ctx().content_rect().height() - 265.).clamp(120., 430.))
            .width(ui.available_width().min(211.))
            .selected_text(mode.name())
            .show_ui(ui, |ui| {
                for m in wheel.modes(p) {
                    if m == Mode::Playback {
                        let option = Mode::Equalizer(None);
                        if ui
                            .selectable_label(matches!(mode, Mode::Equalizer(_)), option.name())
                            .clicked()
                            && !matches!(mode, Mode::Equalizer(_))
                        {
                            mode = option;
                        }
                    }
                    ui.selectable_value(&mut mode, m, m.name());
                }
            });
        let available = if let Mode::Equalizer(ref mut selected) = mode {
            if self.output_list().is_none() {
                self.refresh_speakers();
            }
            let ready =
                sound::select_device(ui, selected, self.output_list().map(|v| v.as_deref()));
            if command(ui, tr("Refresh devices")).clicked() {
                self.refresh_speakers();
            }
            ready
        } else {
            true
        };
        self.product.grouped = Some(mode);
        let result = if available {
            self.wheel_preview(p, wheel, mode)
        } else {
            Err(anyhow::anyhow!("Select a speaker before saving."))
        };
        let mut changed = true;
        if let Ok(plan) = &result {
            changed = !self.wheel_matches(p, plan);
            if mode == Mode::Microphone {
                caption(ui, tr("Uses the default microphone."));
            }
            for (input, b) in &plan.rows {
                ui.add_space(5.);
                caption(ui, notice(&input.label));
                let text = plan
                    .links
                    .iter()
                    .find(|l| l.enabled && l.chord.binding() == *b)
                    .map(|l| {
                        let action = match &l.action {
                            Destination::Mic(a) => match a {
                                crate::catalog::levels::MicAction::Up => tr("Mic volume up").into(),
                                crate::catalog::levels::MicAction::Down => {
                                    tr("Mic volume down").into()
                                }
                                crate::catalog::levels::MicAction::ToggleAll => {
                                    tr("Toggle mic and output mute").into()
                                }
                                crate::catalog::levels::MicAction::Toggle => {
                                    tr("Toggle mic mute").into()
                                }
                            },
                            Destination::Backlight { action, .. } => tr(action.name()).into(),
                            Destination::GlobalBrightness(action) => {
                                brightness::label(*action).into()
                            }
                            _ => self.shortcut_title(&l.action),
                        };
                        format!("{action} · {}", l.chord.label())
                    })
                    .unwrap_or_else(|| {
                        notice(
                            Assignment {
                                binding: b.clone(),
                                name: None,
                            }
                            .for_product(p),
                        )
                    });
                ui.colored_label(GREEN, text);
                if let Some(link) = plan
                    .links
                    .iter()
                    .find(|l| l.enabled && l.chord.binding() == *b)
                {
                    self.shortcut_output_preview(ui, link);
                }
            }
            if let Some(click) = wheel.click
                && !plan.rows.iter().any(|(row, _)| row.id == click.id)
            {
                caption(ui, tr("Center click stays unchanged."));
            }
            if plan.rows.len() == 1 && wheel.click.is_some() {
                caption(ui, tr("Both rotations stay unchanged."));
            }
            ui.separator();
            if plan.links.len() > self.global_links().len() {
                caption(ui, tr("Save registers these shortcuts."));
            }
            if plan.local && mode == Mode::Volume && inputs::volume_wheel(p).is_some() {
                caption(
                    ui,
                    tr("Use the keyboard’s native volume controls without local wheel playback."),
                );
            } else if plan.local && self.hardware.radios.contains_key(&p.pid) {
                caption(
                    ui,
                    tr(
                        "For custom playback, connect the device by USB or use its original receiver.",
                    ),
                );
            } else if plan.local && plan.replaces_volume_turns(p) {
                caption(
                    ui,
                    tr(
                        "Save starts local playback. If prompted, turn the wheel once to identify its input.",
                    ),
                );
                if cfg!(windows) {
                    caption(
                        ui,
                        tr("Replacing volume on Windows requires a device filter."),
                    );
                    #[cfg(windows)]
                    self.windows_support_button(ui, p.pid);
                }
            } else if plan.local && mode != Mode::Volume {
                caption(
                    ui,
                    tr(
                        "Save starts local playback for this control while UnSynapsed runs. Release the control before saving.",
                    ),
                );
            }
            if plan.onboard {
                caption(
                    ui,
                    tr("Store this profile onboard for the hardware buttons."),
                );
            }
        } else if let Err(e) = &result {
            caption(ui, format!("{e:#}"));
        }
        let ready = result.is_ok() && self.pending.is_none();
        let mut cancel = false;
        let mut save = false;
        footer.horizontal(|ui| {
            cancel = ui
                .add_sized([84., 26.], Button::new(tr("CANCEL")))
                .clicked();
            save = ui
                .add_enabled(
                    ready,
                    Button::new(RichText::new(tr("SAVE LOCALLY")).color(if ready {
                        BLACK
                    } else {
                        SOFT
                    }))
                    .min_size(vec2(121., 26.))
                    .fill(if ready { GREEN } else { TILE }),
                )
                .clicked();
        });
        self.desk.changes.note(
            &self.product.draft.binding,
            self.product.draft.name.as_deref(),
            changed,
            ready,
        );
        if self.desk.changes.requested(save, ready, false)
            && let Ok(plan) = result
            && self.save_wheel(p, plan)
        {
            self.desk.changes.saved = true;
            return true;
        }
        cancel
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn elite_click_has_its_own_mic_shortcut_and_does_not_require_wheel_isolation() -> Result<()> {
        use crate::catalog::levels::MicAction;
        let app = App::workspace(&Context::default());
        let p = &PRODUCTS[&0x0228];
        let wheel = p
            .layout()
            .buttons
            .iter()
            .find_map(|b| Wheel::detect(p, b))
            .unwrap();
        let plan = app.wheel_preview(p, wheel, Mode::Microphone)?;
        assert!(plan.local && !plan.onboard && plan.replaces_volume_turns(p));
        assert_eq!(plan.rows.len(), 3);
        for ((input, binding), action) in
            plan.rows
                .iter()
                .zip([MicAction::Down, MicAction::Toggle, MicAction::Up])
        {
            assert!(plan.links.iter().any(|l| l.enabled
                && l.chord.binding() == *binding
                && l.action == Destination::Mic(action)));
            let route = inputs::route(p, input).unwrap();
            assert_eq!(route.windows_filter(p.pid), action != MicAction::Toggle);
            if action == MicAction::Toggle {
                assert_eq!(input.id, "DKM_KBMK_04");
                assert!(matches!(route, inputs::Route::Special(_)));
            }
        }
        let click = app.wheel_preview(p, wheel, Mode::Switch)?;
        assert_eq!(click.rows.len(), 1);
        assert!(!click.replaces_volume_turns(p));
        assert!(
            !app.wheel_preview(p, wheel, Mode::Volume)?
                .replaces_volume_turns(p)
        );
        Ok(())
    }

    #[test]
    fn dial_preset_never_assigns_the_recording_shortcut() -> Result<()> {
        let mut app = App::workspace(&Context::default());
        let p = &PRODUCTS[&0x0228];
        let wheel = p
            .layout()
            .buttons
            .iter()
            .find_map(|b| Wheel::detect(p, b))
            .unwrap();
        let key = Chord {
            usage: 104,
            mods: 0,
        };
        app.editor.record.shortcut = Some(key);
        let preview = app.wheel_preview(p, wheel, Mode::GlobalBrightness)?;
        assert_eq!(preview.links.len(), 3);
        assert!(preview.links.iter().all(|l| l.chord != key));
        Ok(())
    }

    #[test]
    fn dial_actions_are_grouped_by_physical_direction_not_layout_order() {
        let ctx = Context::default();
        let app = App::workspace(&ctx);
        let mut missing = vec![];
        let mut invalid = BTreeSet::new();
        let mut total = [0; 2];
        let mut blackwidow = [0; 2];
        for p in PRODUCTS.values().filter(|p| p.pid == p.model) {
            for b in &p.layout().buttons {
                let Some(m) = defaults::menu(p.model, &b.id) else {
                    continue;
                };
                if !m.has("DIAL_MULTI_FUNCTION") && !m.has("ROLLER_FUNCTION") {
                    continue;
                }
                let Some(w) = Wheel::detect(p, b) else {
                    missing.push((p.model, &b.id));
                    continue;
                };
                total[usize::from(w.roller)] += 1;
                if let Some(index) = [0x0228, 0x025a].iter().position(|&pid| pid == p.model) {
                    assert!(!w.roller && w.click.is_some());
                    blackwidow[index] += 1;
                }
                if w.roller {
                    assert!(w.modes(p).contains(&Mode::Volume));
                    assert_eq!(app.wheel_mode(p, w), Mode::Volume);
                }
                for mode in w.modes(p) {
                    if let Err(e) = app.wheel_preview(p, w, mode) {
                        invalid.insert((p.model, mode.name(), format!("{e:#}")));
                    }
                }
                if w.click.is_some() {
                    assert_eq!(w.rows(p.model, Mode::Volume).count(), 3);
                    assert_eq!(w.rows(p.model, Mode::Zoom).count(), 2);
                    assert_eq!(w.rows(p.model, Mode::Switch).count(), 1);
                }
                for (b, expected) in [(w.down, 0xea), (w.up, 0xe9)] {
                    if let Some(binding) = defaults::binding(p.model, &b.id, false) {
                        assert_eq!(binding.value, expected);
                    }
                }
            }
        }
        assert!(
            missing.is_empty() && invalid.is_empty(),
            "{total:?}, missing {missing:?} invalid {invalid:?}"
        );
        // BlackWidow Elite and V3 Pro each have two directions and a click.
        assert_eq!(blackwidow, [3, 3]);
        assert_eq!(total, [65, 12]);
    }
}
