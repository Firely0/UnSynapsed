//! The native client can inspect sinks and clients but has no sink-input
//! list or move API. Limit pactl to that gap and the same local server.
use super::*;
use serde_json::Value;
use std::{
    collections::HashSet,
    io::Read,
    os::unix::fs::{FileTypeExt, MetadataExt},
    process::{Command, Stdio},
};

const PACTL: &str = "/usr/bin/pactl";

#[derive(PartialEq, Eq)]
struct Socket {
    path: String,
    dev: u64,
    ino: u64,
    uid: u32,
}

impl Socket {
    fn valid(path: &str) -> bool {
        // The Pulse server option also accepts a list of servers.
        path.starts_with('/')
            && path.len() <= 107
            && path
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"/_-.".contains(&b))
            && path
                .split('/')
                .skip(1)
                .all(|s| !matches!(s, "" | "." | ".."))
    }
    fn read() -> Result<Self> {
        let path = backend::socket()?;
        ensure!(Self::valid(&path), UNAVAILABLE);
        let info = std::fs::symlink_metadata(&path)?;
        ensure!(info.file_type().is_socket(), UNAVAILABLE);
        Ok(Self {
            path,
            dev: info.dev(),
            ino: info.ino(),
            uid: info.uid(),
        })
    }

    fn command(&self, change: Option<(u32, Action<'_>)>) -> Command {
        // No shell, inherited audio server, library overrides, display,
        // client profile, user cookie, terminal or process output in logs.
        let mut cmd = unsynapsed_base::launcher::child_command(PACTL);
        cmd.current_dir("/")
            .env_clear()
            .env("LC_ALL", "C")
            .env("HOME", "/dev/null")
            .env("XDG_CONFIG_HOME", "/dev/null")
            .env("PULSE_CLIENTCONFIG", "/dev/null")
            .env("PULSE_COOKIE", "/dev/null/cookie")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .stdout(Stdio::piped())
            .arg(format!("--server=unix:{}", self.path));
        match change {
            Some((index, Action::Move(sink))) => cmd
                .arg("move-sink-input")
                .arg(index.to_string())
                .arg(sink.to_string()),
            Some((index, Action::Volume(values))) => cmd
                .arg("set-sink-input-volume")
                .arg(index.to_string())
                .args(values.iter().map(u32::to_string)),
            Some((index, Action::Mute(muted))) => cmd
                .arg("set-sink-input-mute")
                .arg(index.to_string())
                .arg(if muted { "1" } else { "0" }),
            None => cmd.args(["--format=json", "list", "sink-inputs"]),
        };
        cmd
    }

    fn run(&self, until: Instant, change: Option<(u32, Action<'_>)>) -> Result<Vec<u8>> {
        const LIMIT: u64 = 1024 * 1024;
        ensure!(
            Self::read()? == *self && Instant::now() < until,
            UNAVAILABLE
        );
        let mut child = self.command(change).spawn()?;
        let mut pipe = child
            .stdout
            .take()
            .expect("requested a pipe")
            .take(LIMIT + 1);
        let (tx, rx) = mpsc::sync_channel(1);
        let result = (|| {
            thread::Builder::new().spawn(move || {
                let mut bytes = Vec::new();
                let _ = tx.send(pipe.read_to_end(&mut bytes).map(|_| bytes));
            })?;
            let bytes = rx.recv_timeout(until.saturating_duration_since(Instant::now()))??;
            ensure!(bytes.len() <= LIMIT as usize, UNAVAILABLE);
            loop {
                if let Some(exit) = child.try_wait()? {
                    ensure!(exit.success(), UNAVAILABLE);
                    return Ok(bytes);
                }
                ensure!(Instant::now() < until, UNAVAILABLE);
                thread::park_timeout(Duration::from_millis(2));
            }
        })();
        if result.is_err() {
            let _ = child.kill();
            let _ = child.wait();
        }
        result
    }
}

pub(super) struct Local<'a> {
    server: &'a Server,
    socket: Socket,
}

impl<'a> Local<'a> {
    pub(super) fn new(server: &'a Server) -> Option<Self> {
        if !tool_available(PACTL) {
            return None;
        }
        Some(Self {
            server,
            socket: Socket::read().ok()?,
        })
    }
}

