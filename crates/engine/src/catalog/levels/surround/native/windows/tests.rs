//! Synthetic mix formats and a local in-memory capture interface. These
//! tests never ask the OS to enumerate, activate, capture or play audio.
use super::super::{Mix, Render, Sink};
use super::*;
use ::windows::{
    Win32::Media::{
        Audio::{
            AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY, AUDCLNT_BUFFERFLAGS_SILENT,
            AUDCLNT_E_DEVICE_INVALIDATED, IAudioCaptureClient, IAudioCaptureClient_Impl,
            WAVEFORMATEXTENSIBLE, WAVEFORMATEXTENSIBLE_0,
        },
        MediaFoundation::{MFAudioFormat_Float, MFAudioFormat_PCM},
    },
    core::{GUID, Result as WinResult, implement},
};
use std::{
    cell::Cell,
    ptr,
    sync::{Arc, Mutex, atomic::Ordering},
};

fn wave(channels: u16, mask: u32, kind: GUID, bits: u16) -> WAVEFORMATEXTENSIBLE {
    let align = channels * (bits / 8);
    WAVEFORMATEXTENSIBLE {
        Format: WAVEFORMATEX {
            wFormatTag: 0xfffe,
            nChannels: channels,
            nSamplesPerSec: 48000,
            nAvgBytesPerSec: u32::from(align) * 48000,
            nBlockAlign: align,
            wBitsPerSample: bits,
            cbSize: 22,
        },
        Samples: WAVEFORMATEXTENSIBLE_0 {
            wValidBitsPerSample: bits,
        },
        dwChannelMask: mask,
        SubFormat: kind,
    }
}

fn parse(wave: WAVEFORMATEXTENSIBLE) -> Result<Format> {
    // SAFETY: the whole synthetic extension lives through the read.
    unsafe { Format::read(NonNull::from(&wave).cast()) }
}

fn surround(channels: u16, mask: u32) -> Result<Format> {
    parse(wave(channels, mask, MFAudioFormat_Float, 32))
}

fn headphone_bus() -> Shared {
    Shared::new(Mix {
        headphones: Some(Default::default()),
        ..Default::default()
    })
}

#[test]
fn headphone_output_requires_a_current_front_pair_at_the_renderer_rate() {
    use cpal::{BufferSize, SampleFormat, StreamConfig};
    let config = |channels| StreamConfig {
        channels,
        sample_rate: 48000,
        buffer_size: BufferSize::Default,
    };
    let render = |n, mask, output: StreamConfig| {
        surround(n, mask)?.headphone_output(&output, SampleFormat::F32)
    };
    for (n, mask) in [(2, 0), (2, 3), (6, 0x3f), (6, 0x60f), (8, 0x63f)] {
        assert_eq!(render(n, mask, config(n)).unwrap(), SampleFormat::F32);
    }
    // The channel count alone cannot distinguish L/R from C/LFE or
    // an unassigned bank of output ports.
    for (n, mask) in [(2, 0xc), (4, 0x3c), (6, 0), (8, 0)] {
        assert!(render(n, mask, config(n)).is_err());
    }
    assert!(render(6, 0x3f, config(2)).is_err());
    let mut changed = config(2);
    changed.sample_rate = 44100;
    assert!(render(2, 3, changed).is_err());

    for bits in [24, 32] {
        let mut pcm = wave(2, 3, MFAudioFormat_PCM, bits);
        pcm.Samples.wValidBitsPerSample = 24;
        let output = parse(pcm)
            .unwrap()
            .headphone_output(&config(2), SampleFormat::I24)
            .unwrap();
        assert_eq!(output, SampleFormat::F32);
    }
}

#[test]
fn device_headphones_use_the_wasapi_mask_without_changing_other_monitors() {
    let bus = headphone_bus();
    let mut endpoints = Endpoints {
        source: Some(Source::Monitor("movie".into())),
        rear: "headset".into(),
        front: None,
    };
    let route = |devices: &Endpoints, b: &Shared, mode| {
        headphone_source(devices, b, mode).map(|id| id.map(str::to_owned))
    };
    assert_eq!(
        route(&endpoints, &bus, Mode::Live).unwrap().as_deref(),
        Some("movie")
    );
    assert!(bus.meters.is_none() && !bus.opened.load(Ordering::Acquire));
    assert!(
        route(&endpoints, &Shared::new(Mix::default()), Mode::Live)
            .unwrap()
            .is_none()
    );
    for mode in [
        Mode::Mic,
        Mode::Align,
        Mode::Test,
        Mode::Audition {
            height: false,
            channel: None,
        },
    ] {
        assert!(route(&endpoints, &bus, mode).unwrap().is_none());
    }
    endpoints.front = Some("front speakers".into());
    assert!(route(&endpoints, &bus, Mode::Live).unwrap().is_none());
    endpoints.front = None;
    endpoints.source = Some(Source::SelectedInput("line".into()));
    assert!(route(&endpoints, &bus, Mode::Live).unwrap().is_none());
    endpoints.source = Some(Source::Monitor("headset".into()));
    assert!(route(&endpoints, &bus, Mode::Live).is_err());
}

