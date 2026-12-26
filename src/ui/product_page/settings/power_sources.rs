//! The source tabs are a view, never a request to change power or hardware.
use super::*;
use crate::catalog::{
    Control,
    system::{
        self, Field as Mode, Logo,
        banks::{self, Banks, Brightness, Off, Sleep, Source, Supply},
        follow::{self, Action, Request},
    },
};
use std::time::Instant;

const BRIGHT: &str = "Brightness";
const OFF: &str = "Switch Off Lighting";
pub(super) fn panel(pid: u16, name: &str) -> bool {
    matches!(name, BRIGHT | OFF | system::LIGHTING) && system::dual_power(pid)
}

pub(super) fn supply(ui: &Ui) -> Supply {
    let id = Id::new("current system supply");
    if let Some((_, s)) = ui
        .data(|d| d.get_temp::<(Instant, Supply)>(id))
        .filter(|(when, _)| when.elapsed() < Duration::from_secs(1))
    {
        return s;
    }
    let current = Supply::sample();
    ui.data_mut(|d| d.insert_temp(id, (Instant::now(), current)));
    current
}
pub(super) fn choose(ui: &mut Ui, id: Id, actual: Option<Source>) -> Source {
    let last: Option<(Source, Option<Source>)> = ui.data(|d| d.get_temp(id));
    let selected = last
        .filter(|(_, s)| *s == actual)
        .map(|(s, _)| s)
        .or(actual)
        .unwrap_or(Source::Plugged);
    let mut i = usize::from(selected == Source::Battery);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width().min(345.), 36.), Sense::hover());
    segments(
        ui,
        r,
        "power-source",
        &[tr(Source::Plugged.label()), tr(Source::Battery.label())],
        &mut i,
    );
    let source = [Source::Plugged, Source::Battery][i];
    ui.data_mut(|d| d.insert_temp(id, (source, actual)));
    source
}

