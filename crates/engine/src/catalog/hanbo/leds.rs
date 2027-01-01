//! A temporary custom lighting lease. This protocol has one switch for the
//! cap and a second for both fans. A stream frame is output-only, unlike
//! every other Hanbo command. Never rewrite the device's saved effect.
use super::*;
pub(in crate::catalog) struct Lights<T: Wire = Pipe> {
    pipe: T,
    arrival: Option<crate::catalog::units::Unit>,
    owned: [bool; 2],
    last: [Option<[u8; 62]>; 3],
}
pub(in crate::catalog) const ZONES: [u8; 3] = [4, 129, 130];
impl Lights {
    pub(in crate::catalog) fn open(previous: Option<&Self>) -> Result<Self> {
        let mut lights = Self::new(Pipe::open()?);
        if let Some(old) = previous {
            ensure!(
                old.arrival == lights.arrival && Rc::ptr_eq(&old.pipe.0, &lights.pipe.0),
                "The cooler connection changed"
            );
        }
        lights.check(previous.map_or([false; 2], |old| old.owned))?;
        Ok(lights)
    }
}
impl<T: Wire> Lights<T> {
    fn new(pipe: T) -> Self {
        Self {
            pipe,
            arrival: crate::catalog::units::selected()
                .or_else(|| crate::catalog::scenes::lighting_arrival(PID)),
            owned: [false; 2],
            last: [None; 3],
        }
    }
    fn check_arrival(&self) -> Result<()> {
        ensure!(
            crate::catalog::scenes::same_arrival(PID, self.arrival)
                && self.arrival.is_none_or(|u| u.pid == PID),
            "The cooler connection changed"
        );
        Ok(())
    }
    fn flags(&mut self) -> Result<[bool; 2]> {
        let r = self.pipe.exchange(0x82, &[])?;
        ensure!(
            matches!(r[..4], [0x83, 2, 0..=1, 0..=1]),
            "Unrecognized custom lighting state"
        );
        Ok([r[2] == 1, r[3] == 1])
    }
    fn check(&mut self, desired: [bool; 2]) -> Result<()> {
        ensure!(
            self.flags()? == desired,
            "The cooler's lighting changed. Stop any other lighting app and check the cooler again."
        );
        Ok(())
    }
    pub(in crate::catalog) fn enabled_rows(&mut self) -> Result<[bool; 3]> {
        self.check_arrival()?;
        let Value::CoolingLights(cap, fans) = parse(0x72, &self.pipe.exchange(0x72, &[])?)? else {
            bail!("Missing cooler brightness")
        };
        Ok([cap != 0, fans != 0, fans != 0])
    }
    fn switch(&mut self, which: usize, on: bool) -> Result<()> {
        crate::catalog::scenes::require_device_management(PID)?;
        let ack = self.pipe.exchange(0x80, &[which as u8, u8::from(on), 0]);
        let mut expected = self.owned;
        expected[which] = on;
        let read = self.check(expected);
        if read.is_ok() {
            self.owned = expected;
        }
        ensure!(
            ack?[..3] == [0x81, 2, 1],
            "The cooler declined the lighting change"
        );
        read
    }
    pub(in crate::catalog) fn begin(
        &mut self,
        previous: Option<&mut Self>,
        rows: [bool; 3],
    ) -> Result<()> {
        self.check_arrival()?;
        if let Some(old) = previous {
            ensure!(old.arrival == self.arrival, "The cooler connection changed");
            self.check(old.owned)?;
            self.owned = std::mem::take(&mut old.owned);
        } else {
            self.check([false; 2])?;
        }
        for (i, enabled) in [rows[0], rows[1] || rows[2]].into_iter().enumerate() {
            if self.owned[i] != enabled {
                self.switch(i, enabled)?
            }
        }
        Ok(())
    }
    pub(in crate::catalog) fn show(
        &mut self,
        rows: [bool; 3],
        pixels: &[u8],
        refresh: bool,
    ) -> Result<()> {
        self.check_arrival()?;
        ensure!(
            pixels.len() == 3 * 18 * 3 && self.owned == [rows[0], rows[1] || rows[2]],
            "Invalid cooler lighting frame"
        );
        if refresh {
            self.check(self.owned)?;
        }
        for (row, send) in rows.iter().enumerate() {
            if !send {
                continue;
            }
            let mut command = [0u8; 62];
            command[0] = 7;
            command[5] = row as u8;
            let size = if row == 0 { 48 } else { 54 };
            let start = row * 54;
            for (dst, rgb) in command[6..6 + size]
                .chunks_exact_mut(3)
                .zip(pixels[start..start + size].chunks_exact(3))
            {
                dst.copy_from_slice(&[rgb[1], rgb[0], rgb[2]]);
            }
            if !refresh && self.last[row] == Some(command) {
                continue;
            }
            crate::link::start_shortcut_write(PID)?;
            crate::catalog::scenes::require_device_management(PID)?;
            self.pipe
                .frame(if row == 0 { 0x32 } else { 0x40 }, &command)?;
            self.last[row] = Some(command)
        }
        Ok(())
    }
    /// The external controller may already be using the same custom-mode
    /// flags. Relinquish our claim without resetting those flags on drop.
    pub(in crate::catalog) fn relinquish(&mut self) {
        self.owned = [false; 2];
    }
    pub(in crate::catalog) fn stop(&mut self) -> Result<()> {
        if !self.owned.contains(&true) {
            return Ok(());
        }
        let owned = std::mem::take(&mut self.owned);
        self.check_arrival()?;
        let mut result = Ok(());
        for (i, ours) in owned.into_iter().enumerate() {
            if ours && self.flags()?[i] {
                crate::catalog::scenes::require_device_management(PID)?;
                let ack = self.pipe.exchange(0x80, &[i as u8, 0, 0])?;
                if ack[..3] != [0x81, 2, 1] || self.flags()?[i] {
                    result = Err(anyhow::anyhow!(
                        "Check the cooler. It did not release custom lighting."
                    ));
                }
            }
        }
        result
    }
}
impl<T: Wire> Drop for Lights<T> {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[derive(Default)]
    struct Mock {
        flags: [u8; 2],
        frames: Vec<(u8, [u8; 62])>,
        refuse_second: bool,
    }
    impl Wire for Mock {
        fn exchange(&mut self, c: u8, args: &[u8]) -> Result<[u8; 64]> {
            let mut r = [0; 64];
            r[..2].copy_from_slice(&[c + 1, 2]);
            match (c, args) {
                (0x82, []) => r[2..4].copy_from_slice(&self.flags),
                (0x72, []) => r[2..4].copy_from_slice(&[0, 74]),
                (0x80, [i @ 0..=1, v @ 0..=1, 0]) => {
                    if !self.refuse_second || *i == 0 {
                        self.flags[*i as usize] = *v;
                        r[2] = 1
                    }
                }
                _ => panic!("not a temporary lighting control"),
            }
            Ok(r)
        }
        fn frame(&mut self, c: u8, args: &[u8; 62]) -> Result<()> {
            self.frames.push((c, *args));
            Ok(())
        }
    }
    #[test]
    fn custom_frame_switches_are_guarded_and_released_independently() -> Result<()> {
        assert_eq!(
            Lights::new(Mock::default()).enabled_rows()?,
            [false, true, true]
        );
        let mut l = Lights::new(Mock::default());
        let rows = [true, false, true];
        let pixels = [0x12, 0x34, 0x56].repeat(54);
        l.begin(None, rows)?;
        for _ in 0..2 {
            l.show(rows, &pixels, false)?;
        }
        assert_eq!(l.pipe.flags, [1, 1]);
        assert_eq!(l.pipe.frames.len(), 2);
        let (pump, frame) = l.pipe.frames[0];
        assert_eq!(pump, 0x32);
        assert_eq!(&frame[..9], &[7, 0, 0, 0, 0, 0, 0x34, 0x12, 0x56]);
        assert_eq!(frame[54..], [0; 8]);
        assert_eq!(l.pipe.frames[1].0, 0x40);
        assert_eq!(l.pipe.frames[1].1[5], 2);
        l.pipe.flags[0] = 0;
        assert!(l.show(rows, &pixels, true).is_err());
        l.stop()?;
        assert_eq!(l.pipe.flags, [0; 2]);
        Ok(())
    }
    #[test]
    fn a_canceled_dial_frame_never_reaches_the_cooler() -> Result<()> {
        let mut lights = Lights::new(Mock::default());
        lights.begin(None, [true; 3])?;
        let result = crate::link::with_shortcut_write(
            PID,
            || bail!("resumed"),
            || lights.show([true; 3], &[1; 162], true),
        );
        assert!(lights.pipe.frames.is_empty());
        assert_eq!(result.unwrap_err().to_string(), "resumed");
        lights.show([true; 3], &[1; 162], false)?;
        assert_eq!(lights.pipe.frames.len(), 3);
        Ok(())
    }

