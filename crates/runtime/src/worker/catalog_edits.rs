//! Catalog jobs that coordinate live changes with confirmation, readback
//! or reconnect. Keep device status and write evidence on the same request.
use super::*;
use crate::catalog::{Change, Readings, buttons, onboard, quick_lighting, restore, system, vent};

impl Session {
    pub(super) fn dispatch_button(
        &mut self,
        target: buttons::Target,
        mut edit: Option<buttons::Edit>,
        wheel: Option<buttons::WheelReview>,
        status: &mut Option<DeviceStatus>,
    ) -> Reply {
        let (editor, profiles) = self.extra.editor_and_profiles(target.pid);
        let local = profiles.get_mut(&target.pid);
        // A wheel receipt can only verify a live F-key. Never
        // prepare or upload a macro on its behalf.
        if wheel.is_none()
            && let Some(change) = &mut edit
        {
            match editor.prepare_button(target, change, local.as_deref()) {
                Ok(true) => {
                    return Reply::CatalogUpload(target, Box::new(edit.expect("prepared button")));
                }
                Ok(false) => {}
                Err(e) => {
                    return Reply::Button(target, Err(device_error(e, status)), true, None);
                }
            }
        }
        let write = edit.is_some();
        let saved = edit
            .as_ref()
            .filter(|e| !e.binding.kind.is_macro() && !e.touches_turn())
            .map(|e| (e.profile.clone(), e.binding.clone()));
        let result = match (edit, local) {
            (Some(edit), Some(profile)) => profile.edit(editor, target, edit, wheel.as_ref()),
            (edit, _) => editor.checked_button(target, edit, wheel.as_ref()),
        };
        // Only an explicit live save can offer this follow-up. Missing
        // or uncertain stored state never turns into a write.
        let review = saved.and_then(|(profile, binding)| {
            let report = *result.as_ref().ok()?;
            editor
                .review_button_slot(target, report, profile, binding)
                .ok()
                .map(Box::new)
        });
        Reply::Button(
            target,
            result.map_err(|e| device_error(e, status)),
            write,
            review,
        )
    }

    pub(super) fn dispatch_store_button(
        &mut self,
        review: buttons::SlotEdit,
        status: &mut Option<DeviceStatus>,
    ) -> Reply {
        let target = review.target();
        let result = self.extra.get(target.pid).store_button(review);
        if result.is_ok()
            && let Some(local) = self.extra.local.get_mut(&target.pid)
        {
            local.stored_button(target);
        }
        Reply::ButtonStored(target, result.map_err(|e| device_error(e, status)))
    }

    pub(super) fn dispatch_memory(
        &mut self,
        request: onboard::Request,
        status: &mut Option<DeviceStatus>,
    ) -> Reply {
        use onboard::Response;
        let pid = request.pid();
        let result = self.extra.get(pid).memory_with_lighting(
            &self.radios,
            request,
            Some(&self.lighting_revoked),
        );
        if matches!(&result, Ok(Response::Switched(_)))
            || matches!(&result, Ok(Response::Stored {inventory: inv, slot, ..}) if *slot == inv.active)
        {
            self.extra.local.remove(&pid);
        }
        Reply::Memory(pid, result.map_err(|e| device_error(e, status)))
    }