fn shutoff(ui: &mut Ui, source: Source, off: &mut Off) {
    check_option(ui, &mut off.display, tr("When display is turned off"));
    let mut timed = off.idle.is_some();
    let mut minutes = off.idle.unwrap_or(15);
    check_option(ui, &mut timed, tr("When idle for (minutes)"));
    amount(ui, "minutes", &mut minutes, 1..=60, 1, " min", timed);
    off.idle = timed.then_some(minutes);
    if source != Source::Plugged {
        let mut low = off.low.is_some();
        let mut threshold = off.low.unwrap_or(20);
        check_option(ui, &mut low, tr("When battery level falls below"));
        amount(ui, "low", &mut threshold, 10..=50, 1, "%", low);
        off.low = low.then_some(threshold);
    }
}
fn illuminate(ui: &mut Ui, pid: u16, group: &str, source: Source, lights: &mut banks::Lights) {
    if group == BRIGHT {
        let mut b = lights.keyboard.unwrap_or(Brightness {
            enabled: true,
            level: 100,
        });
        let toggle = field_switch(ui, &mut b.enabled, tr("Enabled")).changed();
        if toggle && b.enabled && b.level == 0 {
            b.level = 100;
        }
        if amount(
            ui,
            "keyboard-backlight",
            &mut b.level,
            0..=100,
            1,
            "%",
            b.enabled,
        ) || toggle
        {
            lights.keyboard = Some(b)
        }
        if lights.keyboard.is_none() {
            caption(
                ui,
                tr("Choose a brightness or read the keyboard to start from its current level."),
            );
        }
        return;
    }
    if Mode::Lid.supported(pid) {
        ui.label(tr("Logo Effect"));
        let modes = [Logo::Static, Logo::Breathing, Logo::Off];
        let mut selected = modes
            .iter()
            .position(|mode| Some(*mode) == lights.lid)
            .unwrap_or(modes.len());
        let (r, _) =
            ui.allocate_exact_size(vec2(ui.available_width().min(340.), 36.), Sense::hover());
        segments(ui, r, "lid", &modes.map(|m| tr(m.name())), &mut selected);
        if let Some(&logo) = modes.get(selected) {
            lights.lid = Some(logo);
        }
    }
    if Mode::Vapor.supported(pid) {
        ui.add_space(8.);
        let mut on = lights.vapor.unwrap_or_default();
        if field_switch(ui, &mut on, tr("Vapor Chamber Lighting")).changed() {
            lights.vapor = Some(on)
        }
        if source != Source::Plugged {
            ui.add_enabled_ui(on, |ui| {
                let mut mode = lights.sleep.unwrap_or(Sleep {
                    mode: 0,
                    minutes: 0,
                });
                let mut enabled = mode.mode != 0;
                let mut timer = mode.mode == 2;
                let mut minutes = if timer { mode.minutes } else { 20 };
                let changed =
                    check_option(ui, &mut enabled, tr("Keep lighting on during sleep")).changed();
                let timed = ui
                    .add_enabled_ui(enabled, |ui| {
                        check_option(ui, &mut timer, tr("Switch off after"))
                    })
                    .inner
                    .changed();
                let length = amount(
                    ui,
                    "vapor-timeout",
                    &mut minutes,
                    1..=60,
                    1,
                    " min",
                    enabled && timer,
                );
                if changed || timed || length {
                    mode.mode = if !enabled {
                        0
                    } else if timer {
                        2
                    } else {
                        1
                    };
                    mode.minutes = if mode.mode == 2 { minutes } else { 0 };
                    lights.sleep = Some(mode);
                }
            });
        }
    }
}
fn link(b: &mut Banks, off: bool, source: Source) {
    let saved = b.get(source);
    if off {
        if b.off_linked {
            b.shared.off = saved.off;
        } else {
            if b.plugged.off == Off::default() {
                b.plugged.off = saved.off;
                b.plugged.off.low = None;
            }
            if b.battery.off == Off::default() {
                b.battery.off = saved.off;
            }
        }
    } else if b.linked {
        b.shared.lights = saved.lights;
    } else {
        for side in [&mut b.plugged, &mut b.battery] {
            if side.lights == banks::Lights::default() {
                side.lights = saved.lights;
            }
        }
    }
}

