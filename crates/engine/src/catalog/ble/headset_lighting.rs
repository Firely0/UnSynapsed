//! Manual streaming on the two-position AudioAWKittyBLE headsets.
//! Use the existing editor subscription only. No discovery, automatic
//! activation, stored color writes or fallback to a USB address.
use super::{Channel, Connection, Family, Session, current, deadline, kitty, kitty_id, service};
use crate::{
    catalog::{Control, SpecialSession, Value, scenes, units::Unit},
    studio::{Kind, Output, Timeline, layout},
};
use anyhow::{Context, Result, ensure};
use std::{
    rc::Rc,
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};

pub(super) const SET_MODE: u8 = 0xc0;
const STREAM: u8 = 5;
const SPECTRUM: u8 = 1;
const GET_MODE: u8 = 0x40;
const SET_COLORS: u8 = 0xc4;
const READ: &str = "Read Bluetooth controls again";
const CHANGED: &str = "Bluetooth device or value changed";
const CHECK: &str = "Check headset lighting again.";
const ONLY: &str = "Select Spectrum Cycling on the headset and close other lighting apps first.";
const LOST: &str = "Headset lighting could not be verified. Check the headset before trying again.";
pub(in crate::catalog) const INTERVAL: Duration = Duration::from_millis(500);
const CHECK_FOR: Duration = Duration::from_secs(30);
const MAX_GAP: Duration = Duration::from_secs(5);
const SAMPLE_FOR: Duration = Duration::from_secs(2);
const SAMPLE_COLORS: [u8; 6] = [48, 0, 0, 0, 0, 48];

// Instant can stop ticking during sleep. Do not use wall time to extend
// an approval or resume after a clock jump, even without a power event.
#[derive(Clone, Copy)]
struct Stamp {
    when: Instant,
    wall: SystemTime,
}
impl Stamp {
    fn now() -> Self {
        Self {
            when: Instant::now(),
            wall: SystemTime::now(),
        }
    }
    fn recent(self, limit: Duration) -> bool {
        let elapsed = self.when.elapsed();
        elapsed < limit
            && self
                .wall
                .elapsed()
                .is_ok_and(|wall| wall < limit && elapsed.abs_diff(wall) < Duration::from_secs(1))
    }
}

pub fn supported(pid: u16) -> bool {
    matches!(pid, 0x0309 | 0x0530 | 0x0534 | 0x0562 | 0x057e | 0x057f)
        && Family::of(pid) == Some(Family::Kitty)
}

fn edition_ok(pid: u16, edition: u8) -> bool {
    supported(pid)
        && (edition == 0
            || matches!(
                (pid, edition),
                (0x0530 | 0x0534, 128) | (0x0562, 128..=134 | 137 | 138)
            ))
}

// Keep the editor's drawing offline. Only this path translates the two
// explicit positions to the six bytes in the streaming color command.
pub fn compatible(pid: u16, scene: &Timeline) -> bool {
    if !supported(pid) {
        return false;
    }
    // The picker checks every saved timeline while it is open. Mirror
    // Timeline::selected without cloning layers for unrelated devices.
    let target = Output::Product(pid);
    let mut found = false;
    for layer in &scene.layers {
        if layer.target.is_some_and(|out| out != target) || !layer.enabled() {
            continue;
        }
        if layer.target.is_none()
            || layer.instance.is_some()
            || !layer.mask.is_empty()
            || layer.uses_keys()
            || layer.has_screen_data()
            || layer.quick.is_some()
            || matches!(layer.kind, Kind::Audio | Kind::Battery)
            || !layer.pixels.as_ref().is_some_and(|p| {
                p.layout == 0 && !p.cells.is_empty() && p.cells.iter().all(|&id| id < 2)
            })
        {
            return false;
        }
        found = true;
    }
    found
}

fn colors(pid: u16, scene: &Timeline, elapsed: Duration) -> Result<[u8; 6]> {
    let map = layout::design::find(pid, 0).context("Missing lighting layout")?;
    ensure!(
        map.preview_only() && map.visible().count() == 2,
        "Check the lighting layout and live frame support"
    );
    let ms = (elapsed.as_millis() % u128::from(scene.length.max(1))) as u32;
    let mut result = [0; 6];
    for (index, color) in result.chunks_exact_mut(3).enumerate() {
        let cell = map
            .visible()
            .find(|c| usize::from(c.id) == index)
            .context("Missing lighting layout")?;
        let rgb = scene.pixel(ms, cell.region, map, cell, 0.)?;
        color.copy_from_slice(
            &rgb.map(|c| ((u16::from(c) * u16::from(scene.level) + 50) / 100) as u8),
        );
    }
    Ok(result)
}

