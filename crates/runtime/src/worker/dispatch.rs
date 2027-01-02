//! Route every ordinary job exactly once. The outer observation keeps
//! status and write evidence with the same result, including failures
//! during confirmation. Timer and listener jobs stay in the worker loop.
use super::*;

fn polling_message(result: Result<()>, reason: &str, status: &mut Option<DeviceStatus>) -> String {
    match result {
        Ok(()) => String::new(),
        Err(e) => format!("{reason} {}", device_error(e, status)),
    }
}

impl Session {
    #[cfg(test)]
    pub(super) fn dispatch(&mut self, job: Job) -> Result<Reply> {
        self.dispatch_report(job).0
    }
    #[cfg(test)]
    pub(super) fn dispatch_report(&mut self, job: Job) -> Dispatch {
        self.dispatch_with_updates(job, &|_| {})
    }
    pub(super) fn dispatch_with_updates(&mut self, job: Job, send: &dyn Fn(Reply)) -> Dispatch {
        let mut status = None;
        let mut write = None;
        let result = if job.dedicated_save() {
            use crate::link::EditWrite;
            let requested_hz = match &job {
                Job::Edit(_, _, Area::Sensor, p, Fields { rate: true, .. })
                | Job::Apply(Area::Sensor | Area::All, p, _) => {
                    self.link.as_ref().map(|l| p.rates(l.pid)[0])
                }
                _ => None,
            };
            let (result, transfer) = crate::link::observe_edit(|| {
                self.dispatch_inner(job, &mut status, &mut write, send)
            });
            if matches!(
                result,
                Err(_) | Ok(Reply::Switched(Err(_)) | Reply::RateStopped(_))
            ) {
                write = match transfer {
                    EditWrite::NotSent => Some(WriteEvidence::NotSent),
                    EditWrite::Attempted => None,
                    EditWrite::Acknowledged => Some(WriteEvidence::Sent),
                };
                if transfer == EditWrite::Acknowledged
                    && let Err(error) = &result
                    && let Some(mismatch) = error.downcast_ref::<crate::device::feedback::Mismatch>()
                    // A receiver restart can pass through an intermediate rate.
                    && !matches!(mismatch.difference, crate::device::Difference::Polling { requested, .. } if Some(requested) != requested_hz)
                {
                    write = Some(WriteEvidence::Dedicated(mismatch.difference));
                }
            } else {
                write = None;
            }
            result
        } else {
            self.dispatch_inner(job, &mut status, &mut write, send)
        };
        if status.is_none()
            && let Err(e) = &result
        {
            status = e.downcast_ref().copied();
        }
        (result, status, write)
    }
    fn dispatch_inner(
        &mut self,
        job: Job,
        status: &mut Option<DeviceStatus>,
        write: &mut Option<WriteEvidence>,
        send: &dyn Fn(Reply),
    ) -> Result<Reply> {
        Ok(match job {
            Job::CalibrateKeys(r) => {
                let pid = r.pid;
                let result = if self.usb.contains(&pid) {
                    r.run(self.extra.get(pid))
                        .map_err(|e| device_error(e, status))
                } else {
                    Err("Keyboard disconnected.".into())
                };
                Reply::CalibrateKeys(pid, result)
            }
            Job::Actuation(r) => {
                let pid = r.pid;
                let result = if self.usb.contains(&pid) || self.radios.contains_key(&pid) {
                    let unit = self.arrival(pid);
                    // New native automation always needs the same verified
                    // physical arrival used by the UI request.
                    self.extra
                        .actuation(r, unit, &self.radios)
                        .map_err(|e| device_error(e, status))
                } else {
                    Err("Keyboard disconnected.".into())
                };
                Reply::Actuation(pid, result)
            }
            Job::LightingRule(r) => self.dispatch_lighting_rule(r, status),
            Job::Backlight(r, _) => self.dispatch_backlight(r, status),
            #[cfg(windows)]
            Job::LightingOwner(pid, expected) => {
                let result = self.lighting_request(|s| s.switch_lighting_owner(pid, expected));
                Reply::LightingOwner(pid, result.map_err(|e| format!("{e:#}")))
            }
            Job::Panel(pid) => Reply::Panel(
                pid,
                self.panels
                    .probe(pid, &self.radios)
                    .map_err(|e| device_error(e, status)),
            ),
            Job::Scene(request, arrivals) => Reply::Scene(
                self.lighting_request(|s| s.play_group(request, &arrivals))
                    .map_err(|e| format!("{e:#}")),
            ),
            Job::PlayFire(review, token) => {
                let result = self.lighting_request(|s| s.panels.start_fire(review, token, write));
                Reply::Scene(result.map_err(|e| device_error(e, status)))
            }
            Job::ReviewHeadsetLighting(unit, generation) => {
                let result = self.lighting_request(|s| {
                    s.check_headset(unit)?;
                    headset_lighting::review(s.extra.get(unit.pid), unit, generation)
                });
                Reply::HeadsetLighting(unit.pid, result.map_err(|e| format!("{e:#}")))
            }
            Job::TestHeadsetColors(review) => {
                let unit = review.unit();
                let result = self.lighting_request(|s| {
                    s.check_headset(unit)?;
                    s.panels.test_headset_colors(s.extra.get(unit.pid), review)
                });
                Reply::HeadsetTest(unit.pid, result.map_err(|e| format!("{e:#}")))
            }
            Job::PlayHeadset {
                sample,
                token,
                timeline,
            } => {
                let result = self.lighting_request(|s| {
                    let unit = sample.unit();
                    s.check_headset(unit)?;
                    s.panels
                        .start_headset(s.extra.get(unit.pid), sample, token, *timeline)
                });
                Reply::Scene(result.map_err(|e| format!("{e:#}")))
            }
            Job::StartupScene(request, arrivals, slot) => Reply::Scene(
                self.lighting_request(|s| s.play_startup(request, &arrivals, slot))
                    .map_err(|e| format!("{e:#}")),
            ),
            Job::StopScene(token, only) => Reply::Scene(
                self.lighting_request(|s| s.stop_group(token, only))
                    .map_err(|e| format!("{e:#}")),
            ),
            Job::ReadSlots(pid) => Reply::Slots(
                pid,
                self.read_slots(pid).map_err(|e| device_error(e, status)),
            ),
            Job::ReadMacroStorage(pid) => Reply::MacroStorage(
                pid,
                self.read_macro_storage(pid)
                    .map(Box::new)
                    .map_err(|e| device_error(e, status)),
            ),
            Job::Switch(ticket) => Reply::Switched(
                self.switch_profile_with_updates(ticket, send)
                    .map_err(|e| device_error(e, status)),
            ),
            Job::Wheel(pid, edit) => {
                let write = edit.is_some();
                let result = crate::wheel::execute(pid, edit, &mut self.browser, &self.radios)
                    .map_err(|e| device_error(e, status));
                Reply::Wheel(
                    pid,
                    result,
                    write,
                    self.browser.as_ref().map(crate::wheel::Browser::pid),
                )
            }
            Job::ReviseRate(expected, rule) => {
                let result = foreground::polling_active()
                    .context("Full-screen detection unavailable")
                    .and_then(|(full, _)| self.extra.revise_rate(expected, rule, full));
                self.extra.reply(
                    rule.pid,
                    polling_message(result, "Could not update Smart Polling.", status),
                )
            }
            Job::Polling(rule, slot) => {
                let result = foreground::polling_active()
                    .context("Full-screen detection unavailable")
                    .and_then(|_| self.extra.start(rule, slot.as_ref()));
                self.extra.reply(
                    rule.pid,
                    polling_message(result, "Could not start Smart Polling.", status),
                )
            }
            Job::StopRate(pid, slot) => {
                let result = self.extra.stop(pid, slot);
                self.extra.reply(
                    pid,
                    polling_message(
                        result,
                        "Smart Polling stopped. Check the desktop rate.",
                        status,
                    ),
                )
            }
            Job::Pod(action, deadline) => {
                let session = self.extra.get(crate::catalog::onboard::pod::PID);
                Reply::Pod(
                    action
                        .execute(session, deadline)
                        .map(|()| action.sent())
                        .map_err(|e| device_error(e, status)),
                )
            }
            Job::ScanBluetooth => {
                crate::catalog::ble::scan_for(None)?;
                Reply::Products(self.inventory().map_err(|e| e.to_string()), true)
            }
            Job::RecheckBluetooth(unit) => {
                discovery::recheck_bluetooth(
                    unit,
                    crate::catalog::ble::connected,
                    crate::catalog::ble::scan_for,
                )?;
                Reply::Products(self.current_inventory().map_err(|e| e.to_string()), true)
            }
            Job::Firmware(target) => Reply::Firmware(
                target,
                target
                    .read(&self.usb, &self.radios)
                    .map_err(|e| format!("{e:#}")),
            ),
            Job::Discover => {
                #[cfg(windows)]
                if discovery::refresh_usb(
                    crate::catalog::units::selected(),
                    self.last_presence.is_none(),
                ) {
                    crate::catalog::units::refresh_usb();
                }
                let result = self.inventory().map_err(|e| e.to_string());
                Reply::Products(result, true)
            }
            Job::SelectMap(pid, slot, action, trigger, _) => {
                return self.select_map(pid, slot, action, trigger);
            }
            Job::Memory(request) => self.dispatch_memory(request, status),
            Job::ControllerLed(action) => {
                let unit = action.unit();
                let writing = action.writing();
                let result = action
                    .run(self.extra.get(unit.pid))
                    .map_err(|e| device_error(e, status));
                Reply::ControllerLed(unit, writing, result)
            }
            Job::ReturnXbox(action) => {
                let unit = action.unit();
                let result = if self.xbox_return.is_some() {
                    Err(
                        "Another device operation is in progress. Try again after it finishes."
                            .into(),
                    )
                } else {
                    action
                        .run(self.extra.get(unit.pid))
                        .map(|watch| {
                            self.xbox_return = Some(watch);
                            crate::catalog::gamepad::xbox::Status::Checking
                        })
                        .map_err(|e| device_error(e, status))
                };
                Reply::XboxReturn(unit, result)
            }
            Job::CameraDefaults(unit) => {
                let result = crate::catalog::camera::defaults::read(self.extra.get(unit.pid), unit)
                    .map_err(|e| device_error(e, status));
                Reply::CameraDefaults(unit, result)
            }
            Job::CameraView { action, .. } => {
                let unit = action.unit();
                let result = if self.usb.contains(&unit.pid) && self.arrival(unit.pid) == Some(unit)
                {
                    action
                        .run(self.extra.get(unit.pid))
                        .map_err(|e| device_error(e, status))
                } else {
                    Err("Camera disconnected".into())
                };
                Reply::CameraView(unit, result)
            }
            Job::SpeakerPreset(action) => {
                let pid = action.target.pid;
                let result = if self.usb.contains(&pid) {
                    action.run().map_err(|e| device_error(e, status))
                } else {
                    Err("Speaker disconnected.".into())
                };
                let result = action.finish(self.extra.get(pid), result);
                Reply::SpeakerPreset(pid, result)
            }
            Job::Speakers(action) => Reply::Speakers(
                action.is_some(),
                crate::catalog::levels::outputs::run(action).map_err(|e| format!("{e:#}")),
            ),
            Job::Mic(action) => Reply::Mic(action.run().map_err(|e| format!("{e:#}"))),
            Job::SampleRate(r, profile) => {
                Reply::SampleRate(r.pid, profile, r.run().map_err(|e| format!("{e:#}")))
            }
            Job::DefaultAudio(r) => {
                let result = r.run().map_err(|e| format!("{e:#}"));
                Reply::DefaultAudio(r, result)
            }
            Job::MicSource(r) => Reply::MicSource(
                r.pid,
                r.run(self.extra.get(r.pid))
                    .map_err(|e| device_error(e, status)),
            ),
            Job::SystemAudio(r) => {
                Reply::SystemAudio(r.pid, r.flow, r.run().map_err(|e| format!("{e:#}")))
            }
            #[cfg(target_os = "linux")]
            Job::SelectRaptor(target) => self.select_raptor(target),
            #[cfg(windows)]
            Job::InputSupport(pid) => Reply::InputSupport(
                pid,
                Ok(crate::catalog::onboard::local::windows_support(pid)),
            ),
            Job::Inspect(pid) => Reply::Controls(
                pid,
                self.inspect_controls(pid, status)
                    .map_err(|e| device_error(e, status)),
            ),
            Job::Boss(plan) => Reply::Boss(
                self.extra
                    .get(crate::product::boss::MODEL)
                    .boss(plan)
                    .map_err(|e| device_error(e, status)),
            ),
            Job::Button(target, edit, wheel) => self.dispatch_button(target, edit, wheel, status),
            Job::StoreButton(review) => self.dispatch_store_button(*review, status),
            Job::Screen(r) => {
                let pid = r.before.pid;
                let status = if self.usb.contains(&pid) {
                    self.extra.screens.entry(pid).or_default().apply(*r)
                } else {
                    Err("The display is disconnected.".into())
                };
                Reply::ScreenStatus(pid, status.map(Box::new))
            }
            Job::Fans(r) => self.dispatch_fans(*r, status),
            Job::Cooling(r) => self.dispatch_cooling(*r, status, write),
            Job::PowerLight(r) => self.dispatch_power_light(*r, status),
            Job::WirelessPresence(unit) => self.wireless_presence(unit),
            Job::RestoreSettings(request) => self.dispatch_restore_settings(*request),
            Job::GamePresets(request) => {
                Reply::GamePresets(self.extra.game_presets(request, &self.radios))
            }
            Job::StopOled(pid) => {
                self.shows.stop(pid);
                Reply::OledStatus(self.shows.status())
            }
            Job::Oled(r) => {
                let pid = r.pid;
                let writing = r.edit.is_some();
                let result = if self.usb.contains(&pid) {
                    self.shows.run(*r).map_err(|e| device_error(e, status))
                } else {
                    Err("The display is disconnected.".into())
                };
                Reply::Oled(pid, writing, result)
            }
            Job::ControllerPulse(request) => {
                let tag = request.tag();
                let result = if self.xbox_return.is_some() {
                    Err(
                        "Another device operation is in progress. Try again after it finishes."
                            .into(),
                    )
                } else {
                    self.controller_pulse
                        .start(request, self.extra.get(tag.unit().pid))
                        .map_err(|e| device_error(e, status))
                };
                Reply::ControllerPulse(tag, result)
            }
            Job::Freyja(request) => Reply::Freyja(
                self.freyja
                    .start(request)
                    .map_err(|e| device_error(e, status)),
            ),
            Job::Switchblade(unit, screens) => {
                let result = if self.usb.contains(&unit.pid)
                    && self.arrivals.get(&unit.pid) == Some(&unit)
                {
                    screens.show(unit).map_err(|e| device_error(e, status))
                } else {
                    Err("The Switchblade connection changed. No images sent.".into())
                };
                Reply::Switchblade(unit, result)
            }
            Job::Emote(clip) => {
                Reply::Emote(self.emote.set(clip).map_err(|e| device_error(e, status)))
            }
            Job::Controller(pid, action) => Reply::Controller(
                pid,
                self.extra
                    .get(pid)
                    .calibrate_controller(pid, action)
                    .map_err(|e| device_error(e, status)),
            ),
            Job::SampleSurface(r) => {
                let pid = r.pid;
                Reply::Surface(
                    pid,
                    r.measure(self.extra.get(pid))
                        .map_err(|e| device_error(e, status)),
                )
            }
            Job::ReviewStaticColor(request) => {
                let pid = request.pid;
                let result = self
                    .extra
                    .get(pid)
                    .review_static_color(request)
                    .map_err(|e| device_error(e, status));
                Reply::StaticColorReview(pid, result)
            }
            Job::QuickLighting(plan) => self.dispatch_quick_lighting(plan, status, write),
            Job::ManualRate(change, reviewed) => {
                self.dispatch_manual_rate(change, reviewed.as_ref(), status, write)
            }
            Job::Change(change) => self.dispatch_control(change, status, write),
            // Only these jobs use the dedicated mouse link. Keep this
            // match exhaustive when adding new controls to the catalog.
            Job::Open(_)
            | Job::ReadTracking
            | Job::Tracking(..)
            | Job::ExportOnboard(..)
            | Job::ReviewOnboard(_)
            | Job::StoreOnboard(_)
            | Job::ReadKeys(..)
            | Job::Assign(..)
            | Job::RestoreKeys(..)
            | Job::Activate(..)
            | Job::Edit(..)
            | Job::Apply(..)
            | Job::Upload(..)
            | Job::Import(_)
            | Job::PrepareDelete(_)
            | Job::Delete(_) => return self.dispatch_mouse(job, status, write),
            // These jobs need the worker loop's listeners, timers or
            // pairing state. They cannot execute as ordinary device I/O.
            Job::Sensitivity(_)
            | Job::GlobalBrightness(..)
            | Job::LiveButtons(_)
            | Job::ActivateButtons(_)
            | Job::Indicators(_)
            | Job::PadShortcut { .. }
            | Job::InputMode(_)
            | Job::Turns(_)
            | Job::AudioGames(_)
            | Job::GamingGames(_)
            | Job::InspectDock(_)
            | Job::DockLight(..)
            | Job::Pair(..)
            | Job::Unpair(..)
            | Job::ConfirmPair(..)
            | Job::StopPairing
            | Job::StopBrowser
            | Job::Quit => anyhow::bail!("Request requires the device worker loop"),
        })
    }