impl App {
    pub(super) fn power_source_card(
        &mut self,
        ui: &mut Ui,
        p: &Product,
        g: &Group,
        form: &mut Form,
    ) {
        let pid = p.pid;
        let profile = self
            .library
            .products
            .get(&p.model)
            .map_or("Default", |s| s.selected.as_str())
            .to_owned();
        let reading = self.hardware.selected == Some(pid)
            && self.hardware.connected.contains(&pid)
            && !self.product.preview
            && !self.catalog_preview(pid);
        let live = self
            .hardware
            .readings
            .iter()
            .filter_map(|(c, v, _)| {
                if !reading || !follow::supported(*c) {
                    return None;
                }
                Some((*c, *v.as_ref().ok()?))
            })
            .collect::<Vec<_>>();
        let active = reading && self.pending.is_none() && !live.is_empty();
        let power = supply(ui);
        let k = banks::key();
        let mut b = match form.get(&k) {
            Some(Preference::SystemLighting(v)) if v.validate(pid).is_ok() => **v,
            _ => {
                let mut b = Banks::default();
                for (name, value) in p.profile_values(&form.saved) {
                    if let Some(c) = p.controls.iter().find(|c| c.label() == name) {
                        b.shared.lights.seed(*c, value);
                    }
                }
                if let Some(Preference::Number(n @ 0..=100)) =
                    form.get(&key("Lighting", BRIGHT, BRIGHT))
                {
                    b.shared.lights.keyboard = Some(Brightness {
                        level: *n as u8,
                        enabled: form.get(&key("Lighting", BRIGHT, "Enabled"))
                            != Some(&Preference::Toggle(false)),
                    });
                }
                if let Some(Preference::Toggle(true)) = form.get(&key("Lighting", OFF, "Idle")) {
                    b.shared.off.idle = match form.get(&key("Lighting", OFF, "Idle Timeout")) {
                        Some(Preference::Number(n @ 1..=60)) => Some(*n as u8),
                        _ => Some(15),
                    }
                }
                b.shared.off.display = form.get(&key("Lighting", OFF, "Display Off"))
                    == Some(&Preference::Toggle(true));
                b
            }
        };
        if let Some(src) = b.current(power, false) {
            for &(c, v) in &live {
                b.at(src).lights.seed(c, v);
            }
        }
        let start = b;
        let off = g.name == OFF;
        let id = Id::new(("system-power", pid, &profile, off));
        let last = ui
            .data(|d| d.get_temp::<(Source, Option<Source>)>(id))
            .filter(|(_, s)| *s == power.source);
        let was_shared = if off { b.off_linked } else { b.linked };
        let prior = if was_shared {
            Source::Shared
        } else {
            last.map(|(s, _)| s)
                .or(power.source)
                .unwrap_or(Source::Plugged)
        };
        let linked = if off {
            &mut b.off_linked
        } else {
            &mut b.linked
        };
        let toggled = field_switch(
            ui,
            linked,
            tr("Use the same settings for both power sources"),
        )
        .changed();
        let both = *linked;
        if toggled {
            link(&mut b, off, prior)
        }
        let src = if both {
            Source::Shared
        } else {
            choose(ui, id, power.source)
        };
        ui.add_space(5.);
        let bank = b.at(src);
        ui.push_id(src.label(), |ui| {
            if off {
                shutoff(ui, src, &mut bank.off)
            } else {
                illuminate(ui, pid, g.name, src, &mut bank.lights)
            }
        });
        let mut action = None;
        if b != start {
            form.set(k.clone(), Preference::SystemLighting(Box::new(b)));
        }
        if let Some(old) = hardware::completed_edit(ui, ui.id().with(("supply-edit", id)), start, b)
            && old != b
            && self.save_completed_preferences(p, form, std::slice::from_ref(&k))
        {
            if off {
                action = Some(Action::Off)
            } else if old.linked != b.linked {
                action = Some(Action::Follow)
            } else {
                let was = old.get(src).lights;
                let now = b.get(src).lights;
                if let Some(&(c, _)) = live
                    .iter()
                    .find(|(c, _)| was.value(*c, true) != now.value(*c, true))
                {
                    action = Some(Action::Edit(c, src))
                }
            }
        }
        let matching = b.current(power, off) == Some(src);
        if !both || g.name == BRIGHT {
            if let Some(current) = power.source {
                ui.weak(trf!("Current power source  ·  {0}", tr(current.label())));
            } else {
                ui.weak(tr("Power source unavailable"));
            }
        }
        if !both && !matching {
            caption(
                ui,
                tr("These settings are saved for the selected power source."),
            );
        }
        if g.name == BRIGHT {
            if let Some(rule) = self.hardware.power_rules.get(&pid) {
                ui.separator();
                ui.label(trf!("Following power changes  ·  {0}", rule.profile));
                if active && command(ui, tr("Stop following")).clicked() {
                    action = Some(Action::Stop)
                }
            }
            if active && form.get(&k).is_some() && command(ui, tr("Use saved lighting")).clicked() {
                action = Some(Action::Follow)
            }
            if g.hardware.is_some()
                && self
                    .hardware
                    .readings
                    .iter()
                    .any(|(c, _, _)| matches!(c, Control::Zone { .. }))
            {
                expandable_subcard(ui, tr("Individual zone controls"), None, |ui| {
                    self.product_controls(ui, pid, Some(("Lighting", BRIGHT)));
                });
            }
        }
        if active && let Some(action) = action {
            let job = Job::PowerLight(Box::new(Request {
                pid,
                profile,
                banks: b,
                action,
                expected: live,
            }));
            if action == Action::Follow {
                self.confirmation = Some(job)
            } else {
                self.send(job)
            }
        }
    }
}
