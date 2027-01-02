//! Audio priority lists, status labels, and Gaming Mode controls.
use super::*;
use crate::catalog::levels::outputs::automatic::{MAX_RULES, availability};
use crate::i18n::uppercase;

impl App {
    pub(in crate::ui) fn automatic_audio_card(&mut self, ui: &mut Ui) {
        if self.devices.current.is_some() && self.automatic_audio.editor.is_none() {
            ui.ctx().request_repaint();
            return;
        }
        if self
            .automatic_audio
            .visible
            .is_none_or(|t| t.elapsed() >= COOLDOWN)
        {
            ui.ctx().request_repaint();
        }
        self.automatic_audio.visible = Some(Instant::now());
        let old = self
            .automatic_audio
            .editor
            .as_ref()
            .unwrap_or_else(|| self.automatic_audio_settings())
            .clone();
        let mut settings = old.clone();
        let state = &mut self.automatic_audio;
        // poll_automatic_audio retains only unique, current primary units.
        let samples = &state.samples;
        let presence = |pid| {
            let (_, (time, result)) = samples.iter().find(|(u, _)| u.pid == pid)?;
            (time.elapsed() < FRESH).then_some(*result).flatten()
        };
        card(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 5.;
            header_row(ui, |ui| {
                ui.label(
                    RichText::new(uppercase(tr("Audio devices")))
                        .size(15.)
                        .color(GREEN),
                );
                FeatureDisclosure::UNOFFICIAL_SOFTWARE_BETA.show_inline(ui);
            });
            caption(
                ui,
                tr(
                    "With Automatic on, the first available device becomes the system default, even while UnSynapsed is in the tray.",
                ),
            );
            if settings
                .playback
                .order
                .iter()
                .chain(&settings.capture.order)
                .any(|entry| entry.hs80)
            {
                #[cfg(windows)]
                caption(
                    ui,
                    tr(
                        "Automatic switching checks the HS80 MAX receiver for a headset connection.",
                    ),
                );
                #[cfg(not(windows))]
                caption(
                    ui,
                    tr(
                        "Automatic switching for the HS80 MAX receiver is only available on Windows.",
                    ),
                );
            }
            if state.save_failed {
                caption(ui, tr("Paused"));
            }
            ui.push_id("auto-playback", |ui| {
                direction(
                    ui,
                    Flow::Playback,
                    &mut settings.playback,
                    &mut state.playback,
                    presence,
                    false,
                    None,
                );
            });
            ui.separator();
            ui.push_id("auto-capture", |ui| {
                direction(
                    ui,
                    Flow::Capture,
                    &mut settings.capture,
                    &mut state.capture,
                    presence,
                    false,
                    None,
                );
            });
        });
        card(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 5.;
            // The master switch controls only automatic audio overrides.
            // Retain both direction switches and endpoint choices when off.
            let writing = [&state.playback, &state.capture]
                .iter()
                .any(|direction| direction.pending.as_ref().is_some_and(|p| p.write));
            let mut gaming_enabled = settings.gaming_enabled();
            header_row(ui, |ui| {
                ui.add_enabled_ui(!writing, |ui| {
                    if leading_header_switch(ui, &mut gaming_enabled, &uppercase(tr("Gaming Mode")))
                        .changed()
                    {
                        settings.gaming_enabled = Some(gaming_enabled);
                    }
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let (rect, _) = ui.allocate_exact_size(vec2(16., 16.), Sense::hover());
                    help(
                        ui,
                        rect.center(),
                        tr("Follow fullscreen and borderless fullscreen apps, respecting shared exceptions."),
                    );
                });
            });
            // Keep each gaming list an ordered subset of its ordinary list,
            // even when normal priorities are edited while gaming is off.
            let playback_choices = &settings.playback.order;
            let capture_choices = &settings.capture.order;
            sync_gaming_choices(&mut settings.gaming_playback, playback_choices);
            sync_gaming_choices(&mut settings.gaming_capture, capture_choices);
            if gaming_enabled {
                ui.add_enabled_ui(!writing, |ui| {
                    overline(ui, tr("After Gaming Mode ends"));
                    if let Some(choice) = option_strip(
                        ui,
                        &[tr("Restore previous settings"), tr("Keep")],
                        usize::from(settings.keep_after_gaming),
                    ) {
                        settings.keep_after_gaming = choice == 1;
                    }
                });
                ui.separator();
                ui.push_id("gaming-playback", |ui| {
                    direction(
                        ui,
                        Flow::Playback,
                        &mut settings.gaming_playback,
                        &mut state.playback,
                        presence,
                        true,
                        Some(playback_choices),
                    );
                });
                ui.separator();
                ui.push_id("gaming-capture", |ui| {
                    direction(
                        ui,
                        Flow::Capture,
                        &mut settings.gaming_capture,
                        &mut state.capture,
                        presence,
                        true,
                        Some(capture_choices),
                    );
                });
            }
        });
        if old != settings {
            if state.editor.is_some() {
                state.editor = Some(settings);
            } else {
                self.apply_audio_settings(settings);
            }
        }
    }
}

