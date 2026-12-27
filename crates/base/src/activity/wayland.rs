//! Read-only Wayland lighting signals on the existing rule worker. Never
//! consume WAYLAND_SOCKET, request an input device or change display power.
use super::{Activity, Duration};
use std::{cell::RefCell, collections::BTreeMap, time::Instant};
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum, delegate_noop,
    protocol::{wl_callback, wl_output, wl_registry, wl_seat},
};
use wayland_protocols::ext::idle_notify::v1::client::{
    ext_idle_notification_v1::{self, ExtIdleNotificationV1},
    ext_idle_notifier_v1::ExtIdleNotifierV1,
};
use wayland_protocols_wlr::output_power_management::v1::client::{
    zwlr_output_power_manager_v1::ZwlrOutputPowerManagerV1,
    zwlr_output_power_v1::{self, ZwlrOutputPowerV1},
};

mod local;
#[cfg(test)]
mod tests;

thread_local! {
    static SESSION: RefCell<Option<Session>> = const { RefCell::new(None) };
}

pub(super) fn stop() {
    SESSION.with_borrow_mut(|s| *s = None);
}

// Catalog rules and laptop power banks can stop independently of the
// dedicated lighting player. Drop their idle subscriptions once no one
// on this worker samples the desktop any more.
pub fn release_unused() {
    SESSION.with_borrow_mut(|s| {
        if s.as_ref()
            .and_then(|s| s.last)
            .is_some_and(|(t, _)| t.elapsed() > Duration::from_secs(3))
        {
            *s = None;
        }
    });
}

pub(super) fn sample() -> Activity {
    if crate::foreground::LINUX_SESSION.inherited_socket {
        return Activity::default();
    }
    SESSION.with_borrow_mut(|session| {
        let now = Instant::now();
        let until = now + Duration::from_millis(120);
        // Reconnect once on hotplug. Never carry "off" or an idle timer
        // across a change in compositor, output inventory or seats.
        for _ in 0..2 {
            if session.is_none() {
                *session = Session::connect(until);
            }
            let Some(s) = session else { break };
            if let Some(a) = s.read(until) {
                return a;
            }
            *session = None;
            if Instant::now() >= until {
                break;
            }
        }
        Activity::default()
    })
}

struct Session {
    conn: Connection,
    queue: EventQueue<State>,
    state: State,
    peer: local::Peer,
    last: Option<(Instant, Activity)>,
}

impl Session {
    fn connect(until: Instant) -> Option<Self> {
        let (socket, peer) = local::Peer::connect()?;
        let conn = Connection::from_socket(socket).ok()?;
        let queue = conn.new_event_queue();
        conn.display().get_registry(&queue.handle(), ());
        let mut session = Self {
            conn,
            queue,
            state: State::default(),
            peer,
            last: None,
        };
        session.sync(until)?;
        let state = &mut session.state;
        state.changed = false;
        if let Some((_, notifier)) = &state.notifier {
            for (&id, (seat, _)) in &state.seats {
                // One second is well below the shortest rule (one minute)
                // and avoids per-input notifications. Respect idle inhibitors.
                notifier.get_idle_notification(1000, seat, &session.queue.handle(), id);
            }
        }
        Some(session)
    }

    // EventQueue::roundtrip can block indefinitely on a stopped compositor.
    // Use one deadline for registry, initial notifications and all outputs.
    fn sync(&mut self, until: Instant) -> Option<()> {
        self.state.done = false;
        self.conn.display().sync(&self.queue.handle(), ());
        loop {
            self.queue.flush().ok()?;
            self.queue.dispatch_pending(&mut self.state).ok()?;
            if self.state.done {
                return Some(());
            }
            if Instant::now() >= until {
                return None;
            }
            if let Some(read) = self.queue.prepare_read() {
                local::readable(read.connection_fd(), until)?;
                read.read().ok()?;
            }
        }
    }

    fn read(&mut self, until: Instant) -> Option<Activity> {
        // Several devices can sample the same desktop in one worker tick.
        if let Some((at, a)) = self.last
            && at.elapsed() < Duration::from_millis(200)
        {
            return Some(a);
        }
        let mut queries = Vec::new();
        if let Some((_, manager)) = &self.state.manager {
            for (&id, output) in &mut self.state.outputs {
                output.off = None;
                queries.push(manager.get_output_power(&output.handle, &self.queue.handle(), id));
            }
        }
        self.sync(until)?;
        // wlroots can make the power object exclusive. Release every query
        // immediately, including failed ones, before sampling any other source.
        for query in queries {
            query.destroy();
        }
        self.queue.flush().ok()?;
        if self.state.changed {
            return None;
        }
        let display_off = if self.state.manager.is_some() {
            all_off(self.state.outputs.values().map(|o| o.off))
        } else {
            self.peer.display_off(&self.state.outputs, until)
        };
        let now = Instant::now();
        let idle = self.state.notifier.as_ref().and_then(|_| {
            self.state
                .seats
                .values()
                .map(|(_, since)| idle_time(*since, now))
                .min()
        });
        let a = Activity {
            idle,
            display_off,
            pointer: None,
        };
        self.last = Some((now, a));
        Some(a)
    }
}

