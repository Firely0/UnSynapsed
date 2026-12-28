//! Recording, timing and movement settings.
use super::*;
#[cfg(target_os = "linux")]
use crate::ui::wayland::input_choice;
impl App {
    pub(super) fn record_options(&mut self, ui: &mut Ui) {
        // The outer scroll area handles small displays. Keep the 20-point
        // gutters and 40-point option rows independent of the visible height.
        let games = self
            .game_links()
            .iter()
            .filter(|(_, g)| !g.removed)
            .map(|(n, g)| (n.clone(), g.title(n).to_owned(), g.executable(n)))
            .collect::<Vec<_>>();
        let keyboards = self.record_keyboards();
        let current = parts::layout(&self.seq.steps).unwrap_or(MacroLayout::Standard);
        let standard = current == MacroLayout::Standard;
        let compact = if standard { 0. } else { 518. };
        let h = if self.editor.game_name.is_some() {
            1196.
        } else {
            1016.
                + if keyboards.is_empty() {
                    0.
                } else {
                    118. + keyboards.len() as f32 * 46.
                }
        } - compact;
        #[cfg(target_os = "linux")]
        let sources = (self.editor.game_name.is_some() && crate::foreground::LINUX_SESSION.wayland)
            .then(|| (self.usb_inputs(false), self.usb_inputs(true)));
        #[cfg(target_os = "linux")]
        let h = h + if sources.is_some() { 304. } else { 0. };
        let (body, _) = ui.allocate_exact_size(vec2(260., h), Sense::hover());
        let o = body.min;
        let ed = &mut self.editor;
        for y in [57., 138., 306., 541.] {
            if !standard && y > 306. {
                continue;
            }
            line(ui, o + vec2(20., y), o + vec2(240., y), EDGE);
        }
        for (y, title, tip) in [
            (
                28.,
                tr("START DELAY"),
                tr("Wait this many seconds before recording input."),
            ),
            (
                81.,
                tr("SHORTCUT KEY"),
                tr(
                    "Choose a key or a shortcut with modifiers. Use a free function key when arming a linked game. Delete or Backspace clears the shortcut. Escape cancels.",
                ),
            ),
            (
                162.,
                tr("MACRO TYPE"),
                tr(
                    "Standard plays the timeline. Sequence plays one command per press. Phased uses Press, Hold and Release. Choose the type before adding actions. Sequence and Phased need local playback.",
                ),
            ),
            (
                330.,
                tr("DELAY SETTINGS"),
                tr(
                    "Record the time between events, use a fixed delay, choose a random delay for each gap, or skip delays. Randomized delays vary on every playback in UnSynapsed.",
                ),
            ),
            (
                565.,
                tr("MOUSE MOVEMENT TRACKING"),
                tr(
                    "Screen uses absolute positions. Foreground scales to the active window. Start Point measures from the initial cursor position. The last two modes need local playback.",
                ),
            ),
        ] {
            if !standard && y > 306. {
                continue;
            }
            label_at(ui, o, 20., y, title);
            help(ui, o + vec2(233., y), tip);
        }
        let mut start = input(ui, rect(o, 167., 14., 50., 27.), "start");
        start.spacing_mut().icon_width = 12.;
        ComboBox::from_id_salt("delay")
            .width(50.)
            .selected_text(format!("{}s", ed.record.start))
            .show_ui(&mut start, |ui| {
                for n in 0..=5 {
                    ui.selectable_value(&mut ed.record.start, n, format!("{n}s"));
                }
            });
        shortcut(ui, rect(o, 20., 94., 220., 28.), self);
        let ed = &mut self.editor;

        let editable = self
            .seq
            .steps
            .iter()
            .all(|step| matches!(step, Step::Part(_)));
        for (y, label, kind) in [
            (191., tr("Standard Macro"), MacroLayout::Standard),
            (231., tr("Sequence Macro"), MacroLayout::Sequence),
            (271., tr("Phased Macro"), MacroLayout::Phased),
        ] {
            if editable {
                if radio(ui, o, y, label, current == kind) && current != kind {
                    ed.change_type(&mut self.seq, kind);
                }
            } else {
                indicator(ui, o + vec2(30., y), current == kind, false);
                text(
                    ui,
                    o + vec2(50., y),
                    Align2::LEFT_CENTER,
                    label,
                    13.5,
                    if current == kind { INK } else { SOFT },
                );
                ui.interact(
                    rect(o, 20., y - 16., 220., 32.),
                    ui.id().with(("macro-mode", y as i32)),
                    Sense::hover(),
                )
                .on_hover_text(tr("Choose the macro type before adding actions."));
            }
        }

        if standard {
            for (i, (y, label)) in [
                (359., tr("Record delay")),
                (399., ""),
                (439., tr("Randomized delay")),
                (506., tr("No delay")),
            ]
            .into_iter()
            .enumerate()
            {
                if radio(ui, o, y, label, ed.record.timing == i) {
                    ed.record.timing = i;
                }
            }
            label_at(ui, o, 125., 399., tr("sec delay"));
            label_at(ui, o, 124., 472., "–");
            label_at(ui, o, 211., 472., tr("secs"));
            for (i, (x, y)) in [(50., 399.), (50., 472.), (134., 472.)]
                .into_iter()
                .enumerate()
            {
                let value = if i == 0 {
                    &mut ed.record.fixed_ms
                } else {
                    &mut ed.record.random[i - 1]
                };
                let mut secs = *value as f64 / 1000.;
                let mut field = input(ui, rect(o, x, y - 13.5, 70., 27.), ("seconds", i));
                let response = field.add(
                    DragValue::new(&mut secs)
                        .range(0.0..=if i == 0 { 999.999 } else { 5. })
                        .speed(0.01)
                        .max_decimals(3),
                );
                if response.changed() {
                    *value = (secs * 1000.).round() as u32;
                }
                if response.clicked() || response.changed() {
                    ed.record.timing = if i == 0 { 1 } else { 2 };
                }
            }

            for (y, mode, label) in [
                (594., Movement::Off, tr("None")),
                (634., Movement::Screen, tr("Screen (absolute position)")),
                (
                    674.,
                    Movement::Foreground,
                    tr("Foreground (relative position)"),
                ),
                (714., Movement::StartPoint, tr("Start Point (mouse cursor)")),
                (754., Movement::Window, tr("Scale window to screen")),
            ] {
                if radio(ui, o, y, label, ed.record.tracking == mode) {
                    ed.record.tracking = mode;
                }
            }
            let hint = match ed.record.tracking {
                Movement::Off => {
                    tr("Records clicks and wheel input.\nPointer movement is ignored.")
                }
                Movement::Screen if !ui.input(|i| Movement::Screen.available(i)) => {
                    tr("Screen position unavailable.\nSelect Scale window to screen.")
                }
                Movement::Screen => tr("Records absolute screen positions\ninside this window."),
                Movement::Foreground => {
                    tr("Scales to the active window.\nRequires UnSynapsed for playback.")
                }
                Movement::StartPoint => {
                    tr("Offsets from the starting cursor.\nRequires UnSynapsed for playback.")
                }
                Movement::Window => {
                    tr("This window maps to the full screen.\nPlayback uses absolute positions.")
                }
            };
            text(
                ui,
                o + vec2(20., 796.),
                Align2::LEFT_CENTER,
                hint,
                12.,
                SOFT,
            );
            line(ui, o + vec2(20., 824.), o + vec2(240., 824.), EDGE);
        }
        let mut pane = child(
            ui,
            rect(o, 20., 838. - compact, 220., h + compact - 843.),
            "record-game",
        );
        let ui = &mut pane;
        ui.checkbox(
            &mut ed.record.bind_after_record,
            tr("Choose a key after recording"),
        );
        ui.add_space(8.);
        overline(ui, tr("RECORD IN"));
        ComboBox::from_id_salt("record-window")
            .width(218.)
            .truncate()
            .selected_text(
                games
                    .iter()
                    .find(|(key, _, _)| ed.game_name.as_ref() == Some(key))
                    .map_or(
                        if ed.game_name.is_some() {
                            tr("Game unavailable")
                        } else {
                            tr("This window")
                        },
                        |(_, title, _)| title.as_str(),
                    ),
            )
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut ed.game_name, None, tr("This window"));
                for (key, title, path) in &games {
                    if ui
                        .selectable_value(&mut ed.game_name, Some(key.clone()), title)
                        .on_hover_text(path)
                        .changed()
                    {
                        ed.record
                            .shortcut
                            .get_or_insert(crate::hotkeys::Chord { usage: 66, mods: 0 });
                    }
                }
            });
        if ed.game_name.is_some() {
            caption(
                ui,
                tr(
                    "Click Arm, focus the game, then press the chosen function key to start or stop. Changing windows ends the take.",
                ),
            );
            ui.separator();
            overline(ui, tr("GAME CONTROLS"));
            caption(ui, tr("Mouse buttons and up to 16 chosen keys."));
            #[cfg(target_os = "linux")]
            if let Some((boards, mice)) = &sources {
                caption(
                    ui,
                    tr("Choose USB inputs for this game. Only the selected controls are sampled."),
                );
                input_choice(
                    ui,
                    tr("Keyboard or keypad"),
                    &mut ed.game_sources.keys,
                    boards,
                );
                input_choice(ui, tr("Mouse"), &mut ed.game_sources.mouse, mice);
                crate::ui::wayland::receiver_notice(
                    ui,
                    [ed.game_sources.keys, ed.game_sources.mouse],
                );
                if ed.record.tracking != Movement::Off {
                    caption(
                        ui,
                        tr(
                            "Record movement on Hyprland or enable pointer support in UnSynapsed Focus on GNOME or Plasma. Keep the pointer on the game’s display.",
                        ),
                    );
                }
            }
            ui.checkbox(&mut ed.game_scroll,tr("Record wheel in game")).on_hover_text(tr("Include vertical and horizontal wheel steps while the selected game has focus. The game still receives them."));
            ComboBox::from_id_salt("game-controls")
                .width(218.)
                .selected_text(trf!("{0} keys selected", ed.game_keys.len()))
                .show_ui(ui, |ui| {
                    for key in (224..=231).chain(4..=115) {
                        if key == 41
                            || key == 69
                            || key_name(key) == "?"
                            || !crate::catalog::onboard::output::supports(key)
                        {
                            continue;
                        }
                        let mut enabled = ed.game_keys.contains(&key);
                        if ui
                            .add_enabled(
                                enabled || ed.game_keys.len() < 16,
                                Checkbox::new(&mut enabled, key_name(key)),
                            )
                            .changed()
                        {
                            if enabled {
                                ed.game_keys.push(key);
                            } else {
                                ed.game_keys.retain(|k| *k != key);
                            }
                        }
                    }
                });
        } else if games.is_empty() {
            caption(ui, tr("Add a game in Linked Games to record there."));
        }
        if ed.game_name.is_none() && !keyboards.is_empty() {
            self.record_arms(ui, &keyboards);
        }
    }
}