pub(super) fn sync_gaming_choices(rules: &mut Rules, choices: &[Entry]) {
    rules.order = choices
        .iter()
        .filter(|entry| rules.order.iter().any(|old| old.key == entry.key))
        .cloned()
        .collect();
}

fn verified_headset(entry: &Entry, headsets: &Headsets) -> bool {
    entry.hs80
        || headsets.contains_key(&entry.key)
        || entry.pid.is_some_and(audio_presence::supported)
}

fn entry_display_label(entry: &Entry, list: Option<&List>) -> String {
    if let Some(output) =
        list.and_then(|list| list.available.iter().find(|output| output.key == entry.key))
    {
        return output.label.clone();
    }
    // Keep the saved role or user-assigned name when disconnected.
    entry.label.clone()
}

// Flat, keyboard-focusable actions with translated hover hints. Disabled
// arrows retain their slot so actions align on all priority rows.
fn priority_action(ui: &mut Ui, icon: &str, hint: &str, enabled: bool) -> bool {
    let response = ui.add_enabled(
        enabled,
        Button::new(RichText::new(icon).size(16.))
            .small()
            .frame(false)
            .min_size(vec2(24., 24.)),
    );
    response
        .widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled() && enabled, hint));
    response.on_hover_text(hint).clicked()
}

pub(super) fn entry_status(
    entry: &Entry,
    state: &Direction,
    presence: impl Fn(u16) -> Option<bool>,
) -> Option<&'static str> {
    let list = state.list.as_ref()?;
    let mut status = availability(entry, list, &presence, &state.headsets);
    if status == Availability::Unknown
        && state.headsets.contains_key(&entry.key)
        && list
            .available
            .iter()
            .any(|o| o.key == entry.key && o.pid == entry.pid)
        && let Some((at, checked)) = state.display_headsets.get(&entry.key)
        && at.elapsed() < FRESH
    {
        status = *checked;
    }
    // A disconnected ordinary endpoint can have the very same saved label
    // as another live one. Mark its absence without claiming hardware state.
    if !verified_headset(entry, &state.headsets) {
        return (status != Availability::Ready).then(|| tr("Unavailable"));
    }
    Some(tr(match status {
        Availability::Ready => "Connected",
        Availability::Offline => "Disconnected",
        Availability::Unknown => "Unknown",
    }))
}

fn audio_row(ui: &mut Ui, inside: impl FnOnce(&mut Ui)) {
    Frame::new()
        .fill(TILE)
        .corner_radius(5)
        .inner_margin(Margin::symmetric(8, 4))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            inside(ui);
        });
}

// Three 24-point buttons and two 4-point gaps.
const PRIORITY_ACTION_WIDTH: f32 = 80.;

