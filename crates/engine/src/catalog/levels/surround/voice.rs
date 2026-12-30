//! Foreground mic monitoring. The route is ephemeral and cannot come from a
//! profile, an imported shortcut or a previously selected default device.
use super::super::{Channel, Flow, PRODUCTS, binding};
use super::{Route, backend, outputs};
use anyhow::{Context, Result, ensure};

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    pub eq: [i8; 10],
    pub hz: [u16; 10],
    pub denoise: u8,
    pub clarity: u8,
    pub normalize: u8,
    /// None bypasses the gate. Zero is the lowest enabled threshold.
    pub gate: Option<u8>,
}
impl Plan {
    pub(super) fn valid(&self) -> bool {
        [
            self.denoise,
            self.clarity,
            self.normalize,
            self.gate.unwrap_or_default(),
        ]
        .iter()
        .all(|v| *v <= 100)
            && self
                .eq
                .iter()
                .zip(self.hz)
                .all(|(v, h)| (-12..=12).contains(v) && (*v == 0 || (20..=20000).contains(&h)))
    }
}
pub fn supported(pid: u16) -> bool {
    PRODUCTS.get(&pid).is_some_and(|p| {
        p.variant != "Other"
            && matches!(p.family, "Audio" | "Earbuds" | "Audio earphones")
            && !matches!(p.model, 1389 | 1459 | 1465 | 2644 | 4130)
            && (binding(p, Flow::Capture)
                .is_some_and(|b| b.tab == "Mic" && b.group == "Microphone")
                || crate::catalog::microphone::known(pid))
    })
}
pub fn route(pid: u16, input: &Channel, output: outputs::Key) -> Route {
    Route {
        rear: Some(output),
        ..input_route(pid, input)
    }
}
pub fn input_route(pid: u16, input: &Channel) -> Route {
    Route {
        pid,
        source: Some(outputs::key(&input.id)),
        ..Route::default()
    }
}
pub(super) fn ready(r: Route, list: &outputs::List) -> bool {
    supported(r.pid)
        && r.front.is_none()
        && r.source.is_some()
        && list
            .available
            .iter()
            .any(|o| o.pid == Some(r.pid) && Some(o.key) == r.rear)
}
#[derive(Debug, PartialEq)]
pub(super) struct Input {
    pub name: String,
    #[cfg(target_os = "linux")]
    pub index: Option<u32>,
}
fn choose(r: Route, inputs: Vec<Channel>) -> Result<Channel> {
    let mut selected = inputs
        .into_iter()
        .filter(|c| Some(outputs::key(&c.id)) == r.source);
    let ch = selected.next().context("The microphone disconnected.")?;
    ensure!(selected.next().is_none(), "Choose one microphone.");
    ensure!(ch.muted != Some(true), "Unmute the microphone first.");
    Ok(ch)
}
pub(super) fn resolve(r: Route) -> Result<Input> {
    let ch = choose(r, backend::list(r.pid, Flow::Capture)?)?;
    input(&ch.id)
}
fn input(channel: &str) -> Result<Input> {
    #[cfg(windows)]
    let name = channel.rsplit_once('|').map(|(_, id)| id);
    #[cfg(target_os = "macos")]
    let name = channel.split_once(':').map(|(_, uid)| uid);
    #[cfg(target_os = "linux")]
    let (index, name) = {
        let (prefix, order) = channel.rsplit_once(':').context("Invalid channel list")?;
        ensure!(!order.is_empty(), "Missing microphone channels");
        let (prefix, id) = prefix.rsplit_once(':').context("Invalid source")?;
        ensure!(
            id.starts_with("alsa_input.") && !id.ends_with(".monitor"),
            "Choose a hardware microphone."
        );
        // The native PipeWire backend's final number is an object serial,
        // not a Pulse source index. Resolve that exact source by name.
        let index = if prefix.starts_with("pipewire:") {
            None
        } else {
            Some(
                prefix
                    .rsplit_once(':')
                    .context("Invalid source index")?
                    .1
                    .parse::<u32>()?,
            )
        };
        (index, Some(id))
    };
    let name = name
        .filter(|s| !s.is_empty())
        .context("Microphone ID unavailable")?
        .to_owned();
    Ok(Input {
        name,
        #[cfg(target_os = "linux")]
        index,
    })
}
#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn pipewire_serial_cannot_be_used_as_a_pulse_source_index() -> Result<()> {
        let pulse = input("/sys/devices/usb:2:15:alsa_input.usb-Razer.mono:mono")?;
        let native = input(
            r#"pipewire:/sys/devices/usb:2:48:7254893010:alsa_input.usb-Razer.mono:["MONO"]"#,
        )?;
        assert_eq!(pulse.name, native.name);
        assert_eq!(pulse.index, Some(15));
        assert_eq!(native.index, None);
        assert!(input("pipewire:usb:2:3:4:alsa_output.usb-Razer.monitor:mono").is_err());
        assert!(input("pipewire:usb:2:3:4:alsa_input.usb-Razer.monitor:mono").is_err());
        assert!(input("usb:2:3:virtual.input:mono").is_err());
        Ok(())
    }

    #[test]
    fn microphone_must_be_selected_unique_unmuted_and_still_connected() {
        let ch = Channel {
            id: "chosen".into(),
            label: "Mic".into(),
            levels: vec![0.5],
            muted: Some(false),
        };
        let r = route(1398, &ch, [7; 32]);
        assert!(supported(1398));
        assert!(!supported(1459));
        assert!(choose(r, vec![]).is_err());
        assert!(choose(r, vec![ch.clone(), ch.clone()]).is_err());
        assert!(
            choose(
                r,
                vec![Channel {
                    muted: Some(true),
                    ..ch.clone()
                }]
            )
            .is_err()
        );
        assert!(
            choose(
                r,
                vec![Channel {
                    id: "default".into(),
                    ..ch.clone()
                }]
            )
            .is_err()
        );
        assert_eq!(choose(r, vec![ch.clone()]).unwrap(), ch);
    }
}
