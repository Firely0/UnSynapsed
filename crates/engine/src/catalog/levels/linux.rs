//! PulseAudio, PipeWire's Pulse server or native PipeWire. Connect only to this user's
//! local socket. Match a physical ALSA USB adapter or verified Blade port.
//! A microphone shortcut targets the default physical ALSA input.
use super::*;
use anyhow::bail;
use serde_json::Value;
use std::{
    io::Read,
    os::unix::fs::{FileTypeExt, MetadataExt},
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const NORMAL: f32 = 65536.;
#[path = "pipewire.rs"]
mod pipewire;
pub(super) use pipewire::clients;

pub(super) fn local_socket(relative: &str) -> Result<String> {
    let uid = unsafe { libc::geteuid() };
    let root = std::env::var("XDG_RUNTIME_DIR")
        .ok()
        .filter(|s| Path::new(s).is_absolute())
        .unwrap_or_else(|| format!("/run/user/{uid}"));
    let socket = format!("{root}/{relative}");
    let server = std::fs::symlink_metadata(&socket)?;
    ensure!(
        server.file_type().is_socket() && server.uid() == uid,
        "Unsupported audio socket"
    );
    Ok(socket)
}

pub(super) fn socket() -> Result<String> {
    local_socket("pulse/native").context("No local pipewire-pulse or PulseAudio service")
}
fn pactl(args: &[&str]) -> Result<Vec<u8>> {
    let socket = socket()?;
    run_mixer(
        unsynapsed_base::launcher::child_command("/usr/bin/pactl")
            .arg(format!("--server=unix:{socket}"))
            .arg("--format=json")
            .args(args),
    )
}
pub(super) fn run_mixer(command: &mut Command) -> Result<Vec<u8>> {
    let mut child = command
        .env_remove("PULSE_SERVER")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| {
            format!(
                "Cannot run {} to adjust system audio",
                command.get_program().to_string_lossy()
            )
        })?;
    let pipe = child.stdout.take().expect("requested piped stdout");
    const LIMIT: u64 = 16 * 1024 * 1024;
    let output = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        pipe.take(LIMIT + 1).read_to_end(&mut bytes).map(|_| bytes)
    });
    let start = Instant::now();
    let status = loop {
        if let Ok(Some(status)) = child.try_wait() {
            break status;
        }
        if start.elapsed() > Duration::from_secs(3) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = output.join();
            bail!("Timed out waiting for the system mixer")
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let data = output
        .join()
        .map_err(|_| anyhow::anyhow!("Could not read audio levels"))??;
    ensure!(
        status.success() && data.len() <= LIMIT as usize,
        "The local mixer could not complete that request"
    );
    Ok(data)
}

