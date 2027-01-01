use super::*;
use crate::dbus::property;
use std::collections::HashMap;
use zbus::{Connection, OwnedObjectPath as Path, Proxy};

const COLOR: &str = "org.freedesktop.ColorManager";
const DEVICE: &str = "org.freedesktop.ColorManager.Device";

async fn open() -> Result<Connection> {
    Ok(crate::dbus::connect(
        zbus::connection::Builder::address("unix:path=/run/dbus/system_bus_socket"),
        Duration::from_millis(800),
    )
    .await?)
}
async fn find<'a>(bus: &'a Connection, output: &str, embedded: bool) -> Result<Proxy<'a>> {
    let manager = Proxy::new(bus, COLOR, "/org/freedesktop/ColorManager", COLOR).await?;
    let devices: Vec<Path> = manager.call("GetDevicesByKind", &("display",)).await?;
    let mut found = None;
    for path in devices {
        let device = Proxy::new(bus, COLOR, path, DEVICE).await?;
        if property::<bool>(&device, "Embedded").await? != embedded
            || !property::<bool>(&device, "Enabled").await?
        {
            continue;
        }
        let data: HashMap<String, String> = property(&device, "Metadata").await?;
        if data.get("XRANDR_name").is_none_or(|n| n != output) {
            continue;
        }
        ensure!(found.is_none(), "Multiple color devices match this display");
        found = Some(device);
    }
    found.context("No color device for this screen")
}

async fn list(bus: &Connection, d: &Proxy<'_>) -> Result<Vec<(String, Path)>> {
    let items: Vec<Path> = property(d, "Profiles").await?;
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
        )
        .await?;
        let name: String = property(&p, "Filename").await?;
        ensure!(
            !name.is_empty() && !result.iter().any(|(n, _)| n == &name),
            "Unidentified or ambiguous color profile"
        );
        result.push((name, path));
    }
    Ok(result)
}
pub(super) fn read(output: &str, embedded: bool) -> Result<Profiles> {
    zbus::block_on(async {
        let bus = open().await?;
        let d = find(&bus, output, embedded).await?;
        let items = list(&bus, &d).await?;
        describe(&items)
    })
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
    zbus::block_on(async {
        let bus = open().await?;
        let d = find(&bus, output, embedded).await?;
        let items = list(&bus, &d).await?;
        ensure!(
            current.colors.as_ref().ok() == Some(&describe(&items)?),
            "Display configuration changed"
        );
        let (_, p) = items
            .into_iter()
            .find(|(n, _)| n == name)
            .context("Display profile is no longer available")?;
        Ok(d.call("MakeProfileDefault", &(p,)).await?)
    })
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