fn input(ui: &mut Ui, bounds: Rect, id: impl std::hash::Hash + std::fmt::Debug) -> Ui {
    let mut field = child(ui, bounds, id);
    let style = field.style_mut();
    style.spacing.button_padding = vec2(5., 3.);
    style.spacing.interact_size = bounds.size();
    style.drag_value_text_style = TextStyle::Body;
    style.visuals.extreme_bg_color = PANEL;
    let widgets = &mut style.visuals.widgets;
    for state in [
        &mut widgets.inactive,
        &mut widgets.hovered,
        &mut widgets.active,
        &mut widgets.open,
    ] {
        state.corner_radius = CornerRadius::ZERO;
        state.bg_fill = PANEL;
        state.weak_bg_fill = PANEL;
    }
    field
}

fn shortcut(ui: &mut Ui, key: Rect, app: &mut App) {
    let ed = &mut app.editor;
    let show_clear = ed.record.shortcut.is_some();
    let clear = key.with_min_x(key.max.x - 26.);
    let field = if show_clear {
        key.with_max_x(clear.min.x)
    } else {
        key
    };
    let response = hit(ui, field, "shortcut");
    if !keyboard::can_capture(ui, field) {
        ed.listening = false;
    } else if response.clicked() {
        ed.listening = true;
        ed.shortcut_warning = false;
        ed.shortcut_conflict = None;
    } else if response.clicked_elsewhere() {
        ed.listening = false;
    }
    if show_clear {
        let remove = hit(ui, clear, "clear_shortcut").on_hover_text(tr("Clear shortcut"));
        let color = if remove.hovered() { GREEN } else { SOFT };
        let c = clear.center();
        ui.painter().circle_stroke(c, 7., Stroke::new(1., color));
        for dy in [-3., 3.] {
            line(ui, c - vec2(3., dy), c + vec2(3., dy), color);
        }
        if remove.clicked() {
            ed.record.shortcut = None;
            ed.shortcut_warning = false;
            ed.shortcut_conflict = None;
            ed.listening = false;
        }
    }
    if ed.listening
        && let Some((usage, mods)) = ui.input(keyboard::capture)
    {
        let key = crate::hotkeys::Chord { usage, mods };
        let taken = app.assigned_shortcut(key);
        let ed = &mut app.editor;
        ed.shortcut_warning = false;
        ed.shortcut_conflict = None;
        match usage {
            41 => (),
            42 | 76 => ed.record.shortcut = None,
            _ if taken => ed.shortcut_conflict = Some(key),
            _ if RecordSettings::usable(key) => ed.record.shortcut = Some(key),
            _ => ed.shortcut_warning = true,
        }
        ed.listening = false;
    }
    let ed = &app.editor;
    let conflict = ed.shortcut_conflict.or_else(|| app.recording_conflict());
    if let Some(chord) = conflict {
        // The field still shows the previous choice. Name the rejected
        // chord explicitly and keep the full explanation in the tooltip.
        let message = format!(
            "{} · {}",
            chord.label(),
            tr("That shortcut is already in use.")
        );
        let line = input_line(ui, &message, 10., key.width(), Color32::LIGHT_RED);
        ui.painter()
            .galley(key.left_bottom() + vec2(0., 1.), line, Color32::LIGHT_RED);
    } else if ed.shortcut_warning {
        text(
            ui,
            key.left_bottom() + vec2(0., 7.),
            Align2::LEFT_CENTER,
            tr("Reserved key. Choose another."),
            10.,
            Color32::LIGHT_RED,
        );
    }
    border(
        ui,
        key,
        0,
        if ed.listening || response.hovered() {
            GREEN
        } else if conflict.is_some() {
            Color32::LIGHT_RED
        } else {
            EDGE
        },
    );
    if let Some(key) = conflict {
        response.on_hover_text(record_conflict_warning(key));
    }
    text(
        ui,
        key.left_center() + vec2(6., 0.),
        Align2::LEFT_CENTER,
        if ed.listening {
            tr("Press shortcut…").to_owned()
        } else {
            ed.record
                .shortcut
                .map_or_else(|| tr("Enter Shortcut Key").into(), |k| k.label())
        },
        13.5,
        if ed.record.shortcut.is_some() || ed.listening {
            INK
        } else {
            Color32::from_gray(112)
        },
    );
}

