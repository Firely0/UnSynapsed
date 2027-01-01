use super::{Curves, Profile};
use crate::{
    catalog::calibration::{Distances, PROXIMITY, SENSOR, SensorLink},
    link::Link,
};
use anyhow::{Result, bail, ensure};

impl SensorLink {
    fn parameters<const N: usize>(self, l: &mut Link, command: u8) -> Result<[u8; N]> {
        // Separate curves each have a 16-byte field, including unused tail.
        let size = match command {
            5 => 10,
            12 | 13 => 18,
            _ => bail!("Unexpected calibration command"),
        };
        let v = l.request(self.tx, PROXIMITY, command | 128, size, &SENSOR)?;
        ensure!(
            v.len() == usize::from(size)
                && N + 2 <= v.len()
                && v[..2] == SENSOR
                && v[N + 2..].iter().all(|&b| b == 0),
            "Unexpected surface configuration reply"
        );
        Ok(v[2..2 + N].try_into()?)
    }

    fn curves(self, l: &mut Link, separate: bool) -> Result<Curves> {
        Ok(if separate {
            Curves::Separate {
                landing: self.parameters(l, 12)?,
                lift: self.parameters(l, 13)?,
            }
        } else {
            Curves::Symmetric(self.parameters(l, 5)?)
        })
    }

    pub(in crate::catalog::calibration) fn read_surface(
        self,
        l: &mut Link,
        mode: u8,
    ) -> Result<Profile> {
        let curves = self.curves(l, matches!(mode, 4 | 6))?;
        Ok(Profile {
            sampled: mode >= 5,
            curves,
        })
    }

    fn write_field(self, l: &mut Link, op: u8, bytes: &[u8]) -> Result<()> {
        self.write_tracked(l, op, bytes, || {})
    }

    fn write_tracked(
        self,
        l: &mut Link,
        op: u8,
        bytes: &[u8],
        record: impl FnOnce(),
    ) -> Result<()> {
        let mut data = SENSOR.to_vec();
        data.extend_from_slice(bytes);
        if matches!(op, 12 | 13) {
            data.resize(18, 0);
        }
        l.set_tracked(self.tx, (PROXIMITY, op), &data, record)
    }

    pub(in crate::catalog::calibration) fn change_surface(
        self,
        l: &mut Link,
        old: Distances,
        new: Distances,
    ) -> Result<()> {
        ensure!(
            old != new && old.accepts(l.pid) && new.accepts(l.pid),
            "No valid tracking change"
        );
        let before = self.family.encode(old)?;
        let after = self.family.encode(new)?;
        let was = matches!(old, Distances::Surface(_));
        let active = matches!(new, Distances::Surface(_));
        ensure!(
            self.inspect(l)? == (was, old),
            "Tracking changed. Read controls again"
        );
        let mut changes = vec![
            Edit::new(3, [u8::from(was)], [u8::from(active)]),
            Edit::new(11, before, after),
        ];
        // Read *both* halves before activating a preset. Some firmware has
        // setters for separate curves but does not implement both getters.
        if let Distances::Surface(target) = new {
            let start = self.curves(l, matches!(target.curves, Curves::Separate { .. }))?;
            ensure!(
                start.restorable(l.pid),
                "Unrecognized lift-off data. Read controls again."
            );
            match (start, target.curves) {
                (Curves::Symmetric(a), Curves::Symmetric(b)) => changes.push(Edit::new(5, a, b)),
                (
                    Curves::Separate {
                        landing: a,
                        lift: b,
                    },
                    Curves::Separate {
                        landing: c,
                        lift: d,
                    },
                ) => {
                    changes.push(Edit::new(12, a, c));
                    changes.push(Edit::new(13, b, d));
                }
                _ => bail!("Unexpected surface configuration reply"),
            }
        }
        ensure!(
            self.inspect(l)? == (was, old),
            "Tracking changed. Read controls again"
        );
        // A partially applied pair is not a complete profile. Check each
        // field against the last step we own in either direction. A stale
        // lift curve must block even the first write to its landing pair.
        let check_others = |l: &mut Link, index: usize| -> Result<()> {
            for (i, other) in changes.iter().enumerate() {
                if i == index {
                    continue;
                }
                let expected = if i < index {
                    &other.after
                } else {
                    &other.before
                };
                ensure!(
                    other.current(self, l)? == *expected,
                    "Sensor changed during calibration"
                );
            }
            Ok(())
        };
        let mut attempted = 0;
        let apply = (|| -> Result<()> {
            for (i, c) in changes.iter().enumerate() {
                if c.before == c.after {
                    continue;
                }
                check_others(l, i)?;
                ensure!(
                    c.current(self, l)? == c.before,
                    "Calibration settings changed. Read controls again."
                );
                self.write_tracked(l, c.op, &c.after, || attempted = i + 1)?;
                ensure!(c.current(self, l)? == c.after, "Tracking readback mismatch");
            }
            ensure!(
                self.inspect(l)? == (active, new),
                "Tracking readback mismatch"
            );
            Ok(())
        })();
        if let Err(err) = apply {
            let rollback = (|| -> Result<()> {
                for (i, c) in changes[..attempted]
                    .iter()
                    .enumerate()
                    .rev()
                    .filter(|(_, c)| c.before != c.after)
                {
                    let current = c.current(self, l)?;
                    if current == c.before {
                        continue;
                    }
                    ensure!(current == c.after, "Sensor changed during calibration");
                    check_others(l, i)?;
                    self.write_field(l, c.op, &c.before)?;
                    ensure!(
                        c.current(self, l)? == c.before,
                        "Could not restore the sensor"
                    );
                }
                ensure!(self.inspect(l)? == (was, old), "Check the previous surface");
                Ok(())
            })();
            if let Err(reason) = rollback {
                return Err(err.context(format!("Could not verify restoration. {reason:#}")));
            }
            return Err(err);
        }
        Ok(())
    }
}

