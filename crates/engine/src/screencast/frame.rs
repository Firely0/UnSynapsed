//! Pure frame geometry, buffer validation and mean-color sampling for screen
//! capture. Tests use synthetic pixels and require no PipeWire installation.

use crate::studio::{Rgb, quick::Area};
use anyhow::{Result, bail, ensure};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixelFormat {
    Bgrx, // BGRx or BGRA: [B, G, R, X/A]
    Rgbx, // RGBx or RGBA: [R, G, B, X/A]
}

impl PixelFormat {
    #[inline]
    pub const fn channels(self) -> (usize, usize) {
        match self {
            Self::Bgrx => (2, 0),
            Self::Rgbx => (0, 2),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Transform {
    #[default]
    Normal,
    Rotate90,
    Rotate180,
    Rotate270,
    Flipped,
    Flipped90,
    Flipped180,
    Flipped270,
}

impl Transform {
    pub const fn from_spa(raw: u32) -> Self {
        match raw {
            1 => Self::Rotate90,
            2 => Self::Rotate180,
            3 => Self::Rotate270,
            4 => Self::Flipped,
            5 => Self::Flipped90,
            6 => Self::Flipped180,
            7 => Self::Flipped270,
            _ => Self::Normal,
        }
    }

    pub const fn logical_size(self, buf_w: u32, buf_h: u32) -> [u32; 2] {
        match self {
            Self::Rotate90 | Self::Rotate270 | Self::Flipped90 | Self::Flipped270 => [buf_h, buf_w],
            Self::Normal | Self::Rotate180 | Self::Flipped | Self::Flipped180 => [buf_w, buf_h],
        }
    }

    #[inline]
    // SPA reports the transform applied to the original image. Map a logical
    // point into that buffer, flipping first, then rotating counter-clockwise.
    pub const fn to_buffer(self, lx: u32, ly: u32, buf_w: u32, buf_h: u32) -> [u32; 2] {
        match self {
            Self::Normal => [lx, ly],
            Self::Rotate90 => [ly, buf_h - 1 - lx],
            Self::Rotate180 => [buf_w - 1 - lx, buf_h - 1 - ly],
            Self::Rotate270 => [buf_w - 1 - ly, lx],
            Self::Flipped => [buf_w - 1 - lx, ly],
            Self::Flipped90 => [ly, lx],
            Self::Flipped180 => [lx, buf_h - 1 - ly],
            Self::Flipped270 => [buf_w - 1 - ly, buf_h - 1 - lx],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl Rect {
    pub fn intersect(self, other: Self) -> Option<Self> {
        let x0 = self.x.max(other.x);
        let y0 = self.y.max(other.y);
        let x1 = self
            .x
            .saturating_add(self.w)
            .min(other.x.saturating_add(other.w));
        let y1 = self
            .y
            .saturating_add(self.h)
            .min(other.y.saturating_add(other.h));
        (x0 < x1 && y0 < y1).then(|| Self {
            x: x0,
            y: y0,
            w: x1 - x0,
            h: y1 - y0,
        })
    }
}

pub struct FrameView<'a> {
    data: &'a [u8],
    width: u32,
    height: u32,
    stride: u32,
    format: PixelFormat,
    transform: Transform,
}

impl<'a> FrameView<'a> {
    pub fn new(
        data: &'a [u8],
        width: u32,
        height: u32,
        stride: u32,
        format: PixelFormat,
        transform: Transform,
    ) -> Result<Self> {
        ensure!(
            width > 0 && height > 0 && width <= 32767 && height <= 32767,
            "Could not read the selected screen region."
        );
        let row_bytes = u64::from(width) * 4;
        ensure!(
            u64::from(stride) >= row_bytes,
            "Could not read the selected screen region."
        );
        let min_len = u64::from(height - 1) * u64::from(stride) + row_bytes;
        ensure!(
            data.len() as u64 >= min_len,
            "Could not read the selected screen region."
        );
        Ok(Self {
            data,
            width,
            height,
            stride,
            format,
            transform,
        })
    }

    pub fn logical_size(&self) -> [u32; 2] {
        self.transform.logical_size(self.width, self.height)
    }

    pub fn rgb_at(&self, lx: u32, ly: u32) -> Option<Rgb> {
        let [lw, lh] = self.logical_size();
        if lx >= lw || ly >= lh {
            return None;
        }
        let [bx, by] = self.transform.to_buffer(lx, ly, self.width, self.height);
        let offset =
            usize::try_from(u64::from(by) * u64::from(self.stride) + u64::from(bx) * 4).ok()?;
        let px = self.data.get(offset..offset + 4)?;
        let (r, b) = self.format.channels();
        Some([px[r], px[1], px[b]])
    }

    pub fn mean_rect(&self, rect: Rect) -> Result<Rgb> {
        let [lw, lh] = self.logical_size();
        let Some(r) = rect.intersect(Rect {
            x: 0,
            y: 0,
            w: lw,
            h: lh,
        }) else {
            bail!("Could not read the selected screen region.");
        };
        let cols = r.w.min(32);
        let rows = r.h.min(32);
        let mut sums = [0u64; 3];
        for iy in 0..rows {
            let ly =
                r.y + ((2 * u64::from(iy) + 1) * u64::from(r.h) / (2 * u64::from(rows))) as u32;
            for ix in 0..cols {
                let lx =
                    r.x + ((2 * u64::from(ix) + 1) * u64::from(r.w) / (2 * u64::from(cols))) as u32;
                let Some(px) = self.rgb_at(lx, ly) else {
                    bail!("Could not read the selected screen region.");
                };
                for (i, v) in px.into_iter().enumerate() {
                    sums[i] += u64::from(v);
                }
            }
        }
        let n = u64::from(cols) * u64::from(rows);
        Ok(sums.map(|v| ((v + n / 2) / n) as u8))
    }
}

pub fn area_rect(area: Area, logical_w: u32, logical_h: u32) -> Result<Rect> {
    let [x, y, w, h] = area.rect(logical_w, logical_h)?;
    Ok(Rect { x, y, w, h })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_pixel(format: PixelFormat, rgb: Rgb) -> [u8; 4] {
        match format {
            PixelFormat::Bgrx => [rgb[2], rgb[1], rgb[0], 0xff],
            PixelFormat::Rgbx => [rgb[0], rgb[1], rgb[2], 0xff],
        }
    }

    #[test]
    fn mean_rect_handles_formats_strides_and_odd_sizes() -> Result<()> {
        let width = 17u32;
        let height = 13u32;
        let stride = width * 4 + 20; // 88 bytes with 20-byte row padding
        let tight_len = ((height - 1) * stride + width * 4) as usize;

        for format in [PixelFormat::Bgrx, PixelFormat::Rgbx] {
            let mut buf = vec![0xaa; tight_len];
            let mut sums = [0u64; 3];
            for y in 0..height {
                for x in 0..width {
                    let rgb = [
                        ((x * 13 + y * 5) % 256) as u8,
                        ((x * 7 + y * 17) % 256) as u8,
                        ((x * 3 + y * 19) % 256) as u8,
                    ];
                    let off = (y * stride + x * 4) as usize;
                    buf[off..off + 4].copy_from_slice(&encode_pixel(format, rgb));
                    for i in 0..3 {
                        sums[i] += u64::from(rgb[i]);
                    }
                }
            }
            let view = FrameView::new(&buf, width, height, stride, format, Transform::Normal)?;
            assert_eq!(view.logical_size(), [width, height]);

            let n = u64::from(width * height);
            let expected = sums.map(|v| ((v + n / 2) / n) as u8);
            assert_eq!(
                view.mean_rect(Rect {
                    x: 0,
                    y: 0,
                    w: width,
                    h: height,
                })?,
                expected
            );
            assert_eq!(view.rgb_at(0, 0), Some([0, 0, 0]));
            assert_eq!(view.rgb_at(width, 0), None);
        }
        Ok(())
    }

    #[test]
    fn rejects_zero_dimensions_short_buffers_and_invalid_strides() {
        let buf = vec![0u8; 64];
        assert!(FrameView::new(&buf, 0, 4, 16, PixelFormat::Bgrx, Transform::Normal).is_err());
        assert!(FrameView::new(&buf, 4, 0, 16, PixelFormat::Bgrx, Transform::Normal).is_err());
        assert!(
            FrameView::new(
                &buf,
                32768,
                1,
                32768 * 4,
                PixelFormat::Bgrx,
                Transform::Normal
            )
            .is_err()
        );
        assert!(FrameView::new(&buf, 4, 4, 12, PixelFormat::Bgrx, Transform::Normal).is_err());
        // Tight length for 4x4 with stride 20 is 3*20 + 16 = 76; 75 must fail.
        let short = vec![0u8; 75];
        assert!(FrameView::new(&short, 4, 4, 20, PixelFormat::Bgrx, Transform::Normal).is_err());
        let exact = vec![0u8; 76];
        assert!(FrameView::new(&exact, 4, 4, 20, PixelFormat::Bgrx, Transform::Normal).is_ok());
        assert!(area_rect(Area([50, 50, 50, 100]), 1920, 1080).is_err());
        assert!(area_rect(Area([60, 10, 40, 90]), 1920, 1080).is_err());
    }

    #[test]
    fn area_scales_to_buffer_pixels_and_rotates_cleanly() -> Result<()> {
        // 5120x2160 physical buffer (e.g. 3413x1440 logical @ 150% scale)
        assert_eq!(
            area_rect(Area([25, 50, 75, 100]), 5120, 2160)?,
            Rect {
                x: 1280,
                y: 1080,
                w: 2560,
                h: 1080,
            }
        );

        // 4x2 quadrant buffer where each 2x1 quadrant has a distinct primary color:
        // (bx<2, by=0) -> R, (bx>=2, by=0) -> G, (bx<2, by=1) -> B, (bx>=2, by=1) -> W
        let (buf_w, buf_h) = (4u32, 2u32);
        let stride = buf_w * 4;
        let mut buf = vec![0u8; (buf_h * stride) as usize];
        let color_for = |bx: u32, by: u32| -> Rgb {
            match (bx >= 2, by >= 1) {
                (false, false) => [200, 0, 0],
                (true, false) => [0, 200, 0],
                (false, true) => [0, 0, 200],
                (true, true) => [200, 200, 200],
            }
        };
        for by in 0..buf_h {
            for bx in 0..buf_w {
                let off = (by * stride + bx * 4) as usize;
                buf[off..off + 4]
                    .copy_from_slice(&encode_pixel(PixelFormat::Rgbx, color_for(bx, by)));
            }
        }

        for raw in 0..8u32 {
            let tr = Transform::from_spa(raw);
            let view = FrameView::new(&buf, buf_w, buf_h, stride, PixelFormat::Rgbx, tr)?;
            let [lw, lh] = view.logical_size();
            // Check orientation against independent expected corners. A
            // full-frame mean alone cannot detect swapped rotations.
            let top_left = [
                (0, 0),
                (0, 1),
                (3, 1),
                (3, 0),
                (3, 0),
                (0, 0),
                (0, 1),
                (3, 1),
            ][raw as usize];
            assert_eq!(view.rgb_at(0, 0), Some(color_for(top_left.0, top_left.1)));
            let swapped = matches!(
                tr,
                Transform::Rotate90
                    | Transform::Rotate270
                    | Transform::Flipped90
                    | Transform::Flipped270
            );
            assert_eq!(
                [lw, lh],
                if swapped {
                    [buf_h, buf_w]
                } else {
                    [buf_w, buf_h]
                }
            );

            // Every logical pixel must map to a unique buffer pixel in-bounds.
            let mut seen = std::collections::BTreeSet::new();
            for ly in 0..lh {
                for lx in 0..lw {
                    let [bx, by] = tr.to_buffer(lx, ly, buf_w, buf_h);
                    assert!(bx < buf_w && by < buf_h);
                    assert!(seen.insert((bx, by)));
                    assert_eq!(view.rgb_at(lx, ly), Some(color_for(bx, by)));
                }
            }
            assert_eq!(seen.len(), (buf_w * buf_h) as usize);

            // Full-frame mean is invariant under all 8 transforms: ([200+0+0+200]/4 = 100, ...).
            assert_eq!(
                view.mean_rect(Rect {
                    x: 0,
                    y: 0,
                    w: lw,
                    h: lh,
                })?,
                [100, 100, 100]
            );
        }
        assert_eq!(Transform::from_spa(99), Transform::Normal);
        Ok(())
    }
}
