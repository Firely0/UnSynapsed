//! Device-specific Chroma v1 files. Callers choose a clock and use the same
//! immutable color planes as game effects. Parsing and sampling do no I/O.
//!
//! The [file format](https://github.com/razerofficial/CChromaEditor/blob/6ce8b24db8e4e00ddafe027de7589b2a0b4dc618/README.md#file-format)
//! stores one COLORREF per LED, in row order. The [player](https://github.com/razerofficial/CChromaEditor/blob/6ce8b24db8e4e00ddafe027de7589b2a0b4dc618/CChromaEditorLibrary/ChromaSDKPlugin.cpp#L1233-L1340)
//! gives both strips and grids a minimum of 33 ms per frame.
use super::{Frame, Kind};
use crate::studio::Rgb;
use anyhow::{Context, Result, ensure};
use std::{sync::Arc, time::Duration};

mod edit;

/// Limit both source bytes and decoded frame overhead, including small strips.
pub const MAX_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_FRAMES: usize = 32_768;
/// The optional native client keeps a smaller per-file limit. The desktop
/// can still play and exchange larger clips without discarding any frames.
pub const NATIVE_MAX_FRAMES: usize = 1024;
pub const MAX_DURATION: Duration = Duration::from_secs(3600);
pub const MIN_FRAME_DURATION: Duration = Duration::from_millis(33);
const VERSION: u32 = 1;
const HEADER: usize = 10;

#[derive(Clone, Copy, Debug)]
struct Canvas {
    tag: [u8; 2],
    kind: Kind,
    rows: usize,
    cols: usize,
}

impl Canvas {
    const fn new(tag: [u8; 2], kind: Kind, rows: usize, cols: usize) -> Self {
        Self {
            tag,
            kind,
            rows,
            cols,
        }
    }

    fn stride(self) -> usize {
        4 * (1 + self.rows * self.cols)
    }

    fn limit(self) -> usize {
        MAX_FRAMES.min((MAX_BYTES - HEADER) / self.stride())
    }

    fn plane(self, colors: Vec<Rgb>) -> Result<Arc<Frame>> {
        Frame::from_plane(self.kind, self.rows, self.cols, colors.into_boxed_slice())
            .map(Arc::new)
            .context("Incorrect Chroma animation plane size.")
    }
}

// The first byte selects the device enumeration. Dimensions are implicit.
// Mousepad::MAX_LEDS is 15 in animation files, including on newer hardware.
const CANVASES: [Canvas; 7] = [
    Canvas::new([0, 0], Kind::Link, 1, 5),
    Canvas::new([0, 1], Kind::Headset, 1, 5),
    Canvas::new([0, 2], Kind::Mousepad, 1, 15),
    Canvas::new([1, 0], Kind::Keyboard, 6, 22),
    Canvas::new([1, 1], Kind::Keypad, 4, 5),
    Canvas::new([1, 2], Kind::Mouse, 9, 7),
    Canvas::new([1, 3], Kind::Keyboard, 8, 24),
];

#[derive(Clone, Debug)]
struct TimedFrame {
    // Retain the original float for byte-exact export, even below the floor.
    seconds: f32,
    end: Duration,
    frame: Arc<Frame>,
}

#[derive(Clone, Debug)]
pub struct Animation {
    canvas: Canvas,
    frames: Arc<[TimedFrame]>,
    duration: Duration,
}

/// Decode exactly one complete file. Neither the filename nor the caller
/// supplies dimensions, and no allocation uses an unchecked frame count.
pub fn parse(bytes: &[u8]) -> Result<Animation> {
    ensure!(bytes.len() <= MAX_BYTES, "Chroma animation exceeds 16 MiB.");
    let (&[ty, device, a, b, c, d], payload) = bytes
        .strip_prefix(&VERSION.to_le_bytes())
        .context("Expected a version 1 Chroma animation.")?
        .split_first_chunk()
        .context("Incomplete Chroma animation header.")?;
    let canvas = CANVASES
        .into_iter()
        .find(|c| c.tag == [ty, device])
        .context("Unknown Chroma animation device.")?;
    let count = u32::from_le_bytes([a, b, c, d]) as usize;
    ensure!(
        (1..=canvas.limit()).contains(&count),
        "Invalid Chroma animation frame count."
    );
    ensure!(
        payload.len() == count * canvas.stride(),
        "Incorrect Chroma animation length."
    );
    let frames = payload.chunks_exact(canvas.stride()).map(|bytes| {
        let (words, _) = bytes.as_chunks::<4>();
        let seconds = f32::from_le_bytes(words[0]);
        let mut colors = Vec::with_capacity(words.len() - 1);
        for &[r, g, b, reserved] in &words[1..] {
            ensure!(reserved == 0, "Invalid Chroma animation color.");
            colors.push([r, g, b]);
        }
        Ok((seconds, colors))
    });
    Animation::build(canvas, frames)
}

fn file_seconds(time: Duration) -> f32 {
    // Round once when writing binary32. Adding an f32 fraction to whole
    // seconds can land one ULP away from the source millisecond value.
    time.as_secs_f64() as f32
}

fn source_time(seconds: f32) -> Result<Duration> {
    ensure!(
        (0.0..=MAX_DURATION.as_secs_f32()).contains(&seconds),
        "Invalid Chroma frame duration."
    );
    // Recover exact millisecond boundaries when they round-trip through
    // the source float. Otherwise 0.1f32 can still show frame 0 at 100 ms.
    let millis = Duration::from_millis((seconds * 1000.).round() as u64);
    // Also recognize files written with Duration::as_secs_f32().
    let duration = if file_seconds(millis) == seconds || millis.as_secs_f32() == seconds {
        millis
    } else {
        Duration::from_secs_f32(seconds)
    };
    Ok(duration)
}