    fn wireless_presence(&self, unit: crate::catalog::units::Unit) -> Reply {
        let result = if self.arrivals.get(&unit.pid) == Some(&unit) {
            crate::catalog::units::Scope::Device(unit)
                .run(|| {
                    if crate::catalog::audio_presence::supported(unit.pid) {
                        crate::catalog::audio_presence::online(unit.pid)
                    } else {
                        crate::catalog::restore::wireless::online(unit.pid)
                    }
                })
                .map_err(|e| format!("{e:#}"))
        } else {
            Err("Device connection changed".into())
        };
        Reply::WirelessPresence(unit, result)
    }

    #[cfg(target_os = "linux")]
    fn select_raptor(&mut self, target: crate::catalog::display::Target) -> Reply {
        let pid = crate::catalog::display::FAST;
        if !self.raptors.usb.contains(&target) {
            return Reply::Raptor(Err(
                "The selected Raptor stand disconnected. Refresh devices.".into(),
            ));
        }
        if self
            .panels
            .tokens()
            .any(|(output, _)| output == Output::Product(pid))
            || self.adaptive.status().contains_key(&pid)
            || self.adaptive.recovering(pid)
            || self
                .extra
                .screens
                .get(&pid)
                .is_some_and(|s| s.running().is_some())
        {
            return Reply::Raptor(Err(
                "Stop active Raptor lighting or refresh rate rules before switching monitors."
                    .into(),
            ));
        }
        if let Err(e) = target.activate() {
            return Reply::Raptor(Err(e.to_string()));
        }
        self.track_raptor();
        self.reconcile_device_lighting();
        self.global.forget(pid);
        self.extra.screens.remove(&pid);
        *self.extra.get(pid) = Default::default();
        Reply::Raptor(Ok(target))
    }
}
