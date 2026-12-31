//! One optional local response to a client-supplied color. A client may
//! request an effect, never a particular key or device. Only the physical
//! worker sees both the approved controls and their current state.
use super::{Address, Client, Feed, Kind, Paint, State, frame::Response};
use crate::{
    catalog::{PRODUCTS, scenes, units::Unit},
    studio::trigger::{self, Buttons, Focus, INPUT_REVIEW, Keys, Lease, Presses, STOPPED},
};
use anyhow::{Context, Result, ensure};
use std::{
    collections::BTreeMap,
    sync::{Arc, Weak},
    time::Instant,
};

#[cfg(test)]
mod tests;

/// The physical worker only accepts one unambiguous, directly attached
/// catalog target. An SDK class, drawing or GUID is insufficient.
pub fn destination(pid: u16) -> Option<Kind> {
    let p = PRODUCTS.get(&pid)?;
    let kind = Kind::for_product(p);
    (p.pid == p.model
        && !p.dedicated()
        && !p.bluetooth
        && matches!(p.variant, "Main" | "USB")
        && matches!(p.family, "Mouse" | "Keyboard" | "Keypad")
        && matches!(kind, Kind::Keyboard | Kind::Keypad | Kind::Mouse)
        && (kind != Kind::Mouse || trigger::mouse_model(pid) == Some(p.model))
        && scenes::game_candidate(pid))
    .then_some(kind)
}

/// Held only by the desktop and the worker. Never save this choice as a
/// title preference or forward the physical arrivals to the SDK.
#[derive(Clone, PartialEq, Eq)]
pub struct Route {
    pub session: u64,
    pub source: Unit,
    pub layout: u8,
    pub keys: Keys,
    pub output: Unit,
}

struct Gate {
    address: Address,
    lease: Lease,
}

pub struct Control {
    focus: Focus,
    gate: Arc<Gate>,
}
impl Control {
    pub fn update(&self, focused: bool) -> bool {
        self.focus.update(focused) && self.gate.lease.valid()
    }
}

/// Consume on the same physical worker that reported both units. Queued
/// work cannot outlive its UI grant and cannot arm a replacement device.
pub struct Ticket {
    gate: Arc<Gate>,
    buttons: Buttons,
    output: Unit,
}
impl Drop for Ticket {
    fn drop(&mut self) {
        self.gate.lease.cancel();
    }
}

struct Command {
    gate: Arc<Gate>,
    response: Response,
}

#[derive(Clone)]
pub(super) struct Marker {
    command: Arc<Command>,
    // Filled on the physical worker only, never sent back to the feed.
    destination: Option<Unit>,
}
impl std::fmt::Debug for Marker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Reactive")
    }
}

#[derive(Default)]
pub(super) struct Slot {
    pub(super) eligible: bool,
    gate: Weak<Gate>,
    current: Option<Arc<Command>>,
}
impl Drop for Slot {
    fn drop(&mut self) {
        self.stop();
    }
}
impl Slot {
    fn stop(&mut self) {
        if let Some(gate) = self.gate.upgrade() {
            gate.lease.cancel();
        }
        self.gate = Weak::new();
        self.current = None;
    }
    pub(super) fn address(&self) -> Option<Address> {
        let command = self.current.as_ref()?;
        command.gate.lease.valid().then_some(command.gate.address)
    }
    pub(super) fn replaced(&mut self, address: Address) {
        if let Some(current) = self.address()
            && address.0 == current.0
            && (address.1.is_none() || current.1 == address.1)
        {
            self.stop();
        }
    }
}

impl State {
    fn permits(&self, client: &Client, address: Address) -> bool {
        let policy = self.rules.get(&client.title).copied().unwrap_or_default();
        self.listening
            && client.reactive.eligible
            && !policy.paused
            && (client.registered & !policy.excluded & address.0.bit()) != 0
            && address
                .1
                .is_some_and(|model| self.inventory.count(&[model]) == 1)
    }

    pub(super) fn check_reactive(&self) {
        for client in self.clients.values() {
            if let Some(gate) = client.reactive.gate.upgrade()
                && !self.permits(client, gate.address)
            {
                gate.lease.cancel();
            }
        }
    }
}

impl Feed {
    /// The permission is tied to the current registration and foreground
    /// window. No hardware or operating system input is accessed here.
    pub fn allow_reactive(&self, route: &Route, focused: bool) -> Result<(Control, Ticket)> {
        let focus = Focus::begin(focused)?;
        let buttons = Buttons::review(route.source, route.layout, &route.keys)?;
        let pid = route.output.pid;
        let address = Address(destination(pid).context(INPUT_REVIEW)?, Some(pid));
        let mut state = self.state();
        let client = state.clients.get(&route.session).context(INPUT_REVIEW)?;
        ensure!(
            !route.output.bluetooth && state.permits(client, address),
            INPUT_REVIEW
        );
        for client in state.clients.values_mut() {
            client.reactive.stop();
        }
        let gate = Arc::new(Gate {
            address,
            lease: focus.lease(),
        });
        state.clients.get_mut(&route.session).unwrap().reactive.gate = Arc::downgrade(&gate);
        Ok((
            Control {
                focus,
                gate: gate.clone(),
            },
            Ticket {
                gate,
                buttons,
                output: route.output,
            },
        ))
    }
}