pub(in crate::catalog) fn adapter(card: u32) -> Option<(u16, String)> {
    let path = Path::new("/sys/class/sound")
        .join(format!("card{card}/device"))
        .canonicalize()
        .ok()?;
    for parent in path.ancestors() {
        let Ok(vid) = std::fs::read_to_string(parent.join("idVendor")) else {
            continue;
        };
        let product = std::fs::read_to_string(parent.join("idProduct")).ok()?;
        if vid.trim() != "1532" {
            return None;
        }
        // A device number changes when the cable is pulled and reinserted.
        let dev = std::fs::read_to_string(parent.join("devnum"))
            .ok()?
            .trim()
            .parse::<u32>()
            .ok()?;
        let pid = u16::from_str_radix(product.trim(), 16).ok()?;
        if !crate::catalog::units::usb_parent(pid, parent) {
            return None;
        }
        return Some((pid, format!("{}:{dev}", parent.display())));
    }
    None
}
fn physical(card: u32, pid: u16) -> Option<String> {
    adapter(card).filter(|a| a.0 == pid).map(|a| a.1)
}
fn card_id(input: &Value) -> Option<u32> {
    let props = &input["properties"];
    // PipeWire's Pulse bridge may only expose the PCM card property.
    // Never pick a device if the available card identities disagree.
    let mut cards = ["alsa.card", "api.alsa.card", "api.alsa.pcm.card"]
        .into_iter()
        .filter_map(|key| props.get(key))
        .map(|card| match card.as_str() {
            Some(s) => s.parse().ok(),
            None => u32::try_from(card.as_u64()?).ok(),
        });
    let id = cards.next()??;
    cards.all(|v| v == Some(id)).then_some(id)
}
fn row(
    input: &Value,
    flow: Flow,
    identity: impl FnOnce(u32) -> Option<String>,
) -> Option<(String, u32, Channel)> {
    let card = card_id(input)?;
    let adapter = identity(card)?;
    let index = u32::try_from(input["index"].as_u64()?).ok()?;
    let name = input["name"].as_str()?;
    // Monitor sources and remapped/virtual devices often inherit props.
    if !name.starts_with(if flow == Flow::Playback {
        "alsa_output."
    } else {
        "alsa_input."
    }) || name.ends_with(".monitor")
    {
        return None;
    }
    let order = input["channel_map"].as_str()?;
    let map = input["volume"].as_object()?;
    let levels = order
        .split(',')
        .map(|channel| {
            let raw = map.get(channel.trim())?.get("value")?.as_u64()?;
            Some(raw as f32 / NORMAL)
        })
        .collect::<Option<Vec<_>>>()?;
    if !(1..=32).contains(&levels.len()) || levels.len() != map.len() {
        return None;
    }
    let id = format!("{adapter}:{index}:{name}:{order}");
    let label = input["description"]
        .as_str()
        .unwrap_or(name)
        .chars()
        .take(160)
        .collect();
    Some((
        adapter,
        index,
        Channel {
            usb: Default::default(),
            id,
            label,
            levels,
            muted: input["mute"].as_bool(),
        },
    ))
}
fn blade_row(
    entry: &Value,
    ports: &[(outputs::Key, surround::blade::Port)],
) -> Option<(String, u32, Channel)> {
    let name = entry["name"].as_str()?;
    let port = surround::blade::verified(ports, outputs::key(name))?;
    if !name.starts_with("alsa_output.pci-")
        || !port.pulse_name(entry["active_port"].as_str()?.as_bytes())
    {
        return None;
    }
    let (id, index, mut c) = row(entry, Flow::Playback, |card| Some(format!("blade:{card}")))?;
    c.id.push_str(&format!(":{port:?}"));
    Some((id, index, c))
}

fn query(pid: u16, flow: Flow) -> Result<Vec<(u32, Channel)>> {
    if pipewire::needed() {
        // A PipeWire node alone cannot prove which analog jack is active.
        if surround::blade::supported(pid) {
            return Ok(Vec::new());
        }
        return pipewire::query(pid, flow);
    }
    let ports = surround::blade::playback_ports(pid, flow)?;
    let scope = if flow == Flow::Playback {
        "sinks"
    } else {
        "sources"
    };
    let entries: Vec<Value> = serde_json::from_slice(&pactl(&["list", scope])?)?;
    let mut found = Vec::new();
    let mut physical_id = None;
    for entry in entries {
        let matched = match &ports {
            Some(ports) => blade_row(&entry, ports),
            None => row(&entry, flow, |card| physical(card, pid)),
        };
        if let Some((id, index, channel)) = matched {
            ensure!(
                physical_id.as_ref().is_none_or(|previous| previous == &id),
                "Choose one USB audio device of this model"
            );
            physical_id = Some(id);
            found.push((index, channel));
        }
    }
    Ok(found)
}
pub(super) fn list(pid: u16, flow: Flow) -> Result<Vec<Channel>> {
    Ok(query(pid, flow)?.into_iter().map(|(_, c)| c).collect())
}
fn scaled_channels(levels: &[f32], new: u8) -> impl Iterator<Item = f32> {
    let max = levels.iter().copied().fold(0.0, f32::max);
    let scale = f32::from(new) / 100.;
    levels
        .iter()
        .map(move |v| if max > 0. { scale * (*v / max) } else { scale })
}
fn balanced(levels: &[f32], new: u8) -> Vec<String> {
    scaled_channels(levels, new)
        .map(|v| ((v * NORMAL).round() as u32).to_string())
        .collect()
}
pub(super) fn write(pid: u16, flow: Flow, edit: &Edit) -> Result<()> {
    let channels = query(pid, flow)?;
    let (index, actual) = channels
        .into_iter()
        .find(|(_, channel)| channel.id == edit.before.id)
        .context("Audio channel is no longer active")?;
    edit.verify(&actual)?;
    apply(index, &actual, flow, edit.change)
}

