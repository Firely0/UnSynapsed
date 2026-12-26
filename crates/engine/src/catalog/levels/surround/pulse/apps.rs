//! PipeWire applications can select a temporary, processed input or output.
//! Only an explicit Start opens audio. pw-cat supplies one virtual node with
//! no automatic links. Our own mixer connects the opposite end to the exact
//! headset selected in the UI. Nothing is installed or made the default.
use super::*;
use crate::catalog::levels::Flow;
use std::{
    io::{Read, Write},
    os::{fd::AsRawFd, unix::process::CommandExt},
    path::Path,
    process::{Child, Command, Stdio},
};

const TOOL: &str = "/usr/bin/pw-cat";

impl Session {
    pub fn start_processed(route: Route, profile: String, mix: Mix) -> Result<Self> {
        let mode = match (mix.mic, mix.headphones, route.source, route.rear) {
            (Some(_), None, Some(_), None) if voice::supported(route.pid) => Mode::Mic,
            (None, Some(_), None, Some(_)) => Mode::Live,
            _ => bail!("Choose a connected headset input or output."),
        };
        ensure!(
            route.front.is_none() && mix.valid() && !mix.mute && mix.delay == 0,
            "Check the selected audio device and levels."
        );
        Self::spawn(route, profile, mix, mode, move |bus| {
            let endpoint = if mode == Mode::Mic {
                Endpoint::Mic(voice::resolve(route)?)
            } else {
                let list = backend::endpoints(Flow::Playback)?;
                Endpoint::Output(output_name(route, &list)?)
            };
            if bus.stopped() {
                return Ok(());
            }
            process(endpoint, bus)
        })
    }
}

enum Endpoint {
    Mic(voice::Input),
    Output(String),
}

fn output_name(r: Route, endpoints: &outputs::Endpoints) -> Result<String> {
    let list = outputs::describe(endpoints)?;
    ensure!(
        list.available
            .iter()
            .any(|s| s.pid == Some(r.pid) && Some(s.key) == r.rear),
        "Reconnect the chosen USB playback device."
    );
    endpoints
        .1
        .iter()
        .find_map(|(name, _, pid)| {
            (*pid == Some(r.pid)
                && name.starts_with("alsa_output.")
                && Some(outputs::key(name)) == r.rear)
                .then(|| name.clone())
        })
        .context("Choose a physical USB audio output.")
}

struct Node(Child);
impl Drop for Node {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Node {
    fn command(mic: bool, name: &str, directory: &Path, help: &[u8]) -> Command {
        let (mode, class, label) = if mic {
            ("--playback", "Source", "UnSynapsed Mic")
        } else {
            ("--record", "Sink", "UnSynapsed Audio")
        };
        // Keep consuming while the last app is disconnected. Reconnecting
        // must not replay voice samples buffered before that app joined.
        let properties = format!(
            "{{ media.class=Audio/{class} node.name={name} node.description=\"{label}\" \
             node.virtual=true node.always-process=true priority.session=0 }}"
        );
        let mut cmd = unsynapsed_base::launcher::child_command(TOOL);
        // Older pw-cat treats "-" as raw PCM. Newer versions expect a file
        // header on stdin before publishing the mic and write one on stdout.
        // We only open the selected headset after the node is published.
        if help.split(u8::is_ascii_whitespace).any(|s| s == b"--raw") {
            cmd.arg("--raw");
        }
        cmd.env("PIPEWIRE_RUNTIME_DIR", directory)
            .env_remove("PIPEWIRE_REMOTE")
            .args([
                mode,
                "--remote",
                "pipewire-0",
                "--target",
                "0",
                "--latency",
                "256",
                "--rate",
                "48000",
                "--channels",
                "2",
                "--format",
                "f32",
                "--properties",
                &properties,
                "-",
            ])
            .stdin(if mic { Stdio::piped() } else { Stdio::null() })
            .stdout(if mic { Stdio::null() } else { Stdio::piped() })
            .stderr(Stdio::null());
        cmd
    }