fn priority_identity(ui: &mut Ui, width: f32, index: usize, label: &str, status: Option<&str>) {
    // The rank owns a fixed column; wrapped device names and status stay
    // aligned beneath the name, never underneath the rank or action buttons.
    ui.set_width(width);
    ui.horizontal_top(|ui| {
        let rank_width = 24_f32.min((width * 0.25).max(1.));
        ui.allocate_ui_with_layout(vec2(rank_width, 24.), Layout::top_down(Align::Min), |ui| {
            caption(ui, (index + 1).to_string());
        });
        let label_width = (width - rank_width - ui.spacing().item_spacing.x).max(1.);
        ui.allocate_ui_with_layout(vec2(label_width, 24.), Layout::top_down(Align::Min), |ui| {
            ui.set_width(label_width);
            ui.spacing_mut().item_spacing.y = 2.;
            ui.add(Label::new(label).wrap());
            if let Some(status) = status {
                caption(ui, status);
            }
        });
    });
}

pub(super) fn direction(
    ui: &mut Ui,
    flow: Flow,
    rules: &mut Rules,
    state: &mut Direction,
    presence: impl Fn(u16) -> Option<bool>,
    gaming: bool,
    normal_choices: Option<&[Entry]>,
) {
    let writing = state.pending.as_ref().is_some_and(|p| p.write);
    let title = uppercase(tr(flow.label()));
    let automatic = tr("Automatic");
    let header_width = 32.
        + HEADER_SWITCH_GAP
        + text_width(ui, &title, 15.)
        + ui.spacing().item_spacing.x
        + text_width(ui, automatic, 13.);
    let mut heading = |ui: &mut Ui| {
        ui.add_enabled_ui(!writing, |ui| {
            leading_header_switch(ui, &mut rules.enabled, &title).on_hover_text(automatic);
        });
    };
    if header_width <= ui.available_width() {
        ui.horizontal(|ui| {
            heading(ui);
            trailing_card_actions(ui, |ui| caption(ui, automatic));
        });
    } else {
        heading(ui);
        caption(ui, automatic);
    }
    let keeping = !gaming && state.policy.keeping();
    if !gaming && state.mode == Some(true) {
        caption(ui, tr("Managed by Gaming Mode"));
    } else if keeping || state.policy.paused(gaming) {
        ui.horizontal_wrapped(|ui| {
            caption(
                ui,
                if keeping {
                    tr("Keeping gaming device")
                } else {
                    tr("Paused")
                },
            );
            if !writing && ui.link(tr("Check again")).clicked() {
                state.policy.rearm(gaming);
                state.next = None;
            }
        });
    }
    if !gaming {
        if let Some(list) = &state.list {
            caption(
                ui,
                trf!(
                    "Current device · {0}",
                    list.label_or(list.active, tr("Unavailable"))
                ),
            );
        } else if let Some(error) = &state.error {
            caption(ui, notice(error));
        } else {
            caption(ui, tr("Reading local audio devices…"));
        }
    }
    ui.add_enabled_ui(!writing, |ui| {
        if gaming {
            caption(ui, tr("Use devices from the normal priority list"));
            let choices = normal_choices.unwrap_or_default();
            if choices.is_empty() {
                caption(ui, tr("Add devices to the normal priority list first."));
            }
            let mut selected = rules
                .order
                .iter()
                .map(|entry| entry.key)
                .collect::<Vec<_>>();
            for entry in choices {
                let mut checked = selected.contains(&entry.key);
                ui.push_id(entry.key, |ui| {
                    audio_row(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 2.;
                        let label = entry_display_label(entry, state.list.as_ref());
                        check_option(ui, &mut checked, &label);
                        if let Some(status) = entry_status(entry, state, &presence) {
                            ui.horizontal(|ui| {
                                ui.add_space(30.);
                                caption(ui, status);
                            });
                        }
                    });
                });
                if checked && !selected.contains(&entry.key) {
                    selected.push(entry.key);
                } else if !checked {
                    selected.retain(|key| *key != entry.key);
                }
            }
            // Gaming choices are an ordered subset of the normal list. Keep
            // the stored endpoint identity even when it is currently offline.
            rules.order = choices
                .iter()
                .filter(|entry| selected.contains(&entry.key))
                .cloned()
                .collect();
            return;
        }
        if card_action_row(ui, Some(tr("Priority")), &[tr("Refresh audio devices")]).is_some() {
            state.refresh(Instant::now());
            ui.ctx().request_repaint();
        }
        let mut move_row = None;
        let mut remove = None;
        for (i, entry) in rules.order.iter().enumerate() {
            ui.push_id(entry.key, |ui| {
                let label = entry_display_label(entry, state.list.as_ref());
                let status = entry_status(entry, state, &presence);
                audio_row(ui, |ui| {
                    let mut actions = |ui: &mut Ui| {
                        ui.spacing_mut().item_spacing.x = 4.;
                        ui.spacing_mut().button_padding = vec2(3., 2.);
                        if priority_action(ui, "↑", tr("Move up"), i > 0) {
                            move_row = Some((i, i - 1));
                        }
                        if priority_action(ui, "↓", tr("Move down"), i + 1 < rules.order.len()) {
                            move_row = Some((i, i + 1));
                        }
                        if priority_action(ui, "×", tr("Remove"), true) {
                            remove = Some(i);
                        }
                    };
                    let width = ui.available_width();
                    let gap = ui.spacing().item_spacing.x;
                    if width >= 210. {
                        ui.horizontal(|ui| {
                            let identity_width = width - PRIORITY_ACTION_WIDTH - gap;
                            ui.allocate_ui_with_layout(
                                vec2(identity_width, 24.),
                                Layout::top_down(Align::Min),
                                |ui| priority_identity(ui, identity_width, i, &label, status),
                            );
                            ui.horizontal(&mut actions);
                        });
                    } else {
                        priority_identity(ui, width, i, &label, status);
                        trailing_card_actions(ui, |ui| {
                            // Nested left-to-right layout keeps the visual and
                            // keyboard action order: up, down, remove.
                            ui.horizontal_wrapped(&mut actions);
                        });
                    }
                });
            });
        }
        if let Some(i) = remove {
            rules.order.remove(i);
        } else if let Some((a, b)) = move_row {
            rules.order.swap(a, b);
        }
        if let Some(list) = &state.list {
            let selected = &mut state.selected;
            let candidates: Vec<_> = list
                .available
                .iter()
                .filter(|e| !rules.order.iter().any(|r| r.key == e.key))
                .collect();
            if !candidates.iter().any(|e| Some(e.key) == *selected) {
                *selected = None;
            }
            let picker = |ui: &mut Ui, selected: &mut Option<Key>| {
                card_combo(
                    ui,
                    "add-endpoint",
                    selected.map_or(tr("Choose device"), |k| list.label(k)),
                )
                .show_ui(ui, |ui| {
                    for e in &candidates {
                        ui.selectable_value(selected, Some(e.key), &e.label);
                    }
                });
            };
            let add = |ui: &mut Ui, selected: &Option<Key>| {
                ui.add_enabled_ui(rules.order.len() < MAX_RULES && selected.is_some(), |ui| {
                    command(ui, tr("Add")).clicked()
                })
                .inner
            };
            let width = ui.available_width();
            let gap = ui.spacing().item_spacing.x;
            let add_width =
                (text_width(ui, tr("Add"), 14.) + 2. * ui.spacing().button_padding.x + 4.)
                    .max(ui.spacing().interact_size.x);
            let mut clicked = false;
            if width >= add_width + gap + 160. {
                ui.horizontal(|ui| {
                    let picker_width = width - add_width - gap;
                    ui.allocate_ui_with_layout(
                        vec2(picker_width, 28.),
                        Layout::top_down(Align::Min),
                        |ui| {
                            ui.set_width(picker_width);
                            picker(ui, selected);
                        },
                    );
                    trailing_card_actions(ui, |ui| clicked = add(ui, selected));
                });
            } else {
                picker(ui, selected);
                trailing_card_actions(ui, |ui| clicked = add(ui, selected));
            }
            if clicked && let Some(e) = candidates.iter().find(|e| Some(e.key) == *selected) {
                let mut entry = Entry::from(*e);
                entry.hs80 = state.headsets.contains_key(&entry.key);
                rules.order.push(entry);
                *selected = None;
            }
        }
    });
}
