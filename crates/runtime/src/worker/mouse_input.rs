//! Temporary mouse input stays on the worker thread. Restore an existing
//! map before entering another arrival's scope and keep the release step
//! and device status available to the original request.
use super::*;
use crate::catalog::units::Unit;

pub(super) fn release_clutch(held: sensitivity::Clutch) -> Reply {
    Reply::Sensitivity(
        held.release()
            .map_err(|e| format!("Sensitivity clutch stopped. {e:#}")),
    )
}

pub(super) fn release_buttons(
    side_keys: &mut Option<side_buttons::Active>,
    received: &Result<Request, RecvTimeoutError>,
    send: &impl Fn(Reply),
) {
    if let Some(keys) = side_keys.as_ref() {
        let stopped = match received {
            Err(RecvTimeoutError::Disconnected) => true,
            Ok(req) => req.job.ends_side_buttons(keys.pid()),
            _ => false,
        };
        if (stopped || !keys.current())
            && let Some(keys) = side_keys.take()
        {
            let result = if stopped {
                keys.restore()
            } else {
                keys.release_focus()
            };
            if let Err(e) = result {
                send(Reply::LiveButtons(Err(format!("{e:#}").into())));
            }
        }
    }
}

impl Session {
    pub(super) fn apply_buttons(
        &mut self,
        job: Job,
        arrival: Option<Unit>,
        side_keys: &mut Option<side_buttons::Active>,
    ) -> (Reply, Option<DeviceStatus>) {
        let pid = job.profile_pid().expect("mouse input request");
        let mut status = None;
        let result = (|| -> Result<_> {
            if let Some(previous) = side_keys.take() {
                previous.restore().context(side_buttons::Step::Restore)?;
            }
            anyhow::ensure!(
                self.usb.contains(&pid) || self.radios.contains_key(&pid),
                "Reconnect the mouse and select the profile again"
            );
            on_unit(arrival, || {
                let plan = match job {
                    Job::LiveButtons(request) => {
                        let plan = request.plan.clone();
                        *side_keys = request.apply(&self.radios, &mut self.extra.local)?;
                        plan
                    }
                    Job::ActivateButtons(request) => {
                        let plan = request.plan().clone();
                        if let Some(review) = request.apply(&self.radios, &mut self.extra.local)? {
                            return Ok(Reply::LiveButtonUpload(Box::new(review)));
                        }
                        plan
                    }
                    _ => unreachable!(),
                };
                Ok(Reply::LiveButtons(Ok(plan)))
            })
        })()
        .unwrap_or_else(|e| {
            let step = e.downcast_ref::<side_buttons::Step>().copied();
            let reason = device_error(e, &mut status);
            Reply::LiveButtons(Err(LiveButtonFailure {
                message: format!("Live mouse profile failed. {reason}"),
                step,
            }))
        });
        (result, status)
    }

    pub(super) fn apply_sensitivity(
        &self,
        request: sensitivity::Request,
        arrival: Option<Unit>,
        clutch: &mut Option<sensitivity::Clutch>,
        power: impl Fn() -> (bool, u64),
    ) -> (Reply, Option<DeviceStatus>) {
        let pid = request.sensor.pid;
        let mut status = None;
        let connected = if request.sensor.model == WIRED {
            self.link.as_ref().is_some_and(|l| l.pid == pid)
        } else {
            self.usb.contains(&pid) || self.radios.contains_key(&pid)
        };
        let result = if connected {
            on_unit(arrival, || request.apply(&self.radios, power))
                .map(|(change, held)| {
                    *clutch = held;
                    change
                })
                .map_err(|e| device_error(e, &mut status))
        } else {
            Err("The target mouse disconnected.".into())
        };
        (Reply::Sensitivity(result), status)
    }

    pub(super) fn poll_mouse(&mut self, enabled: &AtomicBool, send: &impl Fn(Reply)) {
        if let Some(monitor) = self.browser.take() {
            let pid = monitor.pid();
            match monitor.tick() {
                Ok(active) => self.browser = Some(active),
                Err(e) => send(Reply::BrowserStopped(
                    pid,
                    format!("Browser detection stopped. Check the wheel mode. {e:#}"),
                )),
            }
        }
        if let Some(reply) = self.tick() {
            send(reply)
        }
        if enabled.load(Ordering::Relaxed) {
            if let Some(l) = &mut self.link
                && self.power.0.is_some()
                && let Some(sample) = sensitivity::sample(l, self.observed_slot)
            {
                send(Reply::ObservedDpi(sample));
            }
            self.extra.sample_dpi(send);
        }
    }
}