impl Curves {
    fn restorable(self, pid: u16) -> bool {
        let blank = match self {
            Self::Symmetric(row) => row == [0; 8],
            Self::Separate { landing, lift } => landing == [0; 8] && lift == [0; 5],
        };
        blank
            || [false, true].into_iter().any(|sampled| {
                Distances::Surface(Profile {
                    sampled,
                    curves: self,
                })
                .accepts(pid)
            })
    }
}

// A measurement temporarily uses mode 5. Preserve the dormant symmetric
// curve as well as the active universal tracking distance. Saving the new
// surface is a separate operation after the user has seen the result.
pub(in crate::catalog::calibration) struct Sampling {
    sensor: SensorLink,
    original: Distances,
    mode: [u8; 2],
    config: [u8; 8],
    stage: Stage,
}

// Advance for a confirmed or possibly accepted SET. A refusal leaves
// recovery at the previous stage, even if another app selected the same mode.
enum Stage {
    Ready,
    Enabling,
    Switching,
    Measuring,
    Measured([u8; 8]),
}

impl Sampling {
    pub(in crate::catalog::calibration) fn prepare(
        l: &mut Link,
        original: Distances,
    ) -> Result<Self> {
        let s = SensorLink::new(l)?;
        ensure!(
            matches!(s.family, super::super::Family::Pixart)
                && !matches!(original, Distances::Surface(_))
                && s.inspect(l)? == (false, original),
            "Select Default before calibrating."
        );
        let mode = s.family.encode(original)?;
        let config = s.parameters(l, 5)?;
        ensure!(
            Curves::Symmetric(config).restorable(l.pid),
            "Unrecognized lift-off data. Read controls again."
        );
        Ok(Self {
            sensor: s,
            original,
            mode,
            config,
            stage: Stage::Ready,
        })
    }

    pub(in crate::catalog::calibration) fn start(
        &mut self,
        l: &mut Link,
        canceled: impl Fn() -> bool,
    ) -> Result<()> {
        let s = self.sensor;
        ensure!(!canceled(), "Calibration canceled");
        ensure!(
            s.inspect(l)? == (false, self.original) && s.parameters(l, 5)? == self.config,
            "The original sensor setting changed"
        );
        ensure!(!canceled(), "Calibration canceled");
        s.write_tracked(l, 3, &[1], || self.stage = Stage::Enabling)?;
        ensure!(
            s.enabled(l)? && s.mode(l)? == self.mode && s.parameters(l, 5)? == self.config,
            "The original sensor setting changed"
        );
        ensure!(!canceled(), "Calibration canceled");
        s.write_tracked(l, 11, &[5, 0], || self.stage = Stage::Switching)?;
        ensure!(
            s.mode(l)? == [5, 0] && s.enabled(l)? && s.parameters(l, 5)? == self.config,
            "The original sensor setting changed"
        );
        Ok(())
    }

