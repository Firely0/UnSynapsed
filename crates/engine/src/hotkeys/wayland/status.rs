//! Read-only desktop diagnostics on request. A portal version does not imply
//! approval. File permissions do not prove that a particular switch exists.
use super::{Connection, GLOBAL, OwnedVariant, REMOTE, ROOT, SERVICE, Unit, clipboard};
use crate::catalog::units::sysfs;
use crate::{catalog::onboard::local::physical::Review, games::wayland::FocusInfo};
use std::{
    collections::BTreeMap,
    ffi::CString,
    fs,
    os::unix::fs::{FileTypeExt, MetadataExt},
    path::Path,
    time::Duration,
};
use tokio::time::timeout;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NodeAccess {
    #[default]
    Unavailable,
    Denied,
    Granted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputKind {
    Keyboard,
    Mouse,
    Both,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InputEvent {
    pub number: u32,
    pub interface: Option<u8>,
    pub kind: InputKind,
    pub read: NodeAccess,
}

#[derive(Default, Clone, Debug, PartialEq, Eq)]
pub struct DesktopCheck {
    pub registered: bool,
    pub focus: bool,
    pub shortcuts: Option<u32>,
    pub remote: Option<u32>,
    pub screen: Option<u32>,
    pub clipboard: Option<u32>,
    pub inputs: Vec<InputEvent>,
    pub uinput: NodeAccess,
}

#[derive(Default, Clone, Debug, PartialEq, Eq)]
pub struct CheckedDevice {
    pub inputs: Vec<InputEvent>,
    pub issues: Vec<(u8, String)>,
}

#[derive(Default, Clone, Debug, PartialEq, Eq)]
pub struct MappingCheck {
    pub program: bool,
    pub focus: bool,
    pub window: bool,
    pub fullscreen: bool,
    pub unlocked: bool,
    pub devices: BTreeMap<Unit, CheckedDevice>,
    pub uinput: NodeAccess,
}

impl MappingCheck {
    /// On demand, on a worker. Never open an input node, register a
    /// shortcut, request desktop control or authorize the supplied plan.
    pub fn read(program: &Path, sources: &BTreeMap<u8, Unit>, pairs: &[[u8; 2]]) -> Self {
        if crate::TEST_SUPPORT || !crate::foreground::LINUX_SESSION.wayland {
            return Self::default();
        }
        let mut check = Self {
            program: program.is_absolute() && program.is_file(),
            ..Self::default()
        };
        let mut requested = BTreeMap::<Unit, Vec<u8>>::new();
        for (&usage, &unit) in sources {
            requested.entry(unit).or_default().push(usage);
        }
        for (unit, keys) in requested {
            let mut review = Review::new(unit, keys);
            let inputs = events_for(unit, |path, dir, keys, rel| {
                review.include(path, dir, keys, rel)
            });
            let issues = review.issues(pairs);
            check.devices.insert(unit, CheckedDevice { inputs, issues });
        }
        if !sources.is_empty() {
            check.uinput = uinput();
        }
        if let Ok(rt) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            let (focus, session) = rt.block_on(async {
                tokio::join!(
                    observe(),
                    timeout(
                        Duration::from_secs(3),
                        crate::screencast::login_monitor(false, false)
                    )
                )
            });
            check.focus = focus.program;
            check.window = focus.window;
            check.fullscreen = focus.fullscreen;
            check.unlocked = matches!(session, Ok(Ok(Some(_))));
        }
        check
    }
}

fn uinput() -> NodeAccess {
    permissions(
        "/dev/uinput",
        libc::W_OK,
        Path::new("/sys/class/misc/uinput/dev"),
    )
}

impl DesktopCheck {
    /// Called from the Settings worker, never on startup or a UI frame.
    pub fn read(unit: Option<Unit>) -> Self {
        if crate::TEST_SUPPORT || !crate::foreground::LINUX_SESSION.wayland {
            return Self::default();
        }
        let mut check = Self {
            inputs: unit
                .map(|u| events_for(u, |_, _, _, _| true))
                .unwrap_or_default(),
            uinput: uinput(),
            ..Self::default()
        };
        if let Ok(rt) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            rt.block_on(async {
                let (focus, _) =
                    tokio::join!(observe(), timeout(Duration::from_secs(3), check.portals()));
                check.focus = focus.program;
            });
        }
        check
    }

    async fn portals(&mut self) {
        let Ok(bus) = Connection::session().await else {
            return;
        };
        self.registered = crate::wayland::portal::register(&bus).await;
        (self.shortcuts, self.remote, self.screen, self.clipboard) = tokio::join!(
            version(&bus, GLOBAL),
            version(&bus, REMOTE),
            version(&bus, "org.freedesktop.portal.ScreenCast"),
            version(&bus, clipboard::CLIP)
        );
    }
}

async fn version(bus: &Connection, interface: &str) -> Option<u32> {
    let reply = bus
        .call_method(
            Some(SERVICE),
            ROOT,
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            &(interface, "version"),
        )
        .await
        .ok()?;
    let value: OwnedVariant = reply.body().deserialize().ok()?;
    u32::try_from(&value).ok().filter(|n| *n > 0)
}

