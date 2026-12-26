//! Windows device-specific control and completion transport. This file is
//! private to the replacement backend. No raw command or packet API crosses it.
use super::super::{
    accessory::Transport,
    protocol::{IOCTL, Reply, Request},
};
use super::{Entry, FilterPort, Packet};
use std::{
    cell::UnsafeCell,
    fs::{File, OpenOptions},
    io,
    os::windows::{
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{ERROR_GEN_FAILURE, ERROR_IO_INCOMPLETE, ERROR_IO_PENDING, WAIT_TIMEOUT},
    Storage::FileSystem::FILE_FLAG_OVERLAPPED,
    System::{
        IO::{CancelIoEx, DeviceIoControl, GetOverlappedResult, GetOverlappedResultEx, OVERLAPPED},
        Threading::CreateEventW,
    },
};

const WAIT_TURN: u32 = 0x88883018;
const ADD_TURN: u32 = 0x88883024;
const REMOVE_TURN: u32 = 0x8888302c;
const READ_TURN: u32 = 0x88883030;
const ENABLE_TURNS: u32 = 0x88883034;

fn event() -> io::Result<OwnedHandle> {
    // SAFETY: unnamed manual-reset event, non-inheritable default security.
    let handle = unsafe { CreateEventW(null(), 1, 0, null()) };
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: CreateEventW returned a new owned handle.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

fn cancel(file: &File, request: *const OVERLAPPED) {
    let mut n = 0;
    // SAFETY: each request is stable until its final completion, even if
    // cancellation races a successful completion or unplug.
    unsafe {
        CancelIoEx(file.as_raw_handle(), request);
        GetOverlappedResult(file.as_raw_handle(), request, &mut n, 1);
    }
}

struct Read {
    state: UnsafeCell<OVERLAPPED>,
    data: UnsafeCell<Packet>,
    _event: OwnedHandle,
}
pub(super) struct Port {
    file: File,
    read: Box<Read>,
    pending: bool,
}

impl Port {
    pub(super) fn open(path: &str) -> io::Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .custom_flags(FILE_FLAG_OVERLAPPED)
            .open(path)?;
        let signal = event()?;
        let state = OVERLAPPED {
            hEvent: signal.as_raw_handle(),
            ..Default::default()
        };
        Ok(Self {
            file,
            read: Box::new(Read {
                state: UnsafeCell::new(state),
                data: UnsafeCell::new([0; size_of::<Packet>()]),
                _event: signal,
            }),
            pending: false,
        })
    }

    fn control(&self, operation: u32, args: &[u8], response: &mut [u8]) -> io::Result<usize> {
        control(&self.file, &event()?, operation, args, response)
    }
}

impl FilterPort for Port {
    fn next(&mut self) -> io::Result<Option<Packet>> {
        let state = self.read.state.get();
        let data = self.read.data.get();
        let file = self.file.as_raw_handle();
        let mut n = 0;
        // SAFETY: the boxed fields have stable addresses. Only inspect or
        // reuse a buffer after completion, and drain it in Drop on exit.
        unsafe {
            if !self.pending {
                *state = OVERLAPPED {
                    hEvent: self.read._event.as_raw_handle(),
                    ..Default::default()
                };
                if DeviceIoControl(
                    file,
                    WAIT_TURN,
                    null(),
                    0,
                    data.cast(),
                    size_of::<Packet>() as u32,
                    null_mut(),
                    state,
                ) == 0
                {
                    let e = io::Error::last_os_error();
                    if e.raw_os_error() != Some(ERROR_IO_PENDING as i32) {
                        return Err(e);
                    }
                }
                self.pending = true;
            }
            if GetOverlappedResult(file, state, &mut n, 0) == 0 {
                let e = io::Error::last_os_error();
                if matches!(e.raw_os_error(), Some(x) if x == ERROR_IO_INCOMPLETE as i32 || x == WAIT_TIMEOUT as i32)
                {
                    return Ok(None);
                }
                return Err(e);
            }
            self.pending = false;
            if n as usize != size_of::<Packet>() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Incomplete input response",
                ));
            }
            Ok(Some(*data))
        }
    }
    fn entry(&self, index: usize) -> io::Result<Option<Entry>> {
        let mut entry = [0; size_of::<Entry>()];
        match self.control(READ_TURN, &(index as u32).to_le_bytes(), &mut entry) {
            Ok(n) if n == entry.len() => Ok(Some(entry)),
            Ok(_) => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Incomplete input registration",
            )),
            // RzCommon returns STATUS_UNSUCCESSFUL for an out-of-range index.
            Err(e) if e.raw_os_error() == Some(ERROR_GEN_FAILURE as i32) => Ok(None),
            Err(e) => Err(e),
        }
    }
    fn add(&self, entry: &Entry) -> io::Result<()> {
        self.control(ADD_TURN, entry, &mut []).map(drop)
    }
    fn remove(&self, entry: &Entry) -> io::Result<()> {
        self.control(REMOVE_TURN, &entry[..32], &mut []).map(drop)
    }
    fn enable(&self, enabled: bool) -> io::Result<()> {
        self.control(ENABLE_TURNS, &u32::from(enabled).to_le_bytes(), &mut [])
            .map(drop)
    }
}

