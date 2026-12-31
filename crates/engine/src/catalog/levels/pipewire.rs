//! Native PipeWire fallback for desktops without pactl or pipewire-pulse.
//! Keep the node serial in every edit: numeric IDs are recycled on unplug.
use super::*;

pub(super) fn needed() -> bool {
    (!Path::new("/usr/bin/pactl").is_file() || socket().is_err())
        && local_socket("pipewire-0").is_ok()
}

fn run(tool: &str, args: &[&str]) -> Result<Vec<u8>> {
    let remote = local_socket("pipewire-0")?;
    run_mixer(
        unsynapsed_base::launcher::child_command(tool)
            .env("PIPEWIRE_REMOTE", remote)
            .args(args),
    )
}

fn graph() -> Result<Vec<Value>> {
    Ok(serde_json::from_slice(&run("/usr/bin/pw-dump", &["-N"])?)?)
}

pub(in crate::catalog::levels) fn clients(node: &str, flow: Flow) -> Result<Vec<String>> {
    attached(&graph()?, node, flow)
}

// Use one graph snapshot. PipeWire recycles IDs and either side of a
// link can disappear. Never infer a route from app or node labels.
// https://gitlab.freedesktop.org/pipewire/pipewire/-/blob/master/src/tools/pw-dump.c
fn attached(rows: &[Value], node: &str, flow: Flow) -> Result<Vec<String>> {
    let (class, stream, ours, peer) = match flow {
        Flow::Capture => (
            "Audio/Source",
            "Stream/Input/Audio",
            "output-node-id",
            "input-node-id",
        ),
        Flow::Playback => (
            "Audio/Sink",
            "Stream/Output/Audio",
            "input-node-id",
            "output-node-id",
        ),
    };
    let mut own = rows.iter().filter_map(|row| {
        let p = &row["info"]["props"];
        if row["type"] != "PipeWire:Interface:Node"
            || p["media.class"] != class
            || p["node.name"] != node
            || !(p["node.virtual"] == true || p["node.virtual"] == "true")
        {
            return None;
        }
        number(&row["id"])
    });
    let id = own
        .next()
        .filter(|_| own.next().is_none())
        .context("Audio devices changed")?;
    let linked = rows
        .iter()
        .filter_map(|row| {
            let info = &row["info"];
            if row["type"] != "PipeWire:Interface:Link"
                || info["state"] != "active"
                || number(&info[ours])? != id
            {
                return None;
            }
            number(&info[peer])
        })
        .collect::<std::collections::BTreeSet<_>>();
    Ok(rows
        .iter()
        .filter_map(|row| {
            let p = &row["info"]["props"];
            if row["type"] != "PipeWire:Interface:Node"
                || p["media.class"] != stream
                || !linked.contains(&number(&row["id"])?)
                || number(&p["application.process.id"]) == Some(std::process::id())
            {
                return None;
            }
            p["application.process.binary"]
                .as_str()
                .or_else(|| p["application.id"].as_str())
                .map(String::from)
        })
        .collect())
}

fn number(v: &Value) -> Option<u32> {
    v.as_str()
        .and_then(|s| s.parse().ok())
        .or_else(|| u32::try_from(v.as_u64()?).ok())
}

struct Node<'a> {
    index: u32,
    serial: u64,
    name: &'a str,
    label: &'a str,
    card: Option<u32>,
    params: &'a Value,
}

