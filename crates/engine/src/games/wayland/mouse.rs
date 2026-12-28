//! Read the desktop's own pointer preferences on the Mouse Properties
//! worker. These are independent of DPI. Never infer a device from its
//! display name or use Xwayland's virtual core pointer.
use super::{Backend, Desktop, Endpoint, REQUEST_TIMEOUT, connect, ipc, shell};
use crate::{
    catalog::units::{self, Scope, Unit},
    launcher::properties::mouse_status::{self, MouseStatus},
};
use anyhow::{Result, ensure};
use std::{collections::HashMap, path::Path};
use zbus::{Connection, fdo::DBusProxy, zvariant::OwnedValue};

pub fn mouse_status(unit: Option<Unit>) -> MouseStatus {
    let session = &*crate::foreground::LINUX_SESSION;
    if crate::TEST_SUPPORT {
        return MouseStatus::default();
    }
    if !session.wayland {
        return mouse_status::read();
    }
    if session.inherited_socket {
        return MouseStatus::default();
    }
    match Backend::detect(false) {
        Some(
            b @ (Backend::Socket(Endpoint {
                desktop: Desktop::Sway,
                ..
            })
            | Backend::Shell(shell::Desktop::Plasma, _)),
        ) => unit
            .filter(|u| !u.bluetooth)
            .and_then(|u| device(u, b))
            .unwrap_or_default(),
        // GNOME has desktop-wide defaults. Other compositors may not
        // expose a reliable device ID or a per-pointer query.
        Some(Backend::Shell(shell::Desktop::Gnome, _)) | None => mouse_status::read(),
        _ => MouseStatus::default(),
    }
}

fn device(unit: Unit, backend: Backend) -> Option<MouseStatus> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()?;
    rt.block_on(async {
        tokio::time::timeout(REQUEST_TIMEOUT, read(unit, backend))
            .await
            .ok()?
            .ok()
    })
}

async fn read(unit: Unit, backend: Backend) -> Result<MouseStatus> {
    match backend {
        Backend::Socket(ep) if ep.desktop == Desktop::Sway => {
            // Sway only gives us the VID/PID. A second identical USB
            // arrival makes every matching pointer ambiguous.
            let current =
                || Scope::Unfiltered.run(|| units::unique_usb(unit.pid)).ok() == Some(unit);
            ensure!(current());
            let (_, peer) = connect(&ep.display).await?;
            let bytes = ipc::sway_inputs(peer.connect(&ep.command).await?).await?;
            ensure!(current());
            sway(&bytes, unit.pid)
        }
        Backend::Shell(shell::Desktop::Plasma, path) => plasma(&path, unit).await,
        _ => Ok(MouseStatus::default()),
    }
}

fn speed(v: f64) -> Option<String> {
    (-1.0..=1.0).contains(&v).then(|| format!("{v:.2}"))
}
fn sway(bytes: &[u8], pid: u16) -> Result<MouseStatus> {
    #[derive(serde::Deserialize)]
    struct Device {
        vendor: Option<u32>,
        product: Option<u32>,
        #[serde(rename = "type")]
        kind: Option<String>,
        libinput: Option<Settings>,
    }
    #[derive(serde::Deserialize)]
    struct Settings {
        accel_profile: Option<String>,
        accel_speed: Option<f64>,
        natural_scroll: Option<String>,
        send_events: Option<String>,
    }
    let devices: Vec<Device> = serde_json::from_slice(bytes)?;
    let mut matches = devices.into_iter().filter(|d| {
        d.vendor == Some(0x1532)
            && d.product == Some(u32::from(pid))
            && d.kind.as_deref() == Some("pointer")
    });
    let Some(s) = matches.next().and_then(|d| d.libinput) else {
        return Ok(MouseStatus::default());
    };
    ensure!(matches.next().is_none() && s.send_events.as_deref() == Some("enabled"));
    Ok(MouseStatus {
        speed: s.accel_speed.and_then(speed),
        natural_scroll: match s.natural_scroll.as_deref() {
            Some("enabled") => Some(true),
            Some("disabled") => Some(false),
            _ => None,
        },
        acceleration: match s.accel_profile.as_deref() {
            Some("flat") => Some("Flat"),
            Some("adaptive") => Some("Adaptive"),
            _ => None,
        },
        ..Default::default()
    })
}