#[test]
fn device_headphone_mix_matches_discrete_dialogue_lfe_back_side_and_height_impulses() {
    fn render(tap: Tap) -> Vec<f32> {
        let bus = headphone_bus();
        bus.opened.store(true, Ordering::Release);
        let mut sink = Sink::new(bus, Mode::Live, 48000, true, Some(tap));
        let mut output = vec![0.; 3072];
        sink.render(output.len(), 2, |i, v| output[i] = v);
        output
    }
    for (mask, slots) in [
        (0x7, &[0, 1, 2][..]),
        (0xf, &[0, 1, 2, 3]),
        (0x607, &[0, 1, 2, 6, 7]),
        (0x3f, &[0, 1, 2, 3, 4, 5]),
        (0x60f, &[0, 1, 2, 3, 6, 7]),
        (0x637, &[0, 1, 2, 4, 5, 6, 7]),
        (0x63f, &[0, 1, 2, 3, 4, 5, 6, 7]),
        (0x2d63f, &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]),
    ] {
        let format = surround(slots.len() as u16, mask).unwrap();
        let mut bytes = vec![0; format.byte_len(2400).unwrap()];
        let mut expected = vec![0.; 2400 * 12];
        for (channel, &slot) in slots.iter().enumerate() {
            let frame = 64 + slot * 96;
            let i = (frame * slots.len() + channel) * 4;
            bytes[i..i + 4].copy_from_slice(&0.5f32.to_le_bytes());
            expected[frame * 12 + slot] = 0.5;
        }
        let source = Tap::new(format.rate);
        format.feed(&source, 2400, Some(&bytes), || true).unwrap();
        let reference = Tap::new(format.rate);
        reference.feed(expected.len(), 12, |i| expected[i]);
        let output = render(reference);
        assert!(output.iter().any(|v| v.abs() > 0.01));
        assert_eq!(render(source), output, "{mask:#x}");
    }
}

#[test]
fn mask_order_keeps_back_and_side_speakers_distinct() {
    let indices = |n, mask| {
        let slots = surround(n, mask).unwrap().layout.indices;
        assert_eq!(slots[8..], [None; 4]);
        std::array::from_fn::<_, 8, _>(|i| slots[i])
    };
    assert_eq!(indices(2, 0), indices(2, 3));
    assert_eq!(
        indices(4, 0x33),
        [Some(0), Some(1), None, None, Some(2), Some(3), None, None]
    );
    assert_eq!(
        indices(6, 0x3f),
        [
            Some(0),
            Some(1),
            Some(2),
            Some(3),
            Some(4),
            Some(5),
            None,
            None
        ]
    );
    assert_eq!(
        indices(6, 0x60f),
        [
            Some(0),
            Some(1),
            Some(2),
            Some(3),
            None,
            None,
            Some(4),
            Some(5)
        ]
    );
    assert_eq!(indices(8, 0x63f), std::array::from_fn(|i| Some(i as u8)));
}

#[test]
fn no_guessing_multichannel_positions_or_reading_truncated_extensions() {
    for n in [4, 6, 8] {
        let err = surround(n, 0).unwrap_err();
        assert!(err.to_string().contains("assigned speaker positions"));
        // A plain WAVEFORMATEX cannot describe those positions either.
        let mut plain = wave(n, 0x63f, MFAudioFormat_Float, 32);
        plain.Format.wFormatTag = 3;
        plain.Format.cbSize = 0;
        assert!(parse(plain).is_err());
    }
    for (n, mask) in [
        (0, 0),
        (1, 4),
        (2, 12),
        (6, 0x63f),
        (8, 0x3f),
        (8, 0xff),
        (8, 0x6000_003f),
        (9, 0x73f),
        (10, 0x563f),
        (11, 0xd63f),
        (12, 0x2e63f),
        (12, 0x63f),
    ] {
        assert!(surround(n, mask).is_err());
    }
    let mut short = wave(2, 3, MFAudioFormat_Float, 32);
    short.Format.cbSize = 21;
    assert!(parse(short).is_err());
}

