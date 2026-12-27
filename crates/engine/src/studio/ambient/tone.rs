//! Ambient corrections affect transient LED colors only. Device brightness
//! and the configured gradient remain untouched. Neutral defaults are exact.
use super::{Result, Rgb, ensure};
use std::{sync::LazyLock, time::Duration};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tuning {
    /// Percent. This changes the sampled colors, not device brightness.
    pub brightness: u16,
    pub saturation: u16,
    /// Hundredths of the exponent. Higher values darken the midtones.
    pub gamma: u16,
    /// Exponential time constant in milliseconds. Zero bypasses filtering.
    pub smoothing_ms: u16,
    /// Average tiles in linear light instead of averaging sRGB bytes.
    pub linear: bool,
    /// Treat a color as black when every channel is at or below this value.
    /// None still lets natural fades to zero pass through the temporal filter.
    pub black: Option<u8>,
}
impl Default for Tuning {
    fn default() -> Self {
        Self {
            brightness: 100,
            saturation: 100,
            gamma: 100,
            smoothing_ms: 0,
            linear: false,
            black: None,
        }
    }
}
impl Tuning {
    /// Blend percent is the UI scale for the smoothing time constant:
    /// 0% is unfiltered and 100% is the 2000 ms maximum, so more Blend is
    /// smoother and laggier. The stored field stays raw milliseconds.
    pub fn blend_percent(self) -> u8 {
        ((u32::from(self.smoothing_ms) + 10) / 20).min(100) as u8
    }

    /// Set the smoothing time constant from a 0-100% Blend slider.
    pub fn set_blend_percent(&mut self, percent: u8) {
        self.smoothing_ms = u16::from(percent.min(100)) * 20;
    }

    pub(crate) fn validate(self) -> Result<()> {
        ensure!(
            self.brightness <= 200
                && self.saturation <= 200
                && (50..=250).contains(&self.gamma)
                && self.smoothing_ms <= 2000
                && self.black.is_none_or(|n| n <= 64),
            "Check the Ambient color settings."
        );
        Ok(())
    }
    // An exponential response keeps the same feel across the 2-30 fps range,
    // delayed writes and skipped frames. One coefficient for every LED.
    pub(super) fn response(self, elapsed: Option<Duration>) -> u32 {
        let Some(gap) = elapsed.filter(|_| self.smoothing_ms > 0) else {
            return ONE;
        };
        let ratio = 1000. * gap.as_secs_f64() / f64::from(self.smoothing_ms);
        (-(-ratio).exp_m1() * f64::from(ONE)).round() as u32
    }
}

// Precompute 16-bit linear intensities once. The weighted integrator uses
// u64 sums for both the stream fallback and the larger native bitmap.
static LINEAR: LazyLock<[u32; 256]> = LazyLock::new(|| {
    std::array::from_fn(|i| {
        let x = i as f64 / 255.;
        let y = if x <= 0.04045 {
            x / 12.92
        } else {
            ((x + 0.055) / 1.055).powf(2.4)
        };
        (y * 65535.).round() as u32
    })
});

pub(super) fn table() -> &'static [u32; 256] {
    &LINEAR
}
pub(super) fn srgb(n: u32) -> u8 {
    let hi = LINEAR.partition_point(|&l| l < n);
    if hi == 0 {
        return 0;
    }
    if hi == LINEAR.len() {
        return 255;
    }
    (if LINEAR[hi] - n < n - LINEAR[hi - 1] {
        hi
    } else {
        hi - 1
    }) as u8
}

const ONE: u32 = 65536;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Filter {
    pub(super) settings: Tuning,
    curve: [u8; 256],
}
impl Filter {
    pub(super) fn new(settings: Tuning) -> Self {
        let curve = std::array::from_fn(|i| {
            if settings.gamma == 100 && settings.brightness == 100 {
                return i as u8;
            }
            let y = (i as f64 / 255.).powf(f64::from(settings.gamma) / 100.);
            (255. * y * f64::from(settings.brightness) / 100.).round() as u8
        });
        Self { settings, curve }
    }
    fn correct(&self, mut color: Rgb) -> Rgb {
        if self.settings.saturation != 100 {
            let [r, g, b] = color.map(i32::from);
            let luma = (54 * r + 183 * g + 19 * b + 128) / 256;
            color = color.map(|x| {
                let v = 100 * luma + i32::from(self.settings.saturation) * (i32::from(x) - luma);
                ((v + 50) / 100).clamp(0, 255) as u8
            });
        }
        color.map(|x| self.curve[x as usize])
    }
}