// The per-OS transport guards the original subscription against reuse of a
// path after a disconnect. The paired Unit alone cannot establish this.
trait Owner {
    fn io(&self) -> &dyn Channel;
    fn verify(&self) -> Result<()>;
}
struct Pinned {
    connection: Rc<Connection>,
    _access: service::Reservation,
}
impl Owner for Pinned {
    fn io(&self) -> &dyn Channel {
        self.connection.as_ref()
    }
    fn verify(&self) -> Result<()> {
        current(&self.connection)?;
        ensure!(
            self.connection.subscribed()?,
            "Bluetooth notifications unavailable"
        );
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Baseline {
    edition: u8,
    brightness: Value,
}
struct Headset {
    unit: Unit,
    owner: Box<dyn Owner>,
}

fn window(max: Duration) -> deadline::Window {
    let end = Instant::now() + max;
    deadline::until(scenes::recovery_deadline().map_or(end, |old| old.min(end)))
}
impl Headset {
    fn from_editor(unit: Unit, editor: &Session) -> Result<Self> {
        ensure!(
            unit.bluetooth && supported(unit.pid) && editor.pid == unit.pid,
            READ
        );
        Ok(Self {
            unit,
            owner: Box::new(Pinned {
                connection: editor.connection.clone(),
                _access: editor.service.enter()?,
            }),
        })
    }
    fn guard(&self) -> Result<()> {
        ensure!(
            self.unit.bluetooth
                && supported(self.unit.pid)
                && scenes::lighting_arrival(self.unit.pid) == Some(self.unit)
                && self.owner.io().stream().unit.get() == Some(self.unit),
            CHANGED
        );
        scenes::require_device_management(self.unit.pid)?;
        self.owner.io().stream().check_route()?;
        self.owner.io().stream().ready()?;
        deadline::check()?;
        self.owner.verify()?;
        deadline::check()?;
        scenes::require_device_management(self.unit.pid)
    }
    fn read(&self, mode: u8) -> Result<Baseline> {
        self.guard()?;
        let io = self.owner.io();
        let pid = self.unit.pid;
        ensure!(kitty_id(io)? == pid, CHANGED);
        let edition = kitty(io, 4, None, 1)?[0];
        ensure!(edition_ok(pid, edition), CHANGED);
        let raw = kitty(io, 65, None, 1)?[0];
        ensure!(raw != 0, "All lighting zones are off");
        let brightness = if pid == 0x562 && matches!(edition, 134 | 137) {
            ensure!(raw <= 153, "Headset brightness outside the edition range");
            Value::LimitedBrightness(raw)
        } else {
            Value::Brightness(raw)
        };
        // Reject all trailing parameters, even with a recognized mode.
        let actual = kitty(io, GET_MODE, None, 1)?[0];
        ensure!(
            actual == mode,
            if mode == SPECTRUM { ONLY } else { CHANGED }
        );
        self.guard()?;
        Ok(Baseline {
            edition,
            brightness,
        })
    }
    fn transition(
        &self,
        before: u8,
        after: u8,
        baseline: Baseline,
        approved: Option<Stamp>,
    ) -> Result<()> {
        ensure!(self.read(before)? == baseline, CHANGED);
        ensure!(approved.is_none_or(|t| t.recent(CHECK_FOR)), CHECK);
        ensure!(
            kitty(self.owner.io(), SET_MODE, Some(after), 1)? == [0],
            LOST
        );
        ensure!(self.read(after)? == baseline, CHANGED);
        Ok(())
    }
    fn send(&self, rgb: [u8; 6]) -> Result<()> {
        let mut packet = [SET_COLORS, 0, 6, 0, 0, 0, 0, 0, 0];
        packet[3..].copy_from_slice(&rgb);
        // Streaming is explicitly a no-response command. A successful
        // send cannot vouch for the displayed colors. Verify the mode
        // after every packet and refuse stale or unexpected notifications.
        self.owner.io().send(&packet)
    }
}

// A short-lived, one-use editor receipt. Reading another device, reviewing
// again, losing the subscription or changing settings invalidates it.
pub struct Review {
    unit: Unit,
    grant: Arc<()>,
    lease: Option<Weak<AtomicBool>>,
    baseline: Baseline,
    approved: Stamp,
    generation: u64,
}
impl Review {
    pub fn unit(&self) -> Unit {
        self.unit
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn valid(&self) -> bool {
        self.approved.recent(CHECK_FOR)
            && Arc::weak_count(&self.grant) != 0
            && self.lease.as_ref().is_none_or(|lease| {
                lease
                    .upgrade()
                    .is_some_and(|flag| !flag.load(Ordering::Acquire))
            })
    }
    fn claim(self, pending: &mut Option<Weak<()>>) -> Result<Baseline> {
        ensure!(
            self.valid()
                && self.lease.as_ref().is_none_or(|lease| {
                    scenes::frame_lease().is_some_and(|flag| lease.ptr_eq(&Arc::downgrade(&flag)))
                })
                && pending
                    .as_ref()
                    .is_some_and(|id| id.ptr_eq(&Arc::downgrade(&self.grant))),
            CHECK
        );
        pending.take();
        Ok(self.baseline)
    }
}
fn editor(session: &mut crate::catalog::Session, unit: Unit) -> Result<&mut Session> {
    match session.1.as_mut() {
        Some(SpecialSession::Bluetooth(bt))
            if unit.bluetooth && supported(unit.pid) && bt.pid == unit.pid =>
        {
            Ok(bt)
        }
        _ => anyhow::bail!(READ),
    }
}
pub fn review(
    session: &mut crate::catalog::Session,
    unit: Unit,
    generation: u64,
) -> Result<Review> {
    let editor = editor(session, unit)?;
    editor.headset_review = None;
    let _window = window(Duration::from_secs(4));
    let _target = scenes::device_target(unit.pid);
    let io = Headset::from_editor(unit, editor)?;
    inspect(&io, &editor.initial, &mut editor.headset_review, generation)
}

fn inspect(
    io: &Headset,
    values: &[(Control, Value)],
    pending: &mut Option<Weak<()>>,
    generation: u64,
) -> Result<Review> {
    let baseline = io.read(SPECTRUM)?;
    ensure!(
        values.contains(&(Control::BluetoothLight, baseline.brightness)),
        READ
    );
    Ok(receipt(io.unit, baseline, pending, generation))
}

fn receipt(
    unit: Unit,
    baseline: Baseline,
    pending: &mut Option<Weak<()>>,
    generation: u64,
) -> Review {
    let grant = Arc::new(());
    *pending = Some(Arc::downgrade(&grant));
    Review {
        unit,
        grant,
        lease: scenes::frame_lease().as_ref().map(Arc::downgrade),
        baseline,
        approved: Stamp::now(),
        generation,
    }
}

/// A separate one-use receipt. The UI asks for visual confirmation only
/// after the timer has finished and Spectrum Cycling has been read back.
pub struct Sample {
    review: Review,
    restored: Arc<AtomicBool>,
}
impl Sample {
    pub fn unit(&self) -> Unit {
        self.review.unit
    }
    pub fn generation(&self) -> u64 {
        self.review.generation
    }
    pub fn ready(&self) -> bool {
        self.restored.load(Ordering::Acquire) && self.review.valid()
    }
    pub fn showing(&self) -> bool {
        Arc::strong_count(&self.restored) > 1 && !self.ready()
    }
    fn claim(self, pending: &mut Option<Weak<()>>) -> Result<Baseline> {
        ensure!(self.ready(), CHECK);
        self.review.claim(pending)
    }
}

enum Source {
    Sample(Arc<AtomicBool>),
    Layers(Box<Timeline>),
}

pub(in crate::catalog) struct Player {
    target: Headset,
    baseline: Baseline,
    pub(in crate::catalog) token: u64,
    source: Source,
    start: Instant,
    last: Stamp,
    owned: bool,
    suspended: bool,
    generation: u64,
}

impl Player {
    pub(in crate::catalog) fn sample(
        session: &mut crate::catalog::Session,
        review: Review,
    ) -> Result<(Self, Sample)> {
        let unit = review.unit;
        let editor = editor(session, unit)?;
        Self::sample_on(
            Headset::from_editor(unit, editor)?,
            &mut editor.headset_review,
            review,
        )
    }
    fn sample_on(
        target: Headset,
        pending: &mut Option<Weak<()>>,
        review: Review,
    ) -> Result<(Self, Sample)> {
        let unit = target.unit;
        ensure!(unit == review.unit, CHECK);
        let approved = review.approved;
        let generation = review.generation;
        let baseline = review.claim(pending)?;
        let restored = Arc::new(AtomicBool::new(false));
        let player = Self::display(
            target,
            baseline,
            0,
            Source::Sample(restored.clone()),
            approved,
            generation,
        )?;
        let review = receipt(unit, baseline, pending, generation);
        Ok((player, Sample { review, restored }))
    }
    pub(in crate::catalog) fn start(
        session: &mut crate::catalog::Session,
        sample: Sample,
        token: u64,
        scene: Timeline,
    ) -> Result<Self> {
        let unit = sample.unit();
        let editor = editor(session, unit)?;
        let approved = sample.review.approved;
        let generation = sample.generation();
        let baseline = sample.claim(&mut editor.headset_review)?;
        Self::begin(
            Headset::from_editor(unit, editor)?,
            baseline,
            token,
            scene,
            approved,
            generation,
        )
    }
    fn begin(
        target: Headset,
        baseline: Baseline,
        token: u64,
        scene: Timeline,
        approved: Stamp,
        generation: u64,
    ) -> Result<Self> {
        let pid = target.unit.pid;
        scene.validate()?;
        ensure!(
            token != 0 && compatible(pid, &scene),
            "Check the lighting layout and live frame support"
        );
        let scene = scene.selected(Output::Product(pid)).into_owned();
        Self::display(
            target,
            baseline,
            token,
            Source::Layers(Box::new(scene)),
            approved,
            generation,
        )
    }
    fn display(
        target: Headset,
        baseline: Baseline,
        token: u64,
        source: Source,
        approved: Stamp,
        generation: u64,
    ) -> Result<Self> {
        let pid = target.unit.pid;
        let _window = window(Duration::from_secs(4));
        let _target = scenes::device_target(pid);
        let first = match &source {
            Source::Sample(_) => SAMPLE_COLORS,
            Source::Layers(scene) => colors(pid, scene, Duration::ZERO)?,
        };
        let last = Stamp::now();
        target
            .transition(SPECTRUM, STREAM, baseline, Some(approved))
            .context(LOST)?;
        let mut playing = Self {
            target,
            baseline,
            token,
            source,
            start: Instant::now(),
            last,
            owned: true,
            suspended: false,
            generation,
        };
        if let Err(error) = playing.push(first) {
            playing.stop().context(LOST)?;
            return Err(error).context(LOST);
        }
        Ok(playing)
    }
    pub(in crate::catalog) fn unit(&self) -> Unit {
        self.target.unit
    }
    fn push(&mut self, rgb: [u8; 6]) -> Result<()> {
        // read(STREAM) just verified the subscription. Do not start
        // another OS query between that final mode check and the send.
        self.owned = true;
        ensure!(self.last.recent(MAX_GAP), CHECK);
        deadline::check()?;
        scenes::require_device_management(self.unit().pid)?;
        // A transport submission error can still leave the original
        // mode on the same headset. Recovery must recheck the whole snapshot.
        self.target.send(rgb)?;
        self.owned = false;
        ensure!(
            kitty(self.target.owner.io(), GET_MODE, None, 1)? == [STREAM],
            CHANGED
        );
        self.target.guard()?;
        self.owned = true;
        self.last = Stamp::now();
        Ok(())
    }
    // The worker checks this even when a queue of other requests prevents
    // normal frame ticks. A delayed wake must still retire the old claim.
    pub(in crate::catalog) fn release_due(&self) -> bool {
        !self.suspended
            && (!self.last.recent(MAX_GAP)
                || (matches!(self.source, Source::Sample(_))
                    && self.last.when.elapsed() >= SAMPLE_FOR))
    }
    pub(in crate::catalog) fn finish_timer(self) -> Result<()> {
        let on_time = self.last.when.elapsed() >= SAMPLE_FOR && self.last.recent(MAX_GAP);
        self.restore()?;
        ensure!(on_time, CHECK);
        let Source::Sample(restored) = self.source else {
            anyhow::bail!(CHECK);
        };
        restored.store(true, Ordering::Release);
        Ok(())
    }
    pub(in crate::catalog) fn frame(&mut self) -> Result<()> {
        ensure!(self.owned, LOST);
        if self.suspended {
            return Ok(());
        }
        ensure!(self.last.recent(MAX_GAP), CHECK);
        let Source::Layers(scene) = &self.source else {
            return Ok(());
        };
        if self.last.when.elapsed() < INTERVAL {
            return Ok(());
        }
        let _window = window(Duration::from_secs(1));
        let _target = scenes::device_target(self.unit().pid);
        let rgb = colors(self.unit().pid, scene, self.start.elapsed())?;
        self.owned = false;
        ensure!(self.target.read(STREAM)? == self.baseline, CHANGED);
        self.push(rgb)
    }
    pub(in crate::catalog) fn ends_on_wake(&mut self, blocked: bool, generation: u64) -> bool {
        let suspended = std::mem::replace(&mut self.suspended, blocked);
        !blocked && (suspended || generation != self.generation)
    }
    pub(in crate::catalog) fn stop(self) -> Result<()> {
        self.restore()
    }
    fn restore(&self) -> Result<()> {
        ensure!(self.owned && !self.suspended, LOST);
        let _window = window(Duration::from_secs(3));
        let _target = scenes::device_target(self.unit().pid);
        self.target
            .transition(STREAM, SPECTRUM, self.baseline, None)
            .context(LOST)
    }
}

#[cfg(any(test, feature = "test-support"))]
mod simulation;
#[cfg(feature = "test-support")]
pub use simulation::Monitor;
