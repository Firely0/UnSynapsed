//! Verified same-device or single-application playback. Probe while
//! audible. A separate destination is a monitor unless the caller
//! explicitly redirects one player. No volume or default-device writes.
//! <https://developer.apple.com/documentation/coreaudio/catapmutebehavior>
//! <https://developer.apple.com/documentation/coreaudio/audiohardwareprocess>
//! <https://developer.apple.com/documentation/coreaudio/audiohardwaretap>
use super::super::{Mix, Mode, Render, Sink};
use super::*;
use crossbeam_queue::ArrayQueue;
use objc2::rc::{Retained, autoreleasepool};
use speaker::{Destination, Speaker};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize},
    },
    thread,
    time::{Duration, Instant},
};

const CHANGED: &str = "Audio devices changed. Refresh and choose the endpoint again.";
const STOPPED: &str = "Playback stopped. Check the selected audio devices.";
const UNSAFE: &str =
    "Cannot verify the stereo output and exclude this app. Use a separate playback source.";
const NO_SIGNAL: &str =
    "Play audio on this output and allow system audio recording, then try again.";
const STEP: Duration = Duration::from_millis(20);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Delivery {
    Direct,
    Monitor,
    Redirect,
}
impl Delivery {
    fn valid(self, same_uid: bool, same_object: bool, has_player: bool) -> bool {
        match self {
            Self::Direct => same_uid && same_object,
            Self::Monitor | Self::Redirect => !same_uid && !same_object && has_player,
        }
    }

    fn mutes(self) -> bool {
        matches!(self, Self::Direct | Self::Redirect)
    }

    fn active(self, phase: &Phase) -> bool {
        if self.mutes() {
            phase.redirect()
        } else {
            *phase != Phase::Probe
        }
    }

    fn can_bypass(self, full_volume: impl FnOnce() -> bool) -> bool {
        // On a different output, even 100% in-app gain tells us nothing
        // about the level of the original speakers. Don't switch back on
        // a pause or send the first resumed samples there.
        self == Self::Direct && full_volume()
    }
}

fn full_volume(mix: &Mix) -> bool {
    // A master at 100% may still have a muted channel or an attenuating
    // EQ or dynamics preset. Leave the processed path in place in doubt.
    !mix.mute
        && mix.master == 100
        && mix.rear == 100
        && mix.eq[1] == [0; 3]
        && mix.headphones.is_some_and(|plan| {
            plan.levels == [100; 8]
                && plan.eq == [0; 10]
                && plan.normalize == 0
                && plan.bass == 0
                && plan.voice == 0
        })
}

#[cfg(test)]
use speaker::physical_target;

fn eligible(transport: u32, outputs: &[u32], selected: &Source) -> bool {
    // Apple's mute contract is expressed for a process. Do not assume
    // sibling streams or the subdevices of an aggregate stay audible.
    matches!(
        transport,
        hal::kAudioDeviceTransportTypeBuiltIn
            | hal::kAudioDeviceTransportTypeUSB
            | hal::kAudioDeviceTransportTypeThunderbolt
    ) && selected.input.is_tap()
        && selected.output != 0
        && outputs == [selected.output]
        && selected.map.stride == 2
        && selected.map.channels() == 2
}

fn inspect(id: &str) -> Result<Source> {
    let s = source(id, Purpose::Player)?;
    let outputs = words(s.device, hal::kAudioDevicePropertyStreams, OUTPUT).context(CHANGED)?;
    // SAFETY: DeviceTransportType returns a UInt32.
    let transport = unsafe { property::<u32>(s.device, hal::kAudioDevicePropertyTransportType) };
    ensure!(eligible(transport.context(CHANGED)?, &outputs, &s), UNSAFE);
    Ok(s)
}

