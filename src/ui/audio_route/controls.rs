use super::*;
use crate::catalog::levels::surround::{spatial, system::CHANNELS};

pub(super) fn meter(ui: &mut Ui, state: &State) {
    let testing = state.playback.as_ref().is_some_and(Playback::testing);
    heading(
        ui,
        if testing {
            tr("Channel test")
        } else {
            tr("Input channels")
        },
    );
    if let Some(session) = &state.playback
        && !testing
        && session.opened()
        && session.channels() > 0
    {
        let map = session.source_map().join(" · ");
        ui.label(format!(
            "{} · {map}",
            channel_label(u16::from(session.channels()))
        ));
    }
    // Peaks show audible input, not the number of lanes in the stream.
    let available = ui.available_width().min(510.);
    let heights = state.height_source();
    let channels = if heights { 12 } else { 8 };
    let columns = if heights && available < 410. {
        8
    } else {
        channels
    };
    let (rect, _) = ui.allocate_exact_size(
        vec2(available, if columns < channels { 178. } else { 86. }),
        Sense::hover(),
    );
    let names = [
        "Front left",
        "Front right",
        "Center",
        "Subwoofer",
        "Back left",
        "Back right",
        "Side left",
        "Side right",
        "Top front left",
        "Top front right",
        "Top back left",
        "Top back right",
    ];
    for (i, &short) in CHANNELS[..channels].iter().enumerate() {
        let row = i / columns;
        let width = rect.width() / (channels - row * columns).min(columns) as f32;
        let offset = 92. * row as f32;
        let x = rect.left() + width * ((i % columns) as f32 + 0.5);
        let rail = Rect::from_center_size(
            pos2(x, rect.top() + offset + 31.),
            vec2((width - 6.).clamp(5., 24.), 60.),
        );
        let value = state.levels[i];
        ui.painter().rect_filled(rail, 2., Color32::from_gray(44));
        if value != 0 {
            // Compress the range so quiet dialogue and LFE are visible.
            let height = (f32::from(value) / 100.).sqrt() * rail.height();
            let mut fill = rail;
            fill.min.y = fill.max.y - height;
            ui.painter().rect_filled(fill, 2., GREEN);
        }
        let color = if value > 0 { GREEN } else { SOFT };
        ui.painter().text(
            pos2(x, rect.top() + offset + 86.),
            Align2::CENTER_BOTTOM,
            short,
            FontId::proportional(12.),
            color,
        );
        ui.interact(rail, ui.id().with(("input-lane", i)), Sense::hover())
            .on_hover_text(tr(names[i]));
    }
    if let Some(i) = state.playback.as_ref().and_then(Playback::solo) {
        caption(ui, tr(names[i]));
    } else if testing {
        caption(
            ui,
            tr("The test moves clockwise from front left and ends with the subwoofer."),
        );
    } else {
        caption(
            ui,
            if heights {
                tr(
                    "TFL, TFR, TBL and TBR show the four height channels as received. Upmixing can fill them even on a stereo track.",
                )
            } else {
                tr(
                    "Stereo, 5.1 and 7.1 switch automatically on a 7.1 output. The meters show incoming channels before processing.",
                )
            },
        );
        if !heights && state.playback.is_some() {
            caption(
                ui,
                tr("Using the available channels. Height audio requires mapped 7.1.4 PCM."),
            );
        }
        caption(
            ui,
            tr(
                "For movies, choose a surround track and decode it to PCM in your player. Audio passthrough and exclusive playback can bypass the mix.",
            ),
        );
    }
}

fn percentage(ui: &mut Ui, name: &str, value: &mut u8) {
    ui.label(tr(name));
    ui.push_id(name, |ui| {
        ui.spacing_mut().slider_width = (ui.available_width() - 75.).clamp(85., 360.);
        ui.add(Slider::new(value, 0..=100).suffix("%"));
    });
}

