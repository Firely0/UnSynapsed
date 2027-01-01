//! Render the last read-back. A drag previews a single field and queues
//! one operation on release, never the rest of the panel.
use super::*;

pub(super) fn interactive(ui: &Ui) -> bool {
    ui.is_enabled() && !ui.input(edit_cancelled)
}

pub(super) fn ready(ui: &Ui) -> bool {
    interactive(ui)
        && !ui.ctx().input(|i| i.pointer.primary_down())
        && ui.ctx().dragged_id().is_none()
}

// A light draft can be shared by setup and a device page. Resume it only
// while the same editor has been interactive on every intervening frame.
pub(super) fn begin_edit(ui: &mut Ui, editor: impl AsIdSalt) -> bool {
    if !interactive(ui) {
        return false;
    }
    let key = ui.id().with("light-editor").with(editor);
    let frame = ui.ctx().cumulative_frame_nr();
    let held = ui.input(|i| {
        !i.pointer.primary_pressed() && (i.pointer.primary_down() || i.pointer.primary_released())
    });
    let continued = ui.data_mut(|data| {
        let active = data
            .get_temp::<u64>(key)
            .is_some_and(|last| last + 1 >= frame);
        if active || !held {
            data.insert_temp(key, frame);
        }
        active
    });
    if held && !continued {
        // A button pressed before a focus change can still report a click
        // on release. Wait for the held pointer to leave this gesture.
        ui.disable();
    }
    continued
}

// A release can still reach a button on the frame that loses focus.
pub(super) fn take_preview<T>(ui: &Ui, preview: &mut Option<T>) -> Option<T> {
    if ready(ui) {
        return preview.take();
    }
    if !interactive(ui) {
        *preview = None;
    }
    None
}

pub(super) fn changed(setting: Setting, pid: u16, c: &Controls) -> bool {
    if c.mode_warning(pid).is_some() {
        return false;
    }
    match setting {
        Setting::ColorMode(v) => c.can_switch(pid) && c.kind.is_some_and(|old| v != old),
        Setting::Power(v) => c.power.is_some_and(|old| v != old),
        Setting::White(v) => c.white_ready(pid) && c.white.is_some_and(|old| v != old),
        Setting::Chroma(v) => c.color_ready(pid) && c.chroma.is_some_and(|old| v != old),
        Setting::Temperature(v) => c.white_ready(pid) && c.temperature.is_some_and(|old| v != old),
        Setting::Effect(old, next) => {
            c.color_ready(pid) && c.effects == Some(old) && old.current != Some(next)
        }
    }
}

pub(super) fn locked(ui: &mut Ui, pid: u16, c: &Controls) -> bool {
    if let Some(reason) = c.mode_warning(pid) {
        caption(ui, tr(reason));
        return true;
    }
    if pid == wifi::KEY_LIGHT {
        if let Some(message) = c.key_access.warning() {
            caption(ui, tr(message));
            return true;
        }
        caption(
            ui,
            tr(
                "Key Light Chroma uses hardware effects only. Studio and Chroma Link streaming are unavailable.",
            ),
        );
    }
    false
}

pub(super) fn temperature_warning(ui: &mut Ui, pid: u16, c: &Controls) {
    if let (Some(k), Some(range)) = (c.reported_temperature, wifi::kelvin(pid))
        && !range.contains(&k)
    {
        caption(
            ui,
            trf!(
                "The light reported {0} K. Temperature editing requires a reading from {1} to {2} K.",
                k,
                range.start(),
                range.end()
            ),
        );
    }
}

pub(super) fn edit(
    ui: &mut Ui,
    pid: u16,
    c: &Controls,
    draft: &mut Option<Setting>,
) -> Option<Setting> {
    ui.separator();
    temperature_warning(ui, pid, c);
    if locked(ui, pid, c) {
        *draft = None;
        return None;
    }
    if !begin_edit(ui, ("setup", pid)) {
        *draft = None;
    }
    if let Some(on) = c.power
        && command(ui, if on { tr("Turn off") } else { tr("Turn on") }).clicked()
    {
        *draft = Some(Setting::Power(!on));
    }
    if c.can_switch(pid)
        && let Some(i) = option_strip(
            ui,
            &[tr("White light"), "Chroma"],
            usize::from(c.color_ready(pid)),
        )
    {
        *draft = Some(Setting::ColorMode(i as u8));
    }
    if c.white_ready(pid)
        && let (Some(current), Some(range)) = (c.temperature, wifi::kelvin(pid))
    {
        let mut v = if let Some(Setting::Temperature(v)) = *draft {
            v
        } else {
            current
        };
        ui.label(tr("Temperature"));
        if amount(ui, "kelvin", &mut v, range, 100, " K", true) {
            *draft = Some(Setting::Temperature(v));
        }
    }
    for (name, value, white) in [("White", c.white, true), ("Chroma", c.chroma, false)] {
        let ready = if white {
            c.white_ready(pid)
        } else {
            c.color_ready(pid)
        };
        if ready && let Some(current) = value {
            ui.push_id(name, |ui| {
                let mut v = match (*draft, white) {
                    (Some(Setting::White(v)), true) | (Some(Setting::Chroma(v)), false) => v,
                    _ => current,
                };
                ui.label(tr(name));
                let limit = c.limits[usize::from(!white)];
                if amount(ui, "level", &mut v, 0..=limit, 1, "%", limit > 0) {
                    *draft = Some(if white {
                        Setting::White(v)
                    } else {
                        Setting::Chroma(v)
                    });
                }
                if limit < 100 {
                    caption(ui, trf!("Max {0}%", limit));
                }
            });
        }
    }
    if c.color_ready(pid)
        && let Some(effects) = c.effects
    {
        ui.separator();
        overline(ui, tr("QUICK EFFECTS"));
        let prior = match *draft {
            Some(Setting::Effect(old, v)) if old == effects => v,
            _ => effects
                .current
                .unwrap_or(crate::catalog::Value::Effect(8, [0; 3])),
        };
        let mut next = prior;
        super::super::preset::zone(ui, pid, effects.mask, &mut next);
        if prior != next {
            *draft = Some(Setting::Effect(effects, next));
        }
    }
    take_preview(ui, draft).filter(|&s| changed(s, pid, c))
}

