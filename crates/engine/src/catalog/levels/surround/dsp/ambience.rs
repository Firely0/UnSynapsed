//! Optional headphone widening for stereo content. Keep the centre of
//! the mix intact. Only decorrelated left/right energy goes to surrounds.
//! Meter the incoming PCM first, including an independently supplied LFE.
use super::Frame;
/// One short sweep per channel, clockwise from front left, then subwoofer.
/// This feeds the normal binaural/downmix renderer, never a hardware effect.
pub(super) fn identify(
    samples: &mut [Frame],
    rate: u32,
    start: u64,
    solo: Option<usize>,
    heights: bool,
) {
    let rate = u64::from(rate.max(1));
    for (i, f) in samples.iter_mut().enumerate() {
        *f = Frame::default();
        let frame = start + i as u64;
        let index = (frame / rate) as usize;
        let position = match solo {
            Some(channel) => (index == 0 && channel < 12).then_some(channel),
            None if heights => [0, 2, 1, 7, 5, 4, 6, 8, 9, 11, 10, 3].get(index).copied(),
            None => [0, 2, 1, 7, 5, 4, 6, 3].get(index).copied(),
        };
        if let Some(channel) = position {
            let t = (frame % rate) as f32 / rate as f32;
            let fade = (t.min(0.7 - t) * 20.).clamp(0., 1.);
            let hz = if channel == 3 {
                55. + t * 30.
            } else {
                360. + t * 670.
            };
            f.surround[channel] = (std::f32::consts::TAU * t * hz).sin() * 0.07 * fade;
        }
    }
}
pub(super) struct Field {
    delay: Box<[f32]>,
    index: usize,
    hold: usize,
    rate: u32,
    low: f32,
    amount: f32,
    filter: f32,
}