impl Node<'_> {
    fn channel(&self, identity: &str) -> Result<Channel> {
        let props = self.params["Props"]
            .as_array()
            .and_then(|a| a.iter().find(|p| p["channelVolumes"].is_array()))
            .context("PipeWire did not report channel volumes")?;
        let raw = props["channelVolumes"].as_array().unwrap();
        ensure!(
            (1..=32).contains(&raw.len()),
            "Invalid PipeWire channel count"
        );
        // SPA reports linear amplitude. wpctl and the system slider use a cubic scale.
        let levels = raw
            .iter()
            .map(|v| {
                let n = v
                    .as_f64()
                    .filter(|n| n.is_finite() && *n >= 0.)
                    .context("Invalid PipeWire channel volume")?;
                Ok(n.cbrt() as f32)
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Channel {
            usb: Default::default(),
            id: format!(
                "pipewire:{identity}:{}:{}:{}:{}",
                self.index, self.serial, self.name, props["channelMap"]
            ),
            label: self.label.chars().take(160).collect(),
            levels,
            muted: props["mute"].as_bool(),
        })
    }
}

fn nodes(rows: &[Value], flow: Flow) -> impl Iterator<Item = Node<'_>> {
    let (class, prefix) = match flow {
        Flow::Playback => ("Audio/Sink", "alsa_output."),
        Flow::Capture => ("Audio/Source", "alsa_input."),
    };
    rows.iter().filter_map(move |row| {
        let info = &row["info"];
        let props = &info["props"];
        if row["type"] != "PipeWire:Interface:Node" || props["media.class"] != class {
            return None;
        }
        let name = props["node.name"].as_str()?;
        if name.is_empty() || name.ends_with(".monitor") || name.chars().any(char::is_control) {
            return None;
        }
        let card = name
            .starts_with(prefix)
            .then(|| {
                number(&props["api.alsa.pcm.card"])
                    .or_else(|| number(&props["alsa.card"]))
                    .or_else(|| number(&props["api.alsa.card"]))
                    .or_else(|| {
                        let device = number(&props["device.id"])?;
                        let dev = rows.iter().find(|d| {
                            d["type"] == "PipeWire:Interface:Device"
                                && number(&d["id"]) == Some(device)
                        })?;
                        number(&dev["info"]["props"]["api.alsa.card"])
                    })
            })
            .flatten();
        Some(Node {
            index: number(&row["id"])?,
            serial: props["object.serial"].as_u64()?,
            name,
            label: props["node.description"].as_str().unwrap_or(name),
            card,
            params: &info["params"],
        })
    })
}

fn default(rows: &[Value], flow: Flow) -> Result<Node<'_>> {
    let key = match flow {
        Flow::Playback => "default.audio.sink",
        Flow::Capture => "default.audio.source",
    };
    let name = rows
        .iter()
        .find(|r| {
            r["type"] == "PipeWire:Interface:Metadata" && r["props"]["metadata.name"] == "default"
        })
        .and_then(|r| r["metadata"].as_array())
        .and_then(|entries| {
            entries
                .iter()
                .find(|m| m["subject"] == 0 && m["key"] == key)
        })
        .and_then(|m| m["value"]["name"].as_str())
        .context("No default device in WirePlumber")?;
    let mut active = nodes(rows, flow).filter(|n| n.name == name);
    let node = active
        .next()
        .context("The default audio endpoint is disconnected")?;
    ensure!(active.next().is_none(), "Ambiguous default audio device");
    Ok(node)
}

pub(super) fn query(pid: u16, flow: Flow) -> Result<Vec<(u32, Channel)>> {
    let rows = graph()?;
    let mut previous = None;
    let mut matches = Vec::new();
    for node in nodes(&rows, flow) {
        let Some(id) = node.card.and_then(|c| physical(c, pid)) else {
            continue;
        };
        ensure!(
            previous.as_ref().is_none_or(|s| s == &id),
            "Choose one USB audio device of this model"
        );
        matches.push((node.index, node.channel(&id)?));
        previous = Some(id);
    }
    Ok(matches)
}

fn volume_props(levels: &[f32], new: u8) -> Result<String> {
    let linear: Vec<_> = scaled_channels(levels, new).map(|v| v.powi(3)).collect();
    Ok(format!(
        "{{ channelVolumes: {} }}",
        serde_json::to_string(&linear)?
    ))
}