    pub(in crate::catalog::calibration) fn measuring(&mut self) {
        self.stage = Stage::Measuring;
    }

    pub(in crate::catalog::calibration) fn result(&mut self, l: &mut Link) -> Result<[u8; 2]> {
        let s = self.sensor;
        let data = s.parameters::<8>(l, 5)?;
        self.stage = Stage::Measured(data);
        ensure!(
            s.mode(l)? == [5, 0] && data != self.config && data[0] != 0 && data[1] != 0,
            "The optical sensor did not return a complete calibration."
        );
        Ok([data[0], data[1]])
    }

    pub(in crate::catalog::calibration) fn restore(self, l: &mut Link) -> Result<()> {
        if matches!(self.stage, Stage::Ready) {
            return Ok(());
        }
        let s = self.sensor;
        s.identify(l)?;
        let mode = s.mode(l)?;
        let current = s.parameters::<8>(l, 5)?;
        let enabled = s.enabled(l)?;
        if mode == self.mode && current == self.config && !enabled {
            return Ok(());
        }
        // Only the measurement may replace a curve. Before it starts we
        // own at most the enable bit and mode. After seeing a result we
        // can restore only those exact bytes, including the unused tail.
        let sampling_mode = mode == [5, 0];
        ensure!(
            enabled
                && match self.stage {
                    Stage::Ready => false,
                    Stage::Enabling => mode == self.mode && current == self.config,
                    Stage::Switching =>
                        (mode == self.mode || sampling_mode) && current == self.config,
                    Stage::Measuring => sampling_mode,
                    Stage::Measured(data) =>
                        sampling_mode && (current == self.config || current == data),
                },
            "Sensor changed during calibration"
        );
        let restore_curve = if current != self.config {
            ensure!(
                current == s.parameters::<8>(l, 5)? && s.mode(l)? == mode && s.enabled(l)?,
                "Sensor changed during calibration"
            );
            s.write_field(l, 5, &self.config)
        } else {
            Ok(())
        };
        // Even if a curve write fails, attempt to return to the prior mode.
        let curve = s.parameters::<8>(l, 5)?;
        ensure!(
            (curve == self.config || curve == current) && s.mode(l)? == mode && s.enabled(l)?,
            "Sensor changed during calibration"
        );
        let restore_mode = if sampling_mode {
            s.write_field(l, 11, &self.mode)
        } else {
            Ok(())
        };
        let actual_mode = s.mode(l)?;
        ensure!(
            (actual_mode == self.mode || actual_mode == mode) && s.parameters::<8>(l, 5)? == curve,
            "Sensor changed during calibration"
        );
        if s.enabled(l)? {
            s.write_field(l, 3, &[0])?;
        }
        ensure!(
            s.inspect(l)? == (false, self.original) && s.parameters(l, 5)? == self.config,
            "Could not restore the sensor"
        );
        restore_curve?;
        restore_mode
    }
}

struct Edit {
    op: u8,
    before: Vec<u8>,
    after: Vec<u8>,
}

impl Edit {
    fn new<const N: usize>(op: u8, before: [u8; N], after: [u8; N]) -> Self {
        Self {
            op,
            before: before.to_vec(),
            after: after.to_vec(),
        }
    }

    fn current(&self, s: SensorLink, l: &mut Link) -> Result<Vec<u8>> {
        Ok(match self.op {
            3 => vec![u8::from(s.enabled(l)?)],
            11 => s.mode(l)?.to_vec(),
            5 | 12 => s.parameters::<8>(l, self.op)?.to_vec(),
            13 => s.parameters::<5>(l, 13)?.to_vec(),
            _ => bail!("Unexpected calibration command"),
        })
    }
}