impl Field {
    pub(super) fn new(rate: u32) -> Self {
        Self {
            delay: vec![0.; (rate as usize * 17 / 1000).max(2)].into_boxed_slice(),
            rate,
            hold: 0,
            index: 0,
            low: 0.,
            amount: 0.,
            filter: 1. - (-std::f32::consts::TAU * 180. / rate as f32).exp(),
        }
    }
    pub(super) fn process(&mut self, frames: &mut [Frame], expand: bool, peaks: &mut [f32; 12]) {
        for sample in frames {
            let s = &mut sample.surround;
            for (peak, x) in peaks.iter_mut().zip(s.iter()) {
                *peak = (*peak).max(x.abs());
            }
            // A stereo programme can be carried in an eight-channel stream.
            // Yield immediately when discrete channels appear. Avoid pumping
            // between transients and allow old reflections to clear.
            if s[2..].iter().any(|v| v.abs() >= 0.0001) {
                self.hold = self.rate as usize * 2;
            }
            if self.hold > 0 || !expand {
                self.hold = self.hold.saturating_sub(1);
                // Neither retain delayed reflections across bypass nor
                // feed new ones while the widening control is off.
                if self.amount > 0. {
                    self.delay.fill(0.);
                    self.low = 0.;
                    self.amount = 0.;
                }
                continue;
            }
            let diff = (s[0] - s[1]) * 0.5;
            self.low += (diff - self.low) * self.filter;
            let late = self.delay[self.index];
            let early = self.delay[(self.index + self.delay.len() / 2) % self.delay.len()];
            self.delay[self.index] = diff - self.low;
            self.index = (self.index + 1) % self.delay.len();
            self.amount = (self.amount + 20. / self.rate as f32).min(1.);
            let side = early * self.amount * 0.4;
            let back = late * self.amount * 0.25;
            s[4] += back;
            s[5] -= back;
            s[6] += side;
            s[7] -= side;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preview_sends_eight_identifiable_positions_and_goes_silent() {
        let mut seen = std::collections::BTreeSet::new();
        for sec in 0..9 {
            let mut frames = [Frame::default(); 64];
            identify(&mut frames, 48000, sec * 48000 + 6400, None, false);
            let mut channels = std::collections::BTreeSet::new();
            for f in frames {
                for (i, x) in f.surround.iter().enumerate() {
                    assert!(x.abs() <= 0.07);
                    if x.abs() > 0.01 {
                        channels.insert(i);
                    }
                }
            }
            if sec < 8 {
                assert_eq!(channels.len(), 1);
                assert!(seen.insert(channels.pop_first().unwrap()));
            } else {
                assert!(channels.is_empty());
            }
        }
        assert_eq!(seen.len(), 8);
    }
    #[test]
    fn height_sweep_covers_all_twelve_positions_once_and_stops() {
        for (second, slot) in [0, 2, 1, 7, 5, 4, 6, 8, 9, 11, 10, 3, 12]
            .into_iter()
            .enumerate()
        {
            let mut frames = [Frame::default(); 128];
            identify(&mut frames, 48000, second as u64 * 48000 + 6400, None, true);
            for i in 0..12 {
                assert_eq!(frames.iter().any(|f| f.surround[i].abs() > 0.01), i == slot);
            }
        }
    }

    #[test]
    fn a_single_channel_check_is_silent_after_one_second() {
        for channel in 0..12 {
            let mut frames = [Frame::default(); 64];
            identify(&mut frames, 48000, 6400, Some(channel), false);
            assert!(frames.iter().any(|f| f.surround[channel].abs() > 0.01));
            for frame in frames {
                for (i, value) in frame.surround.into_iter().enumerate() {
                    assert!(channel == i || value == 0.);
                }
            }
            identify(&mut frames, 48000, 48000, Some(channel), false);
            assert!(frames.iter().all(|f| f.surround == [0.; 12]));
        }
    }
    #[test]
    fn ambience_is_opt_in_and_never_counts_as_input() {
        let mut field = Field::new(48000);
        let mut peaks = [0.; 12];
        let l = Frame::from(2, |i| if i == 0 { 0.8 } else { 0. });
        let mut frames = vec![l; 2000];
        field.process(&mut frames, false, &mut peaks);
        assert!(frames.iter().all(|f| f.surround == l.surround));
        frames[0].surround[0] = 0.;
        field.process(&mut frames, true, &mut peaks);
        assert!(frames.iter().any(|f| f.surround[4].abs() > 0.01));
        assert_eq!(peaks, l.surround);
        let stereo = Frame::from(2, |_| 0.7);
        let mut centered = vec![stereo; 2000];
        field.process(&mut centered, true, &mut peaks);
        assert!(
            centered
                .iter()
                .skip(1200)
                .all(|f| f.surround[2..].iter().all(|x| x.abs() < 0.0001))
        );
    }
    #[test]
    fn disabling_widening_discards_delayed_reflections_across_a_rapid_toggle() {
        let mut field = Field::new(48000);
        let mut peaks = [0.; 12];
        let mut impulse = [Frame::from(2, |i| f32::from(i == 0))];
        field.process(&mut impulse, true, &mut peaks);
        field.process(&mut impulse, false, &mut peaks);
        let mut silence = vec![Frame::default(); 1024];
        field.process(&mut silence, true, &mut peaks);
        assert!(silence.iter().all(|f| f.surround == [0.; 12]));
    }
    #[test]
    fn discrete_sources_are_never_widened() {
        for pos in 2..12 {
            let mut field = Field::new(44100);
            let mut peaks = [0.; 12];
            let mut frames = vec![Frame::from(2, |i| i as f32); 2000];
            frames[0].surround[pos] = 0.25;
            let original = frames.clone();
            field.process(&mut frames, true, &mut peaks);
            assert!(
                frames
                    .iter()
                    .zip(original)
                    .all(|(a, b)| a.surround == b.surround)
            );
            assert_eq!(peaks[pos], 0.25);
        }
    }
}