    pub(super) fn dispatch_restore_settings(&mut self, mut request: restore::Request) -> Reply {
        let unit = request.unit;
        let paused = self.pause_reconnect_lighting(&mut request);
        self.freyja.release_grant(unit.pid);
        let mut activated = None;
        let pid = unit.pid;
        let receiver = self.radios.get(&pid).copied().unwrap_or(pid);
        let result = if let Some(&master) = self.arrivals.get(&receiver) {
            let lighting = !self.lighting_disabled
                && !self.reset_lighting.contains(&(pid, master))
                && scenes::device_lighting_allowed(master)
                && !self.lighting_revoked.load(Ordering::Acquire)
                && !self.adaptive.recovering(pid)
                && !self.games.owns_pid(pid)
                && !crate::catalog::PRODUCTS.get(&pid).is_some_and(|p| {
                    let output = crate::studio::Output::model(p.model);
                    self.scene_tokens().contains_key(&output)
                })
                && !self.extra.power_status().contains_key(&pid);
            #[cfg(windows)]
            let lighting = lighting && self.require_app_lighting(pid).is_ok();
            let dim = request
                .rules
                .lighting
                .clone()
                .filter(|_| lighting)
                .map(|mut settings| {
                    if !scenes::adaptive::wireless(pid, &self.radios) {
                        settings.options.moving = None;
                    }
                    settings
                });
            #[cfg(any(target_os = "windows", target_os = "macos"))]
            let dim = dim.map(|mut settings| {
                if !self.adaptive.desktop_power_available(pid) {
                    settings.options.sleep = false;
                }
                settings
            });
            let active = self.adaptive.status();
            // Unsupported options cannot authorize stopping some
            // other active policy. Only resume a usable selection.
            let dim = dim.filter(|settings| {
                settings.options.enabled() && active.get(&pid) != Some(settings)
            });
            let lighting =
                (lighting && !active.contains_key(&pid)).then_some(&self.lighting_revoked);
            self.extra
                .restore_settings(request, master, &self.radios, lighting, &mut activated)
                .and_then(|count| {
                    if let Some(settings) = dim
                        && scenes::device_lighting_allowed(master)
                    {
                        crate::catalog::units::Scope::Device(master).run(|| {
                            self.lighting_request(|state| {
                                // Rule::start binds the full slot and mode on the
                                // scoped lighting link. The profile editor accepts
                                // a narrower set of mode replies than lighting.
                                state.adaptive.change(
                                    scenes::adaptive::Request {
                                        pid,
                                        scene: None,
                                        target: Some(settings),
                                    },
                                    &mut state.panels,
                                    &state.radios,
                                )
                            })
                        })?;
                    }
                    Ok(count)
                })
                .map_err(|e| format!("{e:#}"))
        } else {
            Err("Device connection changed".into())
        };
        let result = match result {
            Ok(_) if paused => Err(lighting_power::PAUSED.to_owned()),
            Err(e) if paused => Err(format!("{}\n{e}", lighting_power::PAUSED)),
            other => other,
        };
        Reply::SettingsRestored(unit, result, activated)
    }

    pub(super) fn dispatch_lighting_rule(
        &mut self,
        r: scenes::adaptive::Request,
        status: &mut Option<DeviceStatus>,
    ) -> Reply {
        let pid = r.pid;
        let enabled = r.target.is_some();
        let result = if enabled && !self.usb.contains(&pid) && !self.radios.contains_key(&pid) {
            Err("Reconnect the lighting device.".to_owned())
        } else {
            self.lighting_request(|s| {
                if scenes::adaptive::headset_effect(pid) {
                    scenes::adaptive::Rules::prepare_headset(pid, s.extra.get(pid));
                }
                s.adaptive.change(r, &mut s.panels, &s.radios)
            })
            .map(|()| enabled)
            .map_err(|e| device_error(e, status))
        };
        Reply::LightingRule(pid, result)
    }

    pub(super) fn dispatch_backlight(
        &mut self,
        r: backlight::Request,
        status: &mut Option<DeviceStatus>,
    ) -> Reply {
        let result = if !backlight::supported(r.pid)
            || (!self.usb.contains(&r.pid) && !self.radios.contains_key(&r.pid))
        {
            Err("Keyboard disconnected.".into())
        } else if self
            .panels
            .tokens()
            .any(|(output, _)| output == Output::Product(crate::catalog::PRODUCTS[&r.pid].model))
        {
            Err("Stop the active lighting scene before adjusting the keyboard backlight.".into())
        } else {
            self.extra
                .backlight(
                    r,
                    &mut self.backlight,
                    &self.radios,
                    system::banks::Supply::sample,
                )
                .map_err(|e| device_error(e, status))
        };
        Reply::Backlight(r.pid, result)
    }