pub(in super::super) fn supported(id: &str) -> bool {
    inspect(id).is_ok()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Activity {
    Playing,
    Idle,
}
impl Activity {
    fn confirm(
        self,
        mut verify: impl FnMut() -> Result<Self>,
        check_device: impl FnOnce() -> Result<()>,
    ) -> Result<Self> {
        let next = verify()?;
        if self == Self::Idle && next == Self::Playing {
            // Never rebind a tap. Revalidate both endpoints and the
            // original process before releasing the first resumed block.
            check_device()?;
            return verify();
        }
        Ok(next)
    }
}

// An application can stop output IO on Pause without exiting. During
// that gap HAL may list just the original device or no device at all.
// Neither case authorizes audio. The pinned renderer must keep running.
fn activity(running: u32, devices: &[u32], device: u32, only: bool) -> Option<Activity> {
    if device == 0 {
        return None;
    }
    match running {
        1 if devices.contains(&device) && (!only || devices.len() == 1) => Some(Activity::Playing),
        0 if only && (devices.is_empty() || devices == [device]) => Some(Activity::Idle),
        _ => None,
    }
}

// A PID is not an AudioObjectID. Verify both directions of the mapping
// for the renderer and, if requested, the user-selected player.
pub(super) fn process(pid: i32, device: u32, only: bool) -> Option<(u32, Activity)> {
    if pid <= 0 {
        return None;
    }
    let key = address(
        hal::kAudioHardwarePropertyTranslatePIDToProcessObject,
        GLOBAL,
    );
    let mut id = 0u32;
    let mut len = size_of::<u32>() as u32;
    // SAFETY: the qualifier is one pid_t, the result one AudioObjectID.
    // ProcessPropertyPID and IsRunningOutput have fixed-width scalar types.
    let running = unsafe {
        let status = hal::AudioObjectGetPropertyData(
            hal::kAudioObjectSystemObject as u32,
            NonNull::from(&key),
            size_of::<i32>() as u32,
            ptr::from_ref(&pid).cast(),
            NonNull::from(&mut len),
            NonNull::from(&mut id).cast(),
        );
        if status != 0
            || id == 0
            || len as usize != size_of::<u32>()
            || property::<i32>(id, hal::kAudioProcessPropertyPID)? != pid
        {
            return None;
        }
        property::<u32>(id, hal::kAudioProcessPropertyIsRunningOutput)?
    };
    let devices = words(id, hal::kAudioProcessPropertyDevices, OUTPUT)?;
    Some((id, activity(running, &devices, device, only)?))
}

fn own_process(device: u32) -> Option<u32> {
    let (id, state) = process(i32::try_from(std::process::id()).ok()?, device, false)?;
    (state == Activity::Playing).then_some(id)
}

fn behavior(redirect: bool) -> hal::CATapMuteBehavior {
    if redirect {
        hal::CATapMuteBehavior::MutedWhenTapped
    } else {
        hal::CATapMuteBehavior::Unmuted
    }
}

pub(in crate::catalog::levels::surround) fn redirect_target(id: &str) -> bool {
    Destination::inspect(id).is_ok()
}

struct Route<'a> {
    id: &'a str,
    selected: &'a Source,
    process: u32,
    player: Option<&'a player::Player>,
    delivery: Delivery,
    destination: &'a Destination<'a>,
    speaker: &'a Speaker<'a>,
    capture: &'a Capture,
    input: &'a mut io::Unit,
    input_rate: u32,
}