impl Drop for Port {
    fn drop(&mut self) {
        if self.pending {
            cancel(&self.file, self.read.state.get());
        }
    }
}

fn control(
    device: &File,
    signal: &OwnedHandle,
    operation: u32,
    args: &[u8],
    response: &mut [u8],
) -> io::Result<usize> {
    let mut ov = OVERLAPPED {
        hEvent: signal.as_raw_handle(),
        ..Default::default()
    };
    let mut n = 0;
    let input = if args.is_empty() {
        null()
    } else {
        args.as_ptr().cast()
    };
    let output = if response.is_empty() {
        null_mut()
    } else {
        response.as_mut_ptr().cast()
    };
    let file = device.as_raw_handle();
    // SAFETY: fixed-size input/output slices and OVERLAPPED stay live
    // until completion. Never release memory just because a timer fired.
    unsafe {
        if DeviceIoControl(
            file,
            operation,
            input,
            args.len() as u32,
            output,
            response.len() as u32,
            null_mut(),
            &raw mut ov,
        ) == 0
        {
            let e = io::Error::last_os_error();
            if e.raw_os_error() != Some(ERROR_IO_PENDING as i32) {
                return Err(e);
            }
        }
        if GetOverlappedResultEx(file, &raw const ov, &mut n, 600, 0) == 0 {
            let e = io::Error::last_os_error();
            cancel(device, &raw const ov);
            return Err(e);
        }
    }
    Ok(n as usize)
}

pub(super) struct Direct {
    file: File,
    signal: OwnedHandle,
}

impl Direct {
    pub(super) fn open(path: &str) -> io::Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .custom_flags(FILE_FLAG_OVERLAPPED)
            .open(path)?;
        Ok(Self {
            file,
            signal: event()?,
        })
    }
}

impl Transport for Direct {
    fn exchange(&mut self, request: &Request, reply: &mut Reply) -> anyhow::Result<()> {
        // SAFETY: repr(C) structures with no padding and only unsigned
        // integer fields. The control call waits for completion or cancel.
        let (input, output) = unsafe {
            (
                std::slice::from_raw_parts(
                    std::ptr::from_ref(request).cast(),
                    size_of::<Request>(),
                ),
                std::slice::from_raw_parts_mut(
                    std::ptr::from_mut(reply).cast(),
                    size_of::<Reply>(),
                ),
            )
        };
        let bytes = control(&self.file, &self.signal, IOCTL, input, output)?;
        anyhow::ensure!(bytes == output.len(), "Incomplete accessory response");
        Ok(())
    }
}