fn apply(index: u32, actual: &Channel, flow: Flow, change: Change) -> Result<()> {
    if actual.id.starts_with("pipewire:") {
        return pipewire::apply(index, &actual.levels, change);
    }
    let target = index.to_string();
    let output = flow == Flow::Playback;
    match change {
        Change::Mute(on) => {
            let op = if output {
                "set-sink-mute"
            } else {
                "set-source-mute"
            };
            pactl(&[op, &target, if on { "1" } else { "0" }])?;
        }
        Change::Volume(n) => {
            let op = if output {
                "set-sink-volume"
            } else {
                "set-source-volume"
            };
            let levels = balanced(&actual.levels, n);
            let mut args = vec![op, target.as_str()];
            args.extend(levels.iter().map(String::as_str));
            pactl(&args)?;
        }
    }
    Ok(())
}

fn default_input() -> Result<(u32, Channel)> {
    if pipewire::needed() {
        return pipewire::default_input();
    }
    let info: Value = serde_json::from_slice(&pactl(&["info"])?)?;
    let name = info["default_source_name"]
        .as_str()
        .context("No default microphone")?;
    let list: Vec<Value> = serde_json::from_slice(&pactl(&["list", "sources"])?)?;
    list.iter()
        .filter(|v| v["name"].as_str() == Some(name))
        .find_map(|v| row(v, Flow::Capture, |id| Some(id.to_string())))
        .map(|(_, i, c)| (i, c))
        .context("The default source is not a physical ALSA microphone")
}

pub(super) fn toggle_both() -> Result<bool> {
    if pipewire::needed() {
        return pipewire::toggle_both();
    }
    let read = |flow: Flow| -> Result<(String, bool)> {
        let id = default_endpoint(flow)?;
        ensure!(
            !id.is_empty()
                && !id.starts_with(['-', '@'])
                && !id.ends_with(".monitor")
                && !id.chars().any(|c| c.is_control() || c.is_whitespace()),
            "Select a physical audio input and output"
        );
        let list: Vec<Value> = serde_json::from_slice(&pactl(&[
            "list",
            if flow == Flow::Capture {
                "sources"
            } else {
                "sinks"
            },
        ])?)?;
        let before = list
            .iter()
            .find(|v| {
                v["name"].as_str() == Some(&id)
                    && v["properties"]["device.class"].as_str() != Some("monitor")
            })
            .and_then(|v| v["mute"].as_bool())
            .context("No mute control on this audio device")?;
        Ok((id, before))
    };
    let mic = read(Flow::Capture)?;
    let output = read(Flow::Playback)?;
    super::sync_mute(mic.1, output.1, |flow, mute| {
        let (op, before) = if flow == Flow::Playback {
            ("set-sink-mute", &output)
        } else {
            ("set-source-mute", &mic)
        };
        ensure!(read(flow)? == *before, "Default audio device changed");
        pactl(&[op, &before.0, if mute { "1" } else { "0" }])?;
        let (id, after) = read(flow)?;
        ensure!(id == before.0 && after == mute, "Could not confirm mute");
        Ok(())
    })
}
pub(super) fn microphone(action: MicAction) -> Result<Change> {
    let (index, before) = default_input()?;
    let change = action.desired(before.percent(), before.muted)?;
    apply(index, &before, Flow::Capture, change)?;
    let (_, after) = default_input()?;
    ensure!(
        before.id == after.id && after.matches(change),
        "Could not confirm microphone adjustment"
    );
    Ok(change)
}

