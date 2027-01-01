use super::*;
use crate::dbus::property;
use std::collections::HashMap;
use zbus::{Connection, OwnedVariant, Proxy, fdo::DBusProxy};
pub(super) struct Player(Connection);

impl Player {
    pub(super) fn open() -> Result<Self> {
        let address =
            std::env::var("DBUS_SESSION_BUS_ADDRESS").context("No local media session bus")?;
        anyhow::ensure!(
            address
                .split(';')
                .all(|a| a.starts_with("unix:path=") || a.starts_with("unix:abstract=")),
            "Media information requires a local session bus"
        );
        Ok(Self(zbus::block_on(crate::dbus::connect(
            zbus::connection::Builder::address(address.as_str()),
            Duration::from_millis(1200),
        ))?))
    }
    pub(super) fn playing(&mut self) -> Result<String> {
        zbus::block_on(self.current_track())
    }
    async fn current_track(&self) -> Result<String> {
        let dbus = DBusProxy::new(&self.0).await?;
        let mut names = dbus.list_names().await?;
        names.retain(|s| s.starts_with("org.mpris.MediaPlayer2."));
        names.sort_unstable();
        for name in names.into_iter().take(16) {
            // Query the current unique owner so a vanishing player cannot
            // be auto-started by a properties request.
            let Ok(owner) = dbus.get_name_owner(name.into()).await else {
                continue;
            };
            let proxy = Proxy::new(
                &self.0,
                owner,
                "/org/mpris/MediaPlayer2",
                "org.mpris.MediaPlayer2.Player",
            )
            .await?;
            if property::<String>(&proxy, "PlaybackStatus")
                .await
                .ok()
                .as_deref()
                != Some("Playing")
            {
                continue;
            }
            let Ok(mut meta) = property::<HashMap<String, OwnedVariant>>(&proxy, "Metadata").await
            else {
                continue;
            };
            let title = meta
                .remove("xesam:title")
                .and_then(|v| String::try_from(v).ok())
                .unwrap_or_default();
            let artist = meta
                .remove("xesam:artist")
                .and_then(|v| Vec::<String>::try_from(v).ok())
                .unwrap_or_default()
                .join(", ");
            return Ok(track(&title, &artist));
        }
        Ok(String::new())
    }
}
