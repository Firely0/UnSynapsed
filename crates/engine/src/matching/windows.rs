//! Run the Raw Input window separately, leaving winit's per-process mouse
//! registration untouched. Only progress and a final ratio cross the pipes.
use super::*;
use crate::catalog::onboard::local::raw_wheel::{Receiver, available, mouse_paths};
use anyhow::Context;
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    os::windows::{io::AsRawHandle, process::CommandExt},
    process::Stdio,
    thread,
};
use windows_sys::Win32::{
    Storage::FileSystem::{FILE_TYPE_PIPE, GetFileType},
    System::Threading::CREATE_NO_WINDOW,
    UI::{Input::*, WindowsAndMessaging::*},
};
const REQUEST: &[u8; 8] = b"match1\r\n";
const LOST: &str =
    "Mouse calibration stopped. Check both connections and keep UnSynapsed in front.";

pub(super) fn compare(
    pid: u16,
    base: u16,
    update: impl Fn(Progress) -> Result<bool>,
) -> Result<()> {
    let mut child = unsynapsed_base::launcher::child_command(std::env::current_exe()?)
        .arg("--compare-mice")
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let result = (|| {
        let input = child.stdin.as_mut().context(LOST)?;
        let output = child.stdout.as_mut().context(LOST)?;
        input.write_all(REQUEST)?;
        input.write_all(&pid.to_le_bytes())?;
        input.write_all(&base.to_le_bytes())?;
        input.write_all(&std::process::id().to_le_bytes())?;
        input.flush()?;
        let mut current = Progress::default();
        loop {
            while available(output).map_err(|_| anyhow::anyhow!(LOST))? >= 4 {
                let mut data = [0; 4];
                output.read_exact(&mut data)?;
                let [flags, n, lo, hi] = data;
                match flags {
                    240 => {
                        anyhow::bail!("Connect two separate mice, including the selected device.")
                    }
                    241 => anyhow::bail!(
                        "Use only the two mice. Move both in the same horizontal direction and stop."
                    ),
                    242 => anyhow::bail!("{EXPIRED}"),
                    0..=3 => {}
                    _ => anyhow::bail!(LOST),
                }
                let dpi = u16::from_le_bytes([lo, hi]);
                current = Progress {
                    target: flags & 1 != 0,
                    reference: flags & 2 != 0,
                    percent: n,
                    dpi: (dpi != 0).then_some(dpi),
                };
                if current.dpi.is_some() {
                    break;
                }
            }
            if update(current)? {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(12));
        }
    })();
    drop(child.stdin.take());
    if !matches!(child.try_wait(), Ok(Some(_))) {
        let _ = child.kill();
    }
    let _ = child.wait();
    result
}

pub(crate) fn target_path(name: &str, pid: u16) -> bool {
    let mut part = name.split('#');
    if !part
        .next()
        .is_some_and(|v| v.eq_ignore_ascii_case(r"\\?\hid"))
    {
        return false;
    }
    let Some(hardware) = part.next() else {
        return false;
    };
    // Bluetooth HID paths can also contain the Bluetooth SIG vendor prefix.
    let mut vid = false;
    let mut product = false;
    for v in hardware.to_ascii_uppercase().split('&') {
        vid |= matches!(v, "VID_1532" | "VID&00021532" | "VID_00021532" | "00021532");
        product |= v == format!("PID_{pid:04X}") || v == format!("{pid:04X}");
    }
    vid && product
}

fn motion(input: HRAWINPUT) -> Option<(usize, i32, i32)> {
    let mut raw = RAWINPUT::default();
    let mut size = size_of::<RAWINPUT>() as u32;
    // SAFETY: raw has the requested size and alignment. Read the mouse
    // union only after verifying the complete record and its tag.
    let result = unsafe {
        GetRawInputData(
            input,
            RID_INPUT,
            (&raw mut raw).cast(),
            &mut size,
            size_of::<RAWINPUTHEADER>() as u32,
        )
    };
    if result != size_of::<RAWINPUT>() as u32
        || raw.header.dwType != RIM_TYPEMOUSE
        || raw.header.hDevice.is_null()
    {
        return None;
    }
    let m = unsafe { raw.data.mouse };
    (m.usFlags & MOUSE_MOVE_ABSOLUTE == 0).then_some((
        raw.header.hDevice as usize,
        m.lLastX,
        m.lLastY,
    ))
}