fn default_endpoint(flow: Flow) -> Result<String> {
    let info: Value = serde_json::from_slice(&pactl(&["info"])?)?;
    Ok(info[match flow {
        Flow::Playback => "default_sink_name",
        Flow::Capture => "default_source_name",
    }]
    .as_str()
    .context("No default audio device")?
    .to_owned())
}
// Only identify the receiver here. Its physical headset state is unknown
// until a platform-specific, verified presence probe exists.
fn hs80_card(card: u32) -> bool {
    let Ok(path) = Path::new("/sys/class/sound")
        .join(format!("card{card}/device"))
        .canonicalize()
    else {
        return false;
    };
    for parent in path.ancestors() {
        let Ok(vid) = std::fs::read_to_string(parent.join("idVendor")) else {
            continue;
        };
        return vid.trim().eq_ignore_ascii_case("1b1c")
            && std::fs::read_to_string(parent.join("idProduct"))
                .is_ok_and(|pid| pid.trim().eq_ignore_ascii_case("0a97"));
    }
    false
}

pub(super) fn endpoints(flow: Flow) -> Result<outputs::Endpoints> {
    endpoints_with_receivers(flow, false).map(|(endpoints, _)| endpoints)
}

pub(super) fn automatic_endpoints(flow: Flow) -> Result<outputs::UnverifiedEndpoints> {
    endpoints_with_receivers(flow, true)
}

fn endpoints_with_receivers(
    flow: Flow,
    check_receivers: bool,
) -> Result<outputs::UnverifiedEndpoints> {
    if pipewire::needed() {
        return pipewire::endpoints_with_receivers(flow, check_receivers);
    }
    let rows: Vec<Value> = serde_json::from_slice(&pactl(&[
        "list",
        match flow {
            Flow::Playback => "sinks",
            Flow::Capture => "sources",
        },
    ])?)?;
    let mut receivers = std::collections::BTreeSet::new();
    let list = rows
        .into_iter()
        .filter_map(|row| {
            let name = row["name"].as_str()?;
            if (flow == Flow::Capture
                && (name.ends_with(".monitor")
                    || row["properties"]["device.class"].as_str() == Some("monitor")))
                || name.is_empty()
                || name.starts_with(['-', '@'])
                || name.chars().any(|c| c.is_control() || c.is_whitespace())
            {
                return None;
            }
            let label = outputs::node_description(name, row["description"].as_str());
            let card = name
                .starts_with(match flow {
                    Flow::Playback => "alsa_output.",
                    Flow::Capture => "alsa_input.",
                })
                .then(|| card_id(&row))
                .flatten();
            if check_receivers && card.is_some_and(hs80_card) {
                receivers.insert(name.to_owned());
            }
            let pid = card.and_then(adapter).map(|a| a.0);
            Some((name.to_owned(), label, pid))
        })
        .collect();
    Ok(((default_endpoint(flow)?, list), receivers))
}
pub(super) fn switch_endpoint(
    flow: Flow,
    current: &str,
    target: &str,
    before_write: impl Fn() -> Result<()>,
) -> Result<()> {
    if pipewire::needed() {
        return pipewire::switch_endpoint(flow, current, target, before_write);
    }
    let (active, devices) = endpoints(flow)?;
    ensure!(
        active == current && devices.iter().any(|(n, _, _)| n == target),
        "Audio devices changed."
    );
    before_write()?;
    pactl(&[
        match flow {
            Flow::Playback => "set-default-sink",
            Flow::Capture => "set-default-source",
        },
        target,
    ])?;
    Ok(())
}