    #[test]
    fn opt_out_prevents_new_frames_and_release_of_custom_mode() -> Result<()> {
        use std::sync::{Arc, atomic::AtomicBool};
        let mut lights = Lights::new(Mock::default());
        lights.begin(None, [true; 3])?;
        crate::catalog::scenes::with_management(&Arc::new(AtomicBool::new(true)), || {
            assert!(lights.show([true; 3], &[1; 162], true).is_err());
            assert!(lights.stop().is_err());
            assert!(lights.pipe.frames.is_empty());
            assert_eq!(lights.pipe.flags, [1, 1]);
        });
        Ok(())
    }

    #[test]
    fn a_reconnected_cooler_cannot_receive_stale_rows_or_switch_resets() -> Result<()> {
        use crate::catalog::{scenes, units::Unit};
        scenes::with_device_lighting(Default::default(), || {
            let first = Unit::new(PID, b"cooler", 1);
            let next = Unit::new(PID, b"cooler", 2);
            scenes::device_lighting_routes([(PID, first)].into());
            let mut l = Lights::new(Mock::default());
            l.begin(None, [true; 3])?;
            scenes::device_lighting_routes([(PID, next)].into());
            assert!(l.show([true; 3], &[1; 162], false).is_err());
            assert!(l.stop().is_err());
            assert!(l.pipe.frames.is_empty());
            assert_eq!(l.pipe.flags, [1, 1]);
            assert_eq!(l.owned, [false; 2]);
            Ok(())
        })
    }
    #[test]
    fn handoff_does_not_reset_custom_mode_on_cleanup() -> Result<()> {
        let mut l = Lights::new(Mock::default());
        l.begin(None, [true; 3])?;
        l.relinquish();
        l.stop()?;
        assert_eq!(l.pipe.flags, [1, 1]);
        Ok(())
    }
    #[test]
    fn refused_fan_claim_releases_only_our_own_cap() -> Result<()> {
        let mut l = Lights::new(Mock {
            flags: [0, 1],
            refuse_second: true,
            ..Default::default()
        });
        assert!(l.begin(None, [true; 3]).is_err());
        l.stop()?;
        assert_eq!(l.pipe.flags, [0, 1]);
        l.pipe.flags = [0, 0];
        assert!(l.begin(None, [true; 3]).is_err());
        assert_eq!(l.pipe.flags, [1, 0]);
        l.stop()?;
        assert_eq!(l.pipe.flags, [0, 0]);
        Ok(())
    }
}