pub(super) fn sound(
    ui: &mut Ui,
    settings: &mut Settings,
    focus: &mut crate::ui::speakers::Focus,
    peaks: &[u8; 12],
    heights: bool,
    can_test: bool,
) -> Option<usize> {
    let mut requested = None;
    compact_card(ui, |ui| {
        heading(ui, tr("Virtual surround"));
        ui.checkbox(
            &mut settings.plan.enabled,
            if heights {
                tr("Virtual 7.1.4 for headphones")
            } else {
                tr("Virtual 7.1 for headphones")
            },
        );
        if settings.plan.enabled {
            ui.checkbox(&mut settings.expand, tr("Widen stereo sources"));
            caption(
                ui,
                tr("Adds space to stereo without creating discrete surround channels."),
            );
            ui.checkbox(&mut settings.plan.competitive, tr("Competitive mode"));
            percentage(ui, "Distance", &mut settings.plan.distance);
            settings.plan.distance = settings.plan.distance.max(1);
        } else {
            caption(ui, tr("Surround channels are mixed into stereo."));
        }
        percentage(ui, "Volume", &mut settings.volume);
    });
    compact_card(ui, |ui| {
        heading(ui, tr("Speaker positions"));
        let lfe = spatial::POINTS.len();
        if !heights && (7..lfe).contains(&focus.selected) {
            focus.selected = 0;
        }
        focus.upper = heights && (7..lfe).contains(&focus.selected);
        if heights
            && let Some(layer) = option_strip(
                ui,
                &[tr("Surround"), tr("Overhead")],
                usize::from(focus.upper),
            )
        {
            focus.upper = layer == 1;
            focus.selected = if focus.upper { 7 } else { 0 };
        }
        if settings.plan.enabled {
            caption(
                ui,
                tr("Drag a speaker to adjust its angle. Front is at the top."),
            );
            if let Some((i, angle)) =
                crate::ui::speakers::diagram(ui, &settings.plan.angles, true, focus, |i| {
                    peaks[system::SPEAKER_CHANNELS[i]] >= 1
                })
            {
                settings.plan.angles[i] = angle;
            }
        }
        // The subwoofer always uses a distinct slot, including when
        // switching from a height source back to the horizontal bed.
        let positions = &spatial::POINTS[..if heights { 11 } else { 7 }];
        let name = |i| {
            positions
                .get(i)
                .map_or("Subwoofer", |pos: &spatial::Position| pos.name)
        };
        ComboBox::from_id_salt("sound-direction")
            .width(ui.available_width())
            .truncate()
            .selected_text(tr(name(focus.selected)))
            .show_ui(ui, |ui| {
                for i in (0..positions.len()).chain([lfe]) {
                    ui.selectable_value(&mut focus.selected, i, tr(name(i)));
                }
            });
        let i = focus.selected;
        let channel = system::SPEAKER_CHANNELS.get(i).copied().unwrap_or(3);
        ui.push_id(i, |ui| {
            if settings.plan.enabled
                && let Some(p) = positions.get(i)
            {
                ui.spacing_mut().slider_width = (ui.available_width() - 80.).clamp(85., 360.);
                ui.add(Slider::new(&mut settings.plan.angles[i], p.min..=p.max).suffix("°"));
            }
            if let Some(level) = settings.plan.gain_mut(channel) {
                percentage(ui, "Speaker volume", level);
            }
            if ui
                .add_enabled(can_test, Button::new(tr("Test this speaker")))
                .clicked()
            {
                requested = Some(channel);
            }
        });
    });
    compact_card(ui, |ui| {
        heading(ui, tr("Audio Enhancement"));
        percentage(ui, "Bass Boost", &mut settings.plan.bass);
        percentage(ui, "Voice Clarity", &mut settings.plan.voice);
        percentage(ui, "Sound Normalization", &mut settings.plan.normalize);
        ui.collapsing(tr("Equalizer"), |ui| {
            use system::Preset;
            ComboBox::from_id_salt("headphone-eq")
                .width(ui.available_width())
                .truncate()
                .selected_text(tr(settings.preset.label()))
                .show_ui(ui, |ui| {
                    for p in Preset::ALL {
                        ui.selectable_value(&mut settings.preset, p, tr(p.label()));
                    }
                });
            let mut eq = settings.preset.curve(settings.plan.eq);
            let before = eq;
            for (i, label) in [
                "31 Hz", "63 Hz", "125 Hz", "250 Hz", "500 Hz", "1 kHz", "2 kHz", "4 kHz", "8 kHz",
                "16 kHz",
            ]
            .iter()
            .enumerate()
            {
                ui.push_id(i, |ui| {
                    ui.spacing_mut().slider_width = (ui.available_width() - 160.).clamp(85., 300.);
                    ui.add(Slider::new(&mut eq[i], -12..=12).suffix(" dB").text(*label));
                });
            }
            if eq != before {
                settings.preset = Preset::Custom;
                settings.plan.eq = eq;
            }
        });
        if command(ui, tr("Reset to default")).clicked() {
            *settings = Settings {
                volume: settings.volume,
                ..Settings::default()
            };
        }
        caption(
            ui,
            tr(
                "Sound settings are saved locally. Audio routing starts only when you choose Start.",
            ),
        );
    });
    requested
}

