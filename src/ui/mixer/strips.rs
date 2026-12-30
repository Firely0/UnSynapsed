//! Keep the two outputs fixed while the input channels scroll. The routing
//! checkboxes share a column with their faders, even when a source is added.
use super::*;
use crate::catalog::levels::{
    outputs,
    surround::broadcast::{Channel, HEADPHONES},
};
const WIDTH: f32 = 148.;

pub(super) fn show(
    ui: &mut Ui,
    pid: u16,
    devices: &Devices,
    p: &mut Preset,
    peaks: &[u8; N + 4],
    live: bool,
) -> bool {
    ui.add_space(12.);
    ui.horizontal_wrapped(|ui| {
        ui.add_enabled_ui(!live, |ui| {
            let more = p.channels.iter().any(|c| !c.visible);
            ui.add_enabled_ui(more, |ui| {
                ui.menu_button(tr("Add input"), |ui| {
                    for (i, c) in p.channels.iter_mut().enumerate() {
                        if !c.visible && ui.button(tr(CHANNELS[i])).clicked() {
                            c.visible = true;
                            ui.close();
                        }
                    }
                });
            });
        });
        if !live {
            caption(ui,tr("Choose a separate playback device for each source. Route apps to those devices in system sound settings."));
        }
    });
    ui.add_space(8.);
    let mut panel = Panel {
        pid,
        devices,
        peaks,
        live,
        dragging: false,
    };
    let narrow = ui.available_width() < WIDTH * 3. + 64.;
    let mut whole = |ui: &mut Ui| {
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| panel.outputs(ui, p));
            ui.separator();
            if narrow {
                panel.inputs(ui, p);
            } else {
                ScrollArea::horizontal()
                    .id_salt("stream-inputs")
                    .auto_shrink([false, true])
                    .show(ui, |ui| panel.inputs(ui, p));
            }
        });
    };
    if narrow {
        ScrollArea::horizontal().id_salt("mixer").show(ui, whole);
    } else {
        whole(ui);
    }
    panel.dragging
}

struct Panel<'a> {
    pid: u16,
    devices: &'a Devices,
    peaks: &'a [u8; N + 4],
    live: bool,
    dragging: bool,
}