impl Mixer for Local<'_> {
    fn list(&self, until: Instant) -> Result<Listing> {
        let bytes = self.socket.run(until, None)?;
        let inputs: Vec<Input> = serde_json::from_slice(&bytes)?;
        ensure!(inputs.len() <= 256 && Instant::now() < until, UNAVAILABLE);
        let client = &self.server.client;
        let (sinks, clients) = self.server.runtime.block_on(audio_request(
            until.saturating_duration_since(Instant::now()),
            async {
                let clients = client.list_clients().await?;
                let sinks = client.list_sinks().await?;
                Ok::<_, anyhow::Error>((sinks, clients))
            },
        ))?;
        ensure!(sinks.len() <= 1024 && clients.len() <= 2048, UNAVAILABLE);
        let mut indexes = HashSet::new();
        ensure!(sinks.iter().all(|s| indexes.insert(s.index)), UNAVAILABLE);
        indexes.clear();
        ensure!(inputs.iter().all(|s| indexes.insert(s.index)), UNAVAILABLE);
        let entries = inputs
            .into_iter()
            .filter_map(|i| i.entry(&clients, self.socket.uid))
            .collect();
        Ok(Listing {
            graph: Graph {
                sinks,
                default: None,
            },
            entries,
        })
    }
    fn write(&self, until: Instant, index: u32, action: Action<'_>) -> Result<()> {
        self.socket.run(until, Some((index, action)))?;
        Ok(())
    }
}

#[derive(serde::Deserialize)]
struct Input {
    index: u32,
    sink: u32,
    client: Value,
    driver: String,
    owner_module: Value,
    properties: Value,
    mute: Option<bool>,
    #[serde(default)]
    corked: Value,
    channel_map: Option<String>,
    volume: Option<Value>,
}

// This check also supports native PulseAudio. Never use these untrusted
// properties to authorize a move or a level edit. The stricter identities
// checked by Input::entry below remain mandatory for every such command.
fn app_name(input: &Input, sink: u32) -> Option<String> {
    if input.sink != sink
        || input.corked != false
        || !input.owner_module.is_null()
        || input.client.is_null()
    {
        return None;
    }
    let p = &input.properties;
    let pid = p["application.process.id"].as_str()?.parse::<u32>().ok()?;
    if pid == 0 || pid == std::process::id() {
        return None;
    }
    Some(p["application.process.binary"].as_str()?.to_owned())
}

pub(in crate::catalog::levels::surround) fn playback_clients(
    key: outputs::Key,
) -> Result<Vec<String>> {
    let socket = Socket::read()?;
    let server = Server::connect()?;
    let graph = server.graph()?;
    let mut sources = graph
        .sinks
        .iter()
        .filter(|s| s.name.to_str().is_ok_and(|name| outputs::key(name) == key));
    let source = sources
        .next()
        .filter(|_| sources.next().is_none())
        .and_then(Id::read)
        .context(UNAVAILABLE)?;
    let bytes = socket.run(Instant::now() + TIMEOUT, None)?;
    let inputs: Vec<Input> = serde_json::from_slice(&bytes)?;
    ensure!(
        inputs.len() <= 256
            && Socket::read()? == socket
            && server.graph()?.exact(&source).is_some(),
        UNAVAILABLE
    );
    Ok(inputs
        .iter()
        .filter_map(|input| app_name(input, source.index))
        .collect())
}