    fn start(mic: bool, name: &str) -> Result<Self> {
        let pipe = backend::local_socket("pipewire-0")
            .context("Start PipeWire and pipewire-pulse to process audio for apps.")?;
        let directory = Path::new(&pipe)
            .parent()
            .context("Missing PipeWire socket directory")?;
        let help = backend::run_mixer(unsynapsed_base::launcher::child_command(TOOL).arg("--help"))
            .context("Could not start pw-cat. Check the PipeWire command-line tools.")?;
        let mut cmd = Self::command(mic, name, directory, &help);
        let parent = std::process::id() as libc::pid_t;
        // SAFETY: before exec use only Linux syscalls and an errno value.
        // Tie the node to this thread even if the application crashes.
        unsafe {
            cmd.pre_exec(move || {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if libc::getppid() != parent {
                    return Err(std::io::Error::from_raw_os_error(libc::ECHILD));
                }
                Ok(())
            });
        }
        cmd.spawn()
            .map(Self)
            .context("Could not start pw-cat. Check the PipeWire command-line tools.")
    }
    fn check(&mut self) -> Result<()> {
        ensure!(
            self.0.try_wait()?.is_none(),
            "PipeWire closed the temporary audio device."
        );
        Ok(())
    }
}

// poll() blocks at most 20 ms between stop checks. Writes are at most
// PIPE_BUF and have a single writer. A full pipe must never hold up Stop.
fn ready(pipe: &impl AsRawFd, events: i16) -> Result<bool> {
    let mut fd = libc::pollfd {
        fd: pipe.as_raw_fd(),
        events,
        revents: 0,
    };
    // SAFETY: one initialized pollfd borrowing a live pipe for the call.
    if unsafe { libc::poll(&mut fd, 1, 20) } < 0 {
        let error = std::io::Error::last_os_error();
        if error.kind() == std::io::ErrorKind::Interrupted {
            return Ok(false);
        }
        return Err(error.into());
    }
    ensure!(
        fd.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) == 0,
        "PipeWire disconnected the audio stream."
    );
    Ok(fd.revents & events != 0)
}

