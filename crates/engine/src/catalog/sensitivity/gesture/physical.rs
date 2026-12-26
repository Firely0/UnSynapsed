//! Device-specific wheel observation. Run Raw Input in a separate process
//! so its mouse registration cannot replace winit's. Raw Input identifies
//! the sender but cannot selectively suppress the legacy wheel message.
use super::{Detents, Heartbeat, MAX_HOLD, SOURCE_CHANGED, queue_ticks, verified_handles};
use crate::catalog::{onboard::local::raw_wheel, units::Unit};
use anyhow::{Context, Result, ensure};
use std::{
    io::{Read, Write},
    os::windows::{io::AsRawHandle, process::CommandExt},
    process::{Child, Stdio},
    sync::atomic::{AtomicBool, AtomicI32, Ordering},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Storage::FileSystem::{FILE_TYPE_PIPE, GetFileType},
    System::Threading::CREATE_NO_WINDOW,
    UI::WindowsAndMessaging::*,
};

const START: &[u8; 8] = b"dpiw\x01\r\n\0";
const READY: u8 = 0;
const HANDSHAKE: usize = START.len() + 2 + 1 + 24;

struct Helper(Child);

impl Drop for Helper {
    fn drop(&mut self) {
        drop(self.0.stdin.take());
        // This is the gesture thread, not the UI thread. Never leave a
        // receiver running after a profile switch, a key release or exit.
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
        }
        let _ = self.0.wait();
    }
}

fn held(key: u8, heartbeat: &Heartbeat, alive: &AtomicBool) -> bool {
    alive.load(Ordering::Acquire)
        && heartbeat.current()
        && crate::controls::pressed(key).unwrap_or(false)
}

pub(super) fn listen(
    key: u8,
    unit: Unit,
    heartbeat: &Heartbeat,
    alive: &AtomicBool,
    ticks: &AtomicI32,
    wake: &crate::wake::Wake,
) -> Result<()> {
    let mut child = Helper(
        unsynapsed_base::launcher::child_command(std::env::current_exe()?)
            .arg("--dpi-wheel-input")
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?,
    );
    let input = child.0.stdin.as_mut().context("Missing wheel input pipe")?;
    input.write_all(START)?;
    input.write_all(&unit.pid.to_le_bytes())?;
    input.write_all(&[key])?;
    input.write_all(&unit.token())?;
    input.flush()?;

    let deadline = Instant::now() + Duration::from_secs(4);
    let mut ready = false;
    let mut detents = Detents::default();
    while held(key, heartbeat, alive) {
        // A dead helper cannot authorize any buffered wheel events.
        if child.0.try_wait()?.is_some() {
            ensure!(!held(key, heartbeat, alive), SOURCE_CHANGED);
            return Ok(());
        }
        let output = child.0.stdout.as_mut().context(SOURCE_CHANGED)?;
        let available = match raw_wheel::available(output) {
            Ok(n) => n,
            Err(_) if !held(key, heartbeat, alive) => return Ok(()),
            Err(_) => anyhow::bail!(SOURCE_CHANGED),
        };
        if !ready {
            if available != 0 {
                let mut response = [0];
                output.read_exact(&mut response)?;
                ensure!(response[0] == READY, SOURCE_CHANGED);
                ready = true;
            } else {
                ensure!(Instant::now() < deadline, SOURCE_CHANGED);
            }
        } else {
            let steps = drain(output, available, &mut detents, || {
                held(key, heartbeat, alive)
            })?;
            // Discard the whole burst if the source or lease has expired.
            if !held(key, heartbeat, alive) {
                return Ok(());
            }
            ensure!(child.0.try_wait()?.is_none(), SOURCE_CHANGED);
            queue_ticks(ticks, steps, wake);
        }
        thread::sleep(Duration::from_millis(8));
    }
    Ok(())
}