type Properties = HashMap<String, OwnedValue>;
fn pointer(fields: &Properties, name: &str, pid: u16) -> Option<MouseStatus> {
    let flag = |k: &str| bool::try_from(fields.get(k)?).ok();
    if <&str>::try_from(fields.get("sysName")?).ok()? != name
        || u32::try_from(fields.get("vendor")?).ok()? != 0x1532
        || u32::try_from(fields.get("product")?).ok()? != u32::from(pid)
        || !flag("pointer")?
        || flag("touchpad")?
        || !flag("enabled")?
    {
        return None;
    }
    Some(MouseStatus {
        speed: flag("supportsPointerAcceleration")
            .filter(|b| *b)
            .and_then(|_| f64::try_from(fields.get("pointerAcceleration")?).ok())
            .and_then(speed),
        natural_scroll: flag("supportsNaturalScroll")
            .filter(|b| *b)
            .and_then(|_| flag("naturalScroll")),
        acceleration: match (
            flag("pointerAccelerationProfileFlat"),
            flag("pointerAccelerationProfileAdaptive"),
        ) {
            (Some(true), Some(false)) => Some("Flat"),
            (Some(false), Some(true)) => Some("Adaptive"),
            _ => None,
        },
        ..Default::default()
    })
}
async fn plasma(display: &Path, unit: Unit) -> Result<MouseStatus> {
    // KWin's libinput Device exports one D-Bus object per sysname.
    // No KWin script or input permissions required. Query the verified
    // compositor process directly, without activating any services.
    let events = units::sysfs::events(unit)?;
    ensure!(!events.is_empty() && events.len() <= 32);
    let (_, peer) = connect(display).await?;
    let bus = Connection::session().await?;
    let dbus = DBusProxy::new(&bus).await?;
    let shell = shell::Desktop::Plasma;
    let owner = shell.owner(&dbus, peer).await?;
    let mut found = None;
    for name in events.keys() {
        let path = format!("/org/kde/KWin/InputDevice/{name}");
        let result = bus
            .call_method(
                Some(owner.as_str()),
                path.as_str(),
                Some("org.freedesktop.DBus.Properties"),
                "GetAll",
                &("org.kde.KWin.InputDevice",),
            )
            .await;
        let reply = match result {
            Ok(v) => v,
            // A keyboard or vendor interface can be ignored by libinput.
            Err(zbus::Error::MethodError(n, _, _))
                if n.as_str() == "org.freedesktop.DBus.Error.UnknownObject" =>
            {
                continue;
            }
            Err(e) => return Err(e.into()),
        };
        let fields: Properties = reply.body().deserialize()?;
        if let Some(value) = pointer(&fields, name, unit.pid) {
            ensure!(found.is_none());
            found = Some(value);
        }
    }
    ensure!(shell.owner(&dbus, peer).await? == owner && events == units::sysfs::events(unit)?);
    Ok(found.unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sway_requires_one_exact_active_mouse_even_on_a_shared_receiver() -> Result<()> {
        let p = r#"{"type":"pointer","vendor":5426,"product":153,"libinput":{"send_events":"enabled","accel_speed":0.25,"accel_profile":"flat","natural_scroll":"disabled"}}"#;
        let k = p.replace("pointer", "keyboard");
        let other = p.replace("5426", "1234");
        let value = sway(format!("[{other},{p},{k}]").as_bytes(), 0x99)?;
        assert_eq!(value.speed.as_deref(), Some("0.25"));
        assert_eq!(value.acceleration, Some("Flat"));
        assert_eq!(value.natural_scroll, Some(false));
        assert!(sway(format!("[{p},{p}]").as_bytes(), 0x99).is_err());
        assert!(sway(format!("[{p}]").as_bytes(), 0x9a)?.speed.is_none());
        assert!(
            sway(
                format!("[{p}]").replace("enabled", "disabled").as_bytes(),
                0x99
            )
            .is_err()
        );
        let unsupported = p
            .replace("0.25", "20")
            .replace("flat", "unreported")
            .replace("disabled", "no");
        let v = sway(format!("[{unsupported}]").as_bytes(), 0x99)?;
        assert!(v.speed.is_none() && v.acceleration.is_none() && v.natural_scroll.is_none());
        Ok(())
    }

    #[test]
    fn plasma_checks_input_node_and_omits_unsupported_properties() {
        let mut p = Properties::from([
            ("sysName".into(), zbus::zvariant::Str::from("event8").into()),
            ("vendor".into(), 0x1532u32.into()),
            ("product".into(), 0x99u32.into()),
            ("pointer".into(), true.into()),
            ("touchpad".into(), false.into()),
            ("enabled".into(), true.into()),
            ("supportsPointerAcceleration".into(), true.into()),
            ("pointerAcceleration".into(), (-0.95f64).into()),
            ("pointerAccelerationProfileFlat".into(), false.into()),
            ("pointerAccelerationProfileAdaptive".into(), true.into()),
            ("supportsNaturalScroll".into(), true.into()),
            ("naturalScroll".into(), true.into()),
        ]);
        let v = pointer(&p, "event8", 0x99).unwrap();
        assert_eq!(v.speed.as_deref(), Some("-0.95"));
        assert_eq!(v.acceleration, Some("Adaptive"));
        assert_eq!(v.natural_scroll, Some(true));
        assert!(pointer(&p, "event9", 0x99).is_none());
        assert!(pointer(&p, "event8", 0x98).is_none());
        p.insert("pointerAcceleration".into(), f64::NAN.into());
        p.insert("supportsNaturalScroll".into(), false.into());
        p.insert("pointerAccelerationProfileFlat".into(), true.into());
        let v = pointer(&p, "event8", 0x99).unwrap();
        assert!(v.speed.is_none() && v.acceleration.is_none() && v.natural_scroll.is_none());
        p.insert("touchpad".into(), true.into());
        assert!(pointer(&p, "event8", 0x99).is_none());
        p.remove("touchpad");
        assert!(pointer(&p, "event8", 0x99).is_none());
    }
}
