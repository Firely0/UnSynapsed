//! Use Mutter's native display API in a GNOME Wayland session. A change
//! requires the complete layout, including the other outputs. Carry their
//! current modes, positions, rotations, scales and color flags through.
use super::{Panel, profiles};
use anyhow::{Context, Result, ensure};
use std::{
    collections::{BTreeMap, HashMap},
    time::Duration,
};
use zbus::{
    blocking::{Connection, Proxy},
    zvariant::OwnedValue,
};

type Props = HashMap<String, OwnedValue>;
type Id = (String, String, String, String);
type Mode = (String, i32, i32, f64, f64, Vec<f64>, Props);
type Monitor = (Id, Vec<Mode>, Props);
type Group = (i32, i32, f64, u32, bool, Vec<Id>, Props);
type State = (u32, Vec<Monitor>, Vec<Group>, Props);
type Config = (i32, i32, f64, u32, bool, Vec<(String, String, Props)>);

const IFACE: &str = "org.gnome.Mutter.DisplayConfig";

fn yes(p: &Props, name: &str) -> bool {
    p.get(name).and_then(|v| bool::try_from(v).ok()) == Some(true)
}
fn policy(mode: &Mode) -> &str {
    mode.6
        .get("refresh-rate-mode")
        .and_then(|s| <&str>::try_from(s).ok())
        .unwrap_or("fixed")
}

struct Layout {
    serial: u32,
    panel: Panel,
    connector: String,
    mode_ids: BTreeMap<u32, String>,
    index: usize,
    groups: Vec<Config>,
    properties: Props,
}
fn decode(
    (serial, displays, logical, settings): State,
    external: Option<&super::External>,
) -> Result<Layout> {
    ensure!(
        displays.len() <= 32 && logical.len() <= 32,
        "Too many displays"
    );
    ensure!(
        !displays.iter().any(|(_, _, p)| yes(p, "is-for-lease")),
        "Release leased displays first"
    );
    let mut properties = Props::new();
    let mut key = format!("gnome-{external:?}");
    if yes(&settings, "supports-changing-layout-mode") {
        let layout = settings.get("layout-mode").context("Missing layout mode")?;
        let value = u32::try_from(layout)?;
        properties.insert("layout-mode".into(), value.into());
        key.push_str(&format!("-{value}"));
    }
    let mut groups = vec![];
    let mut target = None;
    for (x, y, scale, rotation, primary, ids, _) in logical {
        let [id] = ids.as_slice() else {
            anyhow::bail!("Disable mirrored displays before changing the refresh rate")
        };
        let (_, modes, info) = displays
            .iter()
            .find(|(name, _, _)| name == id)
            .context("Missing a display")?;
        let mut current = modes.iter().filter(|m| yes(&m.6, "is-current"));
        let mode = current.next().context("No active display timing")?;
        ensure!(current.next().is_none(), "Ambiguous display timing");
        let mut flags = Props::new();
        if let Some(v) = info.get("is-underscanning") {
            flags.insert("underscanning".into(), bool::try_from(v)?.into());
        }
        if let Some(v) = info.get("color-mode") {
            flags.insert("color-mode".into(), u32::try_from(v)?.into());
        }
        let name = &id.0;
        key.push_str(&format!(
            "{id:?}-{x}-{y}-{scale}-{rotation}-{primary}-{}-{:?}-{:?}",
            policy(mode),
            info.get("color-mode"),
            info.get("is-underscanning")
        ));
        let embedded = yes(info, "is-builtin");
        let selected = if let Some((port, _)) = external {
            !embedded
                && id.1.eq_ignore_ascii_case("RZR")
                && (port == name || port.replacen("HDMI-A-", "HDMI-", 1) == *name)
        } else {
            embedded
        };
        if selected {
            ensure!(target.is_none(), "Multiple matching panels");
            let mut available = BTreeMap::new();
            for choice in modes.iter().filter(|m| {
                m.1 == mode.1
                    && m.2 == mode.2
                    && !yes(&m.6, "is-interlaced")
                    && m.3.is_finite()
                    && policy(m) == policy(mode)
                    && m.5.iter().any(|v| (*v - scale).abs() < 0.0001)
            }) {
                available
                    .entry((choice.3 * 1000.).round() as u32)
                    .or_insert(choice.0.clone());
            }
            let rate = (mode.3 * 1000.).round() as u32;
            ensure!(
                available.contains_key(&rate),
                "Unsupported current display timing"
            );
            available.insert(rate, mode.0.clone());
            key.push_str(&format!("-{available:?}"));
            target = Some((
                name.clone(),
                groups.len(),
                (u32::try_from(mode.1)?, u32::try_from(mode.2)?),
                rate,
                available,
            ));
        } else {
            key.push_str(&mode.0);
        }
        groups.push((
            x,
            y,
            scale,
            rotation,
            primary,
            vec![(name.clone(), mode.0.clone(), flags)],
        ));
    }
    let (connector, index, size, rate, mode_ids) =
        target.context("The selected display is inactive")?;
    let panel = Panel {
        key,
        size,
        rate,
        rates: mode_ids.keys().copied().collect(),
        colors: Err(String::new()),
        boe: false,
        signal: None,
    }
    .normalize()?;
    Ok(Layout {
        serial,
        panel,
        mode_ids,
        index,
        connector,
        groups,
        properties,
    })
}