// A partial two-byte step stays in the pipe until it is complete. Drain a
// bounded burst, preserving signed high-resolution motion between reads.
fn drain(
    output: &mut impl Read,
    available: u32,
    detents: &mut Detents,
    current: impl Fn() -> bool,
) -> Result<i32> {
    let mut steps = 0;
    for _ in 0..(available / 2).min(64) {
        if !current() {
            return Ok(0);
        }
        let mut packet = [0; 2];
        output.read_exact(&mut packet).context(SOURCE_CHANGED)?;
        steps += detents.add(i32::from(i16::from_le_bytes(packet)));
    }
    Ok(steps)
}

// Initial arrival notifications are normal. Explicit removal of a selected
// device must end the gesture even if Windows has already recycled its handle.
fn same_devices(expected: &[usize], current: &[usize], removed: Option<usize>) -> bool {
    removed.is_none_or(|h| !expected.contains(&h))
        && super::same_sources(expected, current.iter().copied())
}

fn handshake(bytes: &[u8; HANDSHAKE]) -> Result<(u16, u8, [u8; 24])> {
    ensure!(&bytes[..START.len()] == START, "Unknown DPI wheel request");
    let at = START.len();
    let pid = u16::from_le_bytes([bytes[at], bytes[at + 1]]);
    let key = bytes[at + 2];
    let token: [u8; 24] = bytes[at + 3..].try_into()?;
    ensure!(
        pid != 0 && (104..=115).contains(&key) && token != [0; 24],
        "Invalid DPI wheel identity"
    );
    Ok((pid, key, token))
}

fn run() -> Result<()> {
    let mut rx = std::io::stdin();
    let mut tx = std::io::stdout();
    ensure!(
        unsafe {
            GetFileType(rx.as_raw_handle()) == FILE_TYPE_PIPE
                && GetFileType(tx.as_raw_handle()) == FILE_TYPE_PIPE
        },
        "Missing parent pipes"
    );
    let deadline = Instant::now() + Duration::from_secs(2);
    while raw_wheel::available(&rx)? < HANDSHAKE as u32 {
        ensure!(Instant::now() < deadline, "Missing DPI wheel handshake");
        thread::sleep(Duration::from_millis(10));
    }
    let mut request = [0; HANDSHAKE];
    ensure!(
        raw_wheel::available(&rx)? == HANDSHAKE as u32,
        "Unexpected DPI wheel request"
    );
    rx.read_exact(&mut request)?;
    let (pid, key, token) = handshake(&request)?;
    ensure!(
        !crate::TEST_SUPPORT && crate::controls::pressed(key)?,
        "Inactive sensitivity shortcut"
    );
    let start = Instant::now();
    // Register before enumerating: device changes during identification
    // are queued and invalidate this gesture instead of rebinding it.
    let receiver = raw_wheel::Receiver::new()?;
    let (handles, _) = verified_handles(pid, token)?;
    if !crate::controls::pressed(key)? {
        return Ok(());
    }
    tx.write_all(&[READY])?;
    tx.flush()?;
    let mut msg = MSG::default();
    let mut checked = Instant::now();
    while start.elapsed() < MAX_HOLD && unsafe { GetMessageW(&mut msg, receiver.0, 0, 0) } > 0 {
        // Check the parent/key even under a continuous stream of movement
        // messages: WM_TIMER can be deferred while the queue is busy.
        if checked.elapsed() >= Duration::from_millis(32) || msg.message == WM_TIMER {
            if raw_wheel::available(&rx)? != 0 || !crate::controls::pressed(key)? {
                break;
            }
            checked = Instant::now();
        }
        match msg.message {
            WM_INPUT => {
                let input = msg.lParam as _;
                let wheel = raw_wheel::mouse_sender(input)
                    .filter(|h| handles.contains(&(*h as usize)))
                    .and_then(|h| raw_wheel::delta(input, h).map(|delta| (h, delta)));
                // Windows owns the raw input message; do default cleanup
                // even when it comes from a different mouse.
                unsafe {
                    DefWindowProcW(msg.hwnd, msg.message, msg.wParam, msg.lParam);
                }
                if let Some((handle, delta)) = wheel.filter(|(_, n)| *n != 0) {
                    if !crate::controls::pressed(key)? {
                        break;
                    }
                    // Revalidate only actual wheel events, not high-rate
                    // motion reports. A recycled handle cannot authorize
                    // a different physical arrival before its notification.
                    ensure!(
                        raw_wheel::mouse_path(handle).is_some_and(|path| {
                            crate::matching::windows::target_path(&path, pid)
                                && crate::catalog::units::matches_input(pid, &path, token)
                        }),
                        "DPI wheel source changed"
                    );
                    if !crate::controls::pressed(key)? {
                        break;
                    }
                    tx.write_all(&delta.to_le_bytes())?;
                    tx.flush()?;
                }
            }
            WM_INPUT_DEVICE_CHANGE => {
                let removed = (msg.wParam == GIDC_REMOVAL as usize).then_some(msg.lParam as usize);
                let (current, _) = verified_handles(pid, token)?;
                ensure!(same_devices(&handles, &current, removed), SOURCE_CHANGED);
            }
            WM_CLOSE => anyhow::bail!("DPI wheel receiver closed"),
            WM_TIMER => {}
            _ => unsafe {
                DispatchMessageW(&msg);
            },
        }
    }
    Ok(())
}

