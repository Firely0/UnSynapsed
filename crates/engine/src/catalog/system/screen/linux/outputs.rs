//! Native, short-lived Wayland display sessions. Only switch between
//! advertised timings at the current resolution. Never use XWayland's
//! synthetic outputs or change the mode of an unverified monitor.
use super::{External, Panel, built_in, external, mutter, profiles};
use crate::wayland::{self, Queue};
use anyhow::{Context, Result, ensure};
use std::{
    collections::{BTreeMap, HashMap},
    time::Duration,
};
use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle,
    backend::ObjectId,
    protocol::{wl_callback, wl_registry},
};

mod plasma;
#[cfg(test)]
mod tests;
mod wlroots;

const CHANGED: &str = "Display layout changed";
const NO_BACKEND: &str = "This Wayland desktop does not expose display settings.";
const REFUSED: &str = "The desktop rejected this refresh rate.";
const TIME_LIMIT: Duration = Duration::from_secs(3);

#[derive(Default, Debug)]
struct Head {
    name: String,
    model: String,
    make: String,
    serial: String,
    edid: Option<[u8; 128]>,
    enabled: Option<bool>,
    position: Option<(i32, i32)>,
    transform: Option<i32>,
    scale: Option<f64>,
    adaptive: Option<u32>,
}

impl Head {
    fn matches(&self, external: Option<&External>) -> bool {
        if self.enabled != Some(true) {
            return false;
        }
        let Some((port, edid)) = external else {
            return built_in(&self.name);
        };
        // DRM already matched one Raptor and its monitor ID. Require the
        // same connector and, where the compositor supplies it, exact EDID.
        !built_in(&self.name)
            && !self.name.is_empty()
            && (port == &self.name || port.replacen("HDMI-A-", "HDMI-", 1) == self.name)
            && self.edid.as_ref().map_or_else(
                || {
                    self.make.eq_ignore_ascii_case("RZR")
                        || self
                            .make
                            .split_whitespace()
                            .next()
                            .is_some_and(|s| s.eq_ignore_ascii_case("Razer"))
                },
                |id| id == edid,
            )
    }
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
struct Mode {
    size: (i32, i32),
    refresh: i32,
}
impl Mode {
    fn valid(self) -> bool {
        (1..=131072).contains(&self.size.0)
            && (1..=131072).contains(&self.size.1)
            && (10_000..=1_000_000).contains(&self.refresh)
    }
}

fn timings<T: Clone>(modes: &HashMap<T, Mode>, active: Mode) -> Result<BTreeMap<u32, T>> {
    ensure!(active.valid(), "Unsupported current display timing");
    let mut available = BTreeMap::new();
    for (id, mode) in modes {
        if mode.valid() && mode.size == active.size {
            // The refresh selector cannot distinguish two modelines with
            // identical timings. Do not guess which mode to restore.
            available
                .entry(mode.refresh as u32)
                .and_modify(|v| *v = None)
                .or_insert(Some(id.clone()));
        }
    }
    let timings: BTreeMap<_, _> = available
        .into_iter()
        .filter_map(|(r, id)| Some((r, id?)))
        .collect();
    ensure!(
        timings.contains_key(&(active.refresh as u32)),
        "Ambiguous display timing"
    );
    Ok(timings)
}

#[derive(Default)]
struct Output {
    head: Head,
    modes: HashMap<ObjectId, Mode>,
    current: Option<ObjectId>,
    done: bool,
}
#[derive(Default)]
struct State {
    outputs: HashMap<ObjectId, Output>,
    plasma: Option<plasma::Manager>,
    wlroots: Option<wlroots::Manager>,
    serial: Option<u32>,
    invalid: bool,
    synced: bool,
    response: Option<bool>,
}

struct Selected {
    connector: String,
    panel: Panel,
    head: ObjectId,
    ids: BTreeMap<u32, ObjectId>,
}

fn validate<'a>(
    heads: impl Iterator<Item = &'a Head>,
    external: Option<&External>,
) -> Result<&'a Head> {
    let mut target = None;
    let mut names = std::collections::BTreeSet::new();
    let mut positions = std::collections::BTreeSet::new();
    for head in heads {
        if !head.enabled.context(CHANGED)? {
            continue;
        }
        ensure!(!head.name.is_empty() && names.insert(&head.name), CHANGED);
        ensure!(
            positions.insert(head.position.context(CHANGED)?),
            "Disable mirrored displays before changing the refresh rate"
        );
        if head.matches(external) {
            ensure!(target.is_none(), "Multiple matching panels");
            target = Some(head);
        }
    }
    target.context("The selected display is inactive")
}