pub(super) fn apply(index: u32, levels: &[f32], change: Change) -> Result<()> {
    let (op, value) = match change {
        Change::Mute(on) => ("set-mute", u8::from(on).to_string()),
        Change::Volume(v) => {
            ensure!(v <= 100, "Choose a volume between 0 and 100%");
            // wpctl sets all channels equally. Use the same proportions as
            // the Pulse path when the user has adjusted their balance.
            if levels.windows(2).any(|pair| pair[0] != pair[1]) {
                run(
                    "/usr/bin/pw-cli",
                    &[
                        "set-param",
                        &index.to_string(),
                        "Props",
                        &volume_props(levels, v)?,
                    ],
                )?;
                return Ok(());
            }
            ("set-volume", format!("{v}%"))
        }
    };
    run("/usr/bin/wpctl", &[op, &index.to_string(), &value])?;
    Ok(())
}

pub(super) fn default_input() -> Result<(u32, Channel)> {
    let rows = graph()?;
    let node = default(&rows, Flow::Capture)?;
    let card = node.card.context("Choose a physical ALSA microphone")?;
    Ok((node.index, node.channel(&card.to_string())?))
}

pub(super) fn toggle_both() -> Result<bool> {
    let read = |flow| -> Result<(u32, u64, bool)> {
        let rows = graph()?;
        let node = default(&rows, flow)?;
        Ok((
            node.index,
            node.serial,
            node.channel("default")?
                .muted
                .context("No mute control on this audio device")?,
        ))
    };
    let mic = read(Flow::Capture)?;
    let out = read(Flow::Playback)?;
    sync_mute(mic.2, out.2, |flow, mute| {
        let before = if flow == Flow::Capture { mic } else { out };
        ensure!(read(flow)? == before, "Default audio device changed");
        apply(before.0, &[], Change::Mute(mute))?;
        ensure!(
            read(flow)? == (before.0, before.1, mute),
            "Could not confirm mute"
        );
        Ok(())
    })
}

pub(super) fn endpoints_with_receivers(
    flow: Flow,
    check_receivers: bool,
) -> Result<outputs::UnverifiedEndpoints> {
    let rows = graph()?;
    let current = default(&rows, flow)?;
    let mut receivers = std::collections::BTreeSet::new();
    let all = nodes(&rows, flow)
        .map(|n| {
            if check_receivers && n.card.is_some_and(hs80_card) {
                receivers.insert(n.name.to_owned());
            }
            (
                n.name.to_owned(),
                outputs::node_description(n.name, Some(n.label)),
                n.card.and_then(adapter).map(|a| a.0),
            )
        })
        .collect();
    Ok(((current.name.to_owned(), all), receivers))
}

pub(super) fn switch_endpoint(
    flow: Flow,
    current: &str,
    target: &str,
    before_write: impl Fn() -> Result<()>,
) -> Result<()> {
    let rows = graph()?;
    ensure!(
        default(&rows, flow)?.name == current,
        "Audio devices changed"
    );
    let mut selected = nodes(&rows, flow).filter(|n| n.name == target);
    let index = selected.next().context("Audio device disconnected")?.index;
    ensure!(selected.next().is_none(), "Ambiguous audio device");
    before_write()?;
    run("/usr/bin/wpctl", &["set-default", &index.to_string()])?;
    Ok(())
}

