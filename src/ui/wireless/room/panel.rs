use super::*;
use crate::studio::Timeline;

pub(super) struct Editor<'a> {
    pub controls: &'a Controls,
    pub light: Light,
    pub preview: &'a mut Option<Setting>,
    pub room: &'a mut Room,
    pub advanced: bool,
    pub options: &'a mut Options,
    pub job: &'a mut Option<Action>,
}
impl Editor<'_> {
    pub fn draw(&mut self, ui: &mut Ui, saved: &BTreeMap<String, Timeline>) {
        let c = self.controls;
        if !ui.input(|i| i.focused) {
            *self.preview = None;
            self.room.rules_preview = None;
        }
        let mut on = c.power.unwrap_or(true);
        let mut chroma = c.kind != Some(0);
        let pid = self.light.pid;
        let choice = matches!(pid, 0x30d..=0x30f) && c.kind.is_some();
        ui.columns(2, |columns| {
            let [left, right] = columns else { return };
            card(left, |ui| {
                heading(
                    ui,
                    if pid == 0x30c {
                        tr("Panel light")
                    } else if pid == crate::catalog::room_lights::STRIP || pid == 0x317 {
                        tr("Power")
                    } else {
                        tr("White light")
                    },
                );
                if let Some(old) = c.power {
                    field_switch(ui, &mut on, tr("Power"));
                    if on != old {
                        *self.preview = Some(Setting::Power(on));
                    }
                    ui.add_space(10.);
                }
                ui.add_enabled_ui(on, |ui| {
                    if choice {
                        if let Some(i) =
                            option_strip(ui, &[tr("White light"), "Chroma"], usize::from(chroma))
                        {
                            *self.preview = Some(Setting::ColorMode(i as u8));
                            chroma = i == 1;
                        }
                        ui.add_space(12.);
                    }
                    if let (Some(k), Some(range)) = (c.temperature, wifi::kelvin(pid)) {
                        ui.add_enabled_ui(!choice || !chroma, |ui| {
                            ui.label(if pid == 0x30c {
                                tr("WARMTH")
                            } else {
                                tr("COLOR TEMPERATURE")
                            });
                            let mut v = match self.preview {
                                Some(Setting::Temperature(k)) => *k,
                                _ => k,
                            };
                            if amount(ui, "temperature", &mut v, range, 100, " K", true) {
                                *self.preview = Some(Setting::Temperature(v));
                            }
                            ui.horizontal(|ui| {
                                caption(ui, tr("Warm"));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    caption(ui, tr("Cool"))
                                });
                            });
                        });
                    }
                    if pid == 0x30c {
                        self.level(ui, true);
                    }
                    if (pid == crate::catalog::room_lights::STRIP || pid == 0x317)
                        && let Some(n) = c.strip
                    {
                        caption(ui, trf!("{0} LEDs detected", n));
                    }
                });
            });
            if pid == 0x316 {
                self.policy(left);
            }
            if c.white.is_some() || c.chroma.is_some() {
                card(right, |ui| {
                    heading(
                        ui,
                        if pid == 0x30c {
                            tr("Chroma brightness")
                        } else {
                            tr("Brightness")
                        },
                    );
                    ui.add_enabled_ui(on, |ui| {
                        if pid != 0x30c && c.white.is_some() && (!choice || !chroma) {
                            self.level(ui, true);
                        }
                        if !choice || chroma {
                            self.level(ui, false);
                        }
                    });
                });
            }
            if c.effects.is_some() || pid != 0x30c {
                card(right, |ui| {
                    heading(ui, tr("Effects"));
                    ui.add_enabled_ui(on && chroma, |ui| self.effects(ui, saved));
                });
            }
        });
        if lighting::ready(ui)
            && self.job.is_none()
            && let Some(s) = self.preview.take().filter(|&s| lighting::changed(s, c))
        {
            *self.job = Some(Action::Set(s));
        }
    }
    fn level(&mut self, ui: &mut Ui, white: bool) {
        let c = self.controls;
        let Some(current) = (if white { c.white } else { c.chroma }) else {
            return;
        };
        let mut v = match (*self.preview, white) {
            (Some(Setting::White(n)), true) | (Some(Setting::Chroma(n)), false) => n,
            _ => current,
        };
        let limit = c.limits[usize::from(!white)];
        let id = if white { "White light" } else { "Chroma" };
        ui.label(tr(id));
        if amount(ui, id, &mut v, 0..=limit, 1, "%", limit > 0) {
            *self.preview = Some(if white {
                Setting::White(v)
            } else {
                Setting::Chroma(v)
            });
        }
        if limit < 100 {
            caption(ui, trf!("Maximum {0}% on this power source.", limit));
        }
    }
    fn effects(&mut self, ui: &mut Ui, saved: &BTreeMap<String, Timeline>) {
        let room = &mut self.room;
        let current = room
            .controllers
            .get(&self.light.key())
            .and_then(|c| c.playing.as_deref());
        if self.light.pid != 0x30c {
            if let Some(choice) = option_strip(
                ui,
                &[tr("Quick Effects"), tr("Advanced Effects")],
                usize::from(room.advanced),
            ) {
                room.advanced = choice == 1;
                if !room.advanced && current.is_some() {
                    *self.job = Some(Action::Quick);
                }
            }
            ui.add_space(10.);
        }
        if room.advanced {
            if !self.advanced {
                caption(
                    ui,
                    tr("Turn on UnSynapsed override to stream a Studio effect."),
                );
            }
            let mut usable = 0;
            ui.add_enabled_ui(self.advanced, |ui| {
                for (name, t) in saved.iter().filter(|(_, t)| wifi::room::compatible(t)) {
                    usable += 1;
                    if ui
                        .selectable_label(current == Some(name.as_str()), name)
                        .clicked()
                    {
                        *self.job = Some(Action::Play(name.clone(), t.clone()));
                    }
                }
                if current.is_some() && command(ui, tr("Stop effect")).clicked() {
                    *self.job = Some(Action::Quick);
                }
            });
            if usable == 0 {
                caption(
                    ui,
                    tr("In Chroma Studio, save a Studio effect with layers set to all devices."),
                );
            }
        } else if let Some(effects) = self.controls.effects {
            let prev = match *self.preview {
                Some(Setting::Effect(old, v)) if old == effects => v,
                _ => effects
                    .current
                    .unwrap_or(crate::catalog::Value::Effect(8, [0; 3])),
            };
            let mut next = prev;
            crate::ui::preset::zone(ui, self.light.pid, effects.mask, &mut next);
            if prev != next {
                *self.preview = Some(Setting::Effect(effects, next));
            }
        } else {
            caption(ui, tr("No quick effects reported by this light."));
        }
    }
    fn policy(&mut self, ui: &mut Ui) {
        card(ui, |ui| {
            begin_card_header(ui);
            software_heading(ui, tr("Switch off lighting"));
            let tip = tr("These rules run while override is on and your system reports activity.");
            crate::ui::device_pages::header_help(ui, tip);
            let mut opts = self.room.rules_preview.unwrap_or(*self.options);
            let old = opts;
            let mut n = opts.minutes.clamp(1, 15);
            let mut changed = false;
            crate::ui::product_page::settings::switch_off_rows(
                ui,
                None,
                Some(&mut opts.display),
                Some((&mut opts.idle, false)),
                |ui, enabled| {
                    changed = amount(ui, "room-idle", &mut n, 1..=15, 1, " min", enabled);
                },
            );
            if changed {
                opts.minutes = n;
            }
            if old != opts {
                self.room.rules_preview = Some(opts);
            }
            if lighting::ready(ui)
                && let Some(v) = self.room.rules_preview.take()
            {
                *self.options = v;
            }
            caption(
                ui,
                tr("These rules run while override is on and your system reports activity."),
            );
        });
    }
}