pub fn helper() {
    if run().is_err() {
        // stdout carries only the binary protocol. Never echo raw paths or tokens.
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keep_the_original_arrival_across_notifications() {
        let handles = &[17, 42];
        assert!(same_devices(handles, &[42, 17], None));
        assert!(same_devices(handles, &[17, 42], Some(3)));
        assert!(!same_devices(handles, &[17, 42], Some(42)));
        assert!(!same_devices(handles, &[17, 17], None));
        assert!(!same_devices(handles, &[42, 23], None));
    }
    #[test]
    fn partial_high_resolution_packets_never_outlive_a_hold() {
        let mut detents = Detents::default();
        let mut input = &[60, 0, 60, 0, 136, 255][..];
        assert_eq!(drain(&mut input, 3, &mut detents, || true).unwrap(), 0);
        assert_eq!(input.len(), 4);
        assert_eq!(drain(&mut input, 2, &mut detents, || true).unwrap(), 1);
        assert_eq!(drain(&mut input, 2, &mut detents, || true).unwrap(), -1);
        assert!(drain(&mut input, 2, &mut detents, || true).is_err());

        let held = std::cell::Cell::new(true);
        let bytes = [120, 0].repeat(70);
        let mut input = bytes.as_slice();
        assert_eq!(
            drain(&mut input, 140, &mut detents, || held.replace(false)).unwrap(),
            0
        );
        assert_eq!(input.len(), 138);
        assert_eq!(drain(&mut input, 138, &mut detents, || true).unwrap(), 64);
        assert_eq!(input.len(), 10);
    }
    #[test]
    fn handshake_requires_nonzero_identity_and_allowed_hold_key() {
        let mut bytes = [0; HANDSHAKE];
        bytes[..START.len()].copy_from_slice(START);
        let at = START.len();
        bytes[at..at + 2].copy_from_slice(&0x00a4u16.to_le_bytes());
        bytes[at + 2] = 104;
        assert!(handshake(&bytes).is_err());
        bytes[at + 3..].fill(7);
        assert_eq!(handshake(&bytes).unwrap(), (0x00a4, 104, [7; 24]));
        bytes[at + 2] = 68;
        assert!(handshake(&bytes).is_err());
        bytes[at + 2] = 115;
        bytes[at..at + 2].fill(0);
        assert!(handshake(&bytes).is_err());
        bytes[at] = 1;
        bytes[0] = 0;
        assert!(handshake(&bytes).is_err());
    }
}
