use super::*;
use std::collections::BTreeMap;
use x11rb::{
    connection::Connection as _,
    protocol::randr::{self, ConnectionExt, ModeFlag, ModeInfo, SetConfig},
    rust_connection::RustConnection,
};
mod canvas;
pub use canvas::wayland_canvas;
mod manufacturer;
mod mutter;
mod outputs;
mod profiles;
fn wayland() -> bool {
    crate::foreground::LINUX_SESSION.wayland
}

fn built_in(name: &str) -> bool {
    ["eDP", "LVDS", "DSI"].iter().any(|prefix| {
        name.strip_prefix(prefix).is_some_and(|end| {
            end.is_empty()
                || end
                    .trim_start_matches('-')
                    .split('-')
                    .all(|part| !part.is_empty() && part.bytes().all(|c| c.is_ascii_digit()))
        })
    })
}

fn rate(info: &ModeInfo) -> Option<u32> {
    let flags = u32::from(info.mode_flags);
    if flags & (u32::from(ModeFlag::INTERLACE) | u32::from(ModeFlag::DOUBLE_SCAN)) != 0 {
        return None;
    }
    let dots = u64::from(info.htotal) * u64::from(info.vtotal);
    let r = (u64::from(info.dot_clock) * 1000 + dots / 2).checked_div(dots)?;
    u32::try_from(r).ok()
}

struct Display {
    panel: Panel,
    name: String,
    config: u32,
    crtc: u32,
    state: randr::GetCrtcInfoReply,
    ids: BTreeMap<u32, u32>,
    conn: RustConnection,
}

type External = (String, [u8; 128]);
fn external(pid: u16) -> Result<Option<External>> {
    (pid == FAST)
        .then(|| crate::catalog::display::active_monitor(pid))
        .transpose()
}
pub(super) fn observed_rate(pid: u16) -> Result<u32> {
    if wayland() {
        return outputs::observed_rate(pid);
    }
    Ok(snapshot(pid, false)?.panel.rate)
}
fn screen(pid: u16) -> Result<Display> {
    snapshot(pid, true)
}
fn snapshot(pid: u16, color: bool) -> Result<Display> {
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _};
    let external = external(pid)?;
    let display = std::env::var("DISPLAY").unwrap_or_default();
    ensure!(
        crate::foreground::x11::local_display(&display),
        "Display control needs a local X11 session"
    );
    let (conn, which) = x11rb::connect(Some(&format!("unix/{display}")))?;
    let root = conn.setup().roots[which].root;
    let resources = conn.randr_get_screen_resources_current(root)?.reply()?;
    let config = resources.config_timestamp;
    let edid = if external.is_some() {
        let atom = conn.intern_atom(true, b"EDID")?.reply()?.atom;
        ensure!(atom != 0, "The display server has no monitor identity");
        Some(atom)
    } else {
        None
    };
    let mut target = None;
    let mut rects = Vec::new();
    for &id in &resources.outputs {
        let o = conn.randr_get_output_info(id, config)?.reply()?;
        ensure!(o.status == SetConfig::SUCCESS, "Display list changed");
        if o.connection != randr::Connection::CONNECTED || o.crtc == 0 {
            continue;
        }
        let state = conn.randr_get_crtc_info(o.crtc, config)?.reply()?;
        ensure!(state.status == SetConfig::SUCCESS, "Display layout changed");
        let name = String::from_utf8(o.name.clone())?;
        rects.push((state.x, state.y));
        if let (Some(atom), Some((_, expected))) = (edid, external.as_ref()) {
            if built_in(&name) {
                continue;
            }
            let value = conn
                .randr_get_output_property(id, atom, AtomEnum::INTEGER, 0, 32, false, false)?
                .reply()?;
            if value.format != 8 || value.data.as_slice() != expected {
                continue;
            }
        } else if !built_in(&name) {
            continue;
        }
        ensure!(
            target.is_none() && state.outputs == [id],
            "Multiple or mirrored displays"
        );
        target = Some((id, name, state, o));
    }
    let (id, name, state, o) = target.context("No matching active display")?;
    ensure!(
        rects.iter().filter(|&&p| p == (state.x, state.y)).count() == 1,
        "Turn off display mirroring first"
    );
    let mode = resources
        .modes
        .iter()
        .find(|m| m.id == state.mode)
        .context("Unknown current display mode")?;
    let active = rate(mode).context("No fixed refresh timing")?;
    let size = (mode.width.into(), mode.height.into());
    let mut ids = BTreeMap::new();
    for m in &resources.modes {
        if o.modes.contains(&m.id)
            && (m.width, m.height) == (mode.width, mode.height)
            && let Some(hz) = rate(m)
        {
            ids.entry(hz).or_insert(m.id);
        }
    }
    let key = format!(
        "{}:{id}:{}:{name}:{}:{}:{}:{:?}:{external:?}",
        root,
        o.crtc,
        state.x,
        state.y,
        u16::from(state.rotation),
        ids
    );
    let colors = if color {
        profiles::read(&name, pid != FAST)
            .map_err(|_| "No associated profiles from the system color manager.".into())
    } else {
        Err(String::new())
    };
    let panel = Panel {
        key,
        size,
        rates: ids.keys().copied().collect(),
        rate: active,
        signal: None,
        boe: color && manufacturer::boe(pid, &name),
        colors,
    }
    .normalize()?;
    Ok(Display {
        panel,
        name,
        config,
        crtc: o.crtc,
        state,
        ids,
        conn,
    })
}

impl Host for Desktop {
    fn panel(&self) -> Result<Panel> {
        if wayland() {
            return outputs::read(self.0);
        }
        Ok(screen(self.0)?.panel)
    }
    fn set_rate(&self, current: &Panel, target: u32) -> Result<()> {
        if wayland() {
            return outputs::change(self.0, current, target);
        }
        let d = screen(self.0)?;
        ensure!(
            current.same_screen(&d.panel) && d.panel.rate == current.rate,
            "Display changed"
        );
        let id = *d.ids.get(&target).context("Unsupported mode")?;
        let s = &d.state;
        let status = d
            .conn
            .randr_set_crtc_config(
                d.crtc,
                s.timestamp,
                d.config,
                s.x,
                s.y,
                id,
                s.rotation,
                &s.outputs,
            )?
            .reply()?
            .status;
        ensure!(
            status == SetConfig::SUCCESS,
            "X11 rejected the refresh rate"
        );
        Ok(())
    }
    fn set_profile(&self, current: &Panel, name: &str) -> Result<()> {
        if wayland() {
            return outputs::select(self.0, current, name);
        }
        let d = screen(self.0)?;
        ensure!(current == &d.panel, "The display changed");
        profiles::select(&d.name, name, self.0 != FAST, current)
    }
}

#[test]
fn embedded_display_names_and_fixed_timing() {
    assert!(built_in("eDP-1-1") && built_in("LVDS1"));
    assert!(!built_in("DP-1") && !built_in("HDMI-0") && !built_in("eDP-X"));
    let mut m = ModeInfo {
        htotal: 2200,
        vtotal: 1125,
        dot_clock: 148_500_000,
        ..Default::default()
    };
    assert_eq!(rate(&m), Some(60000));
    m.mode_flags = ModeFlag::INTERLACE;
    assert_eq!(rate(&m), None);
}
