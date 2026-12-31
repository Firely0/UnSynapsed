//! Edits detach only the frame table and any replacement color planes.
//! Keep imported binary32 samples intact when moving or copying frames.
use super::*;

const INDEX: &str = "Invalid Chroma animation frame index.";

impl Animation {
    /// Supported v1 file canvases in device tag order, before LED padding.
    pub fn canvases() -> impl Iterator<Item = (Kind, usize, usize)> {
        CANVASES.into_iter().map(|c| (c.kind, c.rows, c.cols))
    }

    /// Replace the original row-major canvas without changing its timing.
    pub fn paint(&mut self, index: usize, colors: Vec<Rgb>) -> Result<()> {
        if self.colors(index).context(INDEX)? != colors {
            let plane = self.canvas.plane(colors)?;
            Arc::make_mut(&mut self.frames)[index].frame = plane;
        }
        Ok(())
    }

    /// Set a playable duration. Quantize only this sample, as for a new
    /// file. Reapplying the displayed hold preserves a shorter raw sample.
    pub fn set_duration(&mut self, index: usize, hold: Duration) -> Result<()> {
        self.update_duration(index, hold, false)
    }

    /// Edit the requested file value even when the new and old samples
    /// both play back for 33 ms. Only the effective duration moves the clock.
    pub fn set_source_duration(&mut self, index: usize, hold: Duration) -> Result<()> {
        self.update_duration(index, hold, true)
    }

    fn update_duration(&mut self, index: usize, hold: Duration, source: bool) -> Result<()> {
        let old = self.frame_duration(index).context(INDEX)?;
        ensure!(
            hold <= MAX_DURATION && (source || hold >= MIN_FRAME_DURATION),
            "Invalid Chroma frame duration."
        );
        let seconds = file_seconds(hold);
        let new = hold_time(seconds)?;
        ensure!(
            self.duration - old + hold.max(new) <= MAX_DURATION,
            "Chroma animation exceeds one hour."
        );
        if old != new || source && self.frames[index].seconds != seconds {
            Arc::make_mut(&mut self.frames)[index].seconds = seconds;
            if old != new {
                self.shift(index, old, new);
            }
        }
        Ok(())
    }

    /// Insert a copy or a black plane, retaining the selected frame's
    /// original duration in the file and its effective duration in playback.
    pub fn insert_after(&mut self, index: usize, duplicate: bool) -> Result<()> {
        let hold = self.frame_duration(index).context(INDEX)?;
        ensure!(
            self.frame_count() < self.canvas.limit(),
            "Too many Chroma animation frames."
        );
        ensure!(
            self.duration + hold <= MAX_DURATION,
            "Chroma animation exceeds one hour."
        );
        let mut added = self.frames[index].clone();
        if !duplicate {
            added.frame = self
                .canvas
                .plane(vec![[0; 3]; self.canvas.rows * self.canvas.cols])?;
        }
        let mut frames = Vec::with_capacity(self.frame_count() + 1);
        frames.extend_from_slice(&self.frames[..=index]);
        frames.push(added);
        frames.extend_from_slice(&self.frames[index + 1..]);
        self.frames = frames.into();
        self.shift(index + 1, Duration::ZERO, hold);
        Ok(())
    }

    /// Remove one frame, leaving at least one playable frame.
    pub fn remove(&mut self, index: usize) -> Result<()> {
        let hold = self.frame_duration(index).context(INDEX)?;
        ensure!(self.frame_count() > 1, "Empty Chroma animation.");
        let mut frames = Vec::with_capacity(self.frame_count() - 1);
        frames.extend_from_slice(&self.frames[..index]);
        frames.extend_from_slice(&self.frames[index + 1..]);
        self.frames = frames.into();
        self.shift(index, hold, Duration::ZERO);
        Ok(())
    }