fn hold_time(seconds: f32) -> Result<Duration> {
    Ok(source_time(seconds)?.max(MIN_FRAME_DURATION))
}

impl Animation {
    pub(crate) fn frame_limit(kind: Kind, rows: usize, cols: usize) -> Option<usize> {
        CANVASES
            .into_iter()
            .find(|c| (c.kind, c.rows, c.cols) == (kind, rows, cols))
            .map(Canvas::limit)
    }

    /// Create a file from row-major RGB planes using a supported canvas.
    /// Like an imported file, durations are quantized to float seconds.
    pub fn from_frames(
        kind: Kind,
        rows: usize,
        cols: usize,
        frames: impl IntoIterator<Item = (Duration, Vec<Rgb>)>,
    ) -> Result<Self> {
        let canvas = CANVASES
            .into_iter()
            .find(|c| (c.kind, c.rows, c.cols) == (kind, rows, cols))
            .context("Unsupported Chroma animation canvas.")?;
        Self::build(
            canvas,
            frames.into_iter().map(|(duration, colors)| {
                ensure!(duration <= MAX_DURATION, "Invalid Chroma frame duration.");
                Ok((file_seconds(duration), colors))
            }),
        )
    }

    fn build(
        canvas: Canvas,
        frames: impl Iterator<Item = Result<(f32, Vec<Rgb>)>>,
    ) -> Result<Self> {
        let mut timed = Vec::new();
        let mut duration = Duration::ZERO;
        for frame in frames {
            ensure!(
                timed.len() < canvas.limit(),
                "Too many Chroma animation frames."
            );
            let (seconds, colors) = frame?;
            duration += hold_time(seconds)?;
            ensure!(
                duration <= MAX_DURATION,
                "Chroma animation exceeds one hour."
            );
            timed.push(TimedFrame {
                seconds,
                end: duration,
                frame: canvas.plane(colors)?,
            });
        }
        ensure!(!timed.is_empty(), "Empty Chroma animation.");
        Ok(Self {
            canvas,
            frames: timed.into(),
            duration,
        })
    }

    pub fn kind(&self) -> Kind {
        self.canvas.kind
    }

    /// File dimensions in rows and columns, before any device padding.
    pub fn dimensions(&self) -> (usize, usize) {
        (self.canvas.rows, self.canvas.cols)
    }

    pub fn frame_count(&self) -> usize {
        self.frames.len()
    }

    /// Cache charge for the clip, its frame table and all decoded planes,
    /// including Arc counters but excluding allocator overhead. Cloning
    /// shares these allocations. Charge duplicated planes in full, since
    /// painting a copy can detach it without changing the frame count.
    pub fn decoded_bytes(&self) -> usize {
        let counters = 2 * size_of::<usize>();
        size_of::<Self>()
            + counters
            + self.frame_count()
                * (size_of::<TimedFrame>() + counters + self.frames[0].frame.bytes())
    }

    pub fn duration(&self) -> Duration {
        self.duration
    }

    /// The duration stored in the file, before applying the playback floor.
    pub fn source_duration(&self, index: usize) -> Option<Duration> {
        source_time(self.frames.get(index)?.seconds).ok()
    }

    /// All seven canvases fit the native 790,538-byte cap at 1,024
    /// frames. Individual sessions can have less capacity left.
    pub fn fits_native_player(&self) -> bool {
        self.frame_count() <= NATIVE_MAX_FRAMES
            && HEADER + self.frame_count() * self.canvas.stride() <= 790_538
    }

    pub fn frame_duration(&self, index: usize) -> Option<Duration> {
        let end = self.frames.get(index)?.end;
        let start = if index == 0 {
            Duration::ZERO
        } else {
            self.frames[index - 1].end
        };
        Some(end - start)
    }

    /// Row-major samples of the original canvas. Mousepad frames have
    /// fifteen samples here, even when the renderer fills a fourth edge.
    pub fn colors(&self, index: usize) -> Option<&[Rgb]> {
        let (_, _, data) = self.frames.get(index)?.frame.plane()?;
        data.get(..self.canvas.rows * self.canvas.cols)
    }

    pub fn frame(&self, index: usize) -> Option<Arc<Frame>> {
        Some(self.frames.get(index)?.frame.clone())
    }

    /// Half-open frame intervals. Late ticks skip straight to the current
    /// frame, regardless of how many frames or whole loops have elapsed.
    pub fn frame_index_at(&self, mut elapsed: Duration, looped: bool) -> Option<usize> {
        if elapsed >= self.duration {
            if !looped {
                return None;
            }
            // The remainder is below MAX_DURATION, even for Duration::MAX.
            elapsed = Duration::from_nanos((elapsed.as_nanos() % self.duration.as_nanos()) as u64);
        }
        Some(self.frames.partition_point(|frame| frame.end <= elapsed))
    }

    pub fn frame_at(&self, elapsed: Duration, looped: bool) -> Option<Arc<Frame>> {
        self.frame(self.frame_index_at(elapsed, looped)?)
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(HEADER + self.frame_count() * self.canvas.stride());
        bytes.extend_from_slice(&VERSION.to_le_bytes());
        bytes.extend_from_slice(&self.canvas.tag);
        bytes.extend_from_slice(&(self.frame_count() as u32).to_le_bytes());
        for (index, frame) in self.frames.iter().enumerate() {
            bytes.extend_from_slice(&frame.seconds.to_le_bytes());
            for &[r, g, b] in self.colors(index).expect("validated Chroma color plane") {
                bytes.extend_from_slice(&[r, g, b, 0]);
            }
        }
        bytes
    }
}

#[cfg(test)]
mod tests;
