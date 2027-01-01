//! Optional GNOME Shell and KWin helpers. These desktops deliberately do
//! not expose arbitrary foreign window PIDs to a Wayland client. Accept
//! one small report from the *compositor*, never a caller-supplied title,
//! executable, or client app ID. Never execute or install scripts here.
use super::{Peer, Publisher, REQUEST_TIMEOUT, View, connect};
use anyhow::{Context as _, Result, ensure};
use futures_lite::StreamExt;
use std::{
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::time::timeout;
use zbus::{
    Connection, MatchRule, MessageStream, fdo::DBusProxy, message::Type, names::OwnedUniqueName,
};

const CLIENT: &str = "io.github.remesis.UnSynapsed.FocusClient";
const PATH: &str = "/io/github/remesis/UnSynapsed/Focus";
const IFACE: &str = "io.github.remesis.UnSynapsed.Focus1";
// https://github.com/KDE/kwin/blob/v6.8.4/plasma-kwin_wayland.service.in
const KWIN_WRAPPER: &str = "org.kde.KWinWrapper";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Desktop {
    Gnome,
    Plasma,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Report {
    pid: i32,
    id: u64,
    fullscreen: bool,
    geometry: Option<[i32; 10]>,
}

fn decode(body: &str) -> Result<super::Snapshot> {
    ensure!(body.len() <= 256);
    let Some(Report {
        pid,
        id,
        fullscreen,
        geometry,
    }) = serde_json::from_str::<Option<Report>>(body)?
    else {
        return Ok((None, None));
    };
    ensure!(pid > 0 && id != 0);
    Ok((
        Some(View {
            pid,
            id: Some(id),
            fullscreen: Some(fullscreen),
        }),
        geometry,
    ))
}

async fn service_owner(dbus: &DBusProxy<'_>, name: &str) -> Result<(OwnedUniqueName, Peer)> {
    let owner = dbus.get_name_owner(name.try_into()?).await?;
    let uid = dbus
        .get_connection_unix_user(owner.as_str().try_into()?)
        .await?;
    let pid = dbus
        .get_connection_unix_process_id(owner.as_str().try_into()?)
        .await?
        .try_into()?;
    ensure!(pid > 0);
    Ok((owner, Peer { uid, pid }))
}

async fn owner_changes(bus: &Connection, name: &str) -> Result<MessageStream> {
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender("org.freedesktop.DBus")
        .interface("org.freedesktop.DBus")
        .member("NameOwnerChanged")
        .arg(0, name)
        .build()?;
    Ok(MessageStream::for_match_rule(rule, bus, std::num::NonZeroUsize::new(4)).await?)
}

struct KWinProcess {
    status: String,
    exe: io::Result<PathBuf>,
}

impl KWinProcess {
    fn read(peer: Peer) -> Result<Self> {
        let dir = PathBuf::from(format!("/proc/{}", peer.pid));
        let before = fs::metadata(&dir)?;
        ensure!(before.uid() == peer.uid);
        let status = fs::read_to_string(dir.join("status"))?;
        let exe = fs::read_link(dir.join("exe"));
        let after = fs::metadata(&dir)?;
        ensure!(after.uid() == peer.uid && before.ino() == after.ino());
        Ok(Self { status, exe })
    }

    fn field(&self, field: &str) -> Option<&str> {
        self.status
            .lines()
            .find_map(|line| line.strip_prefix(field))
    }

    fn matches(&self, binary: &str, registered: bool) -> bool {
        match &self.exe {
            Ok(path) => path.is_absolute() && path.file_name().is_some_and(|n| n == binary),
            // CAP_SYS_NICE can make KWin's /proc/PID/exe unreadable.
            // Only for a verified D-Bus pair, cross-check the task name
            // (Linux can truncate it to 15 bytes) in that case.
            Err(e) if registered && e.kind() == io::ErrorKind::PermissionDenied => self
                .field("Name:\t")
                .is_some_and(|n| n == binary || Some(n) == binary.get(..15)),
            Err(_) => false,
        }
    }

    fn launched_by(&self, wrapper: &Self, peer: Peer, service: Option<Peer>) -> bool {
        let registered = service == Some(peer);
        self.field("PPid:").and_then(|s| s.trim().parse().ok()) == Some(peer.pid)
            && self.matches("kwin_wayland", registered)
            && wrapper.matches("kwin_wayland_wrapper", registered)
    }
}

impl Desktop {
    pub(super) fn detect(session: &str) -> Option<Self> {
        let mut names = session.split(':').filter_map(|s| {
            if s.eq_ignore_ascii_case("gnome") {
                Some(Self::Gnome)
            } else if s.eq_ignore_ascii_case("kde") {
                Some(Self::Plasma)
            } else {
                None
            }
        });
        let result = names.next()?;
        names.next().is_none().then_some(result)
    }

    fn service(self) -> &'static str {
        match self {
            Self::Gnome => "org.gnome.Shell",
            Self::Plasma => "org.kde.KWin",
        }
    }

    pub(super) async fn owner(
        self,
        dbus: &DBusProxy<'_>,
        peer: Peer,
    ) -> Result<(OwnedUniqueName, Option<MessageStream>)> {
        let (owner, shell) = service_owner(dbus, self.service()).await?;
        if shell == peer {
            return Ok((owner, None));
        }
        // Plasma's restart wrapper can own the socket and pass it to KWin.
        ensure!(self == Self::Plasma && shell.uid == peer.uid);
        let child = KWinProcess::read(shell)?;
        let wrapper = KWinProcess::read(peer)?;
        let (service, changes) = if child.exe.is_ok() && wrapper.exe.is_ok() {
            (None, None)
        } else {
            // A task name alone is never proof. Require the registered wrapper
            // to be the display peer and stop on a change to either service.
            let changes = owner_changes(dbus.inner().connection(), KWIN_WRAPPER).await?;
            let (_, launcher) = service_owner(dbus, KWIN_WRAPPER).await?;
            (Some(launcher), Some(changes))
        };
        ensure!(child.launched_by(&wrapper, peer, service));
        Ok((owner, changes))
    }
    pub(super) async fn listen(self, display: &Path, source: &Publisher) -> Result<()> {
        let (bus, peer, owner, mut messages, watches) = timeout(REQUEST_TIMEOUT, async {
            let (_, peer) = connect(display).await?;
            let bus = Connection::session().await?;
            let dbus = DBusProxy::new(&bus).await?;
            let changes = owner_changes(&bus, self.service()).await?;
            let (owner, wrapper) = self.owner(&dbus, peer).await?;
            let rule = MatchRule::builder()
                .msg_type(Type::MethodCall)
                .sender(owner.as_str())
                .path(PATH)
                .interface(IFACE)
                .member("Report")
                .build()?;
            let messages =
                MessageStream::for_match_rule(rule, &bus, std::num::NonZeroUsize::new(16)).await?;
            bus.request_name(CLIENT).await?;
            Ok::<_, anyhow::Error>((bus, peer, owner, messages, (changes, wrapper)))
        })
        .await??;

        let (mut changes, mut wrapper) = watches;
        loop {
            let msg = tokio::select! {
                biased;
                _ = changes.next() => return Ok(()),
                _ = async {
                    match &mut wrapper {
                        Some(changes) => changes.next().await,
                        None => std::future::pending().await,
                    }
                } => return Ok(()),
                msg = messages.next() => msg.context("Shell disconnected")??,
            };
            let header = msg.header();
            ensure!(
                header
                    .sender()
                    .is_some_and(|s| s.as_str() == owner.as_str())
            );
            let report = msg.body();
            let (view, geometry) = decode(report.deserialize::<&str>()?)?;
            source.report(view, peer.uid, geometry);
            // Stop using an old sample if a helper is disabled or the shell
            // stops answering. The normal observer freshness limits apply.
            let delay = if source.pointer_token().is_some() {
                super::geometry::INTERVAL
            } else if source.input() {
                Duration::from_millis(180)
            } else {
                source.refresh()
            };
            timeout(
                REQUEST_TIMEOUT,
                bus.reply(&header, &(delay.as_millis() as u32)),
            )
            .await??;
        }
    }
}

const KWIN_PACKAGE: &str = "UnSynapsed-Focus.kwinscript";
const GNOME_PACKAGE: &str = "focus@unsynapsed.remesis.github.io.shell-extension.zip";

/// Only export to a new, private directory. Installing and enabling a
/// compositor extension remains a separate choice made by its user.
pub fn export(directory: &Path, pointer: bool) -> Result<()> {
    use std::{fs, io::Write, os::unix::fs::DirBuilderExt as _};
    macro_rules! bundled {
        ($path:literal) => {
            (
                $path,
                include_str!(concat!("../../../../../integrations/wayland/", $path)),
            )
        };
    }
    fs::DirBuilder::new()
        .mode(0o700)
        .create(directory)
        .context("Choose a new directory inside an existing folder")?;
    for name in ["gnome", "kwin", "kwin/contents", "kwin/contents/code"] {
        fs::create_dir(directory.join(name))?;
    }
    // Build the desktop packages directly from the embedded files. Never
    // pack additional files from the chosen folder or follow existing links.
    let mut kwin = zip::ZipWriter::new(fs::File::create_new(directory.join(KWIN_PACKAGE))?);
    let mut gnome = zip::ZipWriter::new(fs::File::create_new(directory.join(GNOME_PACKAGE))?);
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Stored)
        .unix_permissions(0o644);
    for (name, contents) in [
        bundled!("gnome/metadata.json"),
        bundled!("gnome/extension.js"),
        bundled!("kwin/metadata.json"),
        bundled!("kwin/contents/code/main.js"),
        bundled!("README.md"),
        ("LICENSE", include_str!("../../../../../LICENSE")),
    ] {
        let text = if pointer && name.ends_with(".js") {
            contents.replace("const allowPointer = false;", "const allowPointer = true;")
        } else if pointer && name.ends_with("metadata.json") {
            // Extension managers display this before installation.
            let mut metadata: serde_json::Value = serde_json::from_str(contents)?;
            let field = if name.starts_with("gnome/") {
                "/description"
            } else {
                "/KPlugin/Description"
            };
            *metadata.pointer_mut(field).context("Missing helper description")? =
                "Share the focused process ID, focus counter and fullscreen state with UnSynapsed. On request, also share the pointer position and window and monitor bounds.".into();
            serde_json::to_string_pretty(&metadata)? + "\n"
        } else {
            contents.to_owned()
        };
        fs::File::create_new(directory.join(name))?.write_all(text.as_bytes())?;
        for (prefix, bundle) in [("kwin/", &mut kwin), ("gnome/", &mut gnome)] {
            if let Some(path) = name
                .strip_prefix(prefix)
                .or_else(|| (name == "LICENSE").then_some(name))
            {
                bundle.start_file(path, options)?;
                bundle.write_all(text.as_bytes())?;
            }
        }
    }
    kwin.finish()?;
    gnome.finish()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn export_is_offline_exclusive_and_agrees_with_the_listener() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dest = tmp.path().join("helpers");
        export(&dest, false)?;
        for (flavor, script) in [("gnome", "extension.js"), ("kwin", "contents/code/main.js")] {
            let dir = dest.join(flavor);
            let data = std::fs::read_to_string(dir.join(script))?;
            for term in [CLIENT, PATH, IFACE, "Report"] {
                assert!(data.contains(term));
            }
            let metadata: serde_json::Value =
                serde_json::from_slice(&std::fs::read(dir.join("metadata.json"))?)?;
            assert!(metadata.is_object());
        }
        let opt_in = tmp.path().join("with-pointer");
        export(&opt_in, true)?;
        for (flavor, field) in [("gnome", "/description"), ("kwin", "/KPlugin/Description")] {
            for (root, enabled) in [(&dest, false), (&opt_in, true)] {
                let metadata: serde_json::Value = serde_json::from_slice(&std::fs::read(
                    root.join(flavor).join("metadata.json"),
                )?)?;
                let desc = metadata.pointer(field).unwrap().as_str().unwrap();
                assert_eq!(desc.contains("pointer position"), enabled);
                assert_eq!(desc.contains("Share only"), !enabled);
            }
        }
        for script in ["gnome/extension.js", "kwin/contents/code/main.js"] {
            assert!(
                std::fs::read_to_string(dest.join(script))?.contains("const allowPointer = false;")
            );
            assert!(
                std::fs::read_to_string(opt_in.join(script))?
                    .contains("const allowPointer = true;")
            );
        }
        for root in [&dest, &opt_in] {
            for (file, flavor, script) in [
                (KWIN_PACKAGE, "kwin", "contents/code/main.js"),
                (GNOME_PACKAGE, "gnome", "extension.js"),
            ] {
                use std::io::Read;
                let mut zip = zip::ZipArchive::new(std::fs::File::open(root.join(file))?)?;
                assert_eq!(zip.len(), 3);
                for name in ["metadata.json", script, "LICENSE"] {
                    let mut data = Vec::new();
                    zip.by_name(name)?.read_to_end(&mut data)?;
                    let base = if name == "LICENSE" {
                        root.to_owned()
                    } else {
                        root.join(flavor)
                    };
                    assert_eq!(data, std::fs::read(base.join(name))?);
                }
            }
        }
        let readme = dest.join("README.md");
        std::fs::write(&readme, "edited")?;
        assert!(export(&dest, false).is_err());
        assert_eq!(std::fs::read_to_string(&readme)?, "edited");
        Ok(())
    }
    #[test]
    fn only_a_single_recognized_shell_is_accepted() {
        assert_eq!(Desktop::detect("ubuntu:GNOME"), Some(Desktop::Gnome));
        assert_eq!(Desktop::detect("KDE"), Some(Desktop::Plasma));
        for name in ["GNOME:KDE", "GNOME-Classic", "sway", ""] {
            assert_eq!(Desktop::detect(name), None);
        }
    }

    #[test]
    fn protected_kwin_and_its_wrapper_still_have_to_match_the_display() {
        let peer = Peer { uid: 1000, pid: 41 };
        let protected = |name: &str, parent: i32| KWinProcess {
            status: format!("Name:\t{name}\nPPid:\t{parent}\n"),
            exe: Err(io::ErrorKind::PermissionDenied.into()),
        };
        let mut wrapper = protected("kwin_wayland_wr", 1);
        let mut shell = protected("kwin_wayland", 41);
        let service = Some(peer);
        assert!(shell.launched_by(&wrapper, peer, service));
        for wrong in [
            None,
            Some(Peer { uid: 2000, ..peer }),
            Some(Peer { pid: 42, ..peer }),
        ] {
            assert!(!shell.launched_by(&wrapper, peer, wrong));
        }
        assert!(!protected("kwin_wayland", 42).launched_by(&wrapper, peer, service));
        assert!(!protected("other", 41).launched_by(&wrapper, peer, service));
        assert!(!shell.launched_by(&protected("kwin_wayland_w", 1), peer, service));
        wrapper.exe = Ok("/usr/bin/kwin_wayland_wrapper".into());
        assert!(shell.launched_by(&wrapper, peer, service));
        assert!(!shell.launched_by(&wrapper, peer, None));
        for exe in [
            Ok("/usr/bin/unrelated".into()),
            Ok("kwin_wayland".into()),
            Err(io::ErrorKind::NotFound.into()),
        ] {
            shell.exe = exe;
            assert!(!shell.launched_by(&wrapper, peer, service));
        }
        shell.exe = Ok("/usr/bin/kwin_wayland".into());
        assert!(shell.launched_by(&wrapper, peer, None));
        wrapper.exe = Err(io::ErrorKind::PermissionDenied.into());
        assert!(shell.launched_by(&wrapper, peer, service));
        assert!(!shell.launched_by(&wrapper, peer, None));
    }

    #[test]
    fn report_is_minimal_and_never_supplies_an_executable() {
        let s = r#"{"pid":135,"id":4,"fullscreen":false}"#;
        assert_eq!(
            decode(s).unwrap().0,
            Some(View {
                pid: 135,
                id: Some(4),
                fullscreen: Some(false)
            })
        );
        assert_eq!(decode("null").unwrap(), (None, None));
        let pointer = s.replace('}', r#","geometry":[0,0,640,480,0,0,640,480,234,123]}"#);
        assert_eq!(
            decode(&pointer).unwrap().1,
            Some([0, 0, 640, 480, 0, 0, 640, 480, 234, 123])
        );
        for bad in [
            s.replace("135", "0"),
            s.replace("135", "-1"),
            s.replace(":4", ":0"),
            s.replace("false", "0"),
            s.replace('}', r#","title":"game"}"#),
            s.replace('}', r#","path":"/bin/true"}"#),
            " ".repeat(256) + s,
        ] {
            assert!(decode(&bad).is_err());
        }
    }
}
