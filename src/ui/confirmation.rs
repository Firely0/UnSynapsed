//! Review one pending hardware request before dispatching it.
use super::*;
use crate::catalog::{Change, Control, PRODUCTS, Value, buttons, polling::Rule};

impl App {
    pub(super) fn confirmation_dialog(&mut self, ctx: &Context) {
        let Some(job) = &self.confirmation else {
            return;
        };
        let message = self.confirmation_message(job);
        let mut result = None;
        let mut preview = None;
        let activation_current = match job {
            Job::ActivateButtons(request) => self.current_catalog_activation(request),
            _ => false,
        };
        let mut use_one_line = match job {
            Job::Wheel(_, Some(change)) if cfg!(target_os = "windows") && change.browser => {
                Some(change.high_resolution)
            }
            _ => None,
        };
        let id = Id::new("confirm");
        Modal::new(id)
            .area(Modal::default_area(id).anchor(Align2::CENTER_CENTER, Vec2::ZERO))
            .backdrop_color(Color32::from_black_alpha(126))
            .show(ctx, |ui| {
                ui.set_width(390.);
                ui.set_max_width(390.);
                heading(
                    ui,
                    if matches!(job, Job::Polling(..)) {
                        tr("Confirm Smart Polling")
                    } else {
                        tr("Confirm hardware change")
                    },
                );
                ScrollArea::vertical().max_height(310.).show(ui, |ui| {
                    if let Job::Polling(rule, _) = job {
                        polling_summary(ui, rule, message);
                    } else {
                        if let Job::QuickLighting(plan) = job
                            && let Some(still) = plan.picture()
                        {
                            product_page::settings::draw_still(ui, still);
                        }
                        ui.label(message);
                    }
                    if let Some(enabled) = &mut use_one_line {
                        ui.separator();
                        ui.checkbox(
                            enabled,
                            tr("Enable high-resolution scrolling for this session"),
                        );
                        caption(
                            ui,
                            tr(
                                "Temporarily sets Windows wheel scrolling to one line for ALL mice while a listed application is active. UnSynapsed restores the previous value on switching away or exiting, or on the next launch after a crash, unless changed elsewhere.",
                            ),
                        );
                    }
                });
                ui.add_space(10.);
                ui.separator();
                ui.add_space(6.);
                if let Job::ActivateButtons(request) = job
                    && let Some(name) = request.plan().selection()
                    && ui
                        .add_enabled(
                            activation_current,
                            Button::new(tr("Preview without switching")),
                        )
                        .clicked()
                {
                    preview = Some((request.plan().pid, name.to_owned()));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if primary(
                        ui,
                        tr("Confirm"),
                        self.confirmation_ready(job, activation_current),
                    ) {
                        result = Some(true);
                    }
                    if ui
                        .add(Button::new(tr("Cancel")).min_size(vec2(100., 32.)))
                        .clicked()
                    {
                        result = Some(false);
                    }
                });
            });
        if let (Some(value), Some(Job::Wheel(_, Some(change)))) =
            (use_one_line, &mut self.confirmation)
        {
            change.high_resolution = value;
        }
        if let Some((pid, name)) = preview {
            self.resolve_confirmation(false);
            self.preview_catalog_profile(&PRODUCTS[&pid], &name);
        } else if let Some(yes) = result {
            self.resolve_confirmation(yes);
        }
    }

    fn confirmation_ready(&self, job: &Job, activation_current: bool) -> bool {
        if self.hardware.inventory_failed() {
            return false;
        }
        match job {
            Job::StoreButton(plan) => self.current_button_store(plan),
            Job::ActivateButtons(_) => activation_current,
            Job::PlayFire(review, _) => self.fire_current(review),
            Job::ReturnXbox(_) | Job::ControllerLed(_) => self.controller_confirmation_ready(job),
            Job::SampleRate(..)
            | Job::Screen(_)
            | Job::Cooling(_)
            | Job::Fans(_)
            | Job::PowerLight(_)
            | Job::Indicators(_)
            | Job::Change(_)
            | Job::QuickLighting(_)
            | Job::Button(..)
            | Job::LiveButtons(_)
            | Job::Polling(..)
            | Job::StopRate(..)
            | Job::Wheel(..) => self.pending.is_none(),
            _ => self.ready(),
        }
    }

    fn confirmation_message(&self, job: &Job) -> String {
        match job {
            Job::ActivateButtons(request) => {
                let plan = request.plan();
                let ask = activation_message(
                    plan.selection().unwrap_or_default(),
                    request.missing().map(String::as_str),
                );
                format!(
                    "{}\n\n{ask}\n\n{}",
                    PRODUCTS[&plan.pid].name,
                    tr(
                        "Keep the mouse connected. An interrupted transfer may leave partial changes.",
                    )
                )
            }
            Job::Activate(ticket, true) => activation_message(
                &ticket.profile.name,
                ticket.macros.iter().map(|m| m.name.as_str()),
            ),
            Job::Wheel(pid, Some(edit)) => wheel_message(*pid, edit),
            Job::Tracking(_, old, next) => trf!(
                "Change {0} tracking from {1} to {2}? This experimental sensor setting may persist. The mouse will be read again to verify it.",
                route(self.pid).model.name,
                notice(old.label()),
                notice(next.label())
            ),
            Job::StoreButton(plan) => self.stored_button_message(plan),
            Job::Button(target, Some(edit), ..) => button_message(*target, edit),
            Job::Polling(..) if self.rule_edit(job).is_some() => {
                tr("UnSynapsed checks the device and profile before resuming this rule at startup or reconnect.").to_owned()
            }
            Job::Polling(rule, _)
                if self
                    .library
                    .products
                    .get(&PRODUCTS[&rule.pid].model)
                    .is_some_and(|p| !rule.matches_desktop(p)) =>
            {
                tr("The saved desktop rate differs. This rule lasts one session. To remember it, set the same desktop rate on the device and in this profile.").to_owned()
            }
            Job::Polling(..) => {
                tr("This rule lasts until you quit UnSynapsed or disconnect the device.").to_owned()
            }
            Job::PlayFire(review, _) => product_page::settings::fire_confirmation(review),
            Job::QuickLighting(plan) => hardware::review(plan.confirmation()),
            Job::Cooling(r) => notice(r.confirmation()),
            Job::Fans(r) => hardware::review(r.confirmation()),
            Job::Screen(r) => notice(r.confirmation()),
            Job::Oled(r) => notice(r.confirmation()),
            Job::SampleRate(r, _) => {
                use crate::catalog::levels::rates::label;
                r.edit.as_deref().map_or_else(String::new, |e| {
                    trf!(
                        "Set {0} from {1} to {2}? Active audio apps may briefly lose sound while this device restarts. The new rate is also saved in this profile.",
                        e.before.name,
                        label(e.before.hz),
                        label(e.next)
                    )
                })
            }
            Job::ReturnXbox(request) => Self::xbox_return_confirmation(request),
            Job::ControllerLed(request) => Self::controller_led_confirmation(request),
            Job::Indicators(command) => Self::indicator_confirmation(*command),
            Job::PowerLight(r) => trf!(
                "Use the saved lighting for “{0}” on {1}? The current power source will apply now. Changes to power and idle state will adjust lighting while UnSynapsed runs. Keyboard and lid settings can persist after exit.",
                r.profile,
                PRODUCTS[&r.pid].name
            ),
            Job::Change(change) => change_message(change),
            Job::Upload(m, _) => trf!(
                "Save “{0}” into a new macro slot on the mouse? Existing macros are retained.",
                m.name
            ),
            Job::Delete(ticket) => {
                let warning = match ticket.references {
                    Some(0) => tr("No button assignments found.").to_owned(),
                    Some(n) => trf!(
                        "Found {0} references across active and saved mappings. Any buttons using this macro will stop working.",
                        n
                    ),
                    None => tr(
                        "The mouse could not confirm every assignment. Buttons using this macro will stop working.",
                    )
                    .to_owned(),
                };
                trf!(
                    "Delete “{0}” from onboard slot {1}?\n\n{2}\n\nThis cannot be undone. Your local library will stay intact.",
                    ticket.name,
                    ticket.id,
                    warning
                )
            }
            Job::Assign(request, true) => trf!(
                "“{0}” needs a new onboard macro slot. Upload it and assign it to {1} · {2}? Existing macros will be retained. Cancel leaves the mouse unchanged.",
                request.name.as_deref().unwrap_or(tr("This macro")),
                if request.key >= 256 {
                    "Hypershift"
                } else {
                    tr("Standard")
                },
                macros::button_label(route(self.pid).model, request.key)
            ),
            Job::Apply(section, p, inputs) => self.apply_message(*section, p, &inputs.local),
            _ => String::new(),
        }
    }

    fn apply_message(&self, section: Section, p: &Profile, local: &[Sequence]) -> String {
        let name = self.profile_label(Target::Mouse);
        let mut message = if p.target == Target::Dock {
            trf!(
                "Write all lighting settings from “{0}” to the dock?",
                p.name
            )
        } else if section == Section::Lights {
            tr("Replace the lighting for all listed mouse zones? This can overwrite effects created by another application.").to_owned()
        } else if section == Section::Keys {
            trf!(
                "Apply the button assignments shown for “{0}” to the mouse?",
                name
            )
        } else if p.name == "On mouse" && name != p.name {
            trf!(
                "Apply the current editor settings and the button assignments shown for “{0}” to the mouse?",
                name
            )
        } else {
            trf!("Apply all settings from “{0}” to the mouse?", p.name)
        };
        if section == Section::All && p.has_tracking {
            message.push('\n');
            message.push_str(&trf!(
                "Includes persistent sensor calibration ({0})",
                notice(p.tracking.label())
            ));
        }
        if !local.is_empty() {
            message.push_str("\n\n");
            message.push_str(tr("Use exact onboard matches and write missing macros into new slots. Existing macros will be retained."));
            for m in local {
                message.push_str(&format!("\n• {}", m.name));
            }
        }
        message.push_str("\n\n");
        message.push_str(tr(
            "Some settings persist. If a later step fails, previous writes may remain.",
        ));
        message
    }
}