fn bus() -> Result<Connection> {
    let addr = std::env::var("DBUS_SESSION_BUS_ADDRESS").context("Missing GNOME session")?;
    ensure!(
        addr.split(';')
            .all(|a| a.starts_with("unix:path=") || a.starts_with("unix:abstract=")),
        "A local desktop session is required"
    );
    Ok(zbus::blocking::connection::Builder::address(addr.as_str())?
        .method_timeout(Duration::from_millis(1500))
        .build()?)
}
fn display(bus: &Connection, pid: u16) -> Result<(Proxy<'_>, Layout)> {
    let proxy = Proxy::new(bus, IFACE, "/org/gnome/Mutter/DisplayConfig", IFACE)?;
    let data: State = proxy
        .call("GetCurrentState", &())
        .context("A GNOME Wayland or local X11 session is required")?;
    Ok((proxy, decode(data, super::external(pid)?.as_ref())?))
}
pub(super) fn observed_rate(pid: u16) -> Result<u32> {
    let bus = bus()?;
    let (_, layout) = display(&bus, pid)?;
    Ok(layout.panel.rate)
}
pub(super) fn read(pid: u16) -> Result<Panel> {
    let bus = bus()?;
    let (_, mut layout) = display(&bus, pid)?;
    layout.panel.boe = super::manufacturer::boe(pid, &layout.connector);
    layout.panel.colors = profiles::read(&layout.connector, pid != super::FAST)
        .map_err(|_| "No associated profiles from the system color manager.".into());
    Ok(layout.panel)
}
pub(super) fn change(pid: u16, current: &Panel, target: u32) -> Result<()> {
    let bus = bus()?;
    let (proxy, mut d) = display(&bus, pid)?;
    ensure!(
        current.same_screen(&d.panel) && current.rate == d.panel.rate,
        "Display layout changed"
    );
    let mode = d
        .mode_ids
        .remove(&target)
        .context("Unknown screen timing")?;
    d.groups[d.index].5[0].1 = mode;
    for method in [0u32, 1] {
        // Verify first. Temporary only. Mutter also checks the serial number.
        let _: () = proxy.call(
            "ApplyMonitorsConfig",
            &(d.serial, method, &d.groups, &d.properties),
        )?;
    }
    Ok(())
}
pub(super) fn select(pid: u16, current: &Panel, name: &str) -> Result<()> {
    let bus = bus()?;
    let (_, d) = display(&bus, pid)?;
    ensure!(
        current.same_screen(&d.panel) && current.rate == d.panel.rate,
        "Display configuration changed"
    );
    profiles::select(&d.connector, name, pid != super::FAST, current)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn monitor(built_in: bool) -> Monitor {
        let name = if built_in { "eDP-1" } else { "HDMI-1" };
        let id = (name.into(), "Vendor".into(), "Panel".into(), "0".into());
        let rates = [60, 120, 240].map(|n| {
            (
                format!("mode{n}"),
                1920,
                1080,
                n as f64,
                1.,
                vec![1., 1.5],
                Props::from([("is-current".into(), (n == 120).into())]),
            )
        });
        (
            id,
            rates.into(),
            Props::from([
                ("is-builtin".into(), built_in.into()),
                ("color-mode".into(), 1u32.into()),
            ]),
        )
    }
    #[test]
    fn monitor_checks_connector_vendor_and_clone_state() {
        let state = |vendor: &str, duplicate: bool| {
            let mut ext = monitor(false);
            ext.0.1 = vendor.into();
            let mut ids = vec![ext.0.clone()];
            if duplicate {
                ids.push(monitor(true).0);
            }
            (
                44,
                vec![ext],
                vec![(0, 0, 1., 0, true, ids, Props::new())],
                Props::new(),
            )
        };
        let profile = ("HDMI-A-1".into(), [3u8; 128]);
        assert!(decode(state("RZR", false), Some(&profile)).is_ok());
        assert!(decode(state("RZR", false), None).is_err());
        assert!(decode(state("RZR", true), Some(&profile)).is_err());
        assert!(decode(state("Unknown", false), Some(&profile)).is_err());
        assert!(decode(state("RZR", false), Some(&("DP-1".into(), profile.1))).is_err());
    }
    #[test]
    fn keeps_desktop_positions_rotations_and_color_settings() -> Result<()> {
        let primary = monitor(false);
        let secondary = monitor(true);
        let layout = vec![
            (0, 0, 1., 3, true, vec![primary.0.clone()], Props::new()),
            (
                1080,
                0,
                1.5,
                0,
                false,
                vec![secondary.0.clone()],
                Props::new(),
            ),
        ];
        let d = decode((33, vec![primary, secondary], layout, Props::new()), None)?;
        assert_eq!(d.panel.rates, [60000, 120000, 240000]);
        assert_eq!(d.panel.rate, 120000);
        assert_eq!(d.index, 1);
        assert_eq!(d.groups[1].0, 1080);
        assert_eq!(d.groups[0].3, 3);
        assert_eq!(u32::try_from(&d.groups[0].5[0].2["color-mode"])?, 1);
        assert_eq!(d.groups[0].5[0].1, "mode120");
        Ok(())
    }
}