pub(super) fn bends(
    ui: &mut Ui,
    c: &Controls,
    opts: &mut Options,
    owns: bool,
    job: &mut Option<Action>,
    lighting_tab: &mut bool,
) {
    card(ui, |ui| {
        heading(ui, tr("Device layout"));
        ui.label(tr(
            "Set bends on the LED strip and how many LEDs are assigned to each section.",
        ));
        let Some(n) = c.strip else {
            caption(
                ui,
                tr("No LED count reported. Check the strip connection and read settings."),
            );
            return;
        };
        let mut layout = opts.bends.for_count(n);
        let before = layout;
        ui.add_space(14.);
        ui.horizontal_wrapped(|ui| {
            for count in 0..4u8 {
                let selected = layout.lengths().len() == usize::from(count) + 1;
                let (r, res) = ui.allocate_exact_size(vec2(90., 72.), Sense::click());
                if n > count && res.clicked() {
                    layout = strip::Layout::split(n, count);
                }
                let points = [
                    pos2(15., 15.),
                    pos2(75., 15.),
                    pos2(75., 43.),
                    pos2(15., 43.),
                    pos2(15., 19.),
                ];
                let col = if selected { GREEN } else { INK };
                border(ui, r, 4, if selected { GREEN } else { EDGE });
                ui.painter().add(Shape::line(
                    points[..usize::from(count) + 2]
                        .iter()
                        .map(|p| *p + r.min.to_vec2())
                        .collect(),
                    Stroke::new(2., col),
                ));
                text(
                    ui,
                    r.center_bottom() - vec2(0., 5.),
                    Align2::CENTER_BOTTOM,
                    if count == 1 {
                        tr("1 bend").into()
                    } else {
                        trf!("{0} bends", count)
                    },
                    12.,
                    col,
                );
            }
        });
        ui.add_space(16.);
        for idx in 0..layout.lengths().len() {
            ui.push_id(idx, |ui| {
                let max = layout.max_length(idx, n).unwrap_or(1).max(1);
                let mut len = layout.lengths()[idx];
                ui.horizontal_wrapped(|ui| {
                    ui.label(trf!("Section {0}", idx + 1));
                    let response = ui.add(
                        DragValue::new(&mut len)
                            .range(1..=max)
                            .suffix(format!(" {}", tr("LEDs")))
                            .update_while_editing(false),
                    );
                    if response.changed() {
                        layout.set(idx, n, len);
                    }
                    if ui
                        .add_enabled(owns && c.power == Some(true), Button::new(tr("Identify")))
                        .on_hover_text(tr("Flash this section white three times"))
                        .clicked()
                    {
                        *job = Some(Action::Flash {
                            segment: idx,
                            expected: n,
                        });
                    }
                });
            });
        }
        ui.add_space(15.);
        ui.label(trf!(
            "{0} LEDs configured     ·     {1} LEDs detected",
            layout.configured(),
            n
        ));
        if before != layout {
            opts.bends = layout;
        }
        if !owns || c.power != Some(true) {
            ui.horizontal_wrapped(|ui| {
                caption(
                    ui,
                    tr("Turn on the light and UnSynapsed override to identify a section."),
                );
                if ui.link(tr("Lighting")).clicked() {
                    *lighting_tab = true;
                }
            });
        }
    });
}
