//! Decode only interleaved PCM with an explicit, supported speaker map.
//! <https://learn.microsoft.com/windows-hardware/drivers/audio/channel-mask>
use super::{STOPPED, Tap};
use ::windows::Win32::Media::{
    Audio::{WAVE_FORMAT_PCM, WAVEFORMATEX, WAVEFORMATEXTENSIBLE},
    MediaFoundation::{MFAudioFormat_Float as FLOAT, MFAudioFormat_PCM as PCM},
};
use anyhow::{Result, bail, ensure};
use std::ptr::NonNull;
use windows_sys::Win32::Media::KernelStreaming::WAVE_FORMAT_EXTENSIBLE;

const IEEE_FLOAT: u32 = 3;
const UNLABELED: &str = "Choose a Windows source format with assigned speaker positions. Unlabeled multichannel audio cannot be mapped to surround speakers.";
const UNSUPPORTED: &str = "Use a standard PCM or floating point playback source.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Layout {
    pub(super) channels: u8,
    pub(super) indices: [Option<u8>; 12],
}

impl Layout {
    fn decode(n: u16, mask: u32) -> Result<Self> {
        // Stereo can also arrive as plain WAVEFORMATEX. Never infer a
        // multichannel arrangement from nChannels or a DIRECTOUT mask.
        ensure!(mask != 0 || n <= 2, UNLABELED);
        let mask = if (n, mask) == (2, 0) { 3 } else { mask };
        // Interleaved order follows ascending set bits. The older 7.1
        // wide mask (0xff) includes front-of-center channels, not sides.
        // WAVEFORMATEXTENSIBLE 7.1.4 is the 0x63f bed plus TFL,
        // TFR, TBL and TBR. Top-center or incomplete pairs are ambiguous.
        const HEIGHTS: u32 = 0x63f | 0x1000 | 0x4000 | 0x8000 | 0x20000;
        ensure!(
            (mask & !0x63f == 0 || mask == HEIGHTS)
                && mask & 3 == 3
                && mask.count_ones() == u32::from(n),
            "Choose stereo, 5.1, 7.1 or mapped 7.1.4 PCM as the source format."
        );
        let indices = [
            1, 2, 4, 8, 16, 32, 512, 1024, 0x1000, 0x4000, 0x8000, 0x20000,
        ]
        .map(|bit| (mask & bit != 0).then(|| (mask & (bit - 1)).count_ones() as u8));
        Ok(Self {
            channels: n as u8,
            indices,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sample {
    I16,
    I24,
    I32,
    F32,
}

impl Sample {
    fn bytes(self) -> usize {
        match self {
            Self::I16 => 2,
            Self::I24 => 3,
            Self::I32 | Self::F32 => 4,
        }
    }

    // The packet can be unaligned. PCM uses left-aligned significant
    // bits, including 24-bit audio in a 32-bit container.
    fn read(self, data: &[u8]) -> f32 {
        match self {
            Self::I16 => f32::from(i16::from_le_bytes([data[0], data[1]])) / 32768.,
            Self::I24 => i32::from_le_bytes([0, data[0], data[1], data[2]]) as f32 / 2147483648.,
            Self::I32 => {
                i32::from_le_bytes([data[0], data[1], data[2], data[3]]) as f32 / 2147483648.
            }
            Self::F32 => f32::from_le_bytes([data[0], data[1], data[2], data[3]]),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Format {
    pub(super) layout: Layout,
    pub(super) rate: u32,
    sample: Sample,
    valid_bits: u16,
}

impl Format {
    /// # Safety
    /// `mix` must point to a live GetMixFormat allocation, including any
    /// extension declared in cbSize. Packed fields are read by value.
    pub(super) unsafe fn read(mix: NonNull<WAVEFORMATEX>) -> Result<Self> {
        // SAFETY: the allocation includes the WAVEFORMATEX header.
        let header = unsafe { mix.as_ptr().read_unaligned() };
        let rate = header.nSamplesPerSec;
        ensure!(
            (32000..=192000).contains(&rate),
            "Use a stereo or multichannel speaker at 32 to 192 kHz."
        );
        let bits = header.wBitsPerSample;
        let (kind, valid_bits, mask) = match u32::from(header.wFormatTag) {
            WAVE_FORMAT_EXTENSIBLE => {
                let extra = size_of::<WAVEFORMATEXTENSIBLE>() - size_of::<WAVEFORMATEX>();
                ensure!(usize::from(header.cbSize) >= extra, UNSUPPORTED);
                // SAFETY: the tag and checked extension size cover the
                // speaker mask, subtype and precision of this PCM format.
                let wave = unsafe { mix.cast::<WAVEFORMATEXTENSIBLE>().as_ptr().read_unaligned() };
                (
                    wave.SubFormat,
                    unsafe { wave.Samples.wValidBitsPerSample },
                    wave.dwChannelMask,
                )
            }
            WAVE_FORMAT_PCM if bits == 16 => (PCM, bits, 0),
            IEEE_FLOAT => (FLOAT, bits, 0),
            _ => bail!(UNSUPPORTED),
        };
        let layout = Layout::decode(header.nChannels, mask)?;
        ensure!(valid_bits > 0 && valid_bits <= bits, UNSUPPORTED);
        let sample = match (kind, bits) {
            (PCM, 16) => Sample::I16,
            (PCM, 24) => Sample::I24,
            (PCM, 32) => Sample::I32,
            (FLOAT, 32) if valid_bits == 32 => Sample::F32,
            _ => bail!(UNSUPPORTED),
        };
        let align = u16::from(layout.channels) * (bits / 8);
        ensure!(
            header.nBlockAlign == align && header.nAvgBytesPerSec == u32::from(align) * rate,
            UNSUPPORTED
        );
        Ok(Self {
            layout,
            rate,
            sample,
            valid_bits,
        })
    }

    pub(super) fn byte_len(&self, frames: u32) -> Result<usize> {
        // Even on 32-bit hosts one second is at most 192000 * 12 * 4 bytes.
        ensure!(frames <= self.rate, STOPPED);
        Ok(frames as usize * usize::from(self.layout.channels) * self.sample.bytes())
    }

    pub(super) fn headphone_output(
        self,
        config: &cpal::StreamConfig,
        sample: cpal::SampleFormat,
    ) -> Result<cpal::SampleFormat> {
        // The stereo renderer writes only lanes 0 and 1 on DIRECTOUT.
        ensure!(
            self.layout.indices[..2] == [Some(0), Some(1)]
                && u16::from(self.layout.channels) == config.channels
                && self.rate == config.sample_rate,
            super::CHANGED
        );
        // CPAL maps both packed and 32-bit-container PCM24 to I24.
        // Use WASAPI shared-mode PCM conversion for these two encodings.
        Ok(match sample {
            cpal::SampleFormat::I24 => cpal::SampleFormat::F32,
            other => other,
        })
    }

    pub(super) fn feed(
        &self,
        tap: &Tap,
        frames: u32,
        pcm: Option<&[u8]>,
        active: impl Fn() -> bool,
    ) -> Result<()> {
        let size = self.byte_len(frames)?;
        ensure!(pcm.is_none_or(|data| data.len() == size), STOPPED);
        let channels = usize::from(self.layout.channels);
        let width = self.sample.bytes();
        // Recheck Stop even for unusually large packets. The tap handles
        // finite checks and clipping, and its queue is preallocated.
        const BLOCK: usize = 128;
        for start in (0..frames as usize).step_by(BLOCK) {
            if !active() {
                break;
            }
            let count = (frames as usize - start).min(BLOCK);
            tap.feed(count * 12, 12, |i| {
                let (Some(data), Some(channel)) = (pcm, self.layout.indices[i % 12]) else {
                    return 0.;
                };
                let index = (start + i / 12) * channels + usize::from(channel);
                self.sample.read(&data[index * width..])
            });
        }
        Ok(())
    }
}