fn polling_summary(ui: &mut Ui, rule: &Rule, message: String) {
    caption(ui, PRODUCTS[&rule.pid].name);
    ui.add_space(10.);
    ui.columns(3, |cols| {
        cols[0].vertical_centered(|ui| {
            caption(ui, tr("Desktop"));
            ui.label(RichText::new(format!("{} Hz", rule.desktop)).size(22.));
        });
        cols[1].vertical_centered(|ui| {
            ui.add_space(18.);
            ui.label(RichText::new("→").size(22.).color(GREEN));
        });
        cols[2].vertical_centered(|ui| {
            caption(ui, tr("Full screen"));
            ui.label(
                RichText::new(format!("{} Hz", rule.fullscreen))
                    .size(22.)
                    .color(GREEN),
            );
        });
    });
    ui.add_space(8.);
    ui.label(tr("Switch polling rates while UnSynapsed is running."));
    caption(ui, message);
    caption(
        ui,
        tr(
            "Stop switching on the original profile to restore the desktop rate before disconnecting or changing slots.",
        ),
    );
    caption(
        ui,
        tr("An error, disconnect or slot change can leave the last rate active."),
    );
}

fn activation_message<'a>(profile: &str, names: impl Iterator<Item = &'a str>) -> String {
    let missing = names
        .map(|name| format!("• {name}"))
        .collect::<Vec<_>>()
        .join("\n");
    trf!(
        "“{0}” needs macros that aren't on the mouse. Upload missing macros to onboard memory and activate the live buttons and DPI?\n\nCheck for exact matches and keep existing copies. New uploads use onboard storage.\n\n{1}",
        profile,
        missing
    )
}