#[test]
fn fixed_mode_lights_require_a_color_report_and_explain_rejected_modes() {
    let ctx = Context::default();
    let previous = Language::current();
    for &lang in Language::ALL {
        lang.activate();
        crate::ui::configure_fonts(&ctx);
        for kind in [None, Some(0), Some(1), Some(2)] {
            let c = Controls {
                power: kind.map(|_| true),
                kind,
                limits: [100, 100],
                chroma: Some(50),
                ..Default::default()
            };
            for pid in [0x310, 0x316, 0x317] {
                assert!(!c.can_switch(pid));
                let ok = matches!(kind, Some(1 | 2));
                assert_eq!(c.color_ready(pid), ok);
                assert_eq!(changed(Setting::Chroma(75), pid, &c), ok);
                assert_eq!(changed(Setting::Power(false), pid, &c), ok);
                assert!(!changed(Setting::ColorMode(1), pid, &c));
                if !ok {
                    let mut draft = Some(Setting::Chroma(75));
                    let output = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                        assert!(edit(ui, pid, &c, &mut draft).is_none());
                    });
                    assert!(draft.is_none());
                    let warning = tr(c.mode_warning(pid).unwrap());
                    assert!(
                        output
                            .shapes
                            .iter()
                            .any(|s| matches!(&s.shape, Shape::Text(t)
                        if t.galley.text() == warning)),
                        "{lang:?}"
                    );
                }
            }
            for pid in 0x30d..=0x30f {
                assert_eq!(c.can_switch(pid), matches!(kind, Some(0 | 1)));
                assert_eq!(changed(Setting::ColorMode(1), pid, &c), kind == Some(0));
            }
        }
    }
    previous.activate();
}

#[test]
fn white_light_controls_follow_the_active_channel_on_both_editors() {
    let c = Controls {
        kind: Some(1),
        power: Some(true),
        temperature: Some(4000),
        white: Some(50),
        ..Default::default()
    };
    for setting in [Setting::Temperature(4100), Setting::White(55)] {
        assert!(changed(setting, 0x316, &c));
        for pid in 0x30d..=0x30f {
            assert!(!changed(setting, pid, &c));
            for kind in [0, 2] {
                assert!(changed(
                    setting,
                    pid,
                    &Controls {
                        kind: Some(kind),
                        ..c
                    }
                ));
            }
        }
    }
}

#[test]
fn an_unexpected_temperature_is_visible_and_cancels_pending_edits_in_every_language() {
    let ctx = Context::default();
    let previous = Language::current();
    for &lang in Language::ALL {
        lang.activate();
        crate::ui::configure_fonts(&ctx);
        let c = Controls {
            kind: Some(0),
            reported_temperature: Some(2800),
            ..Default::default()
        };
        let mut draft = Some(Setting::Temperature(3000));
        let output = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            assert!(edit(ui, 0x30f, &c, &mut draft).is_none());
        });
        assert!(draft.is_none());
        assert!(
            output
                .shapes
                .iter()
                .any(|s| matches!(&s.shape, Shape::Text(t)
            if ["2800","3000","7000"].iter().all(|k| t.galley.text().contains(k)))),
            "{lang:?}"
        );
    }
    previous.activate();
}

#[test]
fn busy_and_unconfirmed_key_lights_clear_edits_in_every_language() {
    let ctx = Context::default();
    let previous = Language::current();
    for &lang in Language::ALL {
        lang.activate();
        crate::ui::configure_fonts(&ctx);
        for access in [wifi::KeyAccess::Busy, wifi::KeyAccess::Unknown] {
            let c = Controls {
                key_access: access,
                white: Some(10),
                ..Default::default()
            };
            let mut draft = Some(Setting::White(80));
            let output = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                assert!(edit(ui, wifi::KEY_LIGHT, &c, &mut draft).is_none());
                assert!(!locked(
                    ui,
                    0x30d,
                    &Controls {
                        kind: Some(1),
                        ..c.clone()
                    }
                ));
            });
            assert!(draft.is_none());
            let warning = tr(access.warning().unwrap());
            assert!(
                output
                    .shapes
                    .iter()
                    .any(|s| matches!(&s.shape, Shape::Text(t) if t.galley.text()==warning)),
                "{lang:?}"
            );
        }
    }
    previous.activate();
}
