//! wlr-foreign-toplevel-management v2+ exposes fullscreen state, but no
//! trustworthy PID. It can drive a fullscreen rule, never a linked profile,
//! key recording or input. Ignore all application IDs and window titles.
use super::{Path, Publisher, REFRESH, REQUEST_TIMEOUT, View, connect};
use crate::wayland::Queue;
use anyhow::{Result, ensure};
use std::collections::HashMap;
use tokio::time::timeout;
use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle,
    backend::ObjectId,
    event_created_child,
    protocol::{wl_callback, wl_registry},
};
use wayland_protocols_wlr::foreign_toplevel::v1::client::{
    zwlr_foreign_toplevel_handle_v1::{self as window, ZwlrForeignToplevelHandleV1 as Handle},
    zwlr_foreign_toplevel_manager_v1::{self as manager, ZwlrForeignToplevelManagerV1 as Manager},
};

#[derive(Default)]
struct Observer {
    manager: Option<u32>,
    windows: HashMap<ObjectId, State>,
    stopped: bool,
    synced: bool,
}

#[derive(Default)]
struct State {
    pending: Option<Option<bool>>,
    active: Option<bool>,
}

fn active(bytes: &[u8]) -> Option<bool> {
    if !bytes.len().is_multiple_of(4) {
        return None;
    }
    let has = |state: window::State| {
        bytes
            .chunks_exact(4)
            .any(|b| b == (state as u32).to_ne_bytes())
    };
    (has(window::State::Activated) && !has(window::State::Minimized))
        .then(|| has(window::State::Fullscreen))
}

fn unique(states: impl Iterator<Item = Option<bool>>) -> Option<View> {
    let mut active = states.flatten();
    let full = active.next()?;
    active.next().is_none().then_some(View {
        pid: 0,
        id: None,
        fullscreen: Some(full),
    })
}

pub(super) async fn listen(path: &Path, source: &Publisher) -> Result<()> {
    let (socket, peer) = timeout(REQUEST_TIMEOUT, connect(path)).await??;
    let mut q = Queue::open(socket, Observer::default())?;
    loop {
        // A periodic display sync also distinguishes a static screen from
        // a stalled compositor. Wake immediately on real events.
        q.state.synced = false;
        q.bus.display().sync(&q.handle(), ());
        timeout(REQUEST_TIMEOUT, async {
            while !q.state.synced && !q.state.stopped {
                q.dispatch().await?;
            }
            Ok::<_, anyhow::Error>(())
        })
        .await??;
        ensure!(q.state.manager.is_some() && !q.state.stopped);
        source.publish(unique(q.state.windows.values().map(|s| s.active)), peer.uid);
        if let Ok(r) = timeout(REFRESH, q.dispatch()).await {
            r?;
            ensure!(!q.state.stopped);
        }
    }
}

impl Dispatch<wl_callback::WlCallback, ()> for Observer {
    fn event(
        this: &mut Self,
        _: &wl_callback::WlCallback,
        _: wl_callback::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        this.synced = true;
    }
}
impl Dispatch<wl_registry::WlRegistry, ()> for Observer {
    fn event(
        this: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global {
                name,
                interface,
                version,
            } if interface == Manager::interface().name && version >= 2 => {
                if this.manager.replace(name).is_some() {
                    this.stopped = true;
                } else {
                    registry.bind::<Manager, _, _>(name, 2, qh, ());
                }
            }
            wl_registry::Event::GlobalRemove { name } if this.manager == Some(name) => {
                this.stopped = true
            }
            _ => {}
        }
    }
}
impl Dispatch<Manager, ()> for Observer {
    fn event(
        this: &mut Self,
        _: &Manager,
        event: manager::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            manager::Event::Toplevel { toplevel } => {
                this.windows.insert(toplevel.id(), State::default());
            }
            manager::Event::Finished => this.stopped = true,
            _ => {}
        }
    }
    event_created_child!(Observer, Manager, [manager::EVT_TOPLEVEL_OPCODE => (Handle, ())]);
}
impl Dispatch<Handle, ()> for Observer {
    fn event(
        this: &mut Self,
        window: &Handle,
        event: window::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(state) = this.windows.get_mut(&window.id()) else {
            return;
        };
        match event {
            window::Event::State { state: bytes } => state.pending = Some(active(&bytes)),
            window::Event::Done => {
                if let Some(full) = state.pending.take() {
                    state.active = full
                }
            }
            window::Event::Closed => {
                this.windows.remove(&window.id());
                window.destroy();
            }
            _ => {}
        }
    }
}

#[test]
fn only_an_unambiguous_visible_foreground_can_drive_fullscreen() {
    let states = |n: &[u32]| active(&n.iter().flat_map(|s| s.to_ne_bytes()).collect::<Vec<_>>());
    assert_eq!(states(&[0, 2]), Some(false)); // maximized
    assert_eq!(states(&[1, 2, 3]), None); // minimized
    assert_eq!(states(&[3]), None);
    assert_eq!(active(&[2]), None);
    let full = unique([None, states(&[2, 3])].into_iter()).unwrap();
    assert_eq!((full.pid, full.id, full.fullscreen), (0, None, Some(true)));
    assert_eq!(unique([Some(true), Some(false)].into_iter()), None);
}
