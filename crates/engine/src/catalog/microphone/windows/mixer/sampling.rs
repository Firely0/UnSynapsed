//! Query the selected capture endpoint's current WAVEFORMATEX and use
//! IAudioClient to reject unsupported changes before asking Windows.
use super::*;
use crate::catalog::levels::rates::{Edit as RateEdit, Format, rates};
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(C, align(8))]
struct Wave([u8; 40]);
impl Wave {
    fn hz(self) -> u32 {
        u32::from_le_bytes(self.0[4..8].try_into().unwrap())
    }
    fn rate(mut self, hz: u32) -> Result<Self> {
        let u16at = |i| u16::from_le_bytes([self.0[i], self.0[i + 1]]);
        let tag = u16at(0);
        let extra = u16at(16);
        let channels = u16at(2);
        let depth = u16at(14);
        let stride = u32::from(u16at(12));
        let base = match (tag, extra) {
            (1 | 3, 0) => tag as u32,
            (0xfffe, 22) => {
                ensure!(
                    self.0[28..] == [0, 0, 16, 0, 128, 0, 0, 170, 0, 56, 155, 113],
                    "Unknown endpoint audio format"
                );
                u32::from_le_bytes(self.0[24..28].try_into().unwrap())
            }
            _ => bail!("Unexpected sample format"),
        };
        ensure!(
            matches!(base, 1 | 3)
                && (1..=32).contains(&channels)
                && matches!(depth, 16 | 24 | 32)
                && stride == u32::from(channels) * u32::from(depth) / 8
                && (8000..=384000).contains(&hz)
                && self.hz().checked_mul(stride)
                    == Some(u32::from_le_bytes(self.0[8..12].try_into().unwrap())),
            "Only standard PCM and float microphone formats are supported"
        );
        self.0[4..8].copy_from_slice(&hz.to_le_bytes());
        self.0[8..12].copy_from_slice(&(hz * stride).to_le_bytes());
        Ok(self)
    }
}
#[repr(C)]
struct Client {
    // IAudioClient: Initialize, GetBufferSize, GetStreamLatency, GetCurrentPadding.
    first_four: [usize; 4],
    supports: unsafe extern "system" fn(Raw, i32, *const u8, *mut *mut u8) -> HRESULT,
}
fn current(policy: &Com<Policy>, id: &[u16]) -> Result<Wave> {
    // SAFETY: GetDeviceFormat returns a task-allocated WAVEFORMATEX.
    // Read only the 18-byte header plus the declared extension if it fits.
    unsafe {
        let mut buf = ptr::null_mut();
        check(
            (policy.vtable().methods.get_format)(policy.raw(), id.as_ptr(), 0, &mut buf),
            "Microphone format",
        )?;
        ensure!(!buf.is_null(), "Missing endpoint format");
        let mut wave = Wave([0; 40]);
        ptr::copy_nonoverlapping(buf, wave.0.as_mut_ptr(), 18);
        let size = u16::from_le_bytes([wave.0[16], wave.0[17]]);
        if size == 22 {
            ptr::copy_nonoverlapping(buf.add(18), wave.0.as_mut_ptr().add(18), 22)
        }
        CoTaskMemFree(buf.cast());
        wave.rate(wave.hz())
    }
}
fn idle(device: &Com<Device>) -> Result<bool> {
    use ::windows::{
        Win32::{
            Media::Audio::{AudioSessionStateActive, IAudioSessionManager2, IMMDevice},
            System::Com::CLSCTX_ALL,
        },
        core::Interface,
    };
    let raw = device.raw();
    // SAFETY: the physical capture IMMDevice and its apartment outlive all
    // borrowed interfaces. Only read session state. Never open a stream to
    // probe availability, or enumerate the owners of other applications.
    unsafe {
        let endpoint = IMMDevice::from_raw_borrowed(&raw).context("Microphone changed")?;
        let sessions: IAudioSessionManager2 = endpoint.Activate(CLSCTX_ALL, None)?;
        let list = sessions.GetSessionEnumerator()?;
        let count = list.GetCount()?;
        ensure!((0..=1024).contains(&count), "Microphone changed");
        for index in 0..count {
            if list.GetSession(index)?.GetState()? == AudioSessionStateActive {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

fn endpoint(pid: u16, edit: Option<&RateEdit>) -> Result<Format> {
    let mut count = 0;
    adapters(pid, Flow::Capture, |_, _, _| {
        count += 1;
        Ok(())
    })?;
    ensure!(
        count == 1,
        "Connect one microphone with one physical capture endpoint."
    );
    let mut result = None;
    adapters(pid, Flow::Capture, |devices, device, path| {
        ensure!(result.is_none(), "Ambiguous microphone");
        let policy = policy_client()?;
        let name = identity(device)?;
        let id = name.encode_utf16().chain([0]).collect::<Vec<_>>();
        let old = current(&policy, &id)?;
        const CLIENT: GUID = GUID::from_u128(0x1cb9ad4c_dbfa_4c32_b178_c2f568a703b2);
        // SAFETY: IAudioClient is queried for format support only. No audio
        // stream is opened. Exclusive support forbids a closest-format pointer.
        let client = unsafe {
            Com::<Client>::acquire("Microphone formats", |out| {
                (device.vtable().methods.activate)(
                    device.raw(),
                    &CLIENT,
                    CLSCTX_ALL,
                    ptr::null_mut(),
                    out,
                )
            })?
        };
        let supported = rates(pid)
            .iter()
            .copied()
            .filter(|hz| {
                old.rate(*hz).is_ok_and(|w| unsafe {
                    (client.vtable().methods.supports)(
                        client.raw(),
                        1,
                        w.0.as_ptr(),
                        ptr::null_mut(),
                    ) == 0
                })
            })
            .collect();
        let info = Format {
            id: format!("{path}|{name}"),
            name: title(device).unwrap_or_else(|| "Microphone".into()),
            hz: old.hz(),
            supported,
            signature: old.0.to_vec(),
        };
        if let Some(edit) = edit {
            single(pid)?;
            ensure!(
                idle(device)?,
                "Stop applications using this microphone before changing the sampling rate."
            );
            ensure!(
                edit.before == info
                    && info.supported.contains(&edit.next)
                    && adapter_id(devices, device)? == path
                    && current(&policy, &id)? == old,
                "Microphone changed before setting the rate."
            );
            let mut wave = old.rate(edit.next)?;
            // SAFETY: exact IPolicyConfig IID, live endpoint ID, bounded
            // WAVEFORMATEX with its original extension. No default device change.
            unsafe {
                check(
                    (policy.vtable().methods.set_format)(
                        policy.raw(),
                        id.as_ptr(),
                        wave.0.as_mut_ptr(),
                        ptr::null_mut(),
                    ),
                    "Set microphone format",
                )?;
            }
        }
        result = Some(info);
        Ok(())
    })?;
    result.context("Microphone not found")
}
pub(in crate::catalog) fn sampling(pid: u16, edit: Option<&RateEdit>) -> Result<Format> {
    let current = endpoint(pid, edit)?;
    let Some(edit) = edit else { return Ok(current) };
    for _ in 0..8 {
        std::thread::sleep(std::time::Duration::from_millis(60));
        if let Ok(f) = endpoint(pid, None)
            && f.id == edit.before.id
            && f.hz == edit.next
        {
            ensure!(
                f.signature
                    == Wave(
                        edit.before
                            .signature
                            .clone()
                            .try_into()
                            .ok()
                            .context("Invalid sample format")?
                    )
                    .rate(edit.next)?
                    .0,
                "Windows changed the bit depth or channel layout. Check Sound settings."
            );
            return Ok(f);
        }
    }
    bail!("Refresh to check the microphone rate after the endpoint restarts.")
}
#[test]
fn format_delta_preserves_every_other_byte() -> Result<()> {
    let mut w = Wave([0; 40]);
    w.0[..16].copy_from_slice(&[1, 0, 2, 0, 128, 187, 0, 0, 0, 238, 2, 0, 4, 0, 16, 0]);
    assert_eq!(w.rate(44100)?.rate(48000)?, w);
    assert_eq!(w.rate(96000)?.hz(), 96000);
    w.0[0] = 0xfe;
    w.0[1] = 0xff;
    w.0[16] = 22;
    w.0[18] = 16;
    w.0[24..].copy_from_slice(&[1, 0, 0, 0, 0, 0, 16, 0, 128, 0, 0, 170, 0, 56, 155, 113]);
    assert_eq!(w.rate(44100)?.rate(48000)?, w);
    w.0[27] = 3;
    assert!(w.rate(96000).is_err());
    Ok(())
}