// Pulse's physical-source sample rate is server-selected. Forcing a graph
// rate on PipeWire would also change unrelated playback devices.
pub(super) fn sampling(pid: u16, edit: Option<&rates::Edit>) -> Result<rates::Format> {
    ensure!(
        edit.is_none(),
        "The audio server controls the sampling rate on Linux."
    );
    if pipewire::needed() {
        return pipewire::sampling(pid);
    }
    let entries: Vec<Value> = serde_json::from_slice(&pactl(&["list", "sources"])?)?;
    let mut matched = None;
    for source in entries {
        let Some((_, _, c)) = row(&source, Flow::Capture, |card| physical(card, pid)) else {
            continue;
        };
        ensure!(
            matched.is_none(),
            "Choose one physical microphone of this model."
        );
        let spec = source["sample_specification"]
            .as_str()
            .context("Unknown microphone format")?;
        let hz = spec
            .split_whitespace()
            .find_map(|s| s.strip_suffix("Hz")?.parse::<u32>().ok())
            .context("No sampling rate on this channel")?;
        matched = Some(rates::Format {
            id: c.id,
            name: c.label,
            hz,
            supported: Vec::new(),
            signature: spec.as_bytes().to_vec(),
        });
    }
    matched.context("No physical USB microphone on this connection.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blade_volume_follows_only_verified_active_ports_and_rejects_jack_changes() {
        use surround::blade::Port::*;
        let name = "alsa_output.pci-0000_00_1f.3.analog-stereo";
        let key = outputs::key(name);
        let mut entry = serde_json::json!({"index":42,"name":name,"properties":{"alsa.card":"2"},
            "active_port":"analog-output-speaker","volume":{"mono":{"value":32768}},"channel_map":"mono","mute":false});
        let port = (key, Speakers);
        let (_, index, before) = blade_row(&entry, &[port]).unwrap();
        assert_eq!(
            (index, before.percent(), before.muted),
            (42, Some(50), Some(false))
        );
        for ports in [
            vec![],
            vec![(key, Headphones)],
            vec![port, (key, Headphones)],
            vec![port, ([3; 32], Speakers)],
        ] {
            assert!(blade_row(&entry, &ports).is_none());
        }
        entry["active_port"] = "analog-output-headphones".into();
        assert!(blade_row(&entry, &[port]).is_none());
        let (_, _, after) = blade_row(&entry, &[(key, Headphones)]).unwrap();
        assert!(
            Edit {
                before,
                change: Change::Mute(true)
            }
            .verify(&after)
            .is_err()
        );
    }

    #[test]
    fn pipewire_pcm_card_requires_an_unambiguous_physical_endpoint() {
        let mut row_data = serde_json::json!({
            "index":42,"name":"alsa_input.usb-Razer.mono",
            "properties":{"api.alsa.pcm.card":"3"},
            "volume":{"mono":{"value":32768}},"channel_map":"mono","mute":false
        });
        let physical = |card| (card == 3).then(|| "test".into());
        assert!(row(&row_data, Flow::Capture, physical).is_some());
        assert!(row(&row_data, Flow::Playback, physical).is_none());
        assert!(row(&row_data, Flow::Capture, |_| None).is_none());
        row_data["properties"]["api.alsa.card"] = 3.into();
        assert_eq!(card_id(&row_data), Some(3));
        row_data["properties"]["alsa.card"] = 4.into();
        assert!(row(&row_data, Flow::Capture, physical).is_none());
    }

    #[test]
    fn requires_physical_adapter_and_channel_order_preserves_balance() {
        let mut entry = serde_json::json!({"index":43,"name":"alsa_output.usb-Razer.stereo","properties":{"alsa.card":"3"},"volume":{"front-left":{"value":16384},"front-right":{"value":32768}},"channel_map":"front-right,front-left","mute":false});
        assert!(row(&entry, Flow::Playback, |_| None).is_none());
        let (_, index, c) = row(&entry, Flow::Playback, |card| {
            (card == 3).then(|| "test".into())
        })
        .unwrap();
        assert_eq!(index, 43);
        assert_eq!(c.percent(), Some(50));
        assert_eq!(balanced(&c.levels, 100), ["65536", "32768"]);
        assert_eq!(balanced(&[0., 0.], 50), ["32768", "32768"]);
        entry["name"] = "alsa_output.usb-Razer.monitor".into();
        for flow in [Flow::Playback, Flow::Capture] {
            assert!(row(&entry, flow, |_| Some("test".into())).is_none());
        }
    }
}
