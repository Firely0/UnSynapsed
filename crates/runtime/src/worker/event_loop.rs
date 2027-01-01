//! The owning thread serializes requests, releases and timer work. Keep
//! cancellation before input changes, and queue each reply before waking the UI.
use super::*;
use crate::catalog::units::Unit;
use power::Power;
use timers::Timers;

mod power;
mod requests;
mod timers;

struct Replies {
    tx: Sender<Delivery>,
    wake: Wake,
    automatic_pending: HybridAutomatic,
}

impl Replies {
    fn deliver(
        &self,
        completed: Option<RequestId>,
        reply: Reply,
        status: Option<DeviceStatus>,
        write: Option<WriteEvidence>,
    ) {
        let _ = self.tx.send(Delivery {
            completed,
            reply,
            status,
            write,
        });
        self.wake.now();
    }

    fn send(&self, reply: Reply) {
        self.deliver(None, reply, None, None);
    }

    fn finish(&self, id: RequestId, reply: Reply) {
        self.deliver(Some(id), reply, None, None);
    }

    fn reject(&self, id: RequestId, reply: Reply) {
        self.deliver(Some(id), reply, None, Some(WriteEvidence::NotSent));
    }

    fn publish_hybrid(&self, state: &catalog_state::Devices) {
        let next = state.hybrid_pending();
        let mut pending = self
            .automatic_pending
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if *pending != next {
            *pending = next;
            drop(pending);
            self.wake.now();
        }
    }
}

struct Pairing {
    id: RequestId,
    session: crate::pairing::Pairing,
    arrival: Unit,
    poll: Instant,
}

struct EventLoop<'a> {
    inbox: schedule::Inbox<'a>,
    side_keys: Option<side_buttons::Active>,
    clutch: Option<sensitivity::Clutch>,
    updates: updates::Updates,
    reviewed: Option<receiver::Reviewed>,
    pairing: Option<Pairing>,
    input_modes: input_mode::Modes,
    power: Power,
    state: Session,
    timers: Timers,
    replies: Replies,
    monitor_dpi: Arc<AtomicBool>,
    watched_gaming: GamingWatch,
    events: Arc<std::sync::OnceLock<crate::chroma::Feed>>,
    release_policy: scenes::DeviceLighting,
    pending_release: Arc<std::sync::Mutex<Option<LightingRelease>>>,
}

impl Worker {
    /// `wake` runs on the worker thread after each delivery.
    pub fn start(wake: Wake) -> Self {
        let (mut worker, requests, tx) = Self::channels();
        #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
        let power_tx = worker.tx.clone();
        let monitor_dpi = worker.monitor_dpi.clone();
        let watched_gaming = worker.gaming_watch.clone();
        let automatic_pending = worker.hybrid_automatic.clone();
        let lighting_revoked = worker.lighting_disabled.clone();
        let release_policy = worker.device_lighting.clone();
        let pending_release = worker.release_pending.clone();
        let events = worker.chroma.clone();
        let handle = thread::spawn(crate::catalog::units::scoped(move || {
            let _device_policy = scenes::install_device_lighting(release_policy.clone());
            let replies = Replies {
                tx,
                wake,
                automatic_pending,
            };
            let state = Session {
                lighting_revoked,
                ..Default::default()
            };
            #[cfg(target_os = "linux")]
            let mut state = state;
            #[cfg(target_os = "linux")]
            state.adaptive.wake_on_power(Wake::new(move || {
                let _ = power_tx.send(Message::Wake);
            }));
            #[cfg(any(windows, target_os = "macos"))]
            let power = Power::listen(power_tx, &replies);
            #[cfg(not(any(windows, target_os = "macos")))]
            let power = Power::default();
            let input_modes = input_mode::Modes::default();
            #[cfg(target_os = "windows")]
            if !unsynapsed_engine::TEST_SUPPORT
                && crate::catalog::units::selected().is_none()
                && let Err(e) = crate::wheel::lines::recover()
            {
                replies.send(Reply::BrowserStopped(
                    0,
                    format!(
                        "Cannot recover the previous Windows scroll setting. Check Mouse settings. {e:#}"
                    ),
                ));
            }
            let mut event_loop = EventLoop {
                inbox: schedule::Inbox::new(&requests),
                side_keys: None,
                clutch: None,
                updates: updates::Updates::default(),
                reviewed: None,
                pairing: None,
                input_modes,
                power,
                state,
                timers: Timers::new(),
                replies,
                monitor_dpi,
                watched_gaming,
                events,
                release_policy,
                pending_release,
            };
            event_loop.run();
        }));
        worker.handle = Some(handle);
        worker
    }
}

impl EventLoop<'_> {
    fn run(&mut self) {
        loop {
            let plan = self.prepare_wait();
            let received = self.inbox.receive(
                plan.wake_at,
                #[cfg(windows)]
                self.power.desktop,
                #[cfg(windows)]
                || {
                    plan.wake_at == plan.colors
                        && self.pairing.is_none()
                        && self.state.panels.fast_matrix()
                },
            );
            // Power and permission changes apply to both a timer wake and
            // a queued request, including a shutdown or a deferred handover.
            self.after_wait(&received, &plan.lighting_revoked);
            let received = match received {
                Ok(message) => {
                    let Some(request) = self.handle_message(message, &plan) else {
                        continue;
                    };
                    let Some(request) = self.check_request(request) else {
                        continue;
                    };
                    Ok(request)
                }
                Err(e) => Err(e),
            };

            // Release held keys on focus loss before any slow game lighting
            // reads. Earlier rejections must leave the live input untouched.
            mouse_input::release_buttons(&mut self.side_keys, &received, &|r| self.replies.send(r));
            if matches!(received, Err(RecvTimeoutError::Timeout)) {
                self.poll_game(&plan);
                // An input or meter wake need not run device work. A game
                // update can itself have crossed the batch deadline.
                if Instant::now() < plan.batch_at {
                    continue;
                }
            }
            if let Some(held) = self.clutch.take_if(|held| match &received {
                Err(RecvTimeoutError::Disconnected) => true,
                Ok(req) => req.job.ends_clutch(held.model()),
                Err(RecvTimeoutError::Timeout) => false,
            }) {
                self.replies.send(mouse_input::release_clutch(held));
            }
            self.state
                .interrupt_for(&received, self.power.blocked, &|r| self.replies.send(r));

            match received {
                Ok(request) => {
                    if self.state.changes_game_base(&request.job)
                        && let Some(Err(e)) =
                            self.state.managed_lighting(|s| s.yield_game_pid(DOCK))
                    {
                        self.reviewed = None;
                        self.replies
                            .finish(request.id, aborted(request.job, format!("{e:#}")));
                        continue;
                    }
                    self.state.live.invalidate();
                    if let Some(pid) = request.job.profile_pid() {
                        let mut watch = self
                            .watched_gaming
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        for ((id, _, _), (_, sample)) in watch.iter_mut() {
                            if *id == pid {
                                *sample = None;
                            }
                        }
                    }
                    if matches!(request.job, Job::Quit) {
                        break;
                    }
                    self.dispatch(request, &plan.lighting_revoked);
                }
                Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => self.run_batch(&plan),
            }
        }

        #[cfg(target_os = "linux")]
        let was_pairing = self.pairing.is_some();
        if let Some(active) = self.pairing.take() {
            self.replies.finish(
                active.id,
                Reply::Paired(Err("Pairing interrupted by shutdown".into())),
            );
        }
        self.state.shutdown(
            #[cfg(target_os = "linux")]
            was_pairing,
            &self.input_modes,
            &|r| self.replies.send(r),
        );
    }
}
