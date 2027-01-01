//! Additional actions on identified USB mouse controls. Windows
//! delivers the original event normally. Only a switch number and edge,
//! scoped to one live USB arrival and one foreground window, can leave
//! the helper. No key history, pointer coordinates or device paths.
use super::raw_wheel;
use crate::{
    catalog::{onboard::keypad::NUMBERS, units::Unit},
    game_keys::{
        mouse_ports::{self, eligible},
        pointer::Button,
    },
};
use anyhow::{Context, Result, ensure};
use std::{
    io::{Read, Write},
    os::windows::{io::AsRawHandle, process::CommandExt},
    process::{Child, Stdio},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Storage::FileSystem::{FILE_TYPE_PIPE, GetFileType},
    System::{SystemInformation::GetTickCount, Threading::CREATE_NO_WINDOW},
    UI::WindowsAndMessaging::*,
};
mod input;
mod source;
#[cfg(test)]
mod tests;

const ERROR: &str = "The selected device changed. Refresh the device list.";
const START: &[u8; 8] = b"mbtn\x01\r\n\0";
const SIZE: usize = 8 + 2 + 24 + 8 + 4 + 4;
const READY: u8 = 0;
const VERIFIED: u8 = 0x7f;
const DOWN: u8 = 0x80;
const FIRST_TILT: usize = NUMBERS.len() + 6;
const COUNT: usize = FIRST_TILT + 2;
const TIMEOUT: Duration = Duration::from_secs(2);

fn packet(change: u8, sent: u32) -> [u8; 5] {
    let mut frame = [0; 5];
    frame[0] = change;
    frame[1..].copy_from_slice(&sent.to_le_bytes());
    frame
}

fn age(frame: [u8; 5], now: u32) -> Duration {
    let [_, a, b, c, d] = frame;
    Duration::from_millis(u64::from(
        now.wrapping_sub(u32::from_le_bytes([a, b, c, d])),
    ))
}