impl State {
    fn output(&mut self, id: ObjectId) {
        if self.outputs.len() >= 32 || self.outputs.insert(id, Output::default()).is_some() {
            self.invalid = true;
        }
    }
    fn mode(&mut self, id: ObjectId, change: impl FnOnce(&mut Mode)) {
        if let Some(m) = self.outputs.values_mut().find_map(|o| o.modes.get_mut(&id)) {
            change(m);
        } else {
            self.invalid = true;
        }
    }
    fn select(&self, external: Option<&External>, compositor: i32) -> Result<Selected> {
        ensure!(
            !self.invalid && (self.plasma.is_some() ^ self.wlroots.is_some()),
            NO_BACKEND
        );
        if self.wlroots.is_some() {
            ensure!(self.serial.is_some(), CHANGED);
        } else {
            ensure!(self.outputs.values().all(|o| o.done), CHANGED);
        }
        let selected = validate(self.outputs.values().map(|o| &o.head), external)?;
        let (id, output) = self
            .outputs
            .iter()
            .find(|(_, o)| o.head.name == selected.name && o.head.enabled == Some(true))
            .context(CHANGED)?;
        let active = output
            .current
            .as_ref()
            .and_then(|id| output.modes.get(id))
            .copied()
            .context("No active display timing")?;
        let ids = timings(&output.modes, active)?;
        // Exclude the current refresh so the previous setting can be
        // restored. Object IDs are local to this one display connection.
        let layout = self
            .outputs
            .values()
            .filter(|o| o.head.enabled == Some(true))
            .map(|o| (&o.head.name, &o.head))
            .collect::<BTreeMap<_, _>>();
        let identity = format!(
            "{compositor}-{}-{layout:?}-{external:?}",
            self.plasma.is_some()
        );
        let key = ring::digest::digest(&ring::digest::SHA256, identity.as_bytes());
        let panel = Panel {
            key: format!("wayland-{key:?}"),
            size: (active.size.0 as u32, active.size.1 as u32),
            rate: active.refresh as u32,
            rates: ids.keys().copied().collect(),
            colors: Err(String::new()),
            boe: false,
            signal: None,
        }
        .normalize()?;
        Ok(Selected {
            connector: selected.name.clone(),
            panel,
            head: id.clone(),
            ids,
        })
    }
}

impl Dispatch<wl_registry::WlRegistry, ()> for State {
    fn event(
        state: &mut Self,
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
            } => match interface.as_str() {
                k if k == plasma::Manager::interface().name => {
                    state.invalid |= state
                        .plasma
                        .replace(registry.bind(name, 1, qh, ()))
                        .is_some();
                }
                k if k == plasma::Device::interface().name
                    && version >= 2
                    && state.outputs.len() < 32 =>
                {
                    let device: plasma::Device = registry.bind(name, version.min(7), qh, ());
                    state.output(device.id());
                }
                k if k == plasma::Device::interface().name => state.invalid = true,
                k if k == wlroots::Manager::interface().name => {
                    state.invalid |= state
                        .wlroots
                        .replace(registry.bind(name, version.min(4), qh, ()))
                        .is_some();
                }
                _ => {}
            },
            // This is a single snapshot. Stop even if the hotplug
            // preceded our apply request by just one dispatch.
            wl_registry::Event::GlobalRemove { .. } => state.invalid = true,
            _ => {}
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
        s.synced = true;
    }
}
type Desktop = Queue<State>;
async fn sync(q: &mut Desktop) -> Result<()> {
    q.state.synced = false;
    q.bus.display().sync(&q.handle(), ());
    while !q.state.synced {
        q.dispatch().await?;
        ensure!(!q.state.invalid, CHANGED);
    }
    Ok(())
}
async fn respond(q: &mut Desktop) -> Result<()> {
    while q.state.response.is_none() {
        q.dispatch().await?;
    }
    ensure!(q.state.response.take() == Some(true), REFUSED);
    Ok(())
}