/// Q8 color values keep sub-byte progress between frames so a small
/// brightness change never stalls just below its destination.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Default)]
pub(super) struct Sample([u16; 3]);
impl Sample {
    pub(super) fn rgb(self) -> Rgb {
        self.0.map(|v| ((v + 128) >> 8) as u8)
    }
    pub(super) fn update(&mut self, filter: &Filter, raw: Rgb, alpha: u32) -> Rgb {
        if filter
            .settings
            .black
            .is_some_and(|n| raw.iter().all(|&v| v <= n))
        {
            self.0 = [0; 3];
            return [0; 3];
        }
        let target = filter.correct(raw).map(|v| u16::from(v) << 8);
        if alpha == ONE {
            self.0 = target;
        } else if alpha != 0 {
            for (last, next) in self.0.iter_mut().zip(target) {
                let step = ((u32::from(last.abs_diff(next)) * alpha + ONE / 2) / ONE).max(1) as u16;
                *last = if *last < next {
                    (*last + step).min(next)
                } else {
                    last.saturating_sub(step).max(next)
                };
            }
        }
        self.rgb()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn neutral_control_is_bit_exact_and_invalid_edits_fail_closed() {
        let mut sample = Sample::default();
        let s = Tuning::default();
        let f = Filter::new(s);
        for n in 0..=255 {
            let input = [n, 255 - n, 42];
            assert_eq!(sample.update(&f, input, s.response(None)), input);
            assert_eq!(srgb(table()[n as usize]), n);
        }
        for bad in [
            Tuning {
                brightness: 201,
                ..s
            },
            Tuning {
                saturation: 201,
                ..s
            },
            Tuning { gamma: 49, ..s },
            Tuning { gamma: 251, ..s },
            Tuning {
                smoothing_ms: 2001,
                ..s
            },
            Tuning {
                black: Some(65),
                ..s
            },
        ] {
            assert!(bad.validate().is_err());
        }
    }

    #[test]
    fn temporal_response_is_based_on_elapsed_time_and_near_black_can_switch_off() {
        let s = Tuning {
            smoothing_ms: 1000,
            black: Some(8),
            ..Default::default()
        };
        let f = Filter::new(s);
        for samples in [1, 2, 5, 10] {
            let mut pixel = Sample::default();
            pixel.update(&f, [0; 3], s.response(None));
            let alpha = s.response(Some(Duration::from_millis(1000 / samples)));
            for _ in 0..samples {
                pixel.update(&f, [255, 0, 255], alpha);
            }
            assert_eq!(pixel.rgb(), [161, 0, 161]);
            assert_eq!(pixel.update(&f, [8, 8, 7], alpha), [0; 3]);
            assert_eq!(pixel.update(&f, [9, 0, 0], ONE), [9, 0, 0]);
        }
        let mut pixel = Sample::default();
        pixel.update(&f, [12; 3], ONE);
        for _ in 0..100 {
            pixel.update(&f, [13; 3], s.response(Some(Duration::from_millis(100))));
        }
        assert_eq!(pixel.rgb(), [13; 3]);
    }

    #[test]
    fn brightness_gamma_and_saturation_have_separate_bounded_effects() {
        let correct = |s| Filter::new(s).correct([255, 128, 0]);
        let s = Tuning::default();
        assert_eq!(
            correct(Tuning {
                brightness: 200,
                ..s
            }),
            [255, 255, 0]
        );
        assert_eq!(correct(Tuning { gamma: 200, ..s }), [255, 64, 0]);
        assert_eq!(correct(Tuning { saturation: 0, ..s }), [145; 3]);
    }
}
