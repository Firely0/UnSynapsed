//! Fixed, interleaved Float32 storage for AUHAL input and output.
//! <https://developer.apple.com/documentation/audiotoolbox/audiounitrender(_:_:_:_:_:_:)>
use super::audio;

// At most 1 MiB of samples even for the explicit 16-channel loopback.
pub(super) const MAX_FRAMES: u32 = 16_384;
const ALIGNMENT: usize = 16;
const EXTRA: usize = ALIGNMENT / size_of::<f32>() - 1;

pub(super) struct Input {
    samples: Box<[f32]>,
    start: usize,
    channels: usize,
    limit: u32,
}

impl Input {
    pub(super) fn new(limit: u32, channels: usize) -> Option<Self> {
        if !(1..=MAX_FRAMES).contains(&limit) || !(2..=16).contains(&channels) {
            return None;
        }
        // Do not rely on a four-byte-aligned Box<[f32]> happening to
        // start on the 16-byte boundary requested by AudioToolbox.
        let samples = vec![0f32; limit as usize * channels + EXTRA].into_boxed_slice();
        let start = samples.as_ptr().align_offset(ALIGNMENT);
        (start <= EXTRA).then_some(Self {
            samples,
            start,
            channels,
            limit,
        })
    }

    pub(super) fn render(
        &mut self,
        frames: u32,
        render: impl FnOnce(&mut audio::AudioBufferList) -> bool,
    ) -> Option<&mut [f32]> {
        if frames == 0 || frames > self.limit {
            return None;
        }
        let count = frames as usize * self.channels;
        let data = self.samples.get_mut(self.start..self.start + count)?;
        data.fill(0.);
        let buffer = audio::AudioBuffer {
            mNumberChannels: self.channels as u32,
            mDataByteSize: size_of_val(data) as u32,
            mData: data.as_mut_ptr().cast(),
        };
        let mut list = audio::AudioBufferList {
            mNumberBuffers: 1,
            mBuffers: [buffer],
        };
        // Only our allocation is readable. HAL must have rendered the
        // complete request in place with the original channel topology.
        (render(&mut list) && list.mNumberBuffers == 1 && list.mBuffers[0] == buffer)
            .then_some(data)
    }
}

// SAFETY: list is the current AUHAL render buffer, exclusively writable
// for the duration of this callback. Only take a slice after verifying
// one complete interleaved stereo buffer and initializing every sample.
pub(super) unsafe fn output(
    list: *mut audio::AudioBufferList,
    frames: u32,
    render: impl FnOnce(&mut [f32]),
) -> bool {
    if frames == 0 || frames > MAX_FRAMES || list.is_null() || !list.is_aligned() {
        return false;
    }
    // SAFETY: the caller supplied the AudioBufferList for this invocation.
    let list = unsafe { &*list };
    if list.mNumberBuffers != 1 {
        return false;
    }
    let buffer = list.mBuffers[0];
    let count = frames as usize * 2;
    let data = buffer.mData.cast::<f32>();
    if buffer.mNumberChannels != 2
        || buffer.mDataByteSize as usize != count * size_of::<f32>()
        || data.is_null()
        || !data.is_aligned()
    {
        return false;
    }
    // SAFETY: checked capacity, alignment, channel count and bounds.
    // The mutable slice does not escape this callback.
    unsafe {
        data.write_bytes(0, count);
        render(std::slice::from_raw_parts_mut(data, count));
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn varying_capture_sizes_use_one_aligned_allocation() {
        for channels in (2..=8).chain([12, 16]) {
            let mut input = Input::new(4096, channels).unwrap();
            let mut fixed = None;
            for frames in [512, 128, 4096, 1, 913, 17, 4096] {
                let n = frames as usize * channels;
                let result = input
                    .render(frames, |list| {
                        assert_eq!(list.mNumberBuffers, 1);
                        let buffer = list.mBuffers[0];
                        assert_eq!(buffer.mNumberChannels as usize, channels);
                        assert_eq!(buffer.mDataByteSize as usize, n * 4);
                        assert_eq!(buffer.mData.addr() % ALIGNMENT, 0);
                        assert_eq!(*fixed.get_or_insert(buffer.mData), buffer.mData);
                        // SAFETY: render provided exactly n writable f32 samples.
                        let data = unsafe {
                            std::slice::from_raw_parts_mut(buffer.mData.cast::<f32>(), n)
                        };
                        assert!(data.iter().all(|&v| v == 0.));
                        data.fill(frames as f32);
                        true
                    })
                    .unwrap();
                assert_eq!(result.len(), n);
                assert!(result.iter().all(|&v| v == frames as f32));
            }
        }
    }

    #[test]
    fn oversized_partial_or_substituted_capture_is_never_forwarded() {
        for (frames, channels) in [(0, 2), (1, 0), (1, 17), (u32::MAX, 16), (MAX_FRAMES + 1, 8)] {
            assert!(Input::new(frames, channels).is_none());
        }
        let mut input = Input::new(256, 6).unwrap();
        for frames in [0, 257, u32::MAX] {
            assert!(input.render(frames, |_| unreachable!()).is_none());
        }
        for change in 0..5 {
            assert!(
                input
                    .render(64, |list| {
                        match change {
                            0 => return false,
                            1 => list.mNumberBuffers = 0,
                            2 => list.mBuffers[0].mDataByteSize -= 4,
                            3 => list.mBuffers[0].mNumberChannels = 4,
                            _ => list.mBuffers[0].mData = std::ptr::null_mut(),
                        }
                        true
                    })
                    .is_none()
            );
        }
    }

    #[test]
    fn output_rejects_bad_topology_and_exposes_only_the_requested_frames() {
        let mut data = [2f32; 18];
        let mut list = audio::AudioBufferList {
            mNumberBuffers: 1,
            mBuffers: [audio::AudioBuffer {
                mNumberChannels: 2,
                mDataByteSize: 64,
                mData: data.as_mut_ptr().cast(),
            }],
        };
        // SAFETY: all non-null pointers refer to these live local allocations.
        unsafe {
            assert!(output(&mut list, 8, |block| assert_eq!(block, [0.; 16])));
            assert_eq!(data[16..], [2.; 2]);
            for frames in [0, 7, 9, u32::MAX] {
                assert!(!output(&mut list, frames, |_| unreachable!()));
            }
            assert!(!output(std::ptr::null_mut(), 8, |_| unreachable!()));
            for change in 0..4 {
                let mut bad = list;
                match change {
                    0 => bad.mNumberBuffers = 0,
                    1 => bad.mBuffers[0].mNumberChannels = 1,
                    2 => bad.mBuffers[0].mData = std::ptr::null_mut(),
                    _ => bad.mBuffers[0].mData = data.as_mut_ptr().cast::<u8>().add(1).cast(),
                }
                assert!(!output(&mut bad, 8, |_| unreachable!()));
            }
        }
    }
}
