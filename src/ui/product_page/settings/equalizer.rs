mod kitty;
mod stored;
use super::*;
use crate::catalog::{
    Change, Control, Value, bands,
    speakers::{Curve, presets::Bank},
};
use crate::equalizer::Editor;

fn load_curve(eq: &mut Editor<'_>, live: Curve) -> bool {
    if !eq.select("", live.name()) {
        return false;
    }
    match live {
        Curve::Custom(g) => eq.set_curve(g.map(|n| (f32::from(n) / 10.).round() as i32).to_vec()),
        _ => {
            eq.reset();
            true
        }
    }
}
fn target(eq: &Editor<'_>, live: Curve) -> Option<Curve> {
    // Firmware presets are immutable. Editing a named curve uses the
    // custom bank without discarding the preset name in the local library.
    match (eq.title(), eq.changed()) {
        ("Game", false) => Some(Curve::Game),
        ("Music", false) => Some(Curve::Music),
        ("Movie", false) => Some(Curve::Movie),
        ("Custom", _) | ("Game" | "Music" | "Movie", true) => {
            let gains: [i32; 10] = eq.gains().try_into().ok()?;
            if gains.iter().any(|v| !(-6..=6).contains(v)) {
                return None;
            }
            let mut raw = gains.map(|n| (n * 10) as i8);
            if let Curve::Custom(before) = live {
                for (i, n) in before.into_iter().enumerate() {
                    if (f32::from(n) / 10.).round() as i32 == gains[i] {
                        raw[i] = n;
                    }
                }
            }
            Some(Curve::Custom(raw))
        }
        _ => None,
    }
}
fn speaker_curve(eq: &mut Editor<'_>, preset: Bank, gains: [i32; 10]) -> bool {
    // The ten readable registers always describe Custom. Keep
    // them available when moving from a built-in bank to Custom
    // without overwriting a local curve that was already edited.
    if preset != Bank::Custom && eq.select("Standard", "Custom") && !eq.changed() {
        eq.set_curve(gains.to_vec());
    }
    if !eq.select("Standard", preset.label()) {
        return false;
    }
    if preset == Bank::Custom {
        eq.set_curve(gains.to_vec())
    } else {
        eq.reset();
        true
    }
}
fn use_device(eq: &mut Editor<'_>, live: Value) -> bool {
    match live {
        Value::NommoEq(v) => speaker_curve(eq, v.preset, v.bands.map(i32::from)),
        Value::SoundbarEq(v) => speaker_curve(eq, v.preset, v.gains()),
        Value::SpeakerEq(v) => load_curve(eq, v),
        Value::MicEq(b) if eq.select("", b.name()) => {
            if let Some(g) = b.gains {
                eq.set_curve(g.map(i32::from).to_vec())
            } else {
                eq.reset();
                true
            }
        }
        Value::BandEq(b) if eq.select("", b.name()) => {
            if let Some(g) = b.gains {
                eq.set_curve(g.map(i32::from).to_vec())
            } else {
                eq.reset();
                true
            }
        }
        Value::HeadphoneEq(b) if eq.select("", b.name()) => {
            if let Some(g) = b.gains {
                eq.set_curve(g.map(i32::from).to_vec())
            } else {
                eq.reset();
                true
            }
        }
        _ => false,
    }
}
fn preview_device(eq: &mut Editor<'_>, pid: u16, live: Value) -> bool {
    // A Kraken knob change may update the name but leave the old levels.
    // Don't turn a named preset into a custom edit just by opening Sound.
    // "Use device curve" still imports the reported bands explicitly.
    if let Value::BandEq(bank) = live
        && bands::host_curves(pid)
        && bank.name() != "Custom"
    {
        return eq.select("", bank.name());
    }
    use_device(eq, live)
}
fn device_target(eq: &Editor<'_>, pid: u16, old: Value) -> Option<Value> {
    match old {
        Value::NommoEq(v) if eq.group().name == "Standard" => v
            .target(pid, eq.title(), eq.changed(), eq.gains())
            .map(Value::NommoEq),
        Value::SoundbarEq(v) if eq.group().name == "Standard" => v
            .target(pid, eq.title(), eq.changed(), eq.gains())
            .map(Value::SoundbarEq),
        Value::SpeakerEq(v) => target(eq, v).map(Value::SpeakerEq),
        Value::MicEq(_) => {
            crate::catalog::bands::mic::Bank::target(pid, eq.title(), eq.gains().try_into().ok()?)
                .map(Value::MicEq)
        }
        Value::BandEq(b) => b
            .target(pid, eq.title(), eq.gains().try_into().ok()?, eq.changed())
            .map(Value::BandEq),
        Value::HeadphoneEq(_) => {
            let levels: [i32; 10] = eq.gains().try_into().ok()?;
            if levels.iter().any(|n| !(-6..=6).contains(n)) {
                return None;
            }
            crate::catalog::valkyrie::Bank::named(pid, eq.title(), levels.map(|n| n as i8))
                .map(Value::HeadphoneEq)
        }
        _ => None,
    }
}
// Apply only to explicit writes. Reopening a profile, computing a diff or
// selecting the Off switch must not turn a muted hardware EQ back on.
fn activate_eq(pid: u16, mut value: Value) -> Value {
    if let Value::BandEq(b) = &mut value
        && bands::audible_switch(pid)
        && b.enabled == Some(false)
    {
        b.enabled = Some(true);
    }
    value
}