impl Panel<'_> {
    fn outputs(&mut self, ui: &mut Ui, p: &mut Preset) {
        let width = 2. * WIDTH + ui.spacing().item_spacing.x;
        ui.set_width(width);
        heading(ui, tr("Output"));
        ui.horizontal_top(|ui| {
            for (bus, title) in OUTPUTS.into_iter().enumerate() {
                ui.push_id(("master", bus), |ui| {
                    strip(ui, |ui| {
                        ui.strong(tr(title));
                        let out = &mut p.outputs[bus];
                        let label = out.map_or(tr("No output"), |k| {
                            self.devices.outputs.label_or(k, tr("Unavailable"))
                        });
                        ui.add_enabled_ui(!self.live, |ui| {
                            ComboBox::from_id_salt("out")
                                .width(WIDTH - 10.)
                                .truncate()
                                .selected_text(label)
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(out, None, tr("No output"));
                                    for d in &self.devices.outputs.available {
                                        ui.selectable_value(out, Some(d.key), &d.label);
                                    }
                                })
                                .response
                                .on_hover_text(label);
                        });
                        meter(ui, self.peaks[N + bus]);
                        let level = &mut p.master[bus];
                        let kind = if bus == 0 {
                            tr("Stream")
                        } else {
                            tr("Playback")
                        };
                        let (value, active) = fader(ui, level.value, tr(title), kind);
                        self.dragging |= active;
                        level.value = value;
                        let text = if level.enabled {
                            tr("Mute")
                        } else {
                            tr("Muted")
                        };
                        if ui.selectable_label(!level.enabled, text).clicked() {
                            level.enabled = !level.enabled;
                        }
                    });
                });
            }
        });
        routing(
            ui,
            true,
            |ui| {
                ui.add_enabled_ui(p.outputs[1].is_some() || p.monitor, |ui| {
                    ui.checkbox(&mut p.monitor, tr("Monitor Stream Mix"))
                        .on_hover_text(tr("Listen to the stream channels through the playback output at its own master level."));
                });
            },
            |ui, bus| {
                ui.add_sized(vec2(width, 28.), Label::new(tr(OUTPUTS[bus])));
            },
        );
    }
    fn inputs(&mut self, ui: &mut Ui, p: &mut Preset) {
        ui.vertical(|ui| {
            heading(ui, tr("Input"));
            ui.horizontal_top(|ui| {
                for index in (HEADPHONES..N).chain(0..HEADPHONES) {
                    let c = &mut p.channels[index];
                    if !c.visible {
                        continue;
                    }
                    ui.push_id(index, |ui| {
                        ui.vertical(|ui| self.channel(ui, index, c, p.monitor));
                    });
                }
            });
        });
    }
    fn channel(&mut self, ui: &mut Ui, index: usize, c: &mut Channel, monitor: bool) {
        ui.set_width(WIDTH);
        strip(ui, |ui| {
            ui.strong(tr(CHANNELS[index]));
            ui.add_enabled_ui(!self.live, |ui| {
                source(
                    ui,
                    self.devices,
                    self.pid,
                    index,
                    &mut c.source,
                    WIDTH - 10.,
                );
            });
            meter(ui, self.peaks[index]);
            self.dragging |= pair(ui, tr(CHANNELS[index]), c);
            let text = if c.linked {
                tr("Linked")
            } else {
                tr("Link levels")
            };
            if ui
                .selectable_label(c.linked, text)
                .on_hover_text(tr("Use the stream level for both mixes"))
                .clicked()
            {
                c.linked = !c.linked;
                if c.linked {
                    c.edit(0, c.mix[0].value);
                }
            }
        });
        routing(
            ui,
            false,
            |ui| {
                if index < HEADPHONES
                    && ui
                        .add_enabled(!self.live, Button::new(tr("Remove")).small())
                        .on_hover_text(tr("Hide this input and clear its source"))
                        .clicked()
                {
                    c.visible = false;
                    c.source = None;
                }
            },
            |ui, bus| {
                ui.add_enabled_ui(!(monitor && bus == 1), |ui| {
                    let mut value = c.mix[if monitor { 0 } else { bus }].enabled;
                    let text = format!("{} → {}", tr(CHANNELS[index]), tr(OUTPUTS[bus]));
                    if ui
                        .add_sized(vec2(28., 28.), Checkbox::without_text(&mut value))
                        .on_hover_text(text)
                        .changed()
                    {
                        c.mix[bus].enabled = value;
                    }
                });
            },
        );
    }
}
fn routing(
    ui: &mut Ui,
    output: bool,
    top: impl FnOnce(&mut Ui),
    mut row: impl FnMut(&mut Ui, usize),
) {
    ui.add_space(7.);
    let width = ui.available_width();
    let align = if output { Align::Min } else { Align::Center };
    ui.allocate_ui_with_layout(vec2(width, 32.), Layout::top_down(align), |ui| {
        ui.set_min_height(32.);
        top(ui);
    });
    ui.add_space(7.);
    let (marker, _) = ui.allocate_exact_size(vec2(width, 22.), Sense::hover());
    if output {
        ui.painter().text(
            marker.left_center(),
            Align2::LEFT_CENTER,
            tr("ROUTING"),
            FontId::proportional(15.),
            GREEN,
        );
    }
    for bus in 0..2 {
        ui.push_id(("routing", bus), |ui| {
            ui.allocate_ui_with_layout(vec2(width, 30.), Layout::top_down(Align::Center), |ui| {
                ui.set_min_height(30.);
                row(ui, bus);
            });
        });
    }
}
fn strip(ui: &mut Ui, body: impl FnOnce(&mut Ui)) {
    Frame::new()
        .corner_radius(4)
        .fill(BG)
        .inner_margin(4)
        .show(ui, |ui| {
            ui.set_width(WIDTH - 8.);
            ui.vertical_centered(|ui| {
                body(ui);
            });
        });
}
pub(super) fn source(
    ui: &mut Ui,
    devices: &Devices,
    pid: u16,
    index: usize,
    choice: &mut Option<Feed>,
    width: f32,
) {
    use crate::catalog::levels::surround::broadcast::console::{Console, PID};
    let label = choice.map_or(tr("Choose source"), |s| {
        devices.source(s).label_or(s.key(), tr("Unavailable"))
    });
    ComboBox::from_id_salt("source")
        .selected_text(label)
        .truncate()
        .width(width)
        .show_ui(ui, |ui| {
            ui.selectable_value(choice, None, tr("No input"));
            for (title, list, map) in [
                (
                    tr("Playback devices"),
                    &devices.outputs,
                    Feed::Output as fn(outputs::Key) -> Feed,
                ),
                (
                    tr("Recording devices"),
                    &devices.inputs,
                    Feed::Input as fn(outputs::Key) -> Feed,
                ),
            ] {
                let candidate = map([0; 32]);
                let allowed = if pid == PID {
                    Console::allows(index, candidate)
                } else {
                    candidate.allowed(index)
                };
                if !allowed {
                    continue;
                }
                overline(ui, title);
                let mut found = false;
                for d in &list.available {
                    let permitted = if pid == PID {
                        index != 0 || d.pid == Some(PID)
                    } else {
                        index != MIC || accepts_mic(pid, d.pid)
                    };
                    if permitted {
                        ui.selectable_value(choice, Some(map(d.key)), &d.label);
                        found = true;
                    }
                }
                if !found {
                    caption(ui, tr("No matching devices"));
                }
            }
        })
        .response
        .on_hover_text(label);
}
pub(super) fn meter(ui: &mut Ui, peak: u8) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width().max(1.), 4.), Sense::hover());
    ui.painter().rect_filled(r, 2., PANEL);
    let filled = Rect::from_min_size(r.min, vec2(r.width() * f32::from(peak) / 100., r.height()));
    if peak > 0 {
        ui.painter().rect_filled(
            filled,
            2.,
            if peak >= 99 {
                Color32::LIGHT_RED
            } else {
                GREEN
            },
        );
    }
}
fn fader(ui: &mut Ui, mut value: u8, name: &str, kind: &str) -> (u8, bool) {
    caption(ui, kind);
    ui.spacing_mut().slider_width = 136.;
    let width = ui
        .text_style_height(&TextStyle::Body)
        .max(ui.spacing().interact_size.y);
    let (r, _) = ui.allocate_exact_size(vec2(width, 136.), Sense::hover());
    let response = ui
        .place(
            r,
            Slider::new(&mut value, 0..=100)
                .vertical()
                .show_value(false),
        )
        .on_hover_text(format!("{name} · {kind}"));
    let edit = ui.add(
        DragValue::new(&mut value)
            .range(0..=100)
            .update_while_editing(false)
            .suffix("%"),
    );
    (value, response.dragged() || edit.dragged())
}
fn pair(ui: &mut Ui, name: &str, c: &mut Channel) -> bool {
    let mut dragging = false;
    ui.columns(2, |cols| {
        for (bus, col) in cols.iter_mut().enumerate() {
            col.vertical_centered(|ui| {
                let (v, active) = fader(
                    ui,
                    c.mix[bus].value,
                    name,
                    if bus == 0 {
                        tr("Stream")
                    } else {
                        tr("Playback")
                    },
                );
                if v != c.mix[bus].value {
                    c.edit(bus, v);
                }
                dragging |= active;
            });
        }
    });
    dragging
}