async fn observe() -> FocusInfo {
    use crate::games::wayland;
    if !wayland::available() {
        return FocusInfo::default();
    }
    // Give the shell time to report after an idle observer is restarted.
    timeout(Duration::from_secs(4), async {
        loop {
            if let Some(info) = wayland::focus_info().filter(|v| v.program) {
                return info;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .unwrap_or_default()
}

fn events_for(
    unit: Unit,
    mut include: impl FnMut(&Path, &Path, &str, &str) -> bool,
) -> Vec<InputEvent> {
    let Ok(source) = sysfs::Input::mapping(unit) else {
        return vec![];
    };
    let Ok(nodes) = source.events() else {
        return vec![];
    };
    let mut result: Vec<_> = nodes
        .into_iter()
        .filter_map(|(name, path)| {
            let number = name.strip_prefix("event")?.parse().ok()?;
            let parent = source.hid(&path)?.parent()?;
            let interface = fs::read_to_string(parent.join("bInterfaceNumber"))
                .ok()
                .and_then(|n| u8::from_str_radix(n.trim(), 16).ok());
            let caps = path.parent()?.join("capabilities");
            let keys = fs::read_to_string(caps.join("key")).unwrap_or_default();
            let rel = fs::read_to_string(caps.join("rel")).unwrap_or_default();
            let input = format!("/dev/input/{name}");
            if !include(Path::new(&input), &caps, &keys, &rel) {
                return None;
            }
            let kind = classify(&keys, &rel);
            let read = permissions(&input, libc::R_OK, &path.join("dev"));
            Some(InputEvent {
                number,
                interface,
                kind,
                read,
            })
        })
        .collect();
    result.sort_by_key(|event| event.number);
    result
}

// Hints for the permission list only. Never select a source for a shortcut,
// recording, remap or grab on the basis of these coarse capabilities.
fn classify(keys: &str, rel: &str) -> InputKind {
    let typing = [30, 44]
        .into_iter()
        .all(|code| sysfs::capability(keys, code) == Some(true)); // A, Z
    let pointer = sysfs::capability(keys, 0x110) == Some(true) // BTN_LEFT
        && [0, 1].into_iter().all(|code| sysfs::capability(rel, code) == Some(true)); // REL_X/Y
    match (typing, pointer) {
        (true, true) => InputKind::Both,
        (true, false) => InputKind::Keyboard,
        (false, true) => InputKind::Mouse,
        _ => InputKind::Other,
    }
}

fn permissions(path: &str, mode: i32, identity: &Path) -> NodeAccess {
    match fs::read_to_string(identity) {
        Ok(dev) => access(path, mode, dev.trim()),
        Err(_) => NodeAccess::Unavailable,
    }
}
fn access(path: &str, mode: i32, device: &str) -> NodeAccess {
    let unavailable = |e: std::io::Error| {
        if e.kind() == std::io::ErrorKind::PermissionDenied {
            NodeAccess::Denied
        } else {
            NodeAccess::Unavailable
        }
    };
    let m = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) => return unavailable(e),
    };
    if !m.file_type().is_char_device()
        || device != format!("{}:{}", libc::major(m.rdev()), libc::minor(m.rdev()))
    {
        return NodeAccess::Unavailable;
    }
    let Ok(name) = CString::new(path) else {
        return NodeAccess::Unavailable;
    };
    // SAFETY: the NUL-terminated name is live. access checks permissions
    // without opening the node, reading events or creating a virtual device.
    if unsafe { libc::access(name.as_ptr(), mode) } == 0 {
        NodeAccess::Granted
    } else {
        unavailable(std::io::Error::last_os_error())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn offline_tests_do_not_probe_a_live_session() {
        assert_eq!(DesktopCheck::read(None), DesktopCheck::default());
        let keys = [(4, Unit::new(0x203, b"test", 1))].into();
        assert_eq!(
            MappingCheck::read(Path::new("/"), &keys, &[]),
            MappingCheck::default()
        );
    }
    #[test]
    fn do_not_report_a_reused_or_symlinked_device_as_accessible() {
        assert_eq!(
            access("/dev/null", libc::R_OK, "0:0"),
            NodeAccess::Unavailable
        );
        assert_eq!(access("/dev/null", libc::W_OK, "1:3"), NodeAccess::Granted);
        let temp = tempfile::tempdir().unwrap();
        let link = temp.path().join("event0");
        std::os::unix::fs::symlink("/dev/null", &link).unwrap();
        assert_eq!(
            access(link.to_str().unwrap(), libc::R_OK, "1:3"),
            NodeAccess::Unavailable
        );
    }

    #[test]
    fn a_volume_wheel_or_consumer_keys_alone_are_neither_mouse_nor_typing_keyboard() {
        let bitmap = |codes: &[usize]| {
            let width = usize::BITS as usize;
            let mut words = vec![0usize; 0x110 / width + 1];
            for &code in codes {
                words[code / width] |= 1 << (code % width);
            }
            words
                .iter()
                .rev()
                .map(|v| format!("{v:x}"))
                .collect::<Vec<_>>()
                .join(" ")
        };
        assert_eq!(classify(&bitmap(&[30, 44, 0x110]), "103"), InputKind::Both);
        assert_eq!(classify(&bitmap(&[30, 44]), "100"), InputKind::Keyboard);
        assert_eq!(classify(&bitmap(&[0x110]), "3"), InputKind::Mouse);
        assert_eq!(
            classify(&bitmap(&[115, 114, 0x110]), "100"),
            InputKind::Other
        );
        assert_eq!(classify("?", "3"), InputKind::Other);
        assert_eq!(classify("", ""), InputKind::Other);
    }
}
