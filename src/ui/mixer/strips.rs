//! Keep the two outputs fixed while the input channels scroll. The routing
//! checkboxes share a column with their faders, even when a source is added.
use super::*;
use crate::catalog::levels::{
    outputs,
    surround::broadcast::{Channel, HEADPHONES},
};
const MIN_STRIP_WIDTH: f32 = 180.;
const STRIP_PADDING: i8 = 8;
const FADER_HEIGHT: f32 = 144.;
const FADER_LABEL_HEIGHT: f32 = 24.;
const FADER_VALUE_HEIGHT: f32 = 32.;
const FADER_BOTTOM_PAD: f32 = 6.;

// Fill the available deck before falling back to horizontal scrolling.
fn strip_width(available: f32, gap: f32, count: usize) -> f32 {
    ((available - gap * (count - 1) as f32) / count as f32).max(MIN_STRIP_WIDTH)
}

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
    let count = 2 + p.channels.iter().filter(|c| c.visible).count();
    let gap = ui.spacing().item_spacing.x;
    let available = ui.available_width();
    let width = strip_width(available, gap, count);
    let mut panel = Panel {
        width,
        pid,
        devices,
        peaks,
        live,
        dragging: false,
    };
    let narrow = available < MIN_STRIP_WIDTH * 3. + gap * 2.;
    let mut whole = |ui: &mut Ui| {
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| panel.outputs(ui, p));
            // A vertical Separator consumes the remaining height of the page's
            // scroll area. The channel gutter separates the groups instead.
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
        ScrollArea::horizontal()
            .id_salt("mixer")
            .auto_shrink([false, true])
            .show(ui, whole);
    } else {
        whole(ui);
    }
    panel.dragging
}

struct Panel<'a> {
    width: f32,
    pid: u16,
    devices: &'a Devices,
    peaks: &'a [u8; N + 4],
    live: bool,
    dragging: bool,
}