impl Route<'_> {
    fn verify(&self, redirect: bool) -> Result<(Retained<hal::CATapDescription>, Activity)> {
        let (description, state, muted) = self.read_tap()?;
        ensure!(muted == redirect, UNSAFE);
        Ok((description, state))
    }

    fn read_tap(&self) -> Result<(Retained<hal::CATapDescription>, Activity, bool)> {
        let current: u32 =
            self.input
                .unit()
                .get_property(CURRENT_DEVICE, Scope::Global, Element::Output)?;
        ensure!(
            self.speaker.current()? == self.destination.device
                && current == self.capture.aggregate.id
                && own_process(self.destination.device) == Some(self.process),
            UNSAFE
        );
        let (filter, state) = if let Some(p) = self.player {
            let (object, state) = p.status(self.id, self.selected)?;
            (Processes::Only(object), state)
        } else {
            ensure!(self.delivery == Delivery::Direct, UNSAFE);
            (Processes::Except(self.process), Activity::Playing)
        };
        let d = self.capture.description(self.id).context(UNSAFE)?;
        // SAFETY: source() checked macOS availability. All accessors refer
        // to the retained description; the restore flag was added in 26.
        let valid = unsafe {
            let processes = d.processes();
            filter.verified(
                self.process,
                d.isExclusive(),
                processes.len(),
                processes.firstObject().map(|n| n.as_u64()),
            ) && (!objc2::available!(macos = 26.0) || !d.isProcessRestoreEnabled())
        };
        ensure!(valid, UNSAFE);
        // SAFETY: the validated description is still retained. Never
        // accept a permanent mute, even while waiting for a transition.
        let mode = unsafe { d.isMuted() };
        let muted = mode == behavior(true);
        ensure!(
            mode == behavior(false) || (self.delivery.mutes() && muted),
            UNSAFE
        );
        Ok((d, state, muted))
    }

    fn check_device(&self) -> Result<()> {
        let selected = self.selected;
        let current = if self.delivery == Delivery::Direct {
            inspect(self.id)?
        } else {
            player::inspect(self.id)?
        };
        ensure!(
            current == *selected && self.capture.matches(selected),
            CHANGED
        );
        self.speaker.check()?;
        let input = self
            .input
            .unit()
            .stream_format(Scope::Input, Element::Input)?;
        ensure!(
            input.channels as usize == selected.map.stride
                && input.sample_rate == f64::from(self.input_rate),
            CHANGED
        );
        Ok(())
    }

    fn change(&self, redirect: bool) -> Result<()> {
        ensure!(self.delivery.mutes(), UNSAFE);
        self.check_device()?;
        let (d, activity) = self.verify(!redirect)?;
        if self.delivery == Delivery::Redirect {
            ensure!(activity == Activity::Playing, player::CHANGED);
        }
        // SAFETY: only change the mute behavior of our own private tap.
        unsafe { d.setMuteBehavior(behavior(redirect)) };
        ensure!(self.capture.set_description(&d) == 0, UNSAFE);
        confirm_mute(redirect, || {
            self.check_device()?;
            self.read_tap().map(|(_, _, muted)| muted)
        })
    }
}

// Each block is held back until the worker verifies the same process,
// output and process filter *after* capture. Never query HAL in either callback.
// Each block holds only whole frames, including for seven-channel PCM.
const SAMPLES: usize = 240;
struct Block {
    epoch: usize,
    samples: [f32; SAMPLES],
    len: usize,
}
struct Gate {
    channels: usize,
    blocks: ArrayQueue<Block>,
    // Even epochs are pass-through. Odd epochs belong to a verified tap.
    epoch: AtomicUsize,
    heard: AtomicBool,
    rendered: AtomicBool,
    recorded: AtomicBool,
}
impl Gate {
    fn new(channels: usize) -> Self {
        // A large AUHAL slice can contain more than 384 blocks at 7.1.
        // Keep room for the next slice while the worker validates this one.
        let per_slice = (io::MAX_FRAMES as usize).div_ceil(SAMPLES / channels.clamp(2, 12));
        Self {
            channels,
            blocks: ArrayQueue::new(384.max(2 * per_slice)),
            epoch: AtomicUsize::new(0),
            heard: AtomicBool::new(false),
            rendered: AtomicBool::new(false),
            recorded: AtomicBool::new(false),
        }
    }
    fn record(&self, previous: &mut usize, data: &[f32]) -> bool {
        if !matches!(self.channels, 2..=8 | 12)
            || data.is_empty()
            || !data.len().is_multiple_of(self.channels)
            || !data.iter().all(|v| v.is_finite())
        {
            return false;
        }
        let epoch = self.epoch.load(Ordering::Acquire);
        let switched = std::mem::replace(previous, epoch) != epoch;
        if data.iter().any(|v| v.abs() > 0.000001) {
            self.heard.store(true, Ordering::Release);
        }
        // Discard overlap with the preceding pass-through buffer.
        if epoch % 2 == 1 && !switched {
            let capacity = SAMPLES / self.channels * self.channels;
            for samples in data.chunks(capacity) {
                let mut block = Block {
                    epoch,
                    len: samples.len(),
                    samples: [0.; SAMPLES],
                };
                block.samples[..samples.len()].copy_from_slice(samples);
                if self.blocks.push(block).is_err() {
                    return false;
                }
            }
        }
        self.recorded.store(true, Ordering::Release);
        true
    }
    fn release(
        &self,
        verify: impl FnOnce() -> Result<Activity>,
        mut send: impl FnMut(&[f32]),
    ) -> Result<Activity> {
        let available = self.blocks.len();
        let epoch = self.epoch.load(Ordering::Acquire);
        let state = verify()?;
        for _ in 0..available {
            let block = self.blocks.pop().context(STOPPED)?;
            if state == Activity::Playing && block.epoch == epoch && epoch % 2 == 1 {
                send(&block.samples[..block.len]);
            }
        }
        Ok(state)
    }
    fn switch(&self, redirect: bool, change: impl FnOnce() -> Result<()>) -> Result<()> {
        // Gate the speaker before releasing the redirect. Reopen only
        // after observing the new exclusion. Both failures leave it shut.
        if !redirect {
            self.epoch.fetch_add(1, Ordering::AcqRel);
        }
        change()?;
        if redirect {
            self.epoch.fetch_add(1, Ordering::AcqRel);
        }
        Ok(())
    }

