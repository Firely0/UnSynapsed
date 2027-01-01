//! Dedicated mouse requests share one verified connection and the same
//! post-edit snapshot. Keep this path inside Session::dispatch_with_updates so
//! even a failed refresh retains evidence of an attempted write.
use super::*;

fn requires_bank(area: Area, p: &Profile) -> bool {
    p.target == Target::Mouse
        && matches!(area, Area::All | Area::Sensor | Area::Lights | Area::Keys)
}

/// Only the current request can supply the evidence used by its final
/// snapshot. Early replies (including requests for approval) skip this step.
struct Refresh {
    connection: Option<Connection>,
    keys: KeyRead,
    scan: Option<BTreeMap<u16, String>>,
    activation: Option<Box<profiles::Local>>,
    review: Option<Review>,
    // None leaves the rule alone. Some(None) removes it after readback.
    pending_policy: Option<Option<RatePolicy>>,
    uploaded: Option<(u16, u16)>,
}
impl Session {
    // Reject a superseded editor snapshot before ending a newer DPI
    // clutch. Dispatch still checks the hardware for unobserved changes.
    pub(super) fn mouse_target_error(&self, job: &Job) -> Option<&'static str> {
        let reviewed = match job {
            Job::Edit(_, target, ..) => target.mouse_key(),
            Job::Assign(r, _) => r.target.mouse_key(),
            Job::Apply(area, p, inputs) if requires_bank(*area, p) => {
                let Some((_, key)) = &inputs.bank else {
                    return Some("Refresh the mouse to identify the active profile.");
                };
                Some(key)
            }
            // Wheel, power and dock lighting still belong to the connection.
            Job::Apply(..) => None,
            Job::Activate(r, _) => Some(&r.from),
            Job::Sensitivity(r) if r.sensor.model == WIRED => r.expected_key.as_ref(),
            Job::Switch(s) if s.mouse => s.from.as_ref(),
            _ => return None,
        };
        if let Some(pid) = job.arrival_pid()
            && self.link.as_ref().is_none_or(|l| l.pid != pid)
        {
            return Some("The mouse connection changed. Refresh the device.");
        }
        let key = reviewed?;
        let changed = match job {
            // Keep the same legacy name matching as Switch::check.
            Job::Switch(_) => self
                .observed_key
                .as_ref()
                .is_some_and(|now| !key.matches(now)),
            _ => self.observed_key.as_ref() != Some(key),
        };
        changed.then_some("Onboard profile changed. Refresh the mouse before changing settings.")
    }

    fn open_mouse(&mut self, prefer: u16, status: &mut Option<DeviceStatus>) -> Result<Reply> {
        if let Err(e) = self.restore() {
            return Ok(Reply::RateStopped(format!("{e:#}")));
        }
        self.local_profile = None;
        if let Some(reply) = self.refresh_game_link(prefer) {
            return Ok(reply);
        }
        self.games.forget_dedicated();
        self.link = None;
        self.observed_slot = None;
        self.observed_key = None;
        let mut err = vec![];
        for route in ROUTES.iter().filter(|r| prefer == 0 || prefer == r.id) {
            match crate::pairing::radio::dedicated(route.id, &self.radios)
                .and_then(|mut l| l.snapshot(false).map(|s| (l, s)))
            {
                Ok((l, s)) => {
                    self.remember_snapshot(l.polling_route(), &s);
                    self.link = Some(l);
                    return Ok(Reply::Connected(route.id, Box::new(s)));
                }
                Err(e) => {
                    if prefer == route.id {
                        *status = e.downcast_ref().copied();
                    }
                    err.push(format!("{}: {e:#}", route.name));
                }
            }
        }
        anyhow::bail!("{}", err.join(" / "))
    }

    pub(super) fn dispatch_mouse(
        &mut self,
        job: Job,
        status: &mut Option<DeviceStatus>,
        write: &mut Option<WriteEvidence>,
    ) -> Result<Reply> {
        if let Job::Open(prefer) = job {
            return self.open_mouse(prefer, status);
        }
        if let Some(reason) = self.mouse_target_error(&job) {
            anyhow::bail!(reason);
        }
        let l = self.link.as_mut().context("Connect the mouse first")?;
        let mut refresh = Refresh {
            connection: job.dedicated_save().then(|| l.polling_route().connection),
            keys: KeyRead::Unchanged,
            scan: None,
            activation: None,
            review: None,
            pending_policy: None,
            uploaded: None,
        };
        // Edits use the same verify, commit and read-back path as explicit
        // applies, but are restricted to the device, slot and fields captured
        // at the time of the edit. An edit can never authorize an upload.
        let (job, edit) = match job {
            Job::Edit(pid, target, area, p, fields) => (
                Job::Apply(area, p, ApplyInputs::default()),
                Some((pid, target, fields)),
            ),
            job => (job, None),
        };
        let message = match job {
            Job::ExportOnboard(pid, slot) => {
                anyhow::ensure!(pid == l.pid, "The mouse connection changed. Try again.");
                let (snapshot, warnings) = l.export_onboard(slot)?;
                return Ok(Reply::OnboardExport(slot, Box::new(snapshot), warnings));
            }
            Job::ReviewOnboard(request) => {
                return Ok(Reply::OnboardReview(Box::new(l.review_onboard(*request)?)));
            }
            Job::StoreOnboard(mut review) => {
                // This call runs to completion before Quit or any other job.
                // Even an interrupted transfer may have changed the active
                // settings. Force a full read before reusing any cached state.
                let mut started = false;
                let result = l.store_onboard(&review, |link| {
                    self.live.end_games(link, &Default::default())?;
                    started = true;
                    Ok(())
                });
                if started {
                    self.forget_slot();
                }
                review.key = Some(result?);
                return Ok(Reply::OnboardStored(review));
            }
            Job::ReadTracking => return Ok(Reply::Tracking(l.read_tracking()?)),
            Job::Tracking(pid, old, next) => {
                anyhow::ensure!(
                    l.pid == pid,
                    "The mouse connection changed. Read the sensor again."
                );
                l.apply_tracking(&old, &next)?;
                refresh.review = Some(Review::Tracking(next));
                "Tracking distance applied and verified".to_owned()
            }
            Job::ReadKeys(pid, wanted) => {
                anyhow::ensure!(
                    pid == l.pid,
                    "The mouse connection changed. Refresh the device."
                );
                refresh.scan = Some(wanted);
                "Button scan complete".to_owned()
            }
            Job::Activate(request, allow_upload) => {
                anyhow::ensure!(
                    self.observed_slot == Some(request.from.id),
                    "Onboard profile changed. Refresh the mouse before switching."
                );
                let local_lights = self.local_profile.as_ref().is_some_and(|previous| {
                    previous.on_slot(&request.from) && previous.lighting.is_some()
                });
                let Some((read, applied)) =
                    request.apply(l, allow_upload, &mut self.local_profile)?
                else {
                    return Ok(Reply::ActivationUpload(request));
                };
                if local_lights {
                    lighting_groups::temporary_device_lighting(
                        l.pid,
                        &self.lighting_revoked,
                        || {
                            self.lighting.stop(l, Target::Mouse)?;
                            self.live.stop(l, Target::Mouse)
                        },
                    )?;
                }
                refresh.review = Some(Review::Activation(
                    request.profile.stages[request.profile.active],
                    applied,
                ));
                refresh.activation = Some(request);
                refresh.keys = read;
                String::new()
            }
            Job::RestoreKeys(pid, slot, mut profile, local) => {
                anyhow::ensure!(
                    l.pid == pid
                        && self.observed_slot == Some(slot.id)
                        && self.local_profile.is_none(),
                    "The active profile changed before restoring buttons"
                );
                l.restore_slot_keys(slot, &mut profile, &local)?;
                refresh.keys = KeyRead::Applied {
                    resolved: profile.maps,
                    local,
                };
                "Checked saved button assignments".into()
            }
            Job::Assign(request, allow_upload) => {
                if let EditTarget::Overlay(key) = &request.target {
                    anyhow::ensure!(
                        self.local_profile.as_ref().is_some_and(|s| s.on_slot(key)),
                        "Select the local profile again"
                    );
                }
                anyhow::ensure!(
                    self.observed_slot == Some(request.target.slot()),
                    "Onboard profile changed. Refresh the mouse before assigning a button."
                );
                let Some((binding, applied)) = request.apply(l, allow_upload)? else {
                    return Ok(Reply::AssignmentUpload(request));
                };
                if matches!(request.target, EditTarget::Live(_) | EditTarget::Overlay(_))
                    && let Some(local) = &mut self.local_profile
                    && binding.kind != ActionKind::SavedSetting
                {
                    local.assigned(request.key, binding.encode()?);
                }
                refresh.review = Some(Review::Assignment {
                    target: request.target,
                    preserve: binding.kind == ActionKind::SavedSetting,
                    applied,
                });
                refresh.keys = KeyRead::Assigned {
                    key: request.key,
                    binding,
                    local: request.local,
                };
                "Button updated and verified".into()
            }
            Job::Apply(Area::Sensor, p, _)
                if matches!(
                    edit,
                    Some((_, EditTarget::Overlay(_), Fields { dpi: true, .. }))
                ) =>
            {
                let Some((pid, EditTarget::Overlay(key), fields)) = edit else {
                    unreachable!()
                };
                anyhow::ensure!(
                    pid == l.pid
                        && p.target == Target::Mouse
                        && self.observed_slot == Some(key.id)
                        && fields
                            == (Fields {
                                dpi: true,
                                ..Fields::default()
                            }),
                    "The active local sensitivity changed. Check the profile."
                );
                let dpi = p
                    .stages
                    .get(p.active)
                    .copied()
                    .context("No active sensitivity stage")?;
                self.local_profile
                    .as_mut()
                    .context("Select the local profile again")?
                    .change_dpi(l, &key, dpi)?;
                refresh.review = Some(Review::Settings {
                    area: Area::Sensor,
                    target: Some(EditTarget::Overlay(key)),
                    fields,
                    profile: p,
                    polling: None,
                    applied: Applied::default(),
                });
                "Local sensitivity applied and verified".into()
            }
            Job::Apply(area, profile, inputs) => {
                return self.apply_mouse(area, profile, inputs, edit, write, refresh);
            }
            Job::Import(id) => return Ok(Reply::Imported(id, l.read_macro(id)?)),
            Job::Upload(seq, target) => {
                let id = l.upload(&seq)?;
                refresh.uploaded = target.map(|key| (key, id));
                format!("Saved “{}” to the mouse", seq.name)
            }
            Job::PrepareDelete(id) => {
                return Ok(Reply::DeleteReady(Box::new(l.prepare_delete(id)?)));
            }
            Job::Delete(ticket) => {
                l.delete_macro(&ticket)?;
                "Removed the onboard macro".to_owned()
            }
            _ => anyhow::bail!("Unexpected request for a dedicated mouse"),
        };
        self.finish_mouse_request(message, refresh)
    }

    fn apply_mouse(
        &mut self,
        area: Area,
        mut p: Box<Profile>,
        ApplyInputs { bank, local }: ApplyInputs,
        edit: Option<(u16, EditTarget, Fields)>,
        write: &mut Option<WriteEvidence>,
        mut refresh: Refresh,
    ) -> Result<Reply> {
        let l = self.link.as_mut().context("Connect the mouse first")?;
        if let Some((_, EditTarget::Overlay(key), _)) = &edit {
            anyhow::ensure!(
                self.local_profile.as_ref().is_some_and(|s| s.on_slot(key)),
                "Select the local profile again"
            );
        }
        [p.hz, p.game_hz] = p.rates(l.pid);
        // Nothing below this gate may allocate a macro, stop a scene,
        // or touch a setting until all requested controls pass.
        let mut check = match edit {
            Some((pid, ref target, fields)) => l.prepare_edit(area, &p, fields, pid, target),
            None => l.prepare_apply(area, &p),
        }
        .inspect_err(|_| *write = Some(WriteEvidence::NotSent))
        .context("Profile check failed before any changes")?;
        let fields = check.fields;
        let polling = check.polling;
        if check.polling.is_some() && check.polling != self.rate {
            return Ok(
                self.stop_rate("Apply cancelled. The polling rate or onboard profile changed.")
            );
        }
        // In particular, a dock can report exactly the same polling
        // selector and Hz after the user switches mouse profiles.
        anyhow::ensure!(
            self.observed_slot.is_some()
                && (check.slot.is_none() || check.slot == self.observed_slot),
            "Onboard profile changed. Refresh the mouse before changing settings."
        );
        if edit.is_none() && requires_bank(area, &p) {
            let (pid, key) = bank.context("Refresh the mouse to identify the active profile.")?;
            anyhow::ensure!(
                pid == l.pid && self.observed_key.as_ref() == Some(&key),
                "Onboard profile changed. Refresh the mouse before changing settings."
            );
            // Stored DPI and lighting use check.slot. Keep live buttons
            // and wheel settings on bank zero while guarding both.
            check.pin_live(l, &key)?;
        }
        let changes_rule = fields.rate || fields.policy || fields.cap || fields.low;
        let next_policy = if changes_rule {
            RatePolicy::edit(
                l,
                self.policy.as_ref(),
                self.observed_key.as_ref(),
                self.rate,
                fields,
                &p,
            )?
        } else {
            None
        };
        if matches!(area, Area::Lights | Area::All) {
            if p.options.sleep_off {
                self.adaptive.prepare_sleep()?;
            }
            self.lighting.preflight(l, &p)?;
            if p.lights.values().any(|light| light.effect == 7) {
                self.power
                    .0
                    .context("No battery level for the selected live effect")?;
            }
            if p.lights.values().any(|light| light.effect == 10) {
                crate::meter::open().context("Audio meter unavailable")?;
            }
        }
        // Only these bindings have a resolution to remember. An
        // explicit slot with the same name may hold different events.
        let indirect = p
            .maps
            .iter()
            .filter_map(|(&k, b)| {
                (b.kind == ActionKind::SavedSetting || (b.kind.is_macro() && b.value == 0))
                    .then_some(k)
            })
            .collect::<Vec<_>>();
        l.prepare_assignments(&mut check, &mut p, &local)
            .context("Could not prepare button assignments")?;
        if matches!(area, Area::Lights | Area::All) {
            check.verify(l)?;
            self.games.stop_target(p.target);
            scenes::with_management(&self.lighting_revoked, || {
                self.lighting.stop(l, p.target)?;
                self.live.stop(l, p.target)
            })?;
            anyhow::ensure!(
                !self.lighting_revoked.load(Ordering::Acquire),
                scenes::MANAGEMENT_DISABLED
            );
        }
        let applied = l.apply_reviewed(check, &p).with_context(|| {
            if crate::link::edit_write() == Some(crate::link::EditWrite::NotSent) {
                "Profile check failed before any changes"
            } else {
                "Apply stopped. Earlier changes may have taken effect"
            }
        })?;
        if matches!(area, Area::Lights | Area::All) {
            let local = if matches!(edit, Some((_, EditTarget::Overlay(_), _))) {
                self.local_profile.as_mut()
            } else {
                None
            };
            let zones = local
                .as_ref()
                .map_or(0, |s| s.lighting.unwrap_or_default() | fields.zones);
            // The profile transfer above can outlast lighting
            // permission. Never start a new live effect in that case.
            lighting_groups::temporary_device_lighting(l.pid, &self.lighting_revoked, || {
                self.live
                    .start_with_local_zones(l, &p, self.power.0, zones)?;
                if let Err(e) = self.lighting.enable(l, &p) {
                    let _ = self.live.stop(l, p.target);
                    return Err(e)
                        .context("Lighting applied. Automatic brightness could not start");
                }
                Ok(())
            })?;
            if let Some(state) = local
                && scenes::device_pid_allowed(l.pid)
            {
                state.lighting = Some(zones);
            }
        }
        if changes_rule {
            if fields.rate
                && let Some(rate) = &mut self.rate
            {
                // A manual rate may already have replaced the old
                // baseline. Never restore it if the refresh fails.
                self.policy = None;
                rate.hz = p.hz;
            }
            // A failed refresh must not arm a new automatic SET on
            // the next battery or foreground tick.
            refresh.pending_policy = Some(next_policy);
        }
        if matches!(area, Area::Keys | Area::All) {
            let resolved = indirect
                .into_iter()
                .map(|k| (k, p.maps[&k].clone()))
                .collect();
            refresh.keys = KeyRead::Applied { resolved, local };
        }
        let automatic = edit.is_some();
        refresh.review = Some(Review::Settings {
            area,
            target: edit.map(|(_, target, _)| target),
            fields,
            profile: p,
            polling,
            applied,
        });
        let message = if automatic {
            "Setting updated and verified"
        } else {
            "Applied and checked"
        };
        self.finish_mouse_request(message.into(), refresh)
    }

    fn finish_mouse_request(&mut self, mut message: String, refresh: Refresh) -> Result<Reply> {
        let Refresh {
            connection,
            mut keys,
            scan,
            activation,
            review,
            pending_policy,
            uploaded,
        } = refresh;
        let l = self.link.as_mut().context("Connect the mouse first")?;
        let snapshot = l.snapshot(scan.is_some() || matches!(keys, KeyRead::Applied { .. }));
        if snapshot
            .as_ref()
            .is_err_and(|e| e.is::<crate::device::PollingProfileChanged>())
        {
            self.forget_slot();
            anyhow::bail!("Onboard profile changed during the request. Refreshing the mouse.");
        }
        let mut s = snapshot.context("Request completed, refresh failed")?;
        self.failed_mouse_read = None;
        if let KeyRead::Assigned { key, .. } = &keys {
            s.bindings.insert(
                *key,
                l.key(0, *key).context("Button updated, refresh failed")?,
            );
        }
        if let Some(wanted) = scan {
            keys = KeyRead::Scanned(bound_macros(&s, wanted, |id| l.read_macro(id)));
        }
        let active_key = s.active_key();
        if self.observed_slot != Some(s.slot)
            || self.observed_key.is_some() && self.observed_key != active_key
            || review
                .as_ref()
                .and_then(Review::pinned)
                .is_some_and(|key| Some(key) != active_key.as_ref())
        {
            // The header can change without the slot number changing.
            // A partial snapshot cannot carry settings or a live policy to
            // a different (or no longer identifiable) bank. Tick rereads it.
            self.forget_slot();
            anyhow::bail!("Onboard profile changed during the request. Refreshing the mouse.");
        }
        s.rules = self.lighting.options();
        let mut local_read = false;
        if let Some(active) = &self.local_profile
            && !self.lighting_disabled
        {
            active.read_lights(l, &mut s)?;
            local_read = true;
        }
        let route = l.polling_route();
        if connection.is_some_and(|before| before != route.connection) {
            self.forget_slot();
            anyhow::bail!("Device connection changed. Refresh the mouse");
        }
        let observed = Polling::from_snapshot(route, &s);
        self.observed_key = active_key;
        if let Some(policy) = pending_policy {
            self.policy = policy;
        }
        let stopped = self.policy.as_ref().is_some_and(|p| {
            !p.matches(&s)
                || self.rate != observed
                || review
                    .as_ref()
                    .is_some_and(|r| r.conflicts_with_policy(&s, route, &p.profile))
        });
        if stopped {
            self.policy = None;
        }
        self.rate = observed;
        self.power = (s.battery, s.charging);
        self.overlay_policy(&mut s);
        s.save = review.map(|r| r.finish(&s, route, observed, local_read));
        self.live.overlay(&mut s.profile);
        if let Some(text) = s.save.and_then(crate::device::SaveResult::message) {
            message = text.into();
        }
        if stopped {
            message.push(' ');
            message.push_str(POLLING_STOPPED);
        }
        if let Some(request) = activation {
            anyhow::ensure!(
                s.active_key().as_ref() == Some(&request.from),
                "Onboard profile changed during activation. Refresh the mouse."
            );
            return Ok(Reply::Activated(request, Box::new(s), keys));
        }
        Ok(Reply::Updated(Box::new(s), message, uploaded, keys))
    }
}