fn indicator(ui: &Ui, center: Pos2, active: bool, hovered: bool) {
    ui.painter().circle_stroke(
        center,
        9.5,
        Stroke::new(1., if hovered { GREEN } else { EDGE }),
    );
    if active {
        ui.painter().circle_filled(center, 5., GREEN);
    }
}

fn radio(ui: &mut Ui, o: Pos2, y: f32, label: &str, active: bool) -> bool {
    let width = if label.is_empty() { 25. } else { 220. };
    let response = hit(ui, rect(o, 20., y - 16., width, 32.), ("radio", y as i32));
    indicator(ui, o + vec2(30., y), active, response.hovered());
    label_at(ui, o, 50., y, label);
    response.clicked()
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::catalog::units::Unit;
    #[test]
    fn game_recording_lists_usb_inputs_without_auto_selecting_twins_or_a_dock_child() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let board = Unit::new(0x0228, b"a", 1);
        let twin = Unit::new(0x0228, b"b", 2);
        let mouse = Unit::new(0x00a7, b"c", 3);
        app.hardware.units = vec![board, twin, Unit::paired(0x0228, b"d")];
        app.hardware.arrivals.insert(mouse.pid, mouse);
        app.hardware.inventory_current = true;
        let choices = app.usb_inputs(false);
        assert_eq!(choices.len(), 2);
        assert_ne!(choices[0].1, choices[1].1);
        assert!(app.editor.game_sources.keys.is_none());
        assert_eq!(app.usb_inputs(true)[0].0, mouse);
        app.hardware.arrivals.clear();
        app.hardware.radios.insert(mouse.pid, 0x00b5);
        assert!(app.usb_inputs(true).is_empty());
        app.hardware.inventory_current = false;
        assert!(app.usb_inputs(false).is_empty());
    }
}
