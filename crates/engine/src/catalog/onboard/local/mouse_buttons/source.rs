//! Scope a Raw Input sender to the exact USB interface, container and
//! physical arrival. Sibling interfaces can both identify as keyboards.
//! Check the exact interface and HID collection for each connection ID.
use super::*;
use crate::catalog::{
    devnode::{self, Node},
    usb_windows,
};
use windows_sys::Win32::UI::Input::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Port {
    Mouse,
    Keys,
}
impl Port {
    fn hardware(self, pid: u16, hid: bool) -> Option<String> {
        let (interface, collection) = match self {
            Self::Mouse if mouse_ports::dock(pid) || mouse_ports::tilt(pid) => (0, None),
            Self::Mouse => return None,
            Self::Keys => {
                let pad = mouse_ports::thumb(pid)?;
                (pad.interface, pad.collection)
            }
        };
        let mut name = format!("VID_1532&PID_{pid:04X}&MI_{interface:02X}");
        if hid && let Some(n) = collection {
            name.push_str(&format!("&Col{n:02X}"));
        }
        Some(name)
    }
    pub(super) fn matches(self, pid: u16, path: &str) -> bool {
        let Some(expected) = self.hardware(pid, true) else {
            return false;
        };
        let mut parts = path.split('#');
        matches!((parts.next(),parts.next(),parts.next(),parts.next(),parts.next()),
            (Some(bus),Some(hardware),Some(instance),Some(guid),None)
                if bus.eq_ignore_ascii_case(r"\\?\HID")
                && hardware.eq_ignore_ascii_case(&expected)
                && !instance.is_empty() && !guid.is_empty())
    }
    pub(super) fn child(self, bus: &str, pid: u16, id: &str) -> bool {
        let Some(expected) = self.hardware(pid, bus == "HID") else {
            return false;
        };
        let mut parts = id.split('\\');
        matches!((parts.next(),parts.next(),parts.next(),parts.next()),
            (Some(name),Some(hardware),Some(instance),None)
                if name.eq_ignore_ascii_case(bus)
                && hardware.eq_ignore_ascii_case(&expected)
                && !instance.is_empty())
    }
    fn kind(self) -> u32 {
        match self {
            Self::Mouse => RIM_TYPEMOUSE,
            Self::Keys => RIM_TYPEKEYBOARD,
        }
    }
    fn bytes(self) -> u32 {
        HEADER
            + match self {
                Self::Mouse => size_of::<RAWMOUSE>(),
                Self::Keys => size_of::<RAWKEYBOARD>(),
            } as u32
    }
    pub(super) fn unit(self, pid: u16, path: &str) -> Result<Unit> {
        ensure!(self.matches(pid, path), ERROR);
        let instance = devnode::instance_id(path)?;
        ensure!(self.child("HID", pid, &instance), ERROR);
        let input = Node::locate(&instance)?;
        let (port, id) = input.parent()?;
        ensure!(self.child("USB", pid, &id), ERROR);
        let (device, root) = port.parent()?;
        let container = device.container()?;
        ensure!(
            usb_windows::product(&root, |_| true) == Some((pid, false))
                && port.container()? == container
                && input.container()? == container,
            ERROR
        );
        Ok(Unit::new(pid, &container, device.arrival()?))
    }
}

#[derive(Debug)]
pub(super) struct Sender {
    pub handle: usize,
    pub port: Port,
    pub path: String,
}
impl Sender {
    fn find(r: &Request, port: Port) -> Result<Self> {
        let incoming = match port {
            Port::Mouse => raw_wheel::mouse_paths(),
            Port::Keys => raw_wheel::keyboard_paths(),
        }?;
        let mut matched = incoming.into_iter().filter(|(_, path)| {
            port.matches(r.pid, path)
                && port
                    .unit(r.pid, path)
                    .is_ok_and(|unit| unit.token() == r.token)
        });
        let (handle, path) = matched.next().context(ERROR)?;
        ensure!(matched.next().is_none(), ERROR);
        Ok(Self {
            handle: handle as usize,
            port,
            path,
        })
    }
    pub(super) fn current(&self, r: &Request, path: &str, unit: Unit) -> bool {
        self.path.eq_ignore_ascii_case(path)
            && self.port.matches(r.pid, path)
            && unit.pid == r.pid
            && !unit.bluetooth
            && unit.token() == r.token
    }
    fn verify(&self, r: &Request) -> Result<()> {
        let path = raw_wheel::mouse_path(self.handle as _).context(ERROR)?;
        ensure!(self.current(r, &path, self.port.unit(r.pid, &path)?), ERROR);
        Ok(())
    }
}