    fn render(&self, data: &mut [f32], render: impl FnOnce(&mut [f32])) {
        let epoch = self.epoch.load(Ordering::Acquire);
        // Keep draining the old DSP queue while bypassed, but never
        // send these samples to the speaker, even across a transition.
        render(data);
        if epoch.is_multiple_of(2) || epoch != self.epoch.load(Ordering::Acquire) {
            data.fill(0.);
        }
        self.rendered.store(true, Ordering::Release);
    }
}

// AudioObjectSetPropertyData may return before HAL publishes the new
// description. Gate::switch keeps the renderer silent. Only the verified
// previous behavior can be transient. Never repeat the write.
fn confirm_mute(redirect: bool, mut read: impl FnMut() -> Result<bool>) -> Result<()> {
    let deadline = Instant::now() + Duration::from_millis(50);
    while read()? != redirect {
        let remaining = deadline.saturating_duration_since(Instant::now());
        ensure!(!remaining.is_zero(), UNSAFE);
        std::thread::park_timeout(remaining.min(Duration::from_millis(5)));
    }
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
enum Phase {
    Probe,
    Playing,
    Quiet,
    PassThrough,
}
impl Phase {
    fn redirect(&self) -> bool {
        matches!(self, Self::Playing | Self::Quiet)
    }
}

struct Watch {
    start: Instant,
    speaker: Instant,
    input: Instant,
    audio: Option<Instant>,
    idle_signal: Option<(Instant, Instant)>,
    activity: Activity,
}
impl Watch {
    fn new(now: Instant) -> Self {
        Self {
            start: now,
            speaker: now,
            input: now,
            audio: None,
            idle_signal: None,
            activity: Activity::Playing,
        }
    }
    fn check(&mut self, now: Instant, gate: &Gate, can_bypass: bool) -> Result<Phase> {
        if gate.rendered.swap(false, Ordering::AcqRel) {
            self.speaker = now;
        }
        if gate.recorded.swap(false, Ordering::AcqRel) || self.activity == Activity::Idle {
            self.input = now;
        }
        let timeout = Duration::from_millis(750);
        let heard = gate.heard.swap(false, Ordering::AcqRel);
        if self.activity == Activity::Playing {
            self.idle_signal = None;
            if heard {
                self.audio = Some(now);
            }
        } else if heard {
            // A final block can overlap a pause. Continued audio despite
            // inactive output IO cannot be safely attributed to the player.
            let (since, last) = self.idle_signal.get_or_insert((now, now));
            if now.duration_since(*last) > Duration::from_millis(250) {
                *since = now;
            }
            *last = now;
            ensure!(now.duration_since(*since) < timeout, STOPPED);
        }
        ensure!(now.duration_since(self.speaker) < timeout, STOPPED);
        // Permissions may be denied with silence instead of a HAL error.
        // Never mute the normal output based on callback progress alone.
        let Some(audio) = self.audio else {
            ensure!(
                now.duration_since(self.start) < Duration::from_secs(8),
                NO_SIGNAL
            );
            return Ok(Phase::Probe);
        };
        ensure!(now.duration_since(self.input) < timeout, STOPPED);
        let silent = now.duration_since(audio);
        if silent >= Duration::from_secs(30) {
            // Never bypass a lower app volume or a user-requested mute.
            return Ok(if can_bypass {
                Phase::PassThrough
            } else {
                Phase::Quiet
            });
        }
        // Suppress one-frame status changes between tracks. Gate has
        // already discarded any blocks attributed to an idle process.
        if self.activity == Activity::Idle && silent >= Duration::from_millis(250) {
            return Ok(Phase::Quiet);
        }
        Ok(Phase::Playing)
    }
}

impl Route<'_> {
    fn follow(&self, bus: &Shared, gate: &Gate, tap: &Tap) -> Result<()> {
        let meters = bus.meters.as_ref().context(UNSAFE)?;
        let mut last = Instant::now();
        let mut watch = Watch::new(last);
        let mut playing = false;
        let map = self.selected.map;
        while !bus.stopped() {
            let now = Instant::now();
            if last.elapsed() >= Duration::from_secs(1) {
                self.check_device()?;
                last = now;
            }
            watch.activity = autoreleasepool(|_| {
                gate.release(
                    || {
                        watch.activity.confirm(
                            || {
                                self.verify(self.delivery.mutes() && playing)
                                    .map(|(_, state)| state)
                            },
                            || self.check_device(),
                        )
                    },
                    |data| map.feed(tap, data),
                )
            })?;
            let can_bypass = self
                .delivery
                .can_bypass(|| bus.mix.lock().is_ok_and(|mix| full_volume(&mix)));
            let phase = watch.check(now, gate, can_bypass)?;
            if bus.stopped() {
                break;
            }
            let active = self.delivery.active(&phase);
            if active != playing {
                autoreleasepool(|_| {
                    gate.switch(active, || {
                        if self.delivery.mutes() {
                            self.change(active)
                        } else {
                            self.verify(false).map(drop)
                        }
                    })
                })?;
                playing = active;
            }
            meters.set_map(
                if phase == Phase::Playing
                    || (!self.delivery.mutes() && playing && watch.activity == Activity::Playing)
                {
                    map.present()
                } else {
                    [false; 12]
                },
            );
            bus.opened.store(phase != Phase::Probe, Ordering::Release);
            thread::park_timeout(STEP);
        }
        ensure!(!bus.failed.load(Ordering::Acquire), STOPPED);
        Ok(())
    }
}