pub(super) fn sampling(pid: u16) -> Result<rates::Format> {
    let rows = graph()?;
    let mut matched = None;
    for node in nodes(&rows, Flow::Capture) {
        let Some(id) = node.card.and_then(|c| physical(c, pid)) else {
            continue;
        };
        ensure!(
            matched.is_none(),
            "Choose one physical microphone of this model."
        );
        let format = &node.params["Format"][0];
        let hz = number(&format["rate"]).context("No active capture format on this microphone")?;
        matched = Some(rates::Format {
            id: node.channel(&id)?.id,
            name: node.label.to_owned(),
            hz,
            supported: Vec::new(),
            signature: serde_json::to_vec(format)?,
        });
    }
    matched.context("No physical USB microphone on this connection.")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn app_audio_shows_only_direct_active_clients_in_the_selected_direction() {
        let app = |id: u32, class: &str, binary: &str| {
            json!({
                "id":id, "type":"PipeWire:Interface:Node", "info":{"props":{
                    "media.class": class, "application.process.binary": binary, "media.name":"private title"
                }}
            })
        };
        let cable = |class: &str| {
            json!({
                "id":8, "type":"PipeWire:Interface:Node", "info":{"props":{
                    "media.class":class, "node.virtual":true, "node.name":"unsynapsed.input.3"
                }}
            })
        };
        let link = |source: u32, sink: u32, state: &str| {
            json!({
                "type":"PipeWire:Interface:Link", "info":{
                    "output-node-id":source, "input-node-id":sink, "state":state
                }
            })
        };
        let mut rows = vec![
            cable("Audio/Source"),
            app(10, "Stream/Input/Audio", "call"),
            app(11, "Stream/Input/Audio", "muted"),
            app(12, "Stream/Output/Audio", "game"),
            app(13, "Stream/Input/Audio", "wrong"),
            link(8, 10, "active"),
            link(8, 11, "paused"),
            link(12, 8, "active"),
            link(13, 8, "active"),
        ];
        let names = |rows: &[Value], flow| attached(rows, "unsynapsed.input.3", flow);
        assert_eq!(names(&rows, Flow::Capture).unwrap(), ["call"]);
        assert!(names(&rows, Flow::Playback).is_err());
        rows[0] = cable("Audio/Sink");
        assert_eq!(names(&rows, Flow::Playback).unwrap(), ["game"]);
        rows.push(cable("Audio/Sink"));
        assert!(names(&rows, Flow::Playback).is_err());
    }
    #[test]
    fn physical_wireplumber_nodes_keep_balance_and_reject_recycled_ids() {
        let mut rows = vec![
            json!({"type":"PipeWire:Interface:Node","id":38,"info":{"props":{
                "node.name":"alsa_output.test","media.class":"Audio/Sink","object.serial":43,"device.id":30
            },"params":{"Props":[{"channelVolumes":[0.032768,0.004096],"channelMap":["FL","FR"],"mute":true}]}}}),
            json!({"type":"PipeWire:Interface:Device","id":30,"info":{"props":{"api.alsa.card":"2"}}}),
            json!({"type":"PipeWire:Interface:Metadata","props":{"metadata.name":"default"},"metadata":[
                {"subject":0,"key":"default.audio.sink","value":{"name":"alsa_output.test"}},
                {"subject":0,"key":"default.audio.source","value":{"name":"alsa_output.test"}}
            ]}),
        ];
        assert!(default(&rows, Flow::Capture).is_err());
        let n = default(&rows, Flow::Playback).unwrap();
        assert_eq!(n.card, Some(2));
        let ch = n.channel("usb").unwrap();
        assert_eq!(ch.percent(), Some(32));
        assert_eq!(ch.muted, Some(true));
        assert_eq!(ch.levels, [0.32, 0.16]);
        assert_eq!(
            volume_props(&ch.levels, 75).unwrap(),
            "{ channelVolumes: [0.421875,0.052734375] }"
        );
        rows[0]["info"]["props"]["object.serial"] = 44.into();
        assert_ne!(
            ch.id,
            default(&rows, Flow::Playback)
                .unwrap()
                .channel("usb")
                .unwrap()
                .id
        );
        rows[0]["info"]["props"]["node.name"] = "virtual".into();
        assert_eq!(nodes(&rows, Flow::Playback).next().unwrap().card, None);
        rows[0]["info"]["props"]["node.name"] = "alsa_input.test.monitor".into();
        assert_eq!(nodes(&rows, Flow::Playback).count(), 0);
    }
}