    // The lengths were validated before detaching the table. Move the
    // suffix by an exact duration rather than rebuilding from float seconds.
    fn shift(&mut self, start: usize, old: Duration, new: Duration) {
        for item in &mut Arc::make_mut(&mut self.frames)[start..] {
            item.end = item.end - old + new;
        }
        self.duration = self.duration - old + new;
    }

    /// Exchange a frame with its successor. Only their shared boundary moves.
    pub fn swap_adjacent(&mut self, first: usize) -> Result<()> {
        let hold = self.frame_duration(first).context(INDEX)?;
        ensure!(first + 1 < self.frame_count(), INDEX);
        let frames = Arc::make_mut(&mut self.frames);
        frames.swap(first, first + 1);
        frames[first + 1].end = frames[first].end;
        frames[first].end -= hold;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration as D;

    #[test]
    fn painting_detaches_only_changed_planes_on_every_canvas() {
        let canvases = Animation::canvases().collect::<Vec<_>>();
        assert_eq!(
            canvases,
            [
                (Kind::Link, 1, 5),
                (Kind::Headset, 1, 5),
                (Kind::Mousepad, 1, 15),
                (Kind::Keyboard, 6, 22),
                (Kind::Keypad, 4, 5),
                (Kind::Mouse, 9, 7),
                (Kind::Keyboard, 8, 24),
            ]
        );
        for (kind, rows, cols) in canvases {
            let colors = vec![[4, 5, 6]; rows * cols];
            let original = Animation::from_frames(
                kind,
                rows,
                cols,
                [
                    (D::from_millis(125), colors.clone()),
                    (D::from_millis(250), colors.clone()),
                ],
            )
            .unwrap();
            let mut edit = original.clone();
            edit.paint(0, colors.clone()).unwrap();
            assert!(Arc::ptr_eq(&original.frames, &edit.frames));
            let mut painted = colors.clone();
            painted[rows * cols - 1] = [255, 0, 128];
            edit.paint(0, painted.clone()).unwrap();
            assert_eq!(original.colors(0).unwrap(), colors);
            assert_eq!(edit.colors(0).unwrap(), painted);
            assert!(Arc::ptr_eq(
                &original.frames[1].frame,
                &edit.frames[1].frame
            ));
            let table = edit.frames.as_ptr();
            edit.paint(1, painted.clone()).unwrap();
            assert_eq!(table, edit.frames.as_ptr());
            edit.insert_after(0, true).unwrap();
            assert!(Arc::ptr_eq(&edit.frames[0].frame, &edit.frames[1].frame));
            edit.paint(1, colors.clone()).unwrap();
            assert_eq!(edit.colors(0).unwrap(), painted);
            assert_eq!(edit.colors(1).unwrap(), colors);
            edit.insert_after(2, false).unwrap();
            assert_eq!(edit.colors(3).unwrap(), vec![[0; 3]; rows * cols]);
            assert_eq!(edit.frame_duration(3), original.frame_duration(1));
            assert_eq!(parse(&edit.encode()).unwrap().colors(0).unwrap(), painted);
        }
    }

    fn check_timeline(clip: &Animation, holds: &[D]) {
        let round_trip = parse(&clip.encode()).unwrap();
        for animation in [clip, &round_trip] {
            let mut start = D::ZERO;
            assert_eq!(animation.frame_count(), holds.len());
            for (i, &hold) in holds.iter().enumerate() {
                assert_eq!(animation.frame_duration(i), Some(hold));
                assert_eq!(animation.frame_index_at(start, false), Some(i));
                start += hold;
                assert_eq!(
                    animation.frame_index_at(start - D::from_nanos(1), false),
                    Some(i)
                );
            }
            assert_eq!(animation.duration(), start);
            assert_eq!(animation.frame_index_at(start, false), None);
            assert_eq!(animation.frame_index_at(start, true), Some(0));
        }
    }

    #[test]
    fn edits_preserve_raw_samples_and_exact_playback_boundaries() {
        // Negative zero, a subnormal, a split-rounded 1111 ms and 62.5 ms.
        let raw = [0x8000_0000u32, 1, 0x3f8e_3540, 0x3d80_0000];
        let mut bytes = vec![1, 0, 0, 0, 0, 0, 4, 0, 0, 0];
        for (i, sample) in raw.into_iter().enumerate() {
            bytes.extend(sample.to_le_bytes());
            bytes.extend([i as u8 + 1, 0, 0, 0].repeat(5));
        }
        let original = parse(&bytes).unwrap();
        let mut edit = original.clone();
        let short = MIN_FRAME_DURATION;
        let long = D::from_millis(1111);
        let last = D::from_micros(62_500);
        edit.set_duration(1, short).unwrap();
        edit.set_duration(2, long).unwrap();
        assert!(Arc::ptr_eq(&edit.frames, &original.frames));
        edit.paint(0, vec![[9; 3]; 5]).unwrap();
        edit.insert_after(1, true).unwrap();
        edit.insert_after(0, false).unwrap();
        check_timeline(&edit, &[short, short, short, short, long, last]);
        edit.remove(2).unwrap();
        edit.swap_adjacent(2).unwrap();
        check_timeline(&edit, &[short, short, long, short, last]);
        edit.set_duration(1, D::from_millis(1116)).unwrap();
        check_timeline(&edit, &[short, D::from_millis(1116), long, short, last]);
        let data = edit.encode();
        for (frame, expected) in
            data[HEADER..]
                .chunks_exact(24)
                .zip([raw[0], 0x3f8e_d917, raw[2], raw[1], raw[3]])
        {
            assert_eq!(frame[..4], expected.to_le_bytes());
        }
        for (i, red) in [9, 0, 3, 2, 4].into_iter().enumerate() {
            assert_eq!(edit.colors(i).unwrap()[0][0], red);
        }
        edit.remove(4).unwrap();
        edit.remove(0).unwrap();
        check_timeline(&edit, &[D::from_millis(1116), long, short]);
        assert_eq!(original.encode(), bytes);
    }

    #[test]
    fn rejected_edits_keep_the_shared_table_and_duration_intact() {
        let half = MAX_DURATION / 2;
        let clip = Animation::from_frames(Kind::Link, 1, 5, [(half, vec![[8; 3]; 5])]).unwrap();
        let mut edit = clip.clone();
        for bad in [1, usize::MAX] {
            assert!(edit.paint(bad, vec![[1; 3]; 5]).is_err());
            assert!(edit.set_duration(bad, half).is_err());
            assert!(edit.insert_after(bad, true).is_err());
            assert!(edit.remove(bad).is_err());
            assert!(edit.swap_adjacent(bad).is_err());
        }
        assert!(edit.remove(0).is_err());
        assert!(edit.swap_adjacent(0).is_err());
        for len in [0, 4, 6] {
            assert!(edit.paint(0, vec![[0; 3]; len]).is_err());
        }
        for hold in [
            D::ZERO,
            MIN_FRAME_DURATION - D::from_nanos(1),
            MAX_DURATION + D::from_nanos(1),
            D::MAX,
        ] {
            assert!(edit.set_duration(0, hold).is_err());
        }
        assert!(Arc::ptr_eq(&clip.frames, &edit.frames));
        assert_eq!(edit.duration(), half);
        edit.insert_after(0, false).unwrap();
        let full = edit.clone();
        assert!(edit.set_duration(0, half + D::from_nanos(1)).is_err());
        assert!(edit.insert_after(1, true).is_err());
        assert!(edit.remove(2).is_err());
        assert!(edit.swap_adjacent(1).is_err());
        assert!(Arc::ptr_eq(&full.frames, &edit.frames));
        check_timeline(&edit, &[half, half]);
    }

    #[test]
    fn native_player_budget_checks_exact_file_geometry_at_the_boundary() -> Result<()> {
        for (kind, rows, cols) in Animation::canvases() {
            let mut clip = Animation::from_frames(
                kind,
                rows,
                cols,
                (0..NATIVE_MAX_FRAMES).map(|_| (D::from_millis(10), vec![[0; 3]; rows * cols])),
            )?;
            assert!(clip.fits_native_player());
            assert!(clip.encode().len() <= 790_538);
            clip.insert_after(0, false)?;
            assert!(!clip.fits_native_player());
            assert_eq!(parse(&clip.encode())?.frame_count(), NATIVE_MAX_FRAMES + 1);
        }
        Ok(())
    }

    #[test]
    fn editing_a_short_source_sample_keeps_the_clock_and_the_other_samples() -> Result<()> {
        let mut clip = Animation::from_frames(
            Kind::Link,
            1,
            5,
            [10, 125].map(|ms| (D::from_millis(ms), vec![[0; 3]; 5])),
        )?;
        assert_eq!(clip.duration(), D::from_millis(158));
        assert_eq!(clip.source_duration(0), Some(D::from_millis(10)));
        let original = clip.encode();
        clip.set_source_duration(0, D::from_millis(20))?;
        assert_eq!(clip.duration(), D::from_millis(158));
        assert_eq!(clip.source_duration(0), Some(D::from_millis(20)));
        assert_eq!(clip.frame_duration(0), Some(D::from_millis(33)));
        assert_eq!(clip.source_duration(1), Some(D::from_millis(125)));
        assert_eq!(clip.encode()[14..], original[14..]);
        clip.set_source_duration(0, D::from_millis(10))?;
        assert_eq!(parse(&clip.encode())?.encode(), original);
        clip.set_source_duration(0, D::from_millis(33))?;
        assert_eq!(clip.source_duration(0), Some(D::from_millis(33)));
        clip.set_source_duration(0, D::from_millis(55))?;
        assert_eq!(clip.duration(), D::from_millis(180));
        Ok(())
    }

    #[test]
    fn duration_edits_use_the_serialized_hold_for_the_timeline_and_budget() {
        let mut clip = Animation::from_frames(
            Kind::Link,
            1,
            5,
            [
                (D::from_micros(62_501), vec![[1; 3]; 5]),
                (D::from_millis(100), vec![[2; 3]; 5]),
            ],
        )
        .unwrap();
        let original = clip.clone();
        let first = original.frame_duration(0).unwrap();
        // This fits before quantization, but rounds up to 3599.9375 seconds.
        assert!(clip.set_duration(1, MAX_DURATION - first).is_err());
        assert!(Arc::ptr_eq(&clip.frames, &original.frames));
        let requested = D::from_nanos(123_456_789);
        clip.set_duration(1, requested).unwrap();
        let stored = D::from_secs_f32(requested.as_secs_f64() as f32);
        assert_ne!(stored, requested);
        check_timeline(&clip, &[first, stored]);
        assert!(Arc::ptr_eq(
            &clip.frames[1].frame,
            &original.frames[1].frame
        ));
        assert_eq!(original.frame_duration(1), Some(D::from_millis(100)));
    }

    #[test]
    fn inserts_obey_both_frame_and_byte_limits() {
        for canvas in [CANVASES[0], CANVASES[6]] {
            let frames = (1..canvas.limit())
                .map(|_| (MIN_FRAME_DURATION, vec![[0; 3]; canvas.rows * canvas.cols]));
            let mut edit =
                Animation::from_frames(canvas.kind, canvas.rows, canvas.cols, frames).unwrap();
            edit.insert_after(0, true).unwrap();
            let full = edit.clone();
            assert_eq!(full.frame_count(), canvas.limit());
            assert!(edit.insert_after(0, false).is_err());
            assert!(Arc::ptr_eq(&full.frames, &edit.frames));
            assert_eq!(edit.duration(), full.duration());
        }
    }
}