fn wheel_message(pid: u16, edit: &crate::wheel::Change) -> String {
    trf!(
        "Apply the {0} wheel settings to 1532:{1}?\n\n{2} → {3} · {4} enabled stages\nAcceleration {5} · Browser detection {6}\n\n{7}These experimental settings may persist. If a transfer fails, earlier writes may remain.{8}",
        PRODUCTS[&pid].name,
        format_args!("{pid:04X}"),
        tr(edit.before.wheel.name()),
        tr(edit.wanted.name()),
        edit.wanted.enabled.iter().filter(|&&on| on).count(),
        if edit.accel { tr("on") } else { tr("off") },
        if edit.browser { tr("on") } else { tr("off") },
        if edit.replaces_custom() {
            format!(
                "{} ",
                tr("This will replace the current Custom curves on the mouse.")
            )
        } else {
            String::new()
        },
        if edit.browser {
            format!(
                " {}",
                tr(
                    "Browser detection checks foreground application names locally while UnSynapsed is running."
                )
            )
        } else {
            String::new()
        }
    )
}

fn button_message(target: buttons::Target, edit: &buttons::Edit) -> String {
    let layer = if target.shift {
        "Hypershift"
    } else {
        tr("Standard")
    };
    if let Some(upload) = &edit.upload {
        let retained = upload.earlier();
        let name = edit
            .sequence
            .as_ref()
            .map_or(tr("this macro"), |s| s.name.as_str());
        let previous = if retained.is_empty() {
            tr("Existing macros will be kept.").into()
        } else {
            trf!(
                "Keep earlier macro IDs {0} for other assignments.",
                retained
                    .iter()
                    .map(u16::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        };
        trf!(
            "Upload “{0}” to a free slot and assign it to {1} button {2} on {3}?\n\nProfile · {4}\n{5}\n\nCancel keeps this edit local.",
            name,
            layer,
            target.id,
            PRODUCTS[&target.pid].name,
            edit.profile,
            previous
        )
    } else {
        trf!(
            "Change {0} button {1} on {2} (1532:{3}) from “{4}” to “{5}”? This replaces the current assignment and may persist.",
            layer,
            target.id,
            PRODUCTS[&target.pid].name,
            format_args!("{:04X}", target.pid),
            action_text(&edit.old, |n| trf!("Onboard slot {0}", n)),
            edit.sequence
                .as_ref()
                .map(|s| s.name.clone())
                .unwrap_or_else(|| edit.binding.encode().map_or_else(
                    |_| tr("Invalid").into(),
                    |v| action_text(&v, |_| tr("Macro").into())
                ))
        )
    }
}

fn change_message(change: &Change) -> String {
    match change {
        Change {
            next: Value::UsbMode(m),
            ..
        } => notice(m.confirmation()),
        Change {
            control: Control::Laptop(field),
            ..
        } => trf!(
            "Change {0} on {1} from {2} to {3}? {4}",
            tr(field.label()),
            PRODUCTS[&change.pid].name,
            hardware::control_value(change.previous),
            hardware::control_value(change.next),
            tr(field.warning())
        ),
        Change {
            control: Control::Cooler(part),
            previous: Value::Cooler(v),
            next: Value::Cooler(n),
            ..
        } => {
            let detail = if *part == crate::catalog::hanbo::Part::Fan
                && n.mode == crate::catalog::hanbo::Mode::Advanced
            {
                tr(
                    "The radiator uses your CPU temperature while UnSynapsed runs. Closing the app restores the prior preset if the setting still matches.",
                )
            } else {
                tr("Check the cooler and temperature readings after changing the setting.")
            };
            trf!(
                "Change {0} mode from {1} to {2}?\n\n{3}",
                tr(part.label()),
                notice(v.title(*part)),
                notice(n.title(*part)),
                detail
            )
        }
        Change {
            control: Control::PerformanceMode,
            ..
        } => trf!(
            "Change {0} from {1} to {2}? This affects cooling across all profiles. A fixed fan speed can increase temperatures under load. Use Auto for automatic cooling.",
            PRODUCTS[&change.pid].name,
            hardware::control_value(change.previous),
            hardware::control_value(change.next)
        ),
        Change {
            control: Control::Display(field),
            ..
        } => {
            let warning = if matches!(field, crate::catalog::display::Field::Input) {
                tr(
                    "Switching inputs can disconnect this screen. Use the monitor buttons to switch back.",
                )
            } else {
                tr("The picture may go blank briefly while the signal changes.")
            };
            trf!(
                "Change {0} on {1} to {2}? {3}",
                notice(change.control.label()),
                PRODUCTS[&change.pid].name,
                hardware::control_value(change.next),
                warning
            )
        }
        Change {
            pid,
            previous: Value::Ports(was),
            next: Value::Ports(now),
            ..
        } => {
            let changes = (0..6)
                .filter(|&i| was.configured[i] != now.configured[i])
                .map(|i| {
                    trf!(
                        "Port {0}   {1} → {2} LEDs",
                        i + 1,
                        was.length(i),
                        now.length(i)
                    )
                })
                .collect::<Vec<_>>()
                .join("\n");
            trf!(
                "Store the new counts on {0}?\n\n{1}\n\nOnly set counts for LEDs actually connected. Any live effect on this device will stop.",
                PRODUCTS[pid].name,
                changes
            )
        }
        Change {
            control: Control::StreamBrightness,
            ..
        } => trf!(
            "Set the screen brightness on {0} to {1}? You’ll need to check the display. The current level cannot be read or restored automatically.",
            PRODUCTS[&change.pid].name,
            hardware::control_value(change.next)
        ),
        Change {
            next: Value::Dynamic(v),
            ..
        } if v.enabled && v.mode == 3 => {
            trf!(
                "Write the custom sensitivity curve to {0}? UnSynapsed will back up all 250 values and check them after writing.",
                PRODUCTS[&change.pid].name
            )
        }
        _ => trf!(
            "Change {0} on {1} ({2}) from {3} to {4}? This experimental control can persist after you disconnect the device.",
            notice(change.control.label()),
            PRODUCTS[&change.pid].name,
            notice(PRODUCTS[&change.pid].connection_id()),
            hardware::reading(change.pid, change.control, change.previous),
            hardware::reading(change.pid, change.control, change.next)
        ),
    }
}