fn process(endpoint: Endpoint, bus: Shared) -> Result<()> {
    let client = connect()?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()?;
    let mic = matches!(endpoint, Endpoint::Mic(_));
    let name = format!(
        "unsynapsed.{}.{}",
        if mic { "input" } else { "output" },
        std::process::id()
    );
    let mut node = Node::start(mic, &name)?;
    let mut buffer = [0u8; 2048];
    let tap = Tap::new(RATE);
    let sink = Sink::new(
        bus.clone(),
        if mic { Mode::Mic } else { Mode::Live },
        RATE,
        true,
        Some(tap.clone()),
    );
    let mut streams = Streams {
        ready: Ready::default(),
        inputs: vec![],
        outputs: vec![],
    };
    let mut microphone = None;
    runtime.block_on(async {
        let mut timeout_hint = "Check that PipeWire and pipewire-pulse are running together.";
        tokio::time::timeout(TIMEOUT, async {
            loop {
                node.check()?;
                if bus.stopped() {
                    return Ok(());
                }
                let registered = if mic {
                    client.list_sources().await?.iter().any(|s| {
                        s.name.as_bytes() == name.as_bytes() && s.monitor_of_sink_index.is_none()
                    })
                } else {
                    client
                        .list_sinks()
                        .await?
                        .iter()
                        .any(|s| s.name.as_bytes() == name.as_bytes())
                };
                if registered {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            if bus.stopped() {
                return Ok(());
            }
            timeout_hint = CHECK_AUDIO;
            match endpoint {
                Endpoint::Mic(input) => {
                    streams.inputs.push(
                        capture(&client, &Source::Microphone(input), &bus, vec![tap.clone()])
                            .await?,
                    );
                    microphone = Some(sink);
                }
                Endpoint::Output(id) => {
                    streams
                        .outputs
                        .push(output(&client, &id, streams.ready.clone(), sink).await?);
                }
            }
            Ok::<_, anyhow::Error>(())
        })
        .await
        .map_err(|_| anyhow::Error::msg(timeout_hint))?
    })?;
    if bus.stopped() {
        return Ok(());
    }
    bus.opened.store(true, Ordering::Release);
    let mut check = Instant::now();
    let mut leftover = 0;
    while !bus.stopped() {
        if check.elapsed() >= Duration::from_secs(1) {
            node.check()?;
            runtime.block_on(audio_request(TIMEOUT, streams.check()))?;
            check = Instant::now();
        }
        if let Some(sink) = microphone.as_mut() {
            let writer = node.0.stdin.as_mut().context("No virtual mic")?;
            if ready(writer, libc::POLLOUT)? && !bus.stopped() {
                sink.render(buffer.len() / 4, 2, |i, v| {
                    buffer[4 * i..4 * i + 4].copy_from_slice(&v.to_le_bytes())
                });
                writer.write_all(&buffer)?;
            }
        } else {
            let reader = node
                .0
                .stdout
                .as_mut()
                .context("No virtual playback source")?;
            if ready(reader, libc::POLLIN)? {
                let n = reader.read(&mut buffer[leftover..])?;
                ensure!(n != 0, "The application playback source closed.");
                let total = leftover + n;
                let end = total / 8 * 8;
                tap.feed(end / 4, 2, |i| {
                    f32::from_le_bytes(buffer[4 * i..4 * i + 4].try_into().unwrap())
                });
                buffer.copy_within(end..total, 0);
                leftover = total - end;
            }
        }
    }
    ensure!(
        !bus.failed.load(Ordering::Acquire),
        "The audio server returned an invalid block."
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_audio_uses_headerless_pcm_with_both_pw_cat_interfaces() {
        let legacy = b"  --format   Sample format (default s16)\n";
        let current = b"  -a, --raw    RAW mode\n";
        for (help, raw) in [(legacy.as_slice(), false), (current.as_slice(), true)] {
            for (mic, mode, class) in [
                (true, "--playback", "Audio/Source"),
                (false, "--record", "Audio/Sink"),
            ] {
                let command = Node::command(mic, "unsynapsed.test", Path::new("/test"), help);
                let args: Vec<_> = command.get_args().map(|s| s.to_str().unwrap()).collect();
                assert_eq!(args.contains(&"--raw"), raw);
                assert!(args.contains(&mode));
                assert!(args.windows(2).any(|a| a == ["--target", "0"]));
                assert!(args.windows(2).any(|a| a == ["--format", "f32"]));
                assert!(args.iter().any(|a| a.contains(class)));
                assert_eq!(args.last(), Some(&"-"));
            }
        }
    }

    #[test]
    fn app_audio_requires_the_selected_hardware_not_the_default_or_own_sink() {
        let physical = "alsa_output.usb.headset";
        let mut route = Route {
            pid: 0x555,
            rear: Some(outputs::key(physical)),
            ..Default::default()
        };
        let mut endpoints = (
            "other".into(),
            vec![
                ("other".into(), "Default".into(), None),
                (physical.into(), "Headset".into(), Some(route.pid)),
                (
                    "unsynapsed.output.42".into(),
                    "UnSynapsed Audio".into(),
                    Some(route.pid),
                ),
            ],
        );
        assert_eq!(output_name(route, &endpoints).unwrap(), physical);
        endpoints.1[1].2 = Some(0x528);
        assert!(output_name(route, &endpoints).is_err());
        route.rear = Some(outputs::key("unsynapsed.output.42"));
        assert!(output_name(route, &endpoints).is_err());
        route.rear = None;
        assert!(output_name(route, &endpoints).is_err());
    }
}