async fn session(external: Option<&External>, change: Option<(&Panel, u32)>) -> Result<Selected> {
    let display = wayland::display().context(NO_BACKEND)?;
    let (socket, peer) = wayland::connect(&display).await?;
    let mut q = Queue::open(socket, State::default())?;
    sync(&mut q).await?;
    // The registry reply enqueued the output bindings. Wait for the
    // next barrier so the entire layout has arrived.
    sync(&mut q).await?;
    let before = q.state.select(external, peer.pid)?;
    if let Some((current, target)) = change {
        ensure!(
            current.same_screen(&before.panel) && current.rate == before.panel.rate,
            CHANGED
        );
        let mode = before.ids.get(&target).context("Unsupported mode")?;
        if q.state.plasma.is_some() {
            plasma::change(&mut q, &before.head, mode).await?;
        } else {
            wlroots::change(&mut q, &before.head, mode).await?;
        }
    }
    Ok(before)
}

fn inspect(pid: u16, change: Option<(&Panel, u32)>) -> Result<Selected> {
    ensure!(
        !crate::TEST_SUPPORT && !crate::foreground::LINUX_SESSION.inherited_socket,
        NO_BACKEND
    );
    let monitor = external(pid)?;
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            tokio::time::timeout(TIME_LIMIT, session(monitor.as_ref(), change))
                .await
                .context("The desktop did not respond in time.")?
        })
}
fn gnome() -> bool {
    [
        "XDG_CURRENT_DESKTOP",
        "XDG_SESSION_DESKTOP",
        "DESKTOP_SESSION",
    ]
    .iter()
    .filter_map(|name| std::env::var(name).ok())
    .find(|s| !s.is_empty())
    .is_some_and(|name| {
        name.split(':').any(|s| {
            matches!(
                s.to_ascii_lowercase().as_str(),
                "gnome"
                    | "gnome-classic"
                    | "budgie"
                    | "pantheon"
                    | "mutter"
                    | "ubuntu"
                    | "ubuntu-wayland"
                    | "pop"
            )
        })
    })
}
pub(super) fn observed_rate(pid: u16) -> Result<u32> {
    if gnome() {
        return mutter::observed_rate(pid);
    }
    Ok(inspect(pid, None)?.panel.rate)
}
pub(super) fn read(pid: u16) -> Result<Panel> {
    if gnome() {
        return mutter::read(pid);
    }
    let mut d = inspect(pid, None)?;
    d.panel.boe = super::manufacturer::boe(pid, &d.connector);
    d.panel.colors = profiles::read(&d.connector, pid != super::FAST)
        .map_err(|_| "No associated profiles from the system color manager.".into());
    Ok(d.panel)
}
pub(super) fn change(pid: u16, current: &Panel, target: u32) -> Result<()> {
    if current.key.starts_with("gnome-") {
        return mutter::change(pid, current, target);
    }
    inspect(pid, Some((current, target)))?;
    Ok(())
}
pub(super) fn select(pid: u16, current: &Panel, name: &str) -> Result<()> {
    if current.key.starts_with("gnome-") {
        return mutter::select(pid, current, name);
    }
    let d = inspect(pid, None)?;
    ensure!(
        current.same_screen(&d.panel) && current.rate == d.panel.rate,
        CHANGED
    );
    profiles::select(&d.connector, name, pid != super::FAST, current)
}