impl Input {
    fn entry(self, clients: &[p::ClientInfo], uid: u32) -> Option<Entry> {
        let p = self.properties.as_object()?;
        let text = |k: &str| p.get(k)?.as_str();
        if self.driver != "PipeWire"
            || !self.owner_module.is_null()
            || self.index == u32::MAX
            || self.sink == u32::MAX
            || text("media.class") != Some("Stream/Output/Audio")
            || text("node.autoconnect") != Some("true")
            || text("media.category").is_some_and(|c| c != "Playback")
            || text("media.role").is_some_and(|r| {
                !matches!(
                    r.to_ascii_lowercase().as_str(),
                    "music" | "movie" | "video" | "game" | "communication" | "production"
                )
            })
            || [
                "node.virtual",
                "node.passive",
                "node.dont-move",
                "node.dont-reconnect",
                "stream.capture.sink",
            ]
            .iter()
            .any(|k| p.contains_key(*k) && text(k) != Some("false"))
            || [
                "node.link-group",
                "device.class",
                "module.id",
                "filter.apply",
                "filter.want",
            ]
            .iter()
            .any(|k| p.contains_key(*k))
        {
            return None;
        }
        let index: u32 = match &self.client {
            Value::String(s) => s.parse().ok()?,
            n => n.as_u64()?.try_into().ok()?,
        };
        let mut owners = clients.iter().filter(|c| c.index == index);
        let owner = owners.next()?;
        let value = |k: &CStr| prop(&owner.props, k);
        let pid = value(c"application.process.id")?.parse::<u32>().ok()?;
        let binary = value(c"application.process.binary")?;
        let client_serial: u64 = value(c"object.serial")?.parse().ok()?;
        let serial: u64 = text("object.serial")?.parse().ok()?;
        // PipeWire exposes the low 32 bits of a serial as its Pulse
        // index. client.id, however, refers to the native object ID.
        if owners.next().is_some()
            || index == u32::MAX
            || index != client_serial as u32
            || self.index != serial as u32
            || text("client.id")? != value(c"object.id")?
            || value(c"pipewire.sec.uid")?.parse::<u32>().ok()? != uid
            || pid == 0
            || pid == std::process::id()
            || binary.len() > 80
            || !binary.as_bytes().first()?.is_ascii_alphanumeric()
            || !binary
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-+.".contains(&b))
            || text("application.process.id").is_some_and(|id| id.parse().ok() != Some(pid))
            || text("application.process.binary").is_some_and(|s| s != binary)
        {
            return None;
        }
        match value(c"client.api") {
            Some("pipewire-pulse")
                if value(c"pulse.server.type") == Some("unix")
                    && text("client.api") == Some("pipewire-pulse")
                    && text("pulse.server.type") == Some("unix") => {}
            None | Some("pipewire")
                if value(c"pipewire.sec.pid")?.parse::<u32>().ok()? == pid
                    && text("media.category") == Some("Playback") => {}
            _ => return None,
        }
        // Never show the free-form media, stream or window title.
        let id = Identity {
            index: self.index,
            serial,
            client: index,
            client_serial,
            pid,
            binary: binary.to_owned(),
        };
        Some(Entry {
            id,
            sink: self.sink,
            gain: Gain::read(
                self.mute?,
                self.channel_map.as_deref().unwrap_or(""),
                self.volume.as_ref().unwrap_or(&Value::Null),
            ),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_absolute_local_server_and_numeric_move_arguments() {
        for bad in [
            "unix:/foo",
            "/tmp/a tcp:other",
            "/tmp/a\n/tmp/b",
            "/tmp/../socket",
            "/run/./pulse",
            "/a//b",
            "/a{b}",
            "/a:4713",
        ] {
            assert!(!Socket::valid(bad));
        }
        let path = "/run/user/999/pulse/native";
        assert!(Socket::valid(path));
        let server = Socket {
            path: path.into(),
            dev: 1,
            ino: 2,
            uid: 999,
        };
        for (action, expected) in [
            (None, vec!["--format=json", "list", "sink-inputs"]),
            (
                Some((42, Action::Move(77))),
                vec!["move-sink-input", "42", "77"],
            ),
            (
                Some((42, Action::Mute(false))),
                vec!["set-sink-input-mute", "42", "0"],
            ),
            (
                Some((42, Action::Mute(true))),
                vec!["set-sink-input-mute", "42", "1"],
            ),
            (
                Some((42, Action::Volume(&[32768, 16384]))),
                vec!["set-sink-input-volume", "42", "32768", "16384"],
            ),
        ] {
            let command = server.command(action);
            assert_eq!(command.get_program(), "/usr/bin/pactl");
            assert_eq!(command.get_current_dir().unwrap().to_str(), Some("/"));
            let args: Vec<_> = command.get_args().map(|s| s.to_str().unwrap()).collect();
            assert_eq!(args[0], "--server=unix:/run/user/999/pulse/native");
            assert_eq!(args[1..], expected);
            let vars: Vec<_> = command
                .get_envs()
                .filter(|(_, v)| v.is_some())
                .map(|(k, _)| k.to_str().unwrap())
                .collect();
            assert_eq!(
                vars,
                [
                    "HOME",
                    "LC_ALL",
                    "PULSE_CLIENTCONFIG",
                    "PULSE_COOKIE",
                    "XDG_CONFIG_HOME"
                ]
            );
        }
    }

    fn fixture(pulse: bool) -> (Input, p::ClientInfo) {
        let mut entry: Input = serde_json::from_value(json!({
            "index":42,"client":"41","sink":25,"driver":"PipeWire","owner_module":null,"mute":false,
            "properties":{"media.class":"Stream/Output/Audio","media.name":"Private Track",
                "application.name":"Private Window","node.autoconnect":"true",
                "client.id":"39","object.serial":"42"}
        }))
        .unwrap();
        let mut owner = p::ClientInfo {
            index: 41,
            ..Default::default()
        };
        let pid = std::process::id() + 1;
        owner.props.set_bytes(c"object.id", b"39\0");
        owner.props.set_bytes(c"object.serial", b"41\0");
        owner.props.set_bytes(c"pipewire.sec.uid", b"999\0");
        owner
            .props
            .set_bytes(c"application.process.id", format!("{pid}\0"));
        owner
            .props
            .set_bytes(c"application.process.binary", b"vlc\0");
        owner
            .props
            .set_bytes(c"pipewire.sec.pid", format!("{pid}\0"));
        if pulse {
            owner.props.set_bytes(c"client.api", b"pipewire-pulse\0");
            owner.props.set_bytes(c"pulse.server.type", b"unix\0");
            entry.properties["client.api"] = json!("pipewire-pulse");
            entry.properties["pulse.server.type"] = json!("unix");
        } else {
            entry.properties["media.category"] = json!("Playback");
        }
        (entry, owner)
    }

    #[test]
    fn playback_check_excludes_corked_unrelated_and_own_streams() {
        let (mut input, _) = fixture(true);
        input.properties["application.process.id"] = json!((std::process::id() + 1).to_string());
        input.properties["application.process.binary"] = json!("vlc");
        assert_eq!(app_name(&input, 25), None);
        input.corked = json!(false);
        assert_eq!(app_name(&input, 25).as_deref(), Some("vlc"));
        assert_eq!(app_name(&input, 42), None);
        input.corked = json!(true);
        assert_eq!(app_name(&input, 25), None);
        input.corked = json!(false);
        input.properties["application.process.id"] = json!(std::process::id().to_string());
        assert_eq!(app_name(&input, 25), None);
    }

    #[test]
    fn labels_use_only_verified_clients_and_exclude_titles_paths_and_control_characters() {
        for pulse in [true, false] {
            let (input, client) = fixture(pulse);
            let stream = input.entry(&[client], 999).unwrap();
            assert_eq!(stream.id.binary, "vlc");
            assert_eq!(stream.id.index, 42);
            assert_eq!(stream.sink, 25);
        }
        for bad in [
            "/path/to/program",
            "title with words",
            "hello\n",
            "x\u{202e}foo",
            "--foo",
            "",
        ] {
            let (input, mut client) = fixture(true);
            client
                .props
                .set_bytes(c"application.process.binary", format!("{bad}\0"));
            assert!(input.entry(&[client], 999).is_none());
        }
        let (input, client) = fixture(true);
        assert!(input.entry(&[client.clone(), client], 999).is_none());
        let (input, mut client) = fixture(true);
        client.props.set_bytes(
            c"application.process.id",
            format!("{}\0", std::process::id()),
        );
        assert!(input.entry(&[client], 999).is_none());
    }

    #[test]
    fn no_network_clients_filters_pinned_renderers_or_ambiguous_streams() {
        for (key, value) in [
            ("client.id", "41"),
            ("object.serial", "0"),
            ("pulse.server.type", "tcp"),
            ("node.link-group", "feedback"),
            ("node.dont-move", "true"),
            ("node.virtual", "true"),
            ("node.autoconnect", "false"),
            ("node.passive", "true"),
            ("media.role", "Filter"),
            ("media.category", "Capture"),
            ("media.class", "Stream/Input/Audio"),
            ("filter.apply", "anything"),
            ("module.id", "9"),
            ("stream.capture.sink", "true"),
            ("application.process.binary", "other"),
        ] {
            let (mut input, client) = fixture(true);
            input.properties[key] = json!(value);
            assert!(input.entry(&[client], 999).is_none(), "{key}");
        }
        let (input, client) = fixture(false);
        assert!(input.entry(&[client], 123).is_none());
        let (mut input, client) = fixture(true);
        input.owner_module = json!(1);
        assert!(input.entry(&[client], 999).is_none());
    }
}