impl Client {
    pub(super) fn start_response(
        &mut self,
        target: Address,
        response: Response,
    ) -> Option<Address> {
        let gate = self.reactive.gate.upgrade()?;
        let address = gate.address;
        if !gate.lease.valid()
            || target.0 != address.0
            || target.1.is_some() && target.1 != address.1
            || response.partial() && !self.frames.contains_key(&target)
        {
            return None;
        }
        self.reactive.current = Some(Arc::new(Command { gate, response }));
        Some(address)
    }

    /// Publish an unlit background with an opaque command. Color changes
    /// in response to a press are drawn only on a private worker copy.
    pub(super) fn reactive_frame(
        &self,
        owner: u64,
        allowed: u8,
        frames: &mut BTreeMap<Address, Paint>,
        now: Instant,
    ) {
        let Some(address) = self.reactive.address() else {
            return;
        };
        if allowed & address.0.bit() == 0 {
            return;
        }
        let command = self.reactive.current.as_ref().unwrap();
        let base = if command.response.partial() {
            // A patch needs this client's own complete mouse frame.
            let Some(canvas) = self
                .frames
                .get(&address)
                .or_else(|| self.frames.get(&Address(address.0, None)))
            else {
                return;
            };
            Some(canvas.sample(now))
        } else {
            None
        };
        let Some(frame) = command.response.background(address.0, base.as_deref()) else {
            return;
        };
        let mut paint = Paint::new(owner, Arc::new(frame));
        paint.reactive = Some(Marker {
            command: command.clone(),
            destination: None,
        });
        address.publish(frames, paint);
    }
}

impl Paint {
    /// The worker must filter every response, including paints belonging
    /// to a different physical editor with the same product ID.
    pub fn reactive(&self) -> bool {
        self.reactive.is_some()
    }
    /// Reject an unrendered service snapshot, an old worker copy retained
    /// by a panel or a frame sent to any substitute USB attachment.
    pub(crate) fn can_paint(&self, pid: u16, arrival: Option<Unit>) -> bool {
        self.reactive.as_ref().is_none_or(|m| {
            m.destination
                .is_some_and(|dest| dest.pid == pid && arrival == Some(dest))
                && m.command.gate.lease.valid()
        })
    }
}

/// No reader until both a current client command and a matching approved
/// output are visible. Only one expiring fade is kept on the device worker.
pub struct Player {
    ticket: Ticket,
    reader: Option<Presses>,
    last: Option<Instant>,
    command: Option<Weak<Command>>,
}

impl Player {
    pub fn new(ticket: Ticket) -> Self {
        Self {
            ticket,
            reader: None,
            last: None,
            command: None,
        }
    }
    pub fn valid(&self, allow: impl Fn(Unit) -> bool) -> bool {
        self.ticket.gate.lease.valid()
            && allow(self.ticket.output)
            && allow(self.ticket.buttons.unit())
    }
    pub fn started(&self) -> bool {
        self.command.is_some()
    }
    pub fn render(
        &mut self,
        pid: u16,
        paint: &mut Paint,
        allow: impl Fn(Unit) -> bool,
    ) -> Result<()> {
        self.render_at(pid, paint, allow, Instant::now)
    }

    fn render_at(
        &mut self,
        pid: u16,
        paint: &mut Paint,
        allow: impl Fn(Unit) -> bool,
        now: impl FnOnce() -> Instant,
    ) -> Result<()> {
        let marker = paint.reactive.as_mut().context(STOPPED)?;
        let command = &marker.command;
        ensure!(
            marker.destination.is_none()
                && Arc::ptr_eq(&command.gate, &self.ticket.gate)
                && self.ticket.output.pid == pid
                && self.valid(&allow),
            STOPPED
        );
        if self.reader.is_none() {
            ensure!(!crate::TEST_SUPPORT, STOPPED);
            self.reader = Some(self.ticket.buttons.open(&self.ticket.gate.lease, &allow)?);
        }
        if !self
            .command
            .as_ref()
            .is_some_and(|prior| std::ptr::eq(prior.as_ptr(), Arc::as_ptr(command)))
        {
            self.last = None;
            self.command = Some(Arc::downgrade(command));
        }
        let pressed = self.reader.as_mut().unwrap().sample()?;
        ensure!(self.valid(allow), STOPPED);
        let now = now();
        if pressed {
            self.last = Some(now);
        }
        if let Some(at) = self.last {
            let age = now.saturating_duration_since(at);
            if let Some(frame) = command.response.draw(&paint.frame, age) {
                paint.frame = Arc::new(frame);
            } else {
                self.last = None;
            }
        }
        marker.destination = Some(self.ticket.output);
        Ok(())
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn simulate(&mut self, press: impl FnMut() -> Result<bool> + 'static) {
        self.reader = Some(Presses::simulated(press));
    }
}