fn output<'a>(
    destination: Destination<'a>,
    bus: &Shared,
    gate: Arc<Gate>,
    pending: Arc<Mutex<Option<Box<Sink>>>>,
) -> Result<Speaker<'a>> {
    let mut sink = None;
    let mut speaker = Speaker::open(destination, bus, move |data, swap| {
        // Before the worker knows the tap clock the output must already
        // be running for process exclusion. Never wait for the worker.
        if sink.is_none() {
            sink = pending.try_lock().ok().and_then(|mut slot| slot.take());
        }
        let Some(sink) = &mut sink else {
            data.fill(0.);
            return;
        };
        gate.render(data, |buffer| {
            sink.render(buffer.len(), 2, |i, v| buffer[i ^ swap] = v)
        });
    })?;
    speaker.play()?;
    Ok(speaker)
}

pub(in super::super) fn play(id: &str, bus: &Shared) -> Result<()> {
    run(id, id, bus, None, Delivery::Direct)
}

pub(in crate::catalog::levels::surround) fn play_player(
    id: &str,
    target: &str,
    bus: &Shared,
    player: &player::Player,
) -> Result<()> {
    let delivery = if id == target {
        Delivery::Direct
    } else {
        Delivery::Monitor
    };
    run(id, target, bus, Some(player), delivery)
}

