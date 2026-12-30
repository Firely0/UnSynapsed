//! Per-device delivery on Wayland. Only the source switches in a reviewed
//! plan reach the mapper. Other events go straight to the matching virtual
//! node. Never persist input, inspect other keyboards, or grab the seat.
use super::super::{Event, read_events};
use super::*;
use crate::game_keys::pointer::Button;
use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, Instant},
};
pub(crate) mod function;
mod identity;
pub mod keyboard;
pub mod record;
mod review;
mod selection;
pub(crate) use review::Review;
use selection::Source;
#[cfg(test)]
mod tests;

/// System Sleep is a consumer key outside the keyboard page.
pub const SLEEP: u8 = 0xff;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Switch {
    Key(u8, bool),
    Wheel {
        horizontal: bool,
        delta: i32,
        tick: i32,
    },
    /// Coarse event duplicating a high-resolution report. Use its policy
    /// without triggering a second pulse.
    Duplicate(u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    Pass,
    Consume,
    Swap { up: u8, down: u8 },
}

#[derive(Default)]
struct Frame {
    keys: BTreeMap<u16, u8>,
    wheels: BTreeSet<u8>,
    precise: [bool; 2],
    pending_scan: Option<Event>,
    events: Vec<Event>,
    forwarded: BTreeSet<u16>,
    consumed: BTreeSet<u16>,
}
impl Frame {
    fn configure(&mut self, input: Source, usage: u8) -> Result<()> {
        match input {
            Source::Key(code) => ensure!(
                self.keys.insert(code, usage).is_none(),
                "These keys share a keycode on this desktop"
            ),
            Source::Wheel {
                horizontal,
                precise,
            } => {
                self.precise[usize::from(horizontal)] = precise;
                self.wheels.insert(usage);
            }
        }
        Ok(())
    }

    fn emit(&mut self, event: Event) {
        if event.type_ == KEY {
            if event.value == 0 {
                self.forwarded.remove(&event.code);
            } else {
                self.forwarded.insert(event.code);
            }
        }
        self.events.push(event);
    }

    fn swap(&mut self, event: Event, up: u8, down: u8) -> Result<()> {
        let code = |u| {
            self.keys
                .iter()
                .find_map(|(&code, &usage)| (usage == u).then_some(code))
                .context("Paired keys must share a Linux input interface")
        };
        let up = code(up)?;
        let down = code(down)?;
        ensure!(
            up != down && self.forwarded.contains(&up) && !self.forwarded.contains(&down),
            "Invalid paired key transition"
        );
        self.emit(Event {
            code: up,
            value: 0,
            ..event
        });
        self.emit(Event {
            code: down,
            value: 1,
            ..event
        });
        Ok(())
    }

    fn scroll(&self, event: Event) -> Option<Switch> {
        let horizontal = match event.code {
            HWHEEL | HWHEEL_HI => true,
            WHEEL | WHEEL_HI => false,
            _ => return None,
        };
        let delta = event.value;
        let usage = match (horizontal, delta > 0) {
            (false, true) => Button::Up,
            (false, false) => Button::Down,
            (true, true) => Button::RightTilt,
            (true, false) => Button::LeftTilt,
        } as u8;
        if delta == 0 || !self.wheels.contains(&usage) {
            return None;
        }
        let high = matches!(event.code, HWHEEL_HI | WHEEL_HI);
        Some(if self.precise[usize::from(horizontal)] && !high {
            Switch::Duplicate(usage)
        } else {
            Switch::Wheel {
                horizontal,
                delta,
                tick: if high { 120 } else { 1 },
            }
        })
    }

    fn receive(&mut self, e: Event, route: &mut impl FnMut(Switch) -> Route) -> Result<bool> {
        ensure!(
            self.events.len() < 512,
            "Missing Linux input frame boundary"
        );
        match (e.type_, e.code) {
            (0, 3) => anyhow::bail!("Linux dropped input events. Start playback again."),
            (0, 0) => {
                self.pending_scan = None;
                if !self.events.is_empty() {
                    self.events.push(e);
                }
                return Ok(true);
            }
            (MSC, 4) => {
                self.pending_scan = Some(e);
                return Ok(false);
            }
            (KEY, _) if e.value == 2 => {
                // Repeat follows the already routed press, never retriggers it.
                if self.keys.contains_key(&e.code) && !self.forwarded.contains(&e.code) {
                    self.pending_scan = None;
                    return Ok(false);
                }
            }
            (KEY, _) => {
                if let Some(&usage) = self.keys.get(&e.code) {
                    ensure!(matches!(e.value, 0 | 1), "Invalid Linux switch state");
                    let down = e.value == 1;
                    let decision = route(Switch::Key(usage, down));
                    let owned = if down {
                        if decision == Route::Consume {
                            self.consumed.insert(e.code);
                        }
                        false
                    } else {
                        self.consumed.remove(&e.code)
                    };
                    match decision {
                        Route::Pass if !owned => {}
                        other => {
                            self.pending_scan = None;
                            if let Route::Swap { up, down } = other {
                                self.swap(e, up, down)?;
                            }
                            return Ok(false);
                        }
                    }
                }
            }
            (REL, _) => {
                if let Some(event) = self.scroll(e)
                    && route(event) == Route::Consume
                {
                    self.pending_scan = None;
                    return Ok(false);
                }
            }
            (0 | MSC, _) => {}
            // LED and repeat configuration belong to the physical keyboard.
            _ => return Ok(false),
        }
        if let Some(scan) = self.pending_scan.take() {
            self.events.push(scan);
        }
        self.emit(e);
        Ok(false)
    }
}

struct Node {
    file: File,
    identity: identity::Identity,
    mirror: Virtual,
    frame: Frame,
    grabbed: bool,
}

impl Node {
    fn released(&self) -> Result<bool> {
        let fd = self.file.as_raw_fd();
        // Never replay events delivered before the exclusive handoff.
        read_events(fd, |_| Ok(()))?;
        Ok(bitmap(fd, STATE)?.is_empty())
    }
    fn drain(&mut self, route: &mut impl FnMut(Switch) -> Route) -> Result<()> {
        let fd = self.file.as_raw_fd();
        read_events(fd, |event| {
            if self.frame.receive(event, route)? && !self.frame.events.is_empty() {
                self.mirror.send(&self.frame.events)?;
                self.frame.events.clear();
            }
            Ok(())
        })
    }
    fn finish(&mut self) -> Result<()> {
        if !self.grabbed {
            return Ok(());
        }
        self.grabbed = false;
        // SAFETY: EVIOCGRAB accepts an integer. Closing the same file also
        // releases it on error, disconnect, panic, or process termination.
        let released = check(unsafe { libc::ioctl(self.file.as_raw_fd(), GRAB, 0) });
        let held = std::mem::take(&mut self.frame.forwarded);
        if !held.is_empty() {
            let mut keys = Vec::with_capacity(held.len() + 1);
            // SAFETY: input_event is an integer-only C struct. A zero event
            // is SYN_REPORT. The kernel supplies its own event timestamps.
            let sync: Event = unsafe { std::mem::zeroed() };
            keys.extend(held.into_iter().map(|code| Event {
                type_: KEY,
                code,
                ..sync
            }));
            keys.push(sync);
            self.mirror.send(&keys)?;
        }
        match released {
            // Hot-unplug already revoked the exclusive file. Failure to
            // release a virtual key above is still a real error.
            Err(e) if e.raw_os_error() == Some(libc::ENODEV) => Ok(()),
            status => status.context("Could not release the Linux input device"),
        }
    }
}
impl Drop for Node {
    fn drop(&mut self) {
        let _ = self.finish();
    }
}

/// An ungrabbed set until every requested source and virtual mirror is
/// ready. Caller must retain foreground/session authorization while draining.
pub struct Inputs {
    nodes: Vec<Node>,
    arrivals: Vec<units::Unit>,
    opened: Instant,
    verified: Instant,
    armed: bool,
    native_macros: bool,
}

impl Inputs {
    pub fn prepare(sources: &BTreeMap<u8, units::Unit>, pairs: &[[u8; 2]]) -> Result<Self> {
        ensure!(
            !crate::TEST_SUPPORT && crate::foreground::LINUX_SESSION.wayland && !sources.is_empty(),
            "Local input is unavailable in test builds"
        );
        let mut nodes = Vec::new();
        let mut native_macros = false;
        let mut arrivals = Vec::new();
        for unit in sources.values().copied().collect::<BTreeSet<_>>() {
            let requested = sources
                .iter()
                .filter_map(|(&k, &u)| (u == unit).then_some(k))
                .collect::<Vec<_>>();
            let device = units::sysfs::Input::mapping(unit)?;
            if !unit.bluetooth {
                ensure!(units::unique_usb(unit.pid)? == unit, "Input device changed");
            }
            let group = selection::nodes(device, &requested)?;
            // Resolve BlueZ before the focus check and before grabbing any node.
            // The open descriptors and event-node identities then pin this arrival.
            if unit.bluetooth {
                ensure!(
                    units::sysfs::Input::mapping(unit)? == device,
                    "Input device changed"
                );
            }
            native_macros |= group.native_macros;
            nodes.extend(group.nodes);
            arrivals.push(unit);
        }
        for &[first, second] in pairs {
            ensure!(
                nodes.iter().any(|n| {
                    let has = |u| n.frame.keys.values().any(|&v| v == u);
                    has(first) && has(second)
                }),
                "Paired keys must share a Linux input interface"
            );
        }
        Ok(Self {
            nodes,
            arrivals,
            opened: Instant::now(),
            verified: Instant::now(),
            armed: false,
            native_macros,
        })
    }

    /// Dynamic strokes on a separate HID interface must not start until
    /// the original key events are actually being filtered.
    pub fn armed(&self) -> bool {
        self.armed
    }
    pub fn matches(&self, unit: units::Unit) -> bool {
        self.arrivals == [unit]
    }
    pub fn native_macros(&self) -> bool {
        self.native_macros
    }

    /// A separately reviewed Gaming Mode mask can outlive one window, but
    /// must be dropped on login changes, lock, sleep or loss of its owner.
    pub fn while_unlocked(
        mut self,
        mut active: impl FnMut() -> bool,
        mut route: impl FnMut(Switch) -> Route,
    ) -> Result<()> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let result = rt.block_on(async {
            let stop = tokio::time::timeout(
                Duration::from_millis(750),
                crate::screencast::login_monitor(false, false),
            )
            .await??
            .context("Could not verify an unlocked desktop session.")?;
            tokio::pin!(stop);
            let mut tick = tokio::time::interval(Duration::from_millis(3));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    biased;
                    _=&mut stop=>break,
                    _=tick.tick()=>{
                        if !active(){break;}
                        self.drain(&mut route)?;
                    }
                }
            }
            Ok(())
        });
        self.finish().and(result)
    }

    pub fn drain(&mut self, mut route: impl FnMut(Switch) -> Route) -> Result<()> {
        if self.verified.elapsed() >= Duration::from_millis(250) {
            ensure!(
                self.nodes.iter().all(|n| n.identity.current()),
                "Input device changed"
            );
            self.verified = Instant::now();
        }
        if !self.armed {
            // Let the compositor discover all output nodes first. If a key
            // was held on entry, its up event belongs to the original device.
            if self.opened.elapsed() < Duration::from_millis(100) {
                return Ok(());
            }
            for node in &self.nodes {
                if !node.released()? {
                    return Ok(());
                }
            }
            for &unit in self.arrivals.iter().filter(|unit| !unit.bluetooth) {
                ensure!(units::unique_usb(unit.pid)? == unit, "Input device changed");
            }
            ensure!(
                self.nodes.iter().all(|n| n.identity.current()),
                "Input device changed"
            );
            for node in &mut self.nodes {
                exclusive(&node.file)?;
                node.grabbed = true;
            }
            self.armed = true;
        }
        for node in &mut self.nodes {
            node.drain(&mut route)?;
        }
        Ok(())
    }

    pub fn finish(&mut self) -> Result<()> {
        let mut release = Ok(());
        for node in &mut self.nodes {
            release = node.finish().and(release);
        }
        self.armed = false;
        release
    }
}