fn usage(index: usize) -> Option<u8> {
    match index {
        0..12 => Some(NUMBERS[index].1),
        12..COUNT => Some(Button::Right as u8 + (index - 12) as u8),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Request {
    pid: u16,
    token: [u8; 24],
    window: u64,
    process: u32,
    selection: u32,
}
impl Request {
    fn encode(&self) -> [u8; SIZE] {
        let mut buf = [0; SIZE];
        buf[..8].copy_from_slice(START);
        buf[8..10].copy_from_slice(&self.pid.to_le_bytes());
        buf[10..34].copy_from_slice(&self.token);
        buf[34..42].copy_from_slice(&self.window.to_le_bytes());
        buf[42..46].copy_from_slice(&self.process.to_le_bytes());
        buf[46..].copy_from_slice(&self.selection.to_le_bytes());
        buf
    }
    fn decode(buf: &[u8; SIZE]) -> Option<Self> {
        let pid = u16::from_le_bytes(buf[8..10].try_into().ok()?);
        let token: [u8; 24] = buf[10..34].try_into().ok()?;
        let window = u64::from_le_bytes(buf[34..42].try_into().ok()?);
        let process = u32::from_le_bytes(buf[42..46].try_into().ok()?);
        let selection = u32::from_le_bytes(buf[46..].try_into().ok()?);
        (&buf[..8] == START
            && mouse_ports::supported(pid)
            && token[..16] != [0; 16]
            && token[16..] != [0; 8]
            && process != 0
            && window != 0
            && usize::try_from(window).is_ok()
            && selection != 0
            && selection >> COUNT == 0
            && (0..COUNT)
                .all(|i| selection & (1 << i) == 0 || usage(i).is_some_and(|u| eligible(pid, u))))
        .then_some(Self {
            pid,
            token,
            window,
            process,
            selection,
        })
    }
    fn foreground(&self) -> bool {
        let mut owner = 0;
        // SAFETY: read only the current HWND and its owning process ID.
        let window = unsafe { GetForegroundWindow() };
        window as usize as u64 == self.window
            && unsafe { GetWindowThreadProcessId(window, &mut owner) } != 0
            && owner == self.process
            && crate::foreground::interactive()
    }
    fn event(&self, frame: [u8; 5], now: u32) -> Option<(u8, bool)> {
        let i = usize::from((frame[0] & !DOWN).checked_sub(1)?);
        let key = usage(i)?;
        (age(frame, now) <= Duration::from_millis(100) && self.selection & (1 << i) != 0)
            .then_some((key, frame[0] & DOWN != 0))
    }
}

// The helper may stall with both pipes still open. Verify progress even
// when no button is changing, so a held action cannot outlive the source.
struct Heartbeat {
    sent: Instant,
    verified: Instant,
}
impl Heartbeat {
    fn start(now: Instant) -> Self {
        Self {
            sent: now,
            verified: now,
        }
    }
    fn ping(&mut self, now: Instant) -> Result<bool> {
        ensure!(now.duration_since(self.verified) < TIMEOUT, ERROR);
        if now.duration_since(self.sent) < Duration::from_millis(250) {
            return Ok(false);
        }
        self.sent = now;
        Ok(true)
    }
    fn receive(
        &mut self,
        request: &Request,
        frame: [u8; 5],
        now: Instant,
        tick: u32,
    ) -> Result<Option<(u8, bool)>> {
        if frame[0] == VERIFIED {
            // A delayed check cannot renew the session beyond the
            // original verification time. It carries no action.
            let delay = age(frame, tick);
            ensure!(delay < TIMEOUT, ERROR);
            self.verified = now.checked_sub(delay).context(ERROR)?;
            return Ok(None);
        }
        request.event(frame, tick).map(Some).context(ERROR)
    }
}

/// Owned by the session worker, never waited on from a window callback.
pub struct Observer {
    child: Child,
    request: Request,
    heartbeat: Heartbeat,
}
impl Drop for Observer {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
    }
}
impl Observer {
    pub fn open(
        unit: Unit,
        window: u64,
        process: u32,
        selected: impl Iterator<Item = u8>,
    ) -> Result<Self> {
        ensure!(!crate::TEST_SUPPORT && !unit.bluetooth, ERROR);
        let mut selection = 0;
        for key in selected {
            let i = (0..COUNT).find(|&i| usage(i) == Some(key)).context(ERROR)?;
            selection |= 1 << i;
        }
        let request = Request {
            pid: unit.pid,
            token: unit.token(),
            window,
            process,
            selection,
        };
        let data = request.encode();
        ensure!(
            Request::decode(&data).as_ref() == Some(&request)
                && request.process != std::process::id()
                && request.foreground(),
            ERROR
        );
        let child = unsynapsed_base::launcher::child_command(std::env::current_exe()?)
            .arg("--local-mouse-buttons")
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut observer = Self {
            child,
            request,
            heartbeat: Heartbeat::start(Instant::now()),
        };
        observer
            .child
            .stdin
            .as_mut()
            .context(ERROR)?
            .write_all(&data)?;
        let output = observer.child.stdout.as_mut().context(ERROR)?;
        while raw_wheel::available(output)? == 0 {
            ensure!(
                observer.heartbeat.sent.elapsed() < Duration::from_millis(800)
                    && observer.request.foreground(),
                ERROR
            );
            thread::sleep(Duration::from_millis(5));
        }
        let mut ready = [0];
        output.read_exact(&mut ready)?;
        ensure!(ready == [READY] && observer.request.foreground(), ERROR);
        observer.heartbeat = Heartbeat::start(Instant::now());
        Ok(observer)
    }

    pub fn edge(&mut self) -> Result<Option<(u8, bool)>> {
        ensure!(
            self.child.try_wait()?.is_none() && self.request.foreground(),
            ERROR
        );
        if self.heartbeat.ping(Instant::now())? {
            self.child.stdin.as_mut().context(ERROR)?.write_all(&[1])?;
        }
        let output = self.child.stdout.as_mut().context(ERROR)?;
        let len = raw_wheel::available(output)?;
        ensure!(len <= 5 * 128, ERROR);
        if len < 5 {
            return Ok(None);
        }
        let mut frame = [0; 5];
        output.read_exact(&mut frame)?;
        ensure!(
            self.child.try_wait()?.is_none() && self.request.foreground(),
            ERROR
        );
        // SAFETY: MSG.time uses the same 32-bit uptime clock.
        self.heartbeat
            .receive(&self.request, frame, Instant::now(), unsafe {
                GetTickCount()
            })
    }
}

pub fn helper() {
    // Like --wheel-input, the helper never prints a diagnostic on stdout.
    if !crate::TEST_SUPPORT {
        let _ = listen();
    }
}
fn listen() -> Result<()> {
    let mut rx = std::io::stdin();
    let mut tx = std::io::stdout();
    // SAFETY: both borrowed standard handles outlive this check.
    ensure!(
        unsafe {
            GetFileType(rx.as_raw_handle()) == FILE_TYPE_PIPE
                && GetFileType(tx.as_raw_handle()) == FILE_TYPE_PIPE
        },
        ERROR
    );
    let mut heartbeat = Instant::now();
    while raw_wheel::available(&rx)? < SIZE as u32 {
        ensure!(heartbeat.elapsed() < Duration::from_secs(2), ERROR);
        thread::sleep(Duration::from_millis(5));
    }
    let mut data = [0; SIZE];
    rx.read_exact(&mut data)?;
    let request = Request::decode(&data)
        .filter(|r| r.foreground())
        .context(ERROR)?;
    let mouse = request.selection >> 12 != 0;
    let pad = request.selection & 0xfff != 0;
    let receiver = raw_wheel::Receiver::buttons(mouse, pad)?;
    let sources = source::Sources::open(&request, mouse, pad)?;
    let mut edges = input::Edges::start(request.selection)?;
    ensure!(request.foreground(), ERROR);
    tx.write_all(&[READY])?;
    tx.flush()?;
    heartbeat = Instant::now();
    let mut verified = heartbeat;
    let mut msg = MSG::default();
    // SAFETY: receive only on our own hidden window. Its 100ms timer
    // bounds the wait even when the selected device is idle.
    while unsafe { GetMessageW(&mut msg, receiver.0, 0, 0) } > 0 {
        ensure!(request.foreground() && heartbeat.elapsed() < TIMEOUT, ERROR);
        let waiting = raw_wheel::available(&rx)?;
        ensure!(waiting <= 8, ERROR);
        for _ in 0..waiting {
            let mut b = [0];
            rx.read_exact(&mut b)?;
            ensure!(b == [1], ERROR);
            heartbeat = Instant::now();
        }
        if verified.elapsed() >= Duration::from_millis(500) {
            sources.verify(&request)?;
            verified = Instant::now();
            // SAFETY: both processes read the same system uptime clock.
            tx.write_all(&packet(VERIFIED, unsafe { GetTickCount() }))?;
            tx.flush()?;
        }
        match msg.message {
            WM_INPUT_DEVICE_CHANGE => {
                let path = (msg.wParam == GIDC_ARRIVAL as usize)
                    .then(|| raw_wheel::mouse_path(msg.lParam as _))
                    .flatten();
                ensure!(
                    !sources.invalidated(
                        &request,
                        msg.wParam,
                        msg.lParam as usize,
                        path.as_deref(),
                        |port, path| port.unit(request.pid, path).ok(),
                    ),
                    ERROR
                );
                sources.verify(&request)?;
            }
            WM_CLOSE => break,
            WM_TIMER => edges.refresh()?,
            WM_INPUT => {
                let event = sources.read(&request, &msg, &edges);
                // SAFETY: normal cleanup of this WM_INPUT. No legacy
                // messages are suppressed or synthesized by this helper.
                unsafe { DefWindowProcW(msg.hwnd, msg.message, msg.wParam, msg.lParam) };
                if let Some(input) = event? {
                    edges.accept(input, |change| {
                        tx.write_all(&packet(change, msg.time))?;
                        tx.flush()?;
                        Ok(())
                    })?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}
