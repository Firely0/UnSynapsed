//! Pulse metadata only. Use the local, owner-checked socket and stable
//! names for both defaults. Never open a stream or treat a monitor as a mic.
use super::Mutes;
use anyhow::Result;
use std::time::Duration;
pub(super) struct Audio {
    client: pulseaudio::Client,
    runtime: tokio::runtime::Runtime,
}
impl Audio {
    pub(super) fn new() -> Result<Self> {
        Ok(Self {
            client: crate::catalog::levels::surround::local_pulse()?,
            runtime: tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build()?,
        })
    }
    pub(super) fn changed(&self) -> bool {
        // The local protocol client has no subscription interface.
        false
    }
    pub(super) fn read(&mut self) -> Mutes {
        self.runtime.block_on(async {
            tokio::time::timeout(Duration::from_millis(350), read(&self.client))
                .await
                .ok()
                .flatten()
                .unwrap_or_default()
        })
    }
}
async fn read(client: &pulseaudio::Client) -> Option<Mutes> {
    let defaults = client.server_info().await.ok()?;
    let speaker = if let Some(name) = &defaults.default_sink_name {
        client
            .sink_info_by_name(name.clone())
            .await
            .ok()
            .filter(|s| &s.name == name)
            .map(|s| s.muted)
    } else {
        None
    };
    let mic = if let Some(name) = &defaults.default_source_name {
        client
            .source_info_by_name(name.clone())
            .await
            .ok()
            .filter(|s| {
                &s.name == name
                    && s.monitor_of_sink_index.is_none()
                    && s.monitor_of_sink_name.is_none()
            })
            .map(|s| s.muted)
    } else {
        None
    };
    let after = client.server_info().await.ok()?;
    (defaults.default_sink_name == after.default_sink_name
        && defaults.default_source_name == after.default_source_name)
        .then_some(Mutes { speaker, mic })
}