#[cfg(any(windows, target_os = "linux"))]
pub(super) enum Edit {
    Volume(u8),
    Mute(bool),
}

/// Keep the thumb local while dragging. One gesture sends one checked
/// change. Moving to a different session never commits a forgotten edit.
#[cfg(any(windows, target_os = "linux"))]
pub(super) fn levels(ui: &mut Ui, old: u8, mut muted: bool) -> Option<Edit> {
    let id = ui.id().with(("app-gain", old));
    let mut gain = ui.data(|d| d.get_temp::<u8>(id)).unwrap_or(old);
    let min = u8::from(cfg!(target_os = "linux"));
    let mut change = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().slider_width = (ui.available_width() - 146.).clamp(75., 255.);
        let response = ui.add(
            Slider::new(&mut gain, min..=100)
                .clamping(SliderClamping::Edits)
                .suffix("%"),
        );
        if response.dragged() {
            ui.data_mut(|data| data.insert_temp(id, gain));
        } else {
            ui.data_mut(|data| data.remove::<u8>(id));
            if (response.changed() || response.drag_stopped()) && gain != old && gain >= min {
                change = Some(Edit::Volume(gain));
            }
        }
        if ui.checkbox(&mut muted, tr("Mute")).changed() {
            change = Some(Edit::Mute(muted));
        }
    });
    change
}

#[cfg(target_os = "linux")]
pub(super) fn streams(ui: &mut Ui, session: &Playback) {
    heading(ui, tr("App audio"));
    caption(
        ui,
        tr(
            "Move a playing stream into this session. Stop before closing the player to restore its output. PipeWire may remember routing choices.",
        ),
    );
    caption(
        ui,
        tr("Volume and mute changes stay in the app mixer after Stop."),
    );
    let routes = session.streams();
    let (apps, busy, error) = routes.snapshot();
    ui.add_enabled_ui(!busy, |ui| {
        if command(ui, tr("Refresh apps")).clicked() {
            routes.refresh();
        }
        for app in apps {
            ui.push_id(app.key, |ui| {
                ui.separator();
                let mut routed = app.routed;
                if ui.checkbox(&mut routed, app.label).changed() {
                    routes.set(app.key, routed);
                }
                if let Some(level) = app.volume {
                    match levels(ui, level, app.muted) {
                        Some(Edit::Volume(gain)) => {
                            routes.volume(app.key, gain);
                        }
                        Some(Edit::Mute(value)) => {
                            routes.mute(app.key, value);
                        }
                        None => {}
                    }
                } else {
                    caption(ui, tr("Adjust this stream in the system mixer."));
                }
            });
        }
    });
    if busy {
        caption(ui, tr("Loading…"));
    }
    if let Some(error) = error {
        ui.label(notice(error));
    }
}
