//! Manual room screen sharing. One explicit Start, one checked group, one
//! desktop source. No controller joins after that Start or resumes on wake.
use super::*;
pub use crate::catalog::scenes::ambient::room::{MAX_FPS, MAX_LIGHTS, Request};
use crate::catalog::scenes::{ambient::room::Sampler, with_management};
use crate::studio::Rgb;
use std::sync::{Mutex, atomic::AtomicUsize};

const CHANGED: &str = "The lighting target changed.";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Status {
    pub request: Request,
    pub stopping: bool,
    pub streaming: bool,
}

pub(super) struct Group {
    request: Request,
    pending: AtomicUsize,
    cancelled: Arc<AtomicBool>,
    started: AtomicBool,
    sampler: Mutex<Option<Sampler>>,
}

impl Group {
    pub(super) fn stop(&self) {
        self.cancelled.store(true, Ordering::Release);
        if let Ok(mut slot) = self.sampler.try_lock() {
            slot.take();
        }
    }
    fn stopped(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
}

/// A queued target owns one member of the reviewed group. A late failure,
/// stale identity, dropped job or disconnect closes sharing on every light.
pub struct Target {
    group: Arc<Group>,
    index: usize,
    light: Light,
    options: Options,
    length: Option<u8>,
    canvas: Canvas,
    ready: bool,
}

impl Drop for Target {
    fn drop(&mut self) {
        self.group.stop();
    }
}

impl Control {
    /// A private request generation binds an editor selection to the same
    /// override and state. No MAC, IP or login data are encoded in the number.
    pub fn stream_ticket(&self) -> Option<u64> {
        let controls = self.controls.as_ref()?;
        (!self.waiting
            && !self.stopping()
            && self.screen.is_none()
            && !self.link.enabled()
            && self.light.saved()
            && eligible(self.light, controls))
        .then_some(self.generation)
    }

    pub fn screen(&self) -> Option<Status> {
        let group = self.screen.as_ref()?;
        Some(Status {
            request: group.request,
            stopping: group.stopped(),
            streaming: group.started.load(Ordering::Acquire),
        })
    }
}

fn eligible(l: Light, c: &Controls) -> bool {
    room_lights::supports_stream(l.pid)
        && c.power == Some(true)
        && c.color_ready(l.pid)
        && c.chroma.is_some_and(|v| v > 0)
        && (l.pid != room_lights::STRIP || matches!(c.strip, Some(1..=strip::LIMIT)))
}

/// Preflight all routes before queueing any. None may start sampling until
/// all workers have checked ownership, mode and strip length again.
pub fn start(request: Request, targets: Vec<(&mut Control, u64)>) -> Result<()> {
    ensure!((1..=MAX_LIGHTS).contains(&targets.len()), CHANGED);
    let mut boards = Vec::new();
    for (i, (control, generation)) in targets.iter().enumerate() {
        ensure!(control.stream_ticket() == Some(*generation), CHANGED);
        let light = control.light;
        ensure!(
            targets[..i]
                .iter()
                .all(|(other, _)| other.light.mac != light.mac && other.light.ip != light.ip),
            CHANGED
        );
        let length = control.controls.as_ref().and_then(|c| c.strip);
        boards.push((
            Canvas::for_light(light.pid, length, control.options.bends)?,
            length,
        ));
    }
    let layouts = boards.iter().map(|(c, _)| &c.geometry).collect::<Vec<_>>();
    let group = Arc::new(Group {
        request,
        pending: AtomicUsize::new(targets.len()),
        cancelled: Arc::default(),
        started: AtomicBool::new(false),
        sampler: Mutex::new(Some(Sampler::plan(request, &layouts)?)),
    });
    for (index, ((control, _), (canvas, length))) in targets.into_iter().zip(boards).enumerate() {
        let target = Target {
            group: group.clone(),
            index,
            light: control.light,
            options: control.options,
            length,
            canvas,
            ready: false,
        };
        ensure!(
            !group.stopped() && control.send(Action::Screen(Box::new(target))),
            CHANGED
        );
        control.screen = Some(group.clone());
    }
    Ok(())
}

impl Target {
    pub(super) fn matches(&self, out: &Output) -> bool {
        self.light == out.light
            && self.options == out.options
            && out.channel.owner.is_some()
            && !out.link.enabled()
    }
    pub(super) fn length(&self) -> Option<u8> {
        self.length
    }
    pub(super) fn confirm(&mut self, c: &Controls) -> Result<()> {
        ensure!(eligible(self.light, c) && c.strip == self.length, CHANGED);
        if !self.ready {
            self.ready = true;
            self.group.pending.fetch_sub(1, Ordering::AcqRel);
        }
        Ok(())
    }

    pub(super) fn finished(&self, mode: device::Status) -> bool {
        self.group.stopped() || !mode.power || mode.kind == 0 || mode.owner.is_none()
    }

    pub(super) fn render(&self, out: &Output) -> Result<()> {
        ensure!(self.matches(out), CHANGED);
        self.render_with(
            &out.lease,
            |sampler, i| sampler.sample(i),
            |b| out.transmit(b),
        )
    }

    fn render_with(
        &self,
        lease: &Lease,
        sample: impl FnOnce(&mut Sampler, usize) -> Result<Option<Vec<Rgb>>>,
        mut transmit: impl FnMut(&[u8]) -> Result<()>,
    ) -> Result<()> {
        let group = &self.group;
        if !self.ready || group.pending.load(Ordering::Acquire) != 0 || group.stopped() {
            return Ok(());
        }
        let active = || !group.stopped() && lease.active();
        let samples = {
            let mut slot = group.sampler.lock().map_err(|_| anyhow::anyhow!(CHANGED))?;
            if !active() {
                group.cancelled.store(true, Ordering::Release);
                slot.take();
                return Ok(());
            }
            let sampler = slot.as_mut().context(CHANGED)?;
            let result = with_management(&group.cancelled, || sample(sampler, self.index));
            if !active() {
                group.cancelled.store(true, Ordering::Release);
                slot.take();
                return Ok(());
            }
            if result.is_err() {
                group.cancelled.store(true, Ordering::Release);
                slot.take();
            }
            result?
        };
        if let Some(colors) = samples {
            self.canvas.screen(&colors, |bytes| {
                if active() {
                    transmit(bytes)?;
                    group.started.store(true, Ordering::Release);
                }
                Ok(())
            })?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
