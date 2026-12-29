//! A running AUHAL may deliver silent buffers without recording access.
//! Verify access and fresh clocks separately, before leasing the default.
use super::Shared;
use anyhow::{Context, Result, ensure};
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

pub(super) const CAPTURE: &str =
    "Could not start playback capture. Check recording permission for this app.";
const STOPPED: &str = "Playback stopped. Check the selected audio devices.";

// Like Chromium's ProbeAudioTapPermissions, set the unchanged description
// of our own private tap after attaching I/O. A successful read alone
// doesn't establish access. Never retry a failed write or change the mute.
// https://chromium.googlesource.com/chromium/src/+/refs/heads/main/media/audio/mac/catap_audio_input_stream.mm#1341
pub(super) fn probe<T>(
    mut verified: impl FnMut() -> Option<T>,
    set: impl FnOnce(&T) -> i32,
) -> Result<bool> {
    let description = verified().context(CAPTURE)?;
    ensure!(set(&description) == 0 && verified().is_some(), CAPTURE);
    Ok(true)
}

// AVCaptureDevice.h, AVAuthorizationStatus. Until the prompt is answered
// even a denied input can deliver zeroes. Only authorized is affirmative.
fn permission(status: isize) -> Result<bool> {
    ensure!(matches!(status, 0 | 3), CAPTURE);
    Ok(status == 3)
}

// https://developer.apple.com/documentation/avfoundation/avcapturedevice/authorizationstatus(for:)
#[cfg(target_os = "macos")]
pub(super) fn loopback_permission() -> Result<bool> {
    use objc2::runtime::AnyClass;
    use objc2_foundation::NSString;

    #[link(name = "AVFoundation", kind = "framework")]
    unsafe extern "C" {
        static AVMediaTypeAudio: &'static NSString;
    }
    // macOS versions before Mojave have no microphone privacy prompt.
    if !objc2::available!(macos = 10.14) {
        return Ok(true);
    }
    let class = AnyClass::get(c"AVCaptureDevice").context(CAPTURE)?;
    // SAFETY: +authorizationStatusForMediaType: takes the system NSString
    // constant and returns an NSInteger. This query never opens an input.
    let status =
        unsafe { objc2::msg_send![class, authorizationStatusForMediaType: AVMediaTypeAudio] };
    permission(status)
}

pub(super) fn progress(receiving: &AtomicBool) -> Result<()> {
    ensure!(receiving.swap(false, Ordering::AcqRel), STOPPED);
    Ok(())
}

pub(super) fn ready(
    bus: &Shared,
    receiving: &AtomicBool,
    permission: impl FnMut() -> Result<bool>,
) -> Result<bool> {
    wait(bus, receiving, permission, |interval| {
        std::thread::park_timeout(interval);
        Instant::now()
    })
}

fn wait(
    bus: &Shared,
    receiving: &AtomicBool,
    mut permission: impl FnMut() -> Result<bool>,
    mut pause: impl FnMut(Duration) -> Instant,
) -> Result<bool> {
    let rendering = &bus.meters.as_ref().context(STOPPED)?.rendering;
    let permission_deadline = Instant::now() + Duration::from_secs(60);
    while !bus.stopped() && !permission()? {
        ensure!(
            pause(Duration::from_millis(50)) < permission_deadline,
            CAPTURE
        );
    }
    // A speaker callback from before a lengthy permission prompt is stale.
    // Demand a complete buffer on both units while the output stays gated.
    receiving.store(false, Ordering::Release);
    rendering.store(false, Ordering::Release);
    let deadline = Instant::now() + Duration::from_secs(2);
    while !bus.stopped() {
        // Consume the startup pulse. A stopped input must fail the first
        // watchdog interval even when the speaker keeps playing silence.
        if rendering.load(Ordering::Acquire) && receiving.swap(false, Ordering::AcqRel) {
            return Ok(true);
        }
        ensure!(pause(Duration::from_millis(5)) < deadline, CAPTURE);
    }
    ensure!(!bus.failed.load(Ordering::Acquire), STOPPED);
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bus() -> Shared {
        let mut bus = Shared::new(Default::default());
        bus.meters = Some(Default::default());
        bus
    }

    #[test]
    fn private_tap_needs_verified_read_write_and_readback() {
        assert!(probe(|| None::<u32>, |_| unreachable!()).is_err());
        for (status, confirmed) in [(-50, true), (0, false), (0, true)] {
            let mut reads = 0;
            let mut writes = 0;
            let result = probe(
                || {
                    reads += 1;
                    (reads == 1 || confirmed).then_some(7)
                },
                |&id| {
                    assert_eq!(id, 7);
                    writes += 1;
                    status
                },
            );
            assert_eq!(writes, 1);
            assert_eq!(reads, if status == 0 { 2 } else { 1 });
            assert_eq!(result.is_ok(), status == 0 && confirmed);
        }
    }

    #[test]
    fn permission_prompt_invalidates_old_buffers_then_accepts_silent_progress() {
        let bus = bus();
        let input = AtomicBool::new(true);
        let output = &bus.meters.as_ref().unwrap().rendering;
        output.store(true, Ordering::Release);
        let mut statuses = [0, 0, 3].into_iter();
        let mut ticks = 0;
        let result = wait(
            &bus,
            &input,
            || permission(statuses.next().unwrap()),
            |_| {
                ticks += 1;
                assert!(!bus.opened.load(Ordering::Acquire));
                match ticks {
                    1 | 2 => {}
                    3 => {
                        assert!(!output.load(Ordering::Acquire));
                        assert!(!input.swap(true, Ordering::AcqRel));
                    }
                    4 => output.store(true, Ordering::Release),
                    _ => unreachable!(),
                }
                Instant::now()
            },
        );
        assert!(result.unwrap());
        assert_eq!(ticks, 4);
        assert!(progress(&input).is_err());
        input.store(true, Ordering::Release);
        progress(&input).unwrap();
        assert!(progress(&input).is_err());
    }

    #[test]
    fn denied_unanswered_or_stalled_capture_cannot_take_the_default() {
        let bus = bus();
        let input = AtomicBool::new(false);
        let output = &bus.meters.as_ref().unwrap().rendering;
        for status in [-1, 1, 2, 4] {
            assert!(wait(&bus, &input, || permission(status), |_| unreachable!()).is_err());
        }
        let late = Instant::now() + Duration::from_secs(61);
        for (status, incoming, outgoing) in [(0, true, true), (3, true, false), (3, false, true)] {
            let result = wait(
                &bus,
                &input,
                || permission(status),
                |_| {
                    input.store(incoming, Ordering::Release);
                    output.store(outgoing, Ordering::Release);
                    late
                },
            );
            assert_eq!(result.unwrap_err().to_string(), CAPTURE);
            assert!(!bus.opened.load(Ordering::Acquire));
        }
    }

    #[test]
    fn cancellation_and_callback_failure_end_both_stages_before_open() {
        for granted in [true, false] {
            let bus = bus();
            let input = AtomicBool::new(false);
            let stop = |fail| {
                wait(
                    &bus,
                    &input,
                    || Ok(granted),
                    |_| {
                        if fail {
                            bus.fail()
                        } else {
                            bus.stop()
                        }
                        Instant::now()
                    },
                )
            };
            assert!(!stop(false).unwrap());
            assert!(!bus.opened.load(Ordering::Acquire));
            bus.stop.store(false, Ordering::Release);
            assert_eq!(stop(true).unwrap_err().to_string(), STOPPED);
        }
    }
}