impl App {
    pub(super) fn equalizer_card(
        &mut self,
        ui: &mut Ui,
        p: &Product,
        form: &mut Form,
        section: &str,
        panel: &panels::Panel,
    ) {
        let Some(mut eq) = Editor::open(section, panel, |k| form.get(k)) else {
            return;
        };
        if let Some(&control) = p.controls.iter().find(|c| {
            matches!(c, Control::BluetoothEq(_))
                && c.label() == panel.title
                && c.tab_for(p.pid) == section
        }) {
            self.bluetooth_eq_card(ui, p, form, eq, control);
            return;
        }
        let control = if panel.title == Control::MicEq.label() {
            Control::MicEq
        } else {
            Control::PlaybackEq
        };
        let relevant = section == control.tab_for(p.pid)
            && panel.title == control.label()
            && p.controls.contains(&control);
        let online = relevant
            && self.hardware.selected == Some(p.pid)
            && self.hardware.connected.contains(&p.pid);
        let row = self
            .hardware
            .display_rows()
            .iter()
            .find(|r| r.0 == control)
            // An old curve must not seed the editor.
            .filter(|_| online && !self.hardware.recalled());
        let linked = online && !self.catalog_preview(p.pid);
        let waiting = linked && (self.hardware.pending_read(p.pid) || self.pending.is_some());
        let ready = linked && !waiting && self.confirmation.is_none();
        if let Some((_, Ok(Value::StoredEq(board)), _)) = row
            && linked
        {
            self.stored_eq(ui, p, form, eq, *board, ready);
            return;
        }
        let live = row.and_then(|(_, res, _)| match res {
            Ok(
                v @ (Value::SpeakerEq(_)
                | Value::NommoEq(_)
                | Value::SoundbarEq(_)
                | Value::HeadphoneEq(_)
                | Value::BandEq(_)
                | Value::MicEq(_)),
            ) => Some(*v),
            _ => None,
        });
        let mut from_device = false;
        let mut send = false;
        if let Some(live) = live {
            if !eq.preferences().keys().any(|k| form.get(k).is_some())
                || matches!(live,Value::SpeakerEq(Curve::Custom(_)) if eq.title()=="Custom" && !eq.changed())
                || matches!(live,Value::NommoEq(v) if v.preset == Bank::Custom && eq.title()=="Custom" && !eq.changed())
                || matches!(live,Value::HeadphoneEq(b) if b.name()==eq.title() && b.gains.is_some() && !eq.changed())
                || matches!(live,Value::MicEq(b) if b.name()==eq.title() && b.gains.is_some() && !eq.changed())
                || matches!(live,Value::BandEq(b) if b.name()==eq.title() && b.gains.is_some() && !eq.changed())
            {
                preview_device(&mut eq, p.pid, live);
            }
            if let Value::BandEq(mut bank) = live
                && let Some(mut on) = bank.enabled
            {
                let response = ui
                    .add_enabled_ui(ready, |ui| field_switch(ui, &mut on, tr("Onboard EQ")))
                    .inner;
                if response.changed() && ready {
                    bank.enabled = Some(on);
                    self.send(Job::Change(Change {
                        pid: p.pid,
                        control,
                        previous: live,
                        next: Value::BandEq(bank),
                    }));
                    return;
                }
                if !on {
                    caption(
                        ui,
                        tr("Selecting a preset or changing a band will turn EQ on."),
                    );
                }
            }
        }
        // The saved curve can differ from the last read while a write is in
        // flight. Don't offer to overwrite either one or move the preset row
        // under the pointer when switching quickly.
        if waiting {
            caption(ui, tr("Waiting for the device…"));
        } else if let Some(live) = live {
            caption(ui, trf!("On device · {0}", hardware::control_value(live)));
            if let Value::SoundbarEq(v) = live {
                if p.pid == crate::catalog::speakers::leviathan::X {
                    caption(
                        ui,
                        tr("The V2 X uses 2 dB steps. Odd values round down on the soundbar."),
                    );
                }
                if v.preset != Bank::Custom {
                    caption(
                        ui,
                        tr(
                            "The speaker reports the preset name. The graph shows the local curve. Editing a band replaces Custom.",
                        ),
                    );
                }
            }
            if let Value::NommoEq(v) = live {
                if p.pid == crate::catalog::speakers::v2::X {
                    caption(
                        ui,
                        tr(
                            "Selecting a built-in preset resets the speaker’s custom bands to flat.",
                        ),
                    );
                }
                if v.preset != Bank::Custom {
                    caption(
                        ui,
                        tr(
                            "The speaker reports the preset name. The graph shows the local curve. Editing a band replaces Custom.",
                        ),
                    );
                }
                if v.preset != Bank::Custom && eq.title() == "Custom" && v.recall(p.pid).is_none() {
                    caption(
                        ui,
                        tr("Write the preview or edit a band to activate Custom."),
                    );
                }
            }
            if matches!(live, Value::BandEq(_) | Value::MicEq(_) | Value::NommoEq(_))
                && device_target(&eq, p.pid, live).is_none()
            {
                caption(
                    ui,
                    tr("This preset is local. Select a device preset to change the onboard EQ."),
                );
                if matches!(live, Value::NommoEq(_)) {
                    from_device = command(ui, tr("Use device preset")).clicked();
                }
            }
            if let Some(value) = device_target(&eq, p.pid, live)
                && value != live
            {
                ui.horizontal_wrapped(|ui| {
                    from_device = command(ui, tr("Use device curve")).clicked();
                    send = primary(ui, tr("Write preview to device"), ready);
                });
            }
        } else if relevant {
            if let Some((_, Err(e), _)) = row {
                caption(ui, notice(e));
            }
            caption(
                ui,
                tr("Editing the local equalizer. Read the device to change its sound."),
            );
        } else if control == Control::PlaybackEq && super::headphones::local_eq(p) {
            if matches!(p.pid, 0x532 | 0x5a3) {
                caption(
                    ui,
                    tr(
                        "This EQ runs in the local monitor. The soundbar’s saved preset stays unchanged.",
                    ),
                );
            }
            self.game_audio_controls(ui, p, form);
        } else if section == "Mic" && super::voice::has_preview(p) {
            caption(
                ui,
                if cfg!(target_os = "linux") {
                    tr("Listen in Mic Preview or use UnSynapsed Mic for calls.")
                } else {
                    tr("Listen in Mic Preview or use a virtual cable for calls.")
                },
            );
        } else if section == "Sound" && crate::catalog::levels::surround::spatial::supported(p.pid)
        {
            caption(
                ui,
                tr("Listen to this equalizer in Demo or during local playback."),
            );
        } else {
            caption(
                ui,
                tr("Local profile only. This curve does not change your audio output."),
            );
        }
        // Block gestures from the very first read, even before a live EQ exists.
        if linked && !ready {
            ui.disable();
        }
        let before = form.draft.clone();
        let range = (control == Control::PlaybackEq)
            .then(|| bands::gain_range(p.pid))
            .flatten();
        if let Some(range) = &range
            && eq
                .bands
                .iter()
                .any(|b| b.min < *range.start() || b.max > *range.end())
        {
            caption(
                ui,
                trf!(
                    "Headset range is {0} to +{1} dB.",
                    range.start(),
                    range.end()
                ),
            );
            if !eq.gains().iter().all(|g| range.contains(g)) {
                caption(
                    ui,
                    tr(
                        "Bring each band into range to apply this curve. The original is still saved locally.",
                    ),
                );
            }
        }
        if from_device
            && let Some(live) = live
            && use_device(&mut eq, live)
        {
            for (name, value) in eq.preferences() {
                form.set(name, value);
            }
        }
        let chose_bank = ui
            .push_id((section, &panel.title), |ui| {
                form.equalizer(ui, &mut eq, range)
            })
            .inner;
        let profile = self.library.products.get(&p.model).map(|s| &s.selected);
        let id = ui
            .id()
            .with(("eq-gesture", p.pid, profile, section, &panel.title));
        // The read identity is part of the gesture. A device arriving during
        // an offline slider drag cannot turn its release into a write.
        let basis = live.filter(|_| ready);
        if let Some((start, _)) =
            hardware::completed_edit(ui, id, (before, basis), (form.draft.clone(), basis))
        {
            let changed = form
                .draft
                .iter()
                .filter(|(k, v)| start.get(*k) != Some(*v))
                .map(|(k, _)| k.clone())
                .collect::<Vec<_>>();
            if !self.save_completed_preferences(p, form, &changed) {
                return;
            }
            send = !from_device;
        }
        if ready
            && send
            && let Some(old) = live
            && let Some(value) =
                device_target(&eq, p.pid, old).map(|value| activate_eq(p.pid, value))
            && old != value
        {
            let value = match (old, value) {
                (Value::MicEq(a), Value::MicEq(b))
                    if a.name() != b.name() && (chose_bank || b.name() != "Custom") =>
                {
                    Value::MicEq(b.selection())
                }
                (Value::SpeakerEq(a), Value::SpeakerEq(Curve::Custom(_)))
                    if chose_bank && !matches!(a, Curve::Custom(_)) =>
                {
                    Value::SpeakerEq(Curve::RecallCustom)
                }
                (Value::SoundbarEq(mut a), Value::SoundbarEq(b))
                    if chose_bank && eq.title() == "Custom" && b.preset == Bank::Custom =>
                {
                    // Recall never replaces previously stored gains. An
                    // explicit preview write or slider edit can do that.
                    if a.preset == Bank::Custom {
                        return;
                    }
                    a.preset = Bank::Custom;
                    Value::SoundbarEq(a)
                }
                (Value::NommoEq(a), Value::NommoEq(b))
                    if chose_bank && b.preset == Bank::Custom =>
                {
                    if a.preset == Bank::Custom {
                        return;
                    }
                    let Some(recall) = a.recall(p.pid) else {
                        return;
                    };
                    Value::NommoEq(recall)
                }
                (Value::BandEq(a), Value::BandEq(b))
                    if chose_bank && a.index != b.index && !bands::host_curves(p.pid) =>
                {
                    Value::BandEq(b.selection())
                }
                (Value::HeadphoneEq(a), Value::HeadphoneEq(b))
                    if chose_bank && a.index != b.index =>
                {
                    Value::HeadphoneEq(b.selection())
                }
                _ => value,
            };
            self.send(Job::Change(Change {
                pid: p.pid,
                control,
                previous: old,
                next: value,
            }));
        }
    }
}
impl Form {
    fn equalizer(
        &mut self,
        ui: &mut Ui,
        eq: &mut Editor<'_>,
        range: Option<std::ops::RangeInclusive<i32>>,
    ) -> bool {
        let mut chose_bank = false;
        let start = (eq.mode(), eq.index(), eq.gains().to_vec());
        if eq.spec.modes.len() > 1 {
            let labels = eq
                .spec
                .modes
                .iter()
                .map(|group| tr(&group.name))
                .collect::<Vec<_>>();
            ui.push_id("eq-mode", |ui| {
                if let Some(index) = option_strip(ui, &labels, eq.mode()) {
                    eq.set_mode(index);
                }
            });
        }
        chose_bank |= eq.mode() != start.0;
        let group = eq.group();
        let selected = eq.index();
        if group.curves.len() <= 5 {
            let labels = group
                .curves
                .iter()
                .map(|(name, _)| tr(name))
                .collect::<Vec<_>>();
            if let Some(n) = option_strip(ui, &labels, selected) {
                chose_bank = true;
                eq.choose(n);
            }
        } else {
            ComboBox::from_id_salt(("eq", &group.name))
                .selected_text(tr(eq.title()))
                .width(196.)
                .show_ui(ui, |ui| {
                    for (i, (label, _)) in group.curves.iter().enumerate() {
                        if ui.selectable_label(eq.index() == i, tr(label)).clicked() {
                            chose_bank |= eq.index() != i;
                            eq.choose(i);
                        }
                    }
                });
        }
        chart(ui, eq, range);
        let actions = [tr("Reset bands"), tr("Restore preset")];
        let count = if eq.changed() { 2 } else { 1 };
        match card_action_row(ui, Some(tr("Gain (dB)")), &actions[..count]) {
            Some(0) => {
                eq.edit(vec![0; eq.bands.len()]);
            }
            Some(1) => eq.reset(),
            _ => {}
        }
        if (eq.mode(), eq.index()) != (start.0, start.1) || eq.gains() != start.2 {
            for (name, value) in eq.preferences() {
                self.set(name, value);
            }
        }
        chose_bank
    }
}
fn chart(ui: &mut Ui, eq: &mut Editor<'_>, range: Option<std::ops::RangeInclusive<i32>>) {
    let bands: Vec<_> = eq
        .bands
        .iter()
        .map(|f| {
            let (low, high) = range.as_ref().map_or((f.min, f.max), |r| {
                (f.min.max(*r.start()), f.max.min(*r.end()))
            });
            (f.label.as_str(), low, high)
        })
        .collect();
    let mut gains = eq.gains().to_vec();
    frequency_chart(ui, &bands, &mut gains);
    eq.edit(gains);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_explicit_edits_activate_an_audible_eq_switch() {
        for pid in [0x555, 0x565, 0x56e, 0x567, 0x568] {
            let original = bands::Bank {
                index: 7,
                gains: None,
                enabled: bands::audible_switch(pid).then_some(false),
            };
            let p = &PRODUCTS[&pid];
            let panel = panels::for_tab(p.model, "Sound")
                .iter()
                .find(|group| group.title == "Audio Equalizer")
                .unwrap();
            let mut eq = Editor::open("Sound", panel, |_| None).unwrap();
            assert!(eq.select("Standard", "Custom"));
            eq.edit(vec![2; 10]);
            let preview = device_target(&eq, pid, Value::BandEq(original)).unwrap();
            let Value::BandEq(plan) = preview else {
                panic!()
            };
            assert_eq!(plan.enabled, original.enabled);
            let Value::BandEq(write) = activate_eq(pid, preview) else {
                panic!()
            };
            assert_eq!(write.enabled, original.enabled.map(|_| true));
            assert_eq!(write.gains, Some([2; 10]));
        }
    }

    #[test]
    fn kraken_preview_does_not_turn_stale_levels_into_a_custom_write() {
        for pid in [0x567, 0x568] {
            let p = &PRODUCTS[&pid];
            let panel = panels::for_tab(p.model, "Sound")
                .iter()
                .find(|group| group.title == "Audio Equalizer")
                .unwrap();
            let mut eq = Editor::open("Sound", panel, |_| None).unwrap();
            let bank = bands::Bank {
                index: 8,
                gains: Some([2; 10]),
                enabled: Some(true),
            };
            let live = Value::BandEq(bank);
            assert!(preview_device(&mut eq, pid, live));
            assert_eq!(eq.title(), "Music");
            assert!(!eq.changed());
            assert_eq!(
                device_target(&eq, pid, live),
                Some(Value::BandEq(bands::Bank {
                    gains: Some([4, 3, 2, 1, 1, 1, 2, 2, 1, 0]),
                    ..bank
                }))
            );
            assert!(use_device(&mut eq, live));
            assert_eq!(eq.gains(), [2; 10]);
            let cx = Context::default();
            let mut app = App::workspace(&cx);
            app.hardware.selected = Some(pid);
            app.hardware.connected = vec![pid];
            app.hardware.readings = vec![(Control::PlaybackEq, Ok(live), None)];
            let mut form = Form::default();
            let cards = groups(&app, p, "Sound");
            let card = cards.iter().find(|g| g.name == "Audio Equalizer").unwrap();
            crate::ui::offscreen_frame(&cx, RawInput::default(), |ui| {
                ui.set_width(520.);
                app.render_group(ui, p, "Sound", card, &mut form, true);
            });
            assert!(app.pending.is_none());
            assert!(form.draft.is_empty());
        }
    }

    #[test]
    fn soundbar_onboard_and_local_cards_are_separate_and_open_without_writes() {
        use crate::catalog::speakers::leviathan::{Equalizer, PRO, X};
        for (pid, tab, db, flat) in [(PRO, "EQ", 12, 50), (X, "Sound", 10, 5)] {
            let p = &PRODUCTS[&pid];
            let cx = Context::default();
            let mut app = App::workspace(&cx);
            app.hardware.selected = Some(pid);
            app.hardware.connected = vec![pid];
            let state =
                Value::SoundbarEq(Equalizer::from_registers(pid, Bank::Game, [flat; 10]).unwrap());
            app.hardware.readings = vec![(Control::PlaybackEq, Ok(state), None)];
            assert_eq!(Control::PlaybackEq.tab_for(pid), tab);
            let cards = groups(&app, p, tab);
            let card = cards.iter().find(|g| g.name == "Audio Equalizer").unwrap();
            assert!(card.hardware.is_some());
            let mut form = Form::default();
            crate::ui::offscreen_frame(&cx, RawInput::default(), |ui| {
                ui.set_width(520.);
                app.render_group(ui, p, tab, card, &mut form, true);
            });
            assert!(app.pending.is_none() && form.draft.is_empty());
            let panel = panels::for_tab(pid, tab)
                .iter()
                .find(|p| p.equalizer.is_some())
                .unwrap();
            let mut eq = Editor::open(tab, panel, |_| None).unwrap();
            assert!(use_device(&mut eq, state));
            assert_eq!(eq.title(), "Game");
            assert_eq!(device_target(&eq, pid, state), Some(state));
            assert!(eq.select("Standard", "Music"));
            let Some(Value::SoundbarEq(named)) = device_target(&eq, pid, state) else {
                panic!()
            };
            assert_eq!(named.preset, Bank::Music);
            let levels = [-db, 0, db, 1, -1, 2, -2, 3, -3, 4];
            eq.edit(levels.to_vec());
            let Some(Value::SoundbarEq(custom)) = device_target(&eq, pid, state) else {
                panic!()
            };
            assert_eq!(custom.preset, Bank::Custom);
            assert_eq!(
                custom.gains(),
                if pid == X {
                    levels.map(|n| n & !1)
                } else {
                    levels
                }
            );
            assert!(device_target(&eq, 0x532, state).is_none());
            assert!(device_target(&eq, 0x5a3, state).is_none());
            assert!(use_device(&mut eq, Value::SoundbarEq(custom)));
            assert_eq!(eq.gains(), custom.gains());
        }
        for pid in [0x532, 0x5a3] {
            assert!(!PRODUCTS[&pid].controls.contains(&Control::PlaybackEq));
        }
    }

    #[test]
    fn nommo_offscreen_cards_do_not_write_on_open() {
        use crate::catalog::speakers::v2::{Equalizer, PRO, V2, X};
        for pid in [PRO, V2, X] {
            let cx = Context::default();
            let mut app = App::workspace(&cx);
            let p = &PRODUCTS[&pid];
            let mut form = Form::default();
            app.hardware.selected = Some(pid);
            app.hardware.connected = vec![pid];
            let state = Value::NommoEq(Equalizer {
                preset: Bank::Custom,
                bands: [-12, -8, 1, 0, 0, 2, -3, 4, 9, 12],
            });
            app.hardware.readings = vec![(Control::PlaybackEq, Ok(state), None)];
            if pid != X {
                app.hardware.readings.push((
                    Control::Brightness {
                        tx: 31,
                        extended: true,
                        zone: 0,
                    },
                    Ok(Value::Brightness(177)),
                    None,
                ));
            }
            for (section, name) in [
                ("EQ", "Audio Equalizer"),
                ("Lighting", "Effects"),
                ("Lighting", "Brightness"),
            ] {
                let cards = groups(&app, p, section);
                let cards: Vec<_> = cards.iter().filter(|g| g.name == name).collect();
                if pid == X && section == "Lighting" {
                    assert!(cards.is_empty());
                    continue;
                }
                assert_eq!(cards.len(), 1);
                assert_eq!(cards[0].hardware.is_some(), name != "Effects");
                crate::ui::offscreen_frame(&cx, RawInput::default(), |ui| {
                    ui.set_width(520.);
                    app.render_group(ui, p, section, cards[0], &mut form, true);
                });
                assert!(app.pending.is_none());
                assert!(form.draft.is_empty());
            }
        }
    }

    #[test]
    fn nommo_uses_the_ten_band_editor_and_distinguishes_local_presets() {
        use crate::catalog::speakers::v2::{Equalizer, PRO, V2};
        for pid in [PRO, V2, 0x55e] {
            let tab = Control::PlaybackEq.tab_for(pid);
            let panel = panels::for_tab(pid, tab)
                .iter()
                .find(|p| p.title == Control::PlaybackEq.label())
                .unwrap();
            let mut eq = Editor::open(tab, panel, |_| None).unwrap();
            assert_eq!(eq.bands.len(), 10);
            assert!(eq.bands.iter().all(|f| (f.min, f.max) == (-12, 12)));
            let bands = [-12, 12, 0, 1, -2, 8, -7, 5, -3, 2];
            for preset in [Bank::Game, Bank::Music, Bank::Movie, Bank::Custom] {
                let old = Value::NommoEq(Equalizer { preset, bands });
                assert!(use_device(&mut eq, old));
                assert_eq!(device_target(&eq, pid, old), Some(old));
                assert!(eq.select("Standard", "Custom"));
                assert_eq!(eq.gains(), bands.map(i32::from));
            }
            let old = Value::NommoEq(Equalizer {
                preset: Bank::Game,
                bands,
            });
            assert!(eq.select("Standard", "Default"));
            assert_eq!(device_target(&eq, pid, old).is_some(), pid != V2);
            assert!(eq.select("Standard", "Movie"));
            eq.edit(vec![-12; 10]);
            assert_eq!(
                device_target(&eq, pid, old),
                Some(Value::NommoEq(Equalizer {
                    preset: Bank::Custom,
                    bands: [-12; 10],
                }))
            );
            if eq.spec.modes.len() > 1 {
                eq.set_mode(1);
                assert!(device_target(&eq, pid, old).is_none());
            }
        }
    }
    #[test]
    fn room_presets_use_codes_and_an_edit_preserves_other_signed_tenths() {
        for pid in [0x570, 0x5a2, 0xf66] {
            let panel = panels::for_tab(pid, "Sound")
                .iter()
                .find(|p| p.title == "Audio Equalizer")
                .unwrap();
            let mut eq = Editor::open("Sound", panel, |_| None).unwrap();
            for preset in [
                Curve::Music,
                Curve::Game,
                Curve::Movie,
                Curve::Custom([-17; 10]),
            ] {
                assert!(load_curve(&mut eq, preset));
                assert_eq!(target(&eq, preset), Some(preset));
            }
            let mut gains = eq.gains().to_vec();
            gains[1] = 5;
            eq.edit(gains);
            let mut modified = [-17; 10];
            modified[1] = 50;
            assert_eq!(
                target(&eq, Curve::Custom([-17; 10])),
                Some(Curve::Custom(modified))
            );
            assert!(load_curve(&mut eq, Curve::Movie));
            eq.edit(vec![0; 10]);
            assert_eq!(target(&eq, Curve::Movie), Some(Curve::Custom([0; 10])));
        }
    }
}