#[test]
fn checks_rate_block_alignment_encoding_and_precision() {
    let float = wave(2, 3, MFAudioFormat_Float, 32);
    for rate in [8000, 31999, 32000, 44100, 192000, 192001, 352800] {
        let mut f = float;
        f.Format.nSamplesPerSec = rate;
        f.Format.nAvgBytesPerSec = rate * 8;
        assert_eq!(parse(f).is_ok(), (32000..=192000).contains(&rate));
    }
    let mut size = float;
    size.Format.nBlockAlign = 4;
    assert!(parse(size).is_err());
    let mut bytes = float;
    bytes.Format.nAvgBytesPerSec -= 1;
    assert!(parse(bytes).is_err());
    for bits in [0, 24, 33] {
        let mut f = float;
        f.Samples.wValidBitsPerSample = bits;
        assert!(parse(f).is_err());
    }
    assert!(parse(wave(2, 3, GUID::zeroed(), 32)).is_err());
    assert!(parse(wave(2, 3, MFAudioFormat_PCM, 8)).is_err());
    assert!(parse(wave(2, 3, MFAudioFormat_Float, 64)).is_err());
    for (tag, subtype, bits) in [(1, MFAudioFormat_PCM, 16), (3, MFAudioFormat_Float, 32)] {
        let mut basic = wave(2, 0, subtype, bits);
        basic.Format.wFormatTag = tag;
        basic.Format.cbSize = 0;
        assert_eq!(
            parse(basic).unwrap(),
            parse(wave(2, 3, subtype, bits)).unwrap()
        );
    }
}

#[test]
fn signed_pcm_is_left_aligned_and_float_is_sanitized() {
    let tap = Tap::new(48000);
    for (bits, valid) in [(16, 16), (24, 24), (32, 24), (32, 32)] {
        let mut pcm = wave(2, 3, MFAudioFormat_PCM, bits);
        pcm.Samples.wValidBitsPerSample = valid;
        let format = parse(pcm).unwrap();
        let width = usize::from(bits / 8);
        let mut bytes = vec![0; 1 + 2 * width];
        bytes[width] = 0x80;
        bytes[2 * width] = 0x40;
        format.feed(&tap, 1, Some(&bytes[1..]), || true).unwrap();
        let mut front = [[0.; 2]; 1];
        assert!(tap.latest(&mut front));
        assert_eq!(front[0], [-1., 0.5]);
    }
    let bytes: Vec<_> = [f32::NAN, f32::INFINITY, 5., -7.]
        .into_iter()
        .flat_map(f32::to_le_bytes)
        .collect();
    surround(2, 3)
        .unwrap()
        .feed(&tap, 2, Some(&bytes), || true)
        .unwrap();
    let mut front = [[0.; 2]; 2];
    assert!(tap.latest(&mut front));
    assert_eq!(front, [[0., 0.], [1., -1.]]);
}

#[test]
fn invalid_lengths_and_mid_packet_stop_never_publish_stale_data() {
    let format = surround(8, 0x63f).unwrap();
    let tap = Tap::new(format.rate);
    let block = [0.25f32; 8].map(f32::to_le_bytes).concat().repeat(3001);
    assert!(format.feed(&tap, 3000, Some(&block), || true).is_err());
    assert!(format.feed(&tap, 3002, Some(&block), || true).is_err());
    assert!(format.feed(&tap, u32::MAX, None, || true).is_err());
    let mut front = [[0.; 2]; 129];
    assert!(!tap.latest(&mut front));
    let stop = Cell::new(false);
    format
        .feed(&tap, 3001, Some(&block), || !stop.replace(true))
        .unwrap();
    assert!(tap.latest(&mut front));
    assert_eq!(front[0], [0.; 2]);
    assert!(front[1..].iter().all(|p| *p == [0.25; 2]));
    assert!(!tap.latest(&mut front));
}

#[implement(IAudioCaptureClient)]
#[derive(Default)]
struct Fixture {
    bytes: Vec<u8>,
    frames: u32,
    flags: u32,
    fail_read: bool,
    fail_release: bool,
    released: Arc<Mutex<Vec<u32>>>,
}

impl IAudioCaptureClient_Impl for Fixture_Impl {
    fn GetBuffer(
        &self,
        data: *mut *mut u8,
        frames: *mut u32,
        flags: *mut u32,
        _: *mut u64,
        _: *mut u64,
    ) -> WinResult<()> {
        if self.fail_read {
            return Err(AUDCLNT_E_DEVICE_INVALIDATED.into());
        }
        // SAFETY: read() supplies writable out parameters. Our fixture
        // retains the bytes until after the last packet is released.
        unsafe {
            *data = if self.bytes.is_empty() {
                ptr::null_mut()
            } else {
                self.bytes.as_ptr().cast_mut()
            };
            *frames = self.frames;
            *flags = self.flags;
        }
        Ok(())
    }
    fn GetNextPacketSize(&self) -> WinResult<u32> {
        Ok(self.frames)
    }
    fn ReleaseBuffer(&self, frames: u32) -> WinResult<()> {
        self.released.lock().unwrap().push(frames);
        if self.fail_release {
            return Err(AUDCLNT_E_DEVICE_INVALIDATED.into());
        }
        Ok(())
    }
}

