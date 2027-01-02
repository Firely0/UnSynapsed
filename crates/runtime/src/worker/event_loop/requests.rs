//! Control messages can wake the worker without owning a request. Ordinary
//! jobs pass the same checks whether just received or resumed after Hybrid.
use super::*;
use timers::Plan;

impl EventLoop<'_> {
    pub(super) fn handle_message(&mut self, message: Message, plan: &Plan) -> Option<Request> {
        match message {
            Message::Keypad(watch) => {
                self.state.track_map(watch);
                if self.pairing.is_none() && !self.power.blocked {
                    self.state.update_maps(false, &|r| self.replies.send(r));
                }
            }
            Message::Wake => {}
            Message::Reactive(ticket) => {
                if plan.watching
                    && !self.power.blocked
                    && !plan.lighting_revoked.load(Ordering::Acquire)
                {
                    self.state.games.reactive = Some(crate::chroma::reactive::Player::new(*ticket));
                    self.timers.sdk_poll = Instant::now();
                }
            }
            Message::CancelLighting(request) => self.cancel_lighting(*request),
            Message::ReleaseLighting(action, deadline, completion) => {
                let result = self.state.apply_lighting_release(
                    &action,
                    deadline,
                    self.pairing.is_some() || self.power.blocked,
                    &self.release_policy,
                );
                *self
                    .pending_release
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = None;
                let _ = completion.send(result.map_err(|e| format!("{e:#}")));
                self.replies.wake.now();
            }
            Message::DeviceLighting(generation) => self.state.finish_device_lighting(generation),
            #[cfg(windows)]
            Message::AfterHybrid(d) => {
                return d.resume(
                    Instant::now(),
                    self.power.desktop,
                    &mut self.inbox.deferred,
                    &|id, reply| self.replies.finish(id, reply),
                );
            }
            Message::EnableLighting(next) => self.state.replace_lighting_permission(next),
            Message::Request(request) => return Some(*request),
        }
        None
    }

    fn cancel_lighting(&self, request: Request) {
        self.replies.reject(
            request.id,
            aborted(request.job, "Lighting operation cancelled".into()),
        );
    }

    // A stale request must not release the current device's held buttons,
    // DPI clutch or lighting. A release can start after submission.
    pub(super) fn check_request(&mut self, mut req: Request) -> Option<Request> {
        if self
            .pending_release
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_some_and(|action| action.cancel_request(&req, &self.state))
        {
            self.cancel_lighting(req);
            return None;
        }
        if let Job::RestoreSettings(r) = &mut req.job
            && let Some(unit) = self.state.arrival(r.unit.pid)
            && self
                .pending_release
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
                .is_some_and(|action| action.affects_endpoint(r.unit.pid, unit))
        {
            r.skip_lighting();
        }
        let power = if req.job.headset_unit().is_some() {
            (self.power.blocked, self.power.desktop.1)
        } else {
            self.power.desktop
        };
        let req = self
            .state
            .preflight(req, power, &|id, reply| self.replies.reject(id, reply))?;
        if let Some(reply) = receiver::reject_stale(&mut self.reviewed, &req, &self.input_modes) {
            self.replies.finish(req.id, reply);
            return None;
        }
        Some(req)
    }

    pub(super) fn dispatch(&mut self, request: Request, blocked: &Arc<AtomicBool>) {
        let state = &mut self.state;
        let send = |r| self.replies.send(r);
        let blade_power = || self.power.latest();
        match request {
            Request {
                id,
                job:
                    Job::PadShortcut {
                        action,
                        generation,
                        at,
                    },
                arrival,
            } if self.pairing.is_none() => {
                let result = on_unit(arrival, || {
                    state.pad_shortcut(action, generation, at, blade_power)
                });
                self.replies.finish(
                    id,
                    Reply::PadShortcut(generation, result.map_err(|e| format!("{e:#}"))),
                );
            }
            Request {
                id,
                job: Job::Indicators(command),
                arrival,
            } if self.pairing.is_none() || command == indicators::Command::Stop => {
                let reply = on_unit(arrival, || state.indicators(command, &blade_power));
                self.replies.finish(id, reply);
            }
            Request {
                job: Job::AudioGames(game),
                ..
            } => {
                state.extra.audio_games(game, &send);
            }
            Request {
                job: Job::GamingGames(game),
                ..
            } => {
                state.extra.gaming_games(
                    game,
                    &hybrid_automatic_scope(&state.arrivals, &state.radios, &self.input_modes),
                    &send,
                );
                state.refresh_gaming(self.power.blocked, &self.watched_gaming, &send);
                self.replies.publish_hybrid(&state.extra);
            }
            Request {
                job: Job::Turns(rules),
                ..
            } => {
                state.replace_turns(rules, &send);
                self.timers.focus_check = Instant::now();
            }
            Request {
                job: Job::InputMode(cmd),
                ..
            } => {
                if let Some(error) = self.input_modes.process(cmd, self.pairing.is_some()) {
                    send(Reply::Error(error));
                }
                if !state.extra.hybrid_pending().is_empty() {
                    state.extra.retry_hybrid_automatic(
                        &hybrid_automatic_scope(&state.arrivals, &state.radios, &self.input_modes),
                        &send,
                    );
                    if !self.power.blocked {
                        sample_gaming(state, &self.watched_gaming);
                    }
                }
                self.replies.publish_hybrid(&state.extra);
            }
            Request {
                id,
                job: Job::StopPairing,
                ..
            } => {
                if let Some(active) = self.pairing.take() {
                    self.replies.finish(
                        active.id,
                        Reply::Paired(Err(
                            "Stopped waiting. Check the receiver before trying again.".into(),
                        )),
                    );
                }
                self.replies.finish(id, Reply::Acknowledged);
            }
            Request {
                id,
                job: Job::StopBrowser,
                ..
            } => {
                self.replies
                    .finish(id, state.stop_browser().unwrap_or(Reply::Acknowledged));
            }
            Request {
                id,
                job: Job::ConfirmPair(request, receiver, pid),
                ..
            } => {
                if let Some(active) = self.pairing.as_mut()
                    && active.id == request
                    && let Err(e) = active.session.confirm(receiver, pid)
                {
                    self.replies.deliver(
                        Some(request),
                        Reply::Paired(Err(format!("{e:#}"))),
                        e.downcast_ref().copied(),
                        None,
                    );
                    self.pairing = None;
                }
                self.replies.finish(id, Reply::Acknowledged);
            }
            Request { id, job, .. } if self.pairing.is_some() => {
                // A scan will be requested by the UI once the pairing completes.
                // Reject, never buffer, writes targeting the previous occupant.
                self.replies.reject(id, reject_for_pairing(job));
            }
            Request {
                id,
                job: job @ (Job::LiveButtons(_) | Job::ActivateButtons(_)),
                arrival,
            } => {
                let (reply, status) = state.apply_buttons(job, arrival, &mut self.side_keys);
                self.replies.deliver(Some(id), reply, status, None);
            }
            Request {
                id,
                job: Job::Sensitivity(request),
                arrival,
            } => {
                // Windows and macOS drain a fresh snapshot during the gesture.
                // Other platforms keep the original desktop generation here.
                #[cfg(any(windows, target_os = "macos"))]
                let power = blade_power;
                #[cfg(not(any(windows, target_os = "macos")))]
                let power = || self.power.desktop;
                let (reply, status) =
                    state.apply_sensitivity(request, arrival, &mut self.clutch, power);
                self.replies.deliver(Some(id), reply, status, None);
            }
            Request {
                id,
                job: Job::DockLight(unit, edit),
                ..
            } => {
                let mut status = None;
                let result = state
                    .dock_light(unit, edit, blocked, || Link::connect(DOCK))
                    .map_err(|e| device_error(e, &mut status));
                self.replies.deliver(
                    Some(id),
                    Reply::DockLight(unit, edit.is_some(), result),
                    status,
                    None,
                );
            }
            Request {
                id,
                job: Job::InspectDock(receiver),
                arrival: Some(arrival),
            } => {
                let mut status = None;
                let result = receiver::inspect(&mut self.reviewed, arrival, receiver)
                    .map_err(|e| device_error(e, &mut status));
                self.replies
                    .deliver(Some(id), Reply::Dock(result), status, None);
            }
            Request {
                id,
                job: Job::Unpair(receiver, pid),
                arrival: Some(arrival),
            } => {
                let mut status = None;
                let result = receiver::take_review(&mut self.reviewed, arrival)
                    .and_then(|review| {
                        review.remove_after(receiver, pid, |slots| {
                            state.release_receiver(
                                arrival,
                                slots,
                                Some(pid),
                                &self.input_modes,
                                blocked,
                                &send,
                            )
                        })
                    })
                    .map_err(|e| device_error(e, &mut status));
                self.replies
                    .deliver(Some(id), Reply::Unpaired(result), status, None);
            }
            Request {
                id,
                job: Job::Pair(receiver, kind),
                arrival: Some(arrival),
            } => {
                match receiver::take_review(&mut self.reviewed, arrival).and_then(|review| {
                    on_unit(Some(arrival), || {
                        crate::pairing::Pairing::start_for(review, receiver, kind)
                    })
                }) {
                    Ok(session) => {
                        self.pairing = Some(Pairing {
                            id,
                            session,
                            arrival,
                            poll: Instant::now() + PAIR_POLL,
                        });
                    }
                    Err(e) => self.replies.deliver(
                        Some(id),
                        Reply::Paired(Err(format!("{e:#}"))),
                        e.downcast_ref().copied(),
                        None,
                    ),
                }
            }
            request => self.editor_request(request, blocked),
        }
    }

    fn editor_request(&mut self, request: Request, blocked: &Arc<AtomicBool>) {
        let Request { id, job, arrival } = request;
        let state = &mut self.state;
        let send = |r| self.replies.send(r);
        if job.hybrid_write_pid().is_some_and(|pid| {
            protected_hybrid(&state.arrivals, &state.radios, &self.input_modes)(pid).is_some()
        }) {
            self.replies.reject(
                id,
                aborted(
                    job,
                    "Advanced Shortcut Control restoration unconfirmed. Reconnect the device."
                        .into(),
                ),
            );
            return;
        }
        if let Err(e) = job
            .check_startup(
                |pid| self.input_modes.active(pid),
                |unit| self.input_modes.hybrid_protected(unit),
                self.events.get(),
            )
            .and_then(|()| state.check_keymap(&job))
            .and_then(|()| scenes::with_management(blocked, || state.before_lighting_change(&job)))
            .and_then(|()| state.extra.prepare(&job, &send))
        {
            self.replies.reject(id, aborted(job, format!("{e:#}")));
            return;
        }
        let changes_lighting = matches!(
            job,
            Job::Apply(Area::Lights | Area::All, ..) | Job::Edit(_, _, Area::Lights, ..)
        );
        let explicit_write = matches!(
            job,
            Job::Assign(..)
                | Job::RestoreKeys(..)
                | Job::Activate(..)
                | Job::Edit(..)
                | Job::Apply(..)
                | Job::StoreOnboard(_)
                | Job::Upload(..)
                | Job::Delete(..)
        );
        let inspecting = matches!(job, Job::Inspect(_));
        let gaming_changed = matches!(&job, Job::Change(c)
            if matches!(c.control, crate::catalog::Control::GameMode { .. } | crate::catalog::Control::BladeGame));
        let current = self.power.shortcut_guard(&job);
        let (result, status, write) =
            on_unit(arrival, || state.dispatch_with_power(job, &send, current));
        let finish = |id, reply| self.replies.deliver(Some(id), reply, status, write);
        if matches!(&result, Ok(Reply::Switched(Err(_)))) && state.link.is_some() {
            // Physical selection may have succeeded while
            // the complete snapshot failed. Read the active
            // slot sooner; never resend the profile write.
            state.failed_mouse_read = None;
            self.timers.tick = Instant::now();
        }
        self.replies.publish_hybrid(&state.extra);
        if gaming_changed {
            state.refresh_gaming(self.power.blocked, &self.watched_gaming, &send);
        }
        match result {
            Ok(reply) => {
                state.editor_updates(&reply, inspecting, &send);
                finish(id, reply);
            }
            Err(e) => {
                if changes_lighting {
                    send(Reply::LightingStopped(
                        state.lighting.options(),
                        format!("{e:#}"),
                    ));
                }
                let message = format!("{e:#}");
                finish(
                    id,
                    if explicit_write {
                        Reply::WriteFailed(message)
                    } else {
                        Reply::Error(message)
                    },
                );
            }
        }
    }
}