pub(in crate::catalog::levels::surround) fn redirect_player(
    id: &str,
    target: &str,
    bus: &Shared,
    player: &player::Player,
) -> Result<()> {
    run(id, target, bus, Some(player), Delivery::Redirect)
}

fn run(
    id: &str,
    target: &str,
    bus: &Shared,
    player: Option<&player::Player>,
    delivery: Delivery,
) -> Result<()> {
    let selected = if delivery == Delivery::Direct {
        inspect(id)?
    } else {
        player::inspect(id)?
    };
    let destination = Destination::inspect(target)?;
    ensure!(
        delivery.valid(
            id == target,
            selected.device == destination.device,
            player.is_some()
        ) && bus.meters.is_some(),
        CHANGED
    );
    if let Some(p) = player {
        autoreleasepool(|_| p.verify(id, &selected))?;
    }
    let gate = Arc::new(Gate::new(selected.map.stride));
    let pending = Arc::new(Mutex::new(None));
    let speaker = output(destination, bus, gate.clone(), pending.clone())?;
    let start = Instant::now();
    let process = loop {
        if bus.stopped() {
            ensure!(!bus.failed.load(Ordering::Acquire), STOPPED);
            return Ok(());
        }
        if let Some(me) = own_process(destination.device) {
            break me;
        }
        ensure!(start.elapsed() < Duration::from_secs(2), UNSAFE);
        thread::park_timeout(STEP);
    };
    let capture = autoreleasepool(|_| {
        let filter = if let Some(p) = player {
            let object = p.verify(id, &selected)?;
            ensure!(object != process, player::CHANGED);
            Processes::Only(object)
        } else {
            Processes::Except(process)
        };
        Capture::open(id, &selected, filter)
    })?;
    let (unit, client) = prepare(id, &selected, Some(&capture))?;
    let channels = selected.map.stride;
    ensure!(client.channels as usize == channels, CHANGED);
    let input_rate = client.sample_rate as u32;
    let tap = Tap::new(input_rate);
    let sink = Sink::new(
        bus.clone(),
        Mode::Live,
        destination.rate,
        true,
        Some(tap.clone()),
    );
    *pending.lock().map_err(|_| anyhow::anyhow!(STOPPED))? = Some(Box::new(sink));
    let feed = gate.clone();
    let mut previous = 0usize;
    let mut input = io::Unit::input(unit, bus, channels, move |data| {
        feed.record(&mut previous, data)
    })?;
    input.initialize()?;
    let start = Instant::now();
    while !bus.stopped() && !gate.rendered.load(Ordering::Acquire) {
        ensure!(start.elapsed() < Duration::from_secs(2), STOPPED);
        thread::park_timeout(STEP);
    }
    if bus.stopped() {
        ensure!(!bus.failed.load(Ordering::Acquire), STOPPED);
        return Ok(());
    }
    let route = Route {
        id,
        selected: &selected,
        process,
        player,
        delivery,
        destination: &destination,
        speaker: &speaker,
        capture: &capture,
        input: &mut input,
        input_rate,
    };
    route.check_device()?;
    // An include-only request must never begin reading a global tap.
    ensure!(
        autoreleasepool(|_| route.verify(false).map(|(_, state)| state))? == Activity::Playing,
        player::CHANGED
    );
    route.input.start().context(NO_SIGNAL)?;
    // Drop input, private aggregate and tap before the pinned speaker.
    // Even on failure, stop delivering processed samples first.
    let result = route.follow(bus, &gate, &tap);
    bus.opened.store(false, Ordering::Release);
    gate.epoch.store(0, Ordering::Release);
    result
}

#[cfg(test)]
mod tests;