    pub(super) fn dispatch_power_light(
        &mut self,
        r: system::follow::Request,
        status: &mut Option<DeviceStatus>,
    ) -> Reply {
        let pid = r.pid;
        // Stopping is always possible. Only restore the temporary
        // brightness while this worker still owns lighting.
        let result = if r.action == system::follow::Action::Stop && system::dual_power(pid) {
            self.managed_lighting(|s| s.extra.stop_power(pid))
                .unwrap_or(Ok(()))
        } else {
            self.extra.power_edit(r)
        }
        .and_then(|()| self.read_base_controls(pid))
        .map_err(|e| format!("Read system lighting again. {}", device_error(e, status)));
        Reply::Controls(pid, result)
    }

    // A failed read after a completed live write must still report it as sent.
    fn change_live_levels(
        &mut self,
        pid: u16,
        edits: &[Change],
        status: &mut Option<DeviceStatus>,
        write: &mut Option<WriteEvidence>,
    ) -> Result<Readings, String> {
        let mut attempted = false;
        let result = self.panels.change_argb_live_levels(edits, &mut attempted);
        *write = if attempted {
            None
        } else {
            Some(WriteEvidence::NotSent)
        };
        result
            .and_then(|()| {
                *write = Some(WriteEvidence::Sent);
                self.read_base_controls(pid)
            })
            .map_err(|e| device_error(e, status))
    }

    pub(super) fn dispatch_quick_lighting(
        &mut self,
        plan: quick_lighting::Plan,
        status: &mut Option<DeviceStatus>,
        write: &mut Option<WriteEvidence>,
    ) -> Reply {
        let pid = plan.pid;
        let edits = plan.live_edits();
        if self.panels.argb_live_levels(edits) {
            let result = self.change_live_levels(pid, edits, status, write);
            return Reply::QuickLighting(pid, None, result);
        }
        let stored = plan.storage().map(|p| p.slot.id);
        let write_only = plan.write_only();
        let checked = self
            .extra
            .get(pid)
            .apply_quick_lighting_observed(plan, write);
        // An idle rule or another controller can change a live value
        // between rendering the panel and releasing the slider. Rebase
        // the panel once, never the user's gesture or slot approval.
        if let Err(error) = &checked
            && error.is::<crate::catalog::quick_lighting::StaleLighting>()
            && *write == Some(WriteEvidence::NotSent)
            && stored.is_none()
            && !write_only
            && scenes::require_management().is_ok()
            && let Ok(rows) = self.read_base_controls(pid)
        {
            return Reply::RefreshedAfterError(pid, rows, error.to_string());
        }
        let result = checked
            .with_context(|| if *write == Some(WriteEvidence::NotSent) {
                "Lighting check failed before any changes. Read controls again"
            } else {
                "Lighting could not be verified. Partial changes may remain. Read controls again"
            })
            .and_then(|()| self.extra.get(pid).read_via(pid, &self.radios)
                .inspect_err(|_| *write = Some(WriteEvidence::Sent)))
            .map_err(|e| device_error(e, status));
        if write_only {
            Reply::UnverifiedLighting(pid, stored, result)
        } else {
            Reply::QuickLighting(pid, stored, result)
        }
    }

    pub(super) fn dispatch_manual_rate(
        &mut self,
        change: Change,
        reviewed: Option<&Slot>,
        status: &mut Option<DeviceStatus>,
        write: &mut Option<WriteEvidence>,
    ) -> Reply {
        use crate::catalog::polling::UnconfirmedRate;
        let pid = change.pid;
        let result = self
            .extra
            .get(pid)
            .apply_manual_rate(change, reviewed)
            .and_then(|()| {
                // A fresh panel can already belong to a replacement
                // profile. Never save its rate as our confirmation.
                let rows = self.read_base_controls(pid).context(UnconfirmedRate)?;
                self.extra
                    .get(pid)
                    .confirm_manual_rate(change, reviewed)
                    .context(UnconfirmedRate)?;
                Ok(rows)
            });
        match result {
            Err(e) if e.is::<UnconfirmedRate>() => {
                Reply::UnconfirmedRate(pid, device_error(e, status))
            }
            // apply_manual_rate observes actual SETs. An error after
            // sending even one of them is always UnconfirmedRate.
            Err(e) => {
                *write = Some(WriteEvidence::NotSent);
                Reply::Controls(pid, Err(device_error(e, status)))
            }
            Ok(rows) => Reply::Controls(pid, Ok(rows)),
        }
    }