fn packet(bus: &Shared, tap: &Tap, fixture: Fixture) -> Result<bool> {
    let released = fixture.released.clone();
    let expected = if fixture.fail_read || fixture.frames == 0 {
        vec![]
    } else {
        vec![fixture.frames]
    };
    let format = surround(2, 3)?;
    if !fixture.bytes.is_empty() {
        assert_eq!(fixture.bytes.len(), format.byte_len(fixture.frames)?);
    }
    let client: IAudioCaptureClient = fixture.into();
    let mut scratch = [0; 480 * 8];
    // SAFETY: every non-null packet points to the number of stereo float
    // frames checked above, held by the mock for the duration of this call.
    let result = unsafe { capture::read(&client, &mut scratch, format, tap, bus, || true) };
    assert_eq!(*released.lock().unwrap(), expected);
    result
}

fn signal() -> Fixture {
    Fixture {
        bytes: [0.25f32, -0.75].map(f32::to_le_bytes).concat(),
        frames: 1,
        flags: AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32,
        ..Default::default()
    }
}

#[test]
fn continuous_capture_stops_before_publishing_another_consoles_packet() {
    let format = surround(2, 3).unwrap();
    let bus = Shared::new(Default::default());
    bus.opened.store(true, Ordering::Release);
    for handoff in 0usize..4 {
        let tap = Tap::new(format.rate);
        let mut scratch = [0; 8];
        let fixture = signal();
        let released = fixture.released.clone();
        let client: IAudioCaptureClient = fixture.into();
        let checks = Cell::new(0);
        let active = || {
            let n = checks.get();
            checks.set(n + 1);
            n < handoff
        };
        // SAFETY: this fake supplies the same single stereo frame on
        // every read and holds its bytes until the last call returns.
        let mut read =
            || unsafe { capture::read(&client, &mut scratch, format, &tap, &bus, active) };
        let mut front = [[0.; 2]; 1];
        if handoff >= 2 {
            assert!(read().unwrap());
            assert!(tap.latest(&mut front));
        }
        assert!(read().is_err());
        assert!(!tap.latest(&mut front));
        assert_eq!(released.lock().unwrap().len(), handoff.div_ceil(2));
    }
}

#[test]
fn unopened_failed_and_stopped_routes_discard_packets_and_release_them() {
    for fail in [true, false] {
        let bus = Shared::new(Default::default());
        let tap = Tap::new(48000);
        let mut front = [[1.; 2]; 1];
        assert!(packet(&bus, &tap, signal()).unwrap());
        assert!(!tap.latest(&mut front));
        bus.opened.store(true, Ordering::Release);
        assert!(packet(&bus, &tap, signal()).unwrap());
        assert!(tap.latest(&mut front));
        assert_eq!(front[0], [0.25, -0.75]);
        if fail {
            bus.fail();
        } else {
            bus.stop();
        }
        assert!(packet(&bus, &tap, signal()).unwrap());
        assert!(!tap.latest(&mut front));
    }
}

#[test]
fn empty_silent_and_invalidated_packets_balance_get_and_release() {
    let bus = Shared::new(Default::default());
    bus.opened.store(true, Ordering::Release);
    let tap = Tap::new(48000);
    let mut front = [[1.; 2]; 2];
    assert!(!packet(&bus, &tap, Fixture::default()).unwrap());
    assert!(!tap.latest(&mut front));
    let silence = Fixture {
        frames: 2,
        flags: AUDCLNT_BUFFERFLAGS_SILENT.0 as u32,
        ..Default::default()
    };
    assert!(packet(&bus, &tap, silence).unwrap());
    assert!(tap.latest(&mut front));
    assert_eq!(front, [[0.; 2]; 2]);
    for bad in [
        Fixture {
            frames: 1,
            ..Default::default()
        },
        Fixture {
            frames: 481,
            ..Default::default()
        },
        Fixture {
            fail_read: true,
            ..signal()
        },
        Fixture {
            fail_release: true,
            ..signal()
        },
    ] {
        assert!(packet(&bus, &tap, bad).is_err());
        assert!(!tap.latest(&mut front));
    }
}
