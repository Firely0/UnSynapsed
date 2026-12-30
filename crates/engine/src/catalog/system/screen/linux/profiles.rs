use super::*;
use std::collections::HashMap;
use zbus::{
    blocking::{Connection, Proxy},
    zvariant::OwnedObjectPath as Path,
};

const COLOR: &str = "org.freedesktop.ColorManager";
const DEVICE: &str = "org.freedesktop.ColorManager.Device";

fn open() -> Result<Connection> {
    Ok(
        zbus::blocking::connection::Builder::address("unix:path=/run/dbus/system_bus_socket")?
            .method_timeout(Duration::from_millis(800))
            .build()?,
    )
}
fn find<'a>(bus: &'a Connection, output: &str, embedded: bool) -> Result<Proxy<'a>> {
    let manager = Proxy::new(bus, COLOR, "/org/freedesktop/ColorManager", COLOR)?;
    let devices: Vec<Path> = manager.call("GetDevicesByKind", &("display",))?;
    let mut found = None;
    for path in devices {
        let device = Proxy::new(bus, COLOR, path, DEVICE)?;
        if device.get_property::<bool>("Embedded")? != embedded
            || !device.get_property::<bool>("Enabled")?
        {
            continue;
        }
        let data: HashMap<String, String> = device.get_property("Metadata")?;
        if data.get("XRANDR_name").is_none_or(|n| n != output) {
            continue;
        }
        ensure!(found.is_none(), "Multiple color devices match this display");
        found = Some(device);
    }
    found.context("No color device for this screen")
}

fn list(bus: &Connection, d: &Proxy<'_>) -> Result<Vec<(String, Path)>> {
    let items: Vec<Path> = d.get_property("Profiles")?;
    ensure!(
        !items.is_empty() && items.len() <= 64,
        "No active display profiles"
    );
    let mut result = vec![];
    for path in items {
        let p = Proxy::new(
            bus,
            COLOR,
            path.clone(),
            "org.freedesktop.ColorManager.Profile",
        )?;
        let name: String = p.get_property("Filename")?;
        ensure!(
            !name.is_empty() && !result.iter().any(|(n, _)| n == &name),
            "Unidentified or ambiguous color profile"
        );
        result.push((name, path));
    }
    Ok(result)
}
pub(super) fn read(output: &str, embedded: bool) -> Result<Profiles> {
    let bus = open()?;
    let d = find(&bus, output, embedded)?;
    let items = list(&bus, &d)?;
    describe(&items)
}

// colord puts the active profile first. Record it before sorting the menu
// so a non-alphabetical default is still comparable at write time.
fn describe(items: &[(String, Path)]) -> Result<Profiles> {
    Profiles {
        current: items
            .first()
            .context("No active display profiles")?
            .0
            .clone(),
        names: items.iter().map(|(n, _)| n.clone()).collect(),
        read_only: None,
    }
    .normalize()
    .map_err(anyhow::Error::msg)
}

pub(super) fn select(output: &str, name: &str, embedded: bool, current: &Panel) -> Result<()> {
    let bus = open()?;
    let d = find(&bus, output, embedded)?;
    let items = list(&bus, &d)?;
    ensure!(
        current.colors.as_ref().ok() == Some(&describe(&items)?),
        "Display configuration changed"
    );
    let (_, p) = items
        .into_iter()
        .find(|(n, _)| n == name)
        .context("Display profile is no longer available")?;
    Ok(d.call("MakeProfileDefault", &(p,))?)
}

#[test]
fn alphabetical_order_does_not_replace_the_active_colord_profile() -> Result<()> {
    let entries = vec![
        ("Print.icc".into(), Path::try_from("/display/print")?),
        ("Native.icc".into(), Path::try_from("/display/native")?),
    ];
    let active = describe(&entries)?;
    assert_eq!(active.names, ["Native.icc", "Print.icc"]);
    assert_eq!(active.current, "Print.icc");
    Ok(())
}