    pub(super) fn dispatch_fans(
        &mut self,
        r: vent::session::Request,
        status: &mut Option<DeviceStatus>,
    ) -> Reply {
        let pid = r.pid;
        let edit = self.extra.fan_edit(r);
        // A failed confirmation can consume the authorization. Take
        // a fresh reading on the same arrival, never resend the edit.
        if let Err(e) = edit {
            let message = format!("Check the fan controller. {}", device_error(e, status));
            if pid == vent::PAD
                && let Ok(rows) = self.read_base_controls(pid)
            {
                return Reply::RefreshedAfterError(pid, rows, message);
            }
            return Reply::Controls(pid, Err(message));
        }
        let result = self
            .read_base_controls(pid)
            .map_err(|e| format!("Check the fan controller. {}", device_error(e, status)));
        Reply::Controls(pid, result)
    }

    pub(super) fn dispatch_cooling(
        &mut self,
        r: system::cooling::session::Request,
        status: &mut Option<DeviceStatus>,
        write: &mut Option<WriteEvidence>,
    ) -> Reply {
        let pid = r.pid;
        let mut attempted = false;
        let edit = self.extra.cooling_edit(r, &mut attempted);
        if edit.is_err() && !attempted {
            *write = Some(WriteEvidence::NotSent);
        }
        let result = edit
            .and_then(|()| self.read_base_controls(pid))
            .map_err(|e| {
                format!(
                    "Check the current performance settings. {}",
                    device_error(e, status)
                )
            });
        Reply::Controls(pid, result)
    }

    pub(super) fn dispatch_control(
        &mut self,
        change: Change,
        status: &mut Option<DeviceStatus>,
        write: &mut Option<WriteEvidence>,
    ) -> Reply {
        if matches!(
            change.control,
            crate::catalog::Control::Haptics | crate::catalog::Control::HapticZone(_)
        ) {
            self.freyja.release_grant(change.pid);
        }
        let edits = std::slice::from_ref(&change);
        if self.panels.argb_live_levels(edits) {
            let result = self.change_live_levels(change.pid, edits, status, write);
            return Reply::Controls(change.pid, result);
        }
        if let crate::catalog::Value::UsbMode(mode) = change.next {
            return match self.extra.get(change.pid).apply(change) {
                Ok(()) => Reply::UsbMode(change.pid, mode),
                Err(e) => Reply::Controls(change.pid, Err(device_error(e, status))),
            };
        }
        if let crate::catalog::Value::StreamLevel(Some(level)) = change.next {
            let result = self
                .extra
                .get(change.pid)
                .apply(change)
                .context("Brightness command could not be confirmed. Check the display before trying again")
                .and_then(|()| {
                    self.extra
                        .get(change.pid)
                        .read_via(change.pid, &self.radios)
                        .inspect_err(|_| *write = Some(WriteEvidence::Sent))
                        .context("Brightness acknowledged. Could not reconnect to the controller")
                })
                .map_err(|e| device_error(e, status));
            return Reply::StreamLevel(change.pid, level, result);
        }
        if let crate::catalog::Value::Oled(crate::catalog::oled::Setting::Active, _) = change.next {
            self.shows.stop(change.pid);
        }
        let edit = self.extra.observed_change(change, write);
        let applied = edit.is_ok();
        if let Err(e) = &edit {
            *status = e.downcast_ref().copied();
        }
        catalog_state::change_reply(change.pid, change.control, edit, |pid| {
            // The user can hand lighting to another controller
            // during USB preflight or while a read is in flight.
            if change.control.device_lighting() {
                scenes::require_management()?;
            }
            self.read_base_controls(pid).inspect_err(|e| {
                // A failed recovery read must not replace the original rejection.
                if applied {
                    *status = e.downcast_ref().copied();
                    if !change.next.app_rule() {
                        let sent = *write != Some(WriteEvidence::NotSent);
                        if change.previous.app_rule() {
                            *write = Some(WriteEvidence::RuleStopped { sent });
                        } else if sent {
                            *write = Some(WriteEvidence::Sent);
                        }
                    }
                }
            })
        })
    }
}