impl Panel<'_> {
    fn outputs(&mut self, ui: &mut Ui, p: &mut Preset) {
        let width = 2. * self.width + ui.spacing().item_spacing.x;
        ui.set_width(width);
        heading(ui, tr("Output"));
        ui.horizontal_top(|ui| {
            for (bus, title) in OUTPUTS.into_iter().enumerate() {
                ui.push_id(("master", bus), |ui| {
                    strip(ui, self.width, |ui| {
                        strip_title(ui, tr(title));
                        let out = &mut p.outputs[bus];
                        let label = out.map_or(tr("No output"), |k| {
                            self.devices.outputs.label_or(k, tr("Unavailable"))
                        });
                        ui.add_enabled_ui(!self.live, |ui| {
                            ComboBox::from_id_salt("out")
                                .width((ui.available_width() - 24.).max(1.))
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
                        let row = fader_row(ui);
                        let (value, active) = fader(ui, row, level.value, tr(title), kind);
                        self.dragging |= active;
                        level.value = value;
                        let text = if level.enabled {
                            tr("Mute")
                        } else {
                            tr("Muted")
                        };
                        if strip_button(ui, !level.enabled, text).clicked() {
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
                    check_option(ui, &mut p.monitor, tr("Monitor Stream Mix"))
                        .on_hover_text(tr(
                            "Listen to the stream channels through the playback output at its own master level.",
                        ));
                });
            },
            |ui, bus| {
                ui.add_sized(vec2(width, 28.), Label::new(tr(OUTPUTS[bus])));
            },
        );
    }
    fn inputs(&mut self, ui: &mut Ui, p: &mut Preset) {
        ui.vertical(|ui| {
            let count = p.channels.iter().filter(|c| c.visible).count();
            if count > 0 {
                ui.set_width(
                    self.width * count as f32 + ui.spacing().item_spacing.x * (count - 1) as f32,
                );
            }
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
        ui.set_width(self.width);
        strip(ui, self.width, |ui| {
            strip_title(ui, tr(CHANNELS[index]));
            ui.add_enabled_ui(!self.live, |ui| {
                source(
                    ui,
                    self.devices,
                    self.pid,
                    index,
                    &mut c.source,
                    (ui.available_width() - 24.).max(1.),
                );
            });
            meter(ui, self.peaks[index]);
            self.dragging |= pair(ui, tr(CHANNELS[index]), c);
            let text = if c.linked {
                tr("Linked")
            } else {
                tr("Link levels")
            };
            if strip_button(ui, c.linked, text)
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
                    if check_mark(ui, &mut value, &text).changed() {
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
fn strip(ui: &mut Ui, width: f32, body: impl FnOnce(&mut Ui)) {
    Frame::new()
        .corner_radius(6)
        .fill(BG)
        .inner_margin(STRIP_PADDING)
        .show(ui, |ui| {
            ui.set_width(width - 2. * f32::from(STRIP_PADDING));
            ui.spacing_mut().interact_size.y = 30.;
            ui.vertical_centered(body);
        });
}
fn strip_title(ui: &mut Ui, title: &str) {
    ui.add_sized(
        [ui.available_width(), 26.],
        Label::new(RichText::new(title).strong().color(GREEN)).truncate(),
    )
    .on_hover_text(title);
}
fn strip_button(ui: &mut Ui, selected: bool, text: &str) -> Response {
    ui.add_sized(
        [ui.available_width(), 30.],
        Button::selectable(selected, text)
            .truncate()
            .corner_radius(4),
    )
    .on_hover_text(text)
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
    card_combo(ui, "source", label)
        .width(width.max(1.))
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
// Single and paired faders occupy the same vertical band so the routing
// matrix stays aligned beneath them.
fn fader_row(ui: &mut Ui) -> Rect {
    let height = FADER_HEIGHT
        + FADER_LABEL_HEIGHT
        + FADER_VALUE_HEIGHT
        + FADER_BOTTOM_PAD
        + 2. * ui.spacing().item_spacing.y;
    ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover())
        .0
}

fn fader_lane(row: Rect, count: usize, index: usize, gap: f32) -> Rect {
    let width = ((row.width() - gap * (count - 1) as f32) / count as f32).max(1.);
    Rect::from_min_size(
        row.min + vec2(index as f32 * (width + gap), 0.),
        vec2(width, row.height()),
    )
}

// A vertical egui Slider starts at the left of its allocated UI, regardless
// of the enclosing centered column. Allocate only the actual rail width at
// the channel center, rather than a full-width child.
fn vertical_fader(ui: &mut Ui, area: Rect, value: &mut u8) -> Response {
    let mut rail = child(ui, area, "rail");
    rail.spacing_mut().slider_width = area.height();
    rail.spacing_mut().interact_size.y = area.width();
    let visuals = rail.visuals_mut();
    visuals.slider_trailing_fill = true;
    visuals.selection.bg_fill = GREEN;
    for widget in [
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
    ] {
        widget.bg_fill = GREEN;
        widget.bg_stroke = Stroke::NONE;
    }
    rail.add(numeric_slider(value, 0..=100, |s| {
        s.vertical().show_value(false)
    }))
}
// Keep the entire value control, including its outer stroke and focus ring,
// inside the lane's clip rectangle. Reserve the same space on both buses.
fn fader_value_rect(area: Rect) -> Rect {
    Rect::from_center_size(
        pos2(
            area.center().x,
            area.bottom() - FADER_BOTTOM_PAD - FADER_VALUE_HEIGHT / 2.,
        ),
        vec2((area.width() - 8.).clamp(1., 76.), FADER_VALUE_HEIGHT),
    )
}

fn fader_value(ui: &mut Ui, area: Rect, value: &mut u8) -> Response {
    ui.put(
        fader_value_rect(area),
        numeric_drag(value, 0..=100, |field| {
            field.update_while_editing(false).suffix("%")
        }),
    )
}

fn fader(ui: &mut Ui, area: Rect, mut value: u8, name: &str, kind: &str) -> (u8, bool) {
    let mut lane = child(ui, area, kind);
    let center = area.center().x;
    let gap = lane.spacing().item_spacing.y;
    let label = Rect::from_min_size(area.min, vec2(area.width(), FADER_LABEL_HEIGHT));
    lane.put(
        label,
        Label::new(RichText::new(kind).size(13.).color(SOFT)).truncate(),
    )
    .on_hover_text(kind);
    let rail = Rect::from_center_size(
        pos2(
            center,
            area.top() + FADER_LABEL_HEIGHT + gap + FADER_HEIGHT / 2.,
        ),
        vec2(area.width().min(28.), FADER_HEIGHT),
    );
    let response =
        vertical_fader(&mut lane, rail, &mut value).on_hover_text(format!("{name} · {kind}"));
    let edit = fader_value(&mut lane, area, &mut value);
    (value, response.dragged() || edit.dragged())
}
fn pair(ui: &mut Ui, name: &str, c: &mut Channel) -> bool {
    let row = fader_row(ui);
    let gap = ui.spacing().item_spacing.x;
    let mut dragging = false;
    for bus in 0..2 {
        let area = fader_lane(row, 2, bus, gap);
        let (v, active) = fader(
            ui,
            area,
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
    }
    dragging
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_width_fills_the_deck_and_keeps_added_channels_usable() {
        assert_eq!(strip_width(1200., 8., 4), 294.);
        assert_eq!(strip_width(1200., 8., 13), MIN_STRIP_WIDTH);
        assert_eq!(strip_width(420., 8., 4), MIN_STRIP_WIDTH);
    }

    #[test]
    fn only_primary_input_can_move_the_live_fader() {
        use crate::ui::test_input::{drag, frame};
        let area = Rect::from_min_size(pos2(30., 18.), vec2(24., FADER_HEIGHT));
        for button in [
            PointerButton::Secondary,
            PointerButton::Middle,
            PointerButton::Primary,
        ] {
            let ctx = Context::default();
            let mut value = 50;
            let mut changed = false;
            let mut draw = |events| {
                frame(&ctx, 340., events, |ui| {
                    changed |= vertical_fader(ui, area, &mut value).changed();
                });
            };
            let start = area.center();
            draw(vec![]);
            for event in drag(start, start - vec2(0., 40.), button) {
                draw(vec![event]);
            }
            assert_eq!(changed, button == PointerButton::Primary, "{button:?}");
            assert_eq!(value > 50, button == PointerButton::Primary, "{button:?}");
        }
    }

    #[test]
    fn vertical_fader_is_centered_in_single_and_dual_lanes() {
        for width in [76., 170., 280.] {
            let ctx = Context::default();
            crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                ui.set_width(width);
                for count in [1, 2] {
                    let row = fader_row(ui);
                    for i in 0..count {
                        let lane = fader_lane(row, count, i, 8.);
                        let center = lane.center().x;
                        let rail = Rect::from_center_size(
                            pos2(center, lane.center().y),
                            vec2(lane.width().min(28.), FADER_HEIGHT),
                        );
                        let mut value = 50;
                        let mut sub = child(ui, lane, (count, i));
                        let response = vertical_fader(&mut sub, rail, &mut value);
                        assert!((response.rect.center().x - center).abs() < 2.);
                        assert_eq!(value, 50);
                    }
                }
            });
        }
    }

    #[test]
    fn value_boxes_leave_room_for_their_border_in_single_and_dual_lanes() {
        for width in [164., 280.] {
            let ctx = Context::default();
            crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                ui.set_width(width);
                ui.spacing_mut().interact_size.y = 30.;
                for count in [1, 2] {
                    let row = fader_row(ui);
                    for i in 0..count {
                        let area = fader_lane(row, count, i, 8.);
                        let mut lane = child(ui, area, (count, i));
                        let mut value = 100;
                        let edit = fader_value(&mut lane, area, &mut value);
                        assert!(area.contains_rect(edit.rect.expand(1.)));
                        assert!((edit.rect.center().x - area.center().x).abs() < 2.);
                        assert_eq!(value, 100);
                    }
                }
            });
        }
    }

    #[test]
    fn mixer_layout_does_not_consume_the_page_or_change_a_preset() {
        let empty = || outputs::List {
            active: [0; 32],
            available: Vec::new(),
        };
        let devices = Devices::simulated(empty(), empty());
        for width in [420., 800., 1200.] {
            for all_visible in [false, true] {
                let mut preset = Preset::default();
                if all_visible {
                    for channel in &mut preset.channels {
                        channel.visible = true;
                    }
                }
                let before = preset.clone();
                let ctx = Context::default();
                crate::ui::offscreen_frame(
                    &ctx,
                    RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 1200.))),
                        ..Default::default()
                    },
                    |ui| {
                        let response = ui.scope(|ui| {
                            assert!(!show(ui, 0x5a6, &devices, &mut preset, &[0; N + 4], false,));
                        });
                        assert!(response.response.rect.height() < 850.);
                    },
                );
                assert_eq!(preset, before);
            }
        }
    }
}