pub(super) struct Sources(pub Vec<Sender>);
const HEADER: u32 = size_of::<RAWINPUTHEADER>() as u32;
impl Sources {
    pub(super) fn open(r: &Request, mouse: bool, pad: bool) -> Result<Self> {
        let mut sources = vec![];
        if mouse {
            sources.push(Sender::find(r, Port::Mouse)?);
        }
        if pad {
            sources.push(Sender::find(r, Port::Keys)?);
        }
        ensure!(
            !sources.is_empty() && (sources.len() < 2 || sources[0].handle != sources[1].handle),
            ERROR
        );
        Ok(Self(sources))
    }
    pub(super) fn invalidated(
        &self,
        r: &Request,
        kind: usize,
        handle: usize,
        arrived: Option<&str>,
        identify: impl Fn(Port, &str) -> Option<Unit>,
    ) -> bool {
        let owned = self.0.iter().find(|s| s.handle == handle);
        if kind == GIDC_REMOVAL as usize {
            return owned.is_some();
        }
        // Windows may announce devices already present when Raw Input
        // was registered. Only tolerate the same sender, verified again
        // against its original USB arrival, or an unrelated device.
        if kind != GIDC_ARRIVAL as usize {
            return true;
        }
        if let Some(source) = owned {
            return !arrived.is_some_and(|p| p.eq_ignore_ascii_case(&source.path));
        }
        // A separate, verified container may have the same model and
        // interface. Reject an ambiguous second sender or a replacement
        // arrival of our own device. The original handles are rechecked
        // independently even after an unrelated hotplug notification.
        arrived.is_some_and(|path| {
            self.0.iter().any(|s| {
                s.port.matches(r.pid, path)
                    && (s.path.eq_ignore_ascii_case(path)
                        || identify(s.port, path).is_none_or(|unit| {
                            unit.bluetooth
                                || unit.pid != r.pid
                                || unit.token()[..16] == r.token[..16]
                        }))
            })
        })
    }
    pub(super) fn verify(&self, r: &Request) -> Result<()> {
        for source in &self.0 {
            source.verify(r)?;
        }
        Ok(())
    }
    pub(super) fn sender(&self, header: &RAWINPUTHEADER) -> Result<Option<&Sender>> {
        let Some(source) = self.0.iter().find(|s| s.handle == header.hDevice as usize) else {
            return Ok(None);
        };
        ensure!(
            source.handle != 0
                && header.wParam == RIM_INPUTSINK as usize
                && header.dwType == source.port.kind()
                && header.dwSize == source.port.bytes(),
            ERROR
        );
        Ok(Some(source))
    }
    pub(super) fn read(
        &self,
        r: &Request,
        msg: &MSG,
        edges: &input::Edges,
    ) -> Result<Option<input::Event>> {
        let mut header = RAWINPUTHEADER::default();
        let mut len = HEADER;
        // SAFETY: read just the fixed-size header first. Other keyboards
        // and mice never reach the call requesting a payload.
        let n = unsafe {
            GetRawInputData(
                msg.lParam as _,
                RID_HEADER,
                (&raw mut header).cast(),
                &mut len,
                HEADER,
            )
        };
        ensure!(n == HEADER, ERROR);
        let Some(source) = self.sender(&header)? else {
            return Ok(None);
        };
        let mut packet = RAWINPUT::default();
        len = size_of::<RAWINPUT>() as u32;
        // SAFETY: RAWINPUT holds a mouse or keyboard payload. Require the
        // complete expected arm and recheck the sender before reading it.
        let n = unsafe {
            GetRawInputData(
                msg.lParam as _,
                RID_INPUT,
                (&raw mut packet).cast(),
                &mut len,
                HEADER,
            )
        };
        ensure!(
            n == source.port.bytes()
                && self
                    .sender(&packet.header)?
                    .is_some_and(|s| s.handle == source.handle),
            ERROR
        );
        // SAFETY: sender() establishes the union arm. Do not use cursor
        // movement or translate an input into characters.
        let event = unsafe {
            match source.port {
                Port::Keys => input::keyboard(packet.data.keyboard)?,
                Port::Mouse => {
                    let mouse = packet.data.mouse;
                    let buttons = mouse.Anonymous.Anonymous;
                    edges.pointer(
                        buttons.usButtonFlags,
                        buttons.usButtonData as i16,
                        mouse.ulRawButtons,
                    )
                }
            }
        };
        if event.is_some() {
            source.verify(r)?;
            ensure!(r.foreground(), ERROR);
        }
        Ok(event)
    }
}