fn idle_time(since: Option<Instant>, now: Instant) -> Duration {
    since.map_or(Duration::ZERO, |t| {
        now.saturating_duration_since(t) + Duration::from_secs(1)
    })
}

fn all_off(states: impl Iterator<Item = Option<bool>>) -> Option<bool> {
    // A single lit screen suffices to restore. Never black out a device
    // based on an empty inventory or a partial set of power-off events.
    let mut off = None;
    let mut unknown = false;
    for state in states {
        match state {
            Some(false) => return Some(false),
            Some(true) => off = Some(true),
            None => unknown = true,
        }
    }
    if unknown { None } else { off }
}

struct Output {
    handle: wl_output::WlOutput,
    name: Option<String>,
    off: Option<bool>,
}

#[derive(Default)]
struct State {
    outputs: BTreeMap<u32, Output>,
    seats: BTreeMap<u32, (wl_seat::WlSeat, Option<Instant>)>,
    manager: Option<(u32, ZwlrOutputPowerManagerV1)>,
    notifier: Option<(u32, ExtIdleNotifierV1)>,
    changed: bool,
    done: bool,
}

impl Dispatch<wl_registry::WlRegistry, ()> for State {
    fn event(
        s: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        q: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global {
                name,
                interface,
                version,
            } => {
                if interface == wl_output::WlOutput::interface().name {
                    let handle = registry.bind(name, version.min(4), q, name);
                    s.outputs.insert(
                        name,
                        Output {
                            handle,
                            off: None,
                            name: None,
                        },
                    );
                } else if interface == wl_seat::WlSeat::interface().name {
                    s.seats.insert(name, (registry.bind(name, 1, q, ()), None));
                } else if interface == ZwlrOutputPowerManagerV1::interface().name {
                    s.manager = Some((name, registry.bind(name, 1, q, ())));
                } else if interface == ExtIdleNotifierV1::interface().name {
                    s.notifier = Some((name, registry.bind(name, 1, q, ())));
                } else {
                    return;
                }
                s.changed = true;
            }
            wl_registry::Event::GlobalRemove { name } => {
                s.changed |= s.outputs.contains_key(&name)
                    || s.seats.contains_key(&name)
                    || s.manager.as_ref().is_some_and(|(n, _)| *n == name)
                    || s.notifier.as_ref().is_some_and(|(n, _)| *n == name);
            }
            _ => (),
        }
    }
}

impl Dispatch<wl_output::WlOutput, u32> for State {
    fn event(
        s: &mut Self,
        _: &wl_output::WlOutput,
        event: wl_output::Event,
        id: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_output::Event::Name { name } = event
            && let Some(output) = s.outputs.get_mut(id)
        {
            output.name = Some(name);
        }
    }
}

impl Dispatch<ZwlrOutputPowerV1, u32> for State {
    fn event(
        s: &mut Self,
        _: &ZwlrOutputPowerV1,
        event: zwlr_output_power_v1::Event,
        id: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use zwlr_output_power_v1::{Event, Mode};
        if let Some(output) = s.outputs.get_mut(id) {
            output.off = match event {
                Event::Mode {
                    mode: WEnum::Value(Mode::Off),
                } => Some(true),
                Event::Mode {
                    mode: WEnum::Value(Mode::On),
                } => Some(false),
                _ => None,
            };
        }
    }
}

impl Dispatch<ExtIdleNotificationV1, u32> for State {
    fn event(
        s: &mut Self,
        _: &ExtIdleNotificationV1,
        event: ext_idle_notification_v1::Event,
        id: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let Some((_, since)) = s.seats.get_mut(id) {
            *since = matches!(event, ext_idle_notification_v1::Event::Idled).then(Instant::now);
        }
    }
}

impl Dispatch<wl_callback::WlCallback, ()> for State {
    fn event(
        s: &mut Self,
        _: &wl_callback::WlCallback,
        _: wl_callback::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        s.done = true;
    }
}

delegate_noop!(State: ignore wl_seat::WlSeat);
delegate_noop!(State: ignore ExtIdleNotifierV1);
delegate_noop!(State: ignore ZwlrOutputPowerManagerV1);