pub fn helper() -> Result<()> {
    let mut rx = std::io::stdin();
    let mut tx = std::io::stdout();
    ensure!(
        unsafe {
            GetFileType(rx.as_raw_handle()) == FILE_TYPE_PIPE
                && GetFileType(tx.as_raw_handle()) == FILE_TYPE_PIPE
        },
        "Parent pipes required"
    );
    let wait = Instant::now();
    while available(&rx)? < 16 {
        ensure!(wait.elapsed() < Duration::from_secs(2), "Parent went away");
        thread::sleep(Duration::from_millis(8));
    }
    let mut packet = [0; 16];
    rx.read_exact(&mut packet)?;
    ensure!(&packet[..8] == REQUEST, "Missing calibration request");
    let pid = u16::from_le_bytes([packet[8], packet[9]]);
    let base = u16::from_le_bytes([packet[10], packet[11]]);
    let parent = u32::from_le_bytes(packet[12..].try_into()?);
    ensure!(
        pid != 0 && parent != 0 && base >= 100,
        "Missing calibration target"
    );
    let mut send = |data: [u8; 4]| -> Result<()> {
        tx.write_all(&data)?;
        tx.flush()?;
        Ok(())
    };
    let ids: BTreeMap<usize, bool> = mouse_paths()?
        .into_iter()
        .map(|(handle, path)| (handle as usize, target_path(&path, pid)))
        .collect();
    if !ids.values().any(|&v| v) || ids.values().all(|&v| v) {
        return send([240, 0, 0, 0]);
    }
    let receiver = Receiver::new()?;
    let mut m = Measure::new(base);
    let start = Instant::now();
    let mut msg = MSG::default();
    let mut previous = start;
    while unsafe { GetMessageW(&mut msg, receiver.0, 0, 0) } > 0 {
        let mut focused = 0;
        unsafe {
            GetWindowThreadProcessId(GetForegroundWindow(), &mut focused);
        }
        match msg.message {
            WM_INPUT => {
                let sample = (focused == parent)
                    .then(|| motion(msg.lParam as _))
                    .flatten();
                unsafe {
                    DefWindowProcW(msg.hwnd, msg.message, msg.wParam, msg.lParam);
                }
                if let Some((id, x, y)) = sample {
                    let Some(&selected) = ids.get(&id) else {
                        break;
                    };
                    if m.add(selected, id, x, y).is_err() {
                        return send([241, 0, 0, 0]);
                    }
                }
            }
            WM_INPUT_DEVICE_CHANGE
                if msg.wParam == GIDC_REMOVAL as usize
                    && ids.contains_key(&(msg.lParam as usize)) =>
            {
                break;
            }
            WM_CLOSE => break,
            WM_TIMER => (),
            _ => unsafe {
                DispatchMessageW(&msg);
            },
        }
        if focused != parent {
            break;
        }
        if previous.elapsed() >= Duration::from_millis(30) {
            if start.elapsed() >= TIMEOUT {
                return send([242, 0, 0, 0]);
            }
            if available(&rx)? != 0 {
                break;
            }
            previous = Instant::now();
            let Ok(progress) = m.poll() else {
                return send([241, 0, 0, 0]);
            };
            let [lo, hi] = progress.dpi.unwrap_or(0).to_le_bytes();
            send([
                u8::from(progress.target) + u8::from(progress.reference) * 2,
                progress.percent,
                lo,
                hi,
            ])?;
            if progress.dpi.is_some() {
                break;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn match_product_components_only() {
        assert!(target_path(r"\\?\HID#VID_1532&PID_00A4&MI_00#00", 164));
        assert!(!target_path(r"\\?\HID#VID_1532&PID_00A40&MI_00#00", 164));
        assert!(!target_path(r"\\?\HID#VID_0153&PID_00A4&MI_00#00", 164));
    }
}
