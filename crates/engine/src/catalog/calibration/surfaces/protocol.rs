pub(super) mod capture;
use super::{Engine, Setting, Spec, spec};
use super::{Mat, Sample, art};
use crate::{
    catalog::{Control, PRODUCTS},
    link::Link,
};
use anyhow::{Context, Result, bail, ensure};
const CLASS: u8 = super::super::PROXIMITY;

struct Sensor {
    spec: &'static Spec,
    tx: u8,
    address: [u8; 2],
}
impl Sensor {
    fn open(l: &mut Link) -> Result<Self> {
        let p = PRODUCTS
            .get(&l.pid)
            .filter(|p| p.controls.contains(&super::control(p.model)))
            .context("Unsupported surface sensor")?;
        let s = spec(p.model).context("Unknown calibration model")?;
        let tx = p
            .controls
            .iter()
            .find_map(|c| match *c {
                Control::Dpi { tx, .. } => Some(tx),
                _ => None,
            })
            .context("No DPI interface")?;
        let address = match s.engine {
            Engine::Height => [1, 4],
            Engine::Philips => [0, 5],
            _ => [0, 4],
        };
        ensure!(
            l.request(tx, CLASS, 0x80, 2, &[])? == [1, address[1]],
            "Unexpected surface sensor. Check the connected device."
        );
        Ok(Self {
            spec: s,
            tx,
            address,
        })
    }
    fn get<const N: usize>(&self, l: &mut Link, op: u8) -> Result<[u8; N]> {
        let v = l.request(self.tx, CLASS, op | 128, (N + 2) as u8, &self.address)?;
        ensure!(
            v.len() == N + 2 && v[..2] == self.address,
            "Unexpected sensor reply for {op:02X}"
        );
        Ok(v[2..].try_into()?)
    }
    fn set(&self, l: &mut Link, op: u8, payload: &[u8]) -> Result<()> {
        self.set_tracked(l, op, payload, || {})
    }
    fn set_tracked(
        &self,
        l: &mut Link,
        op: u8,
        payload: &[u8],
        record: impl FnOnce(),
    ) -> Result<()> {
        let mut data = self.address.to_vec();
        data.extend_from_slice(payload);
        l.set_tracked(self.tx, (CLASS, op), &data, record)
    }
    fn active(&self, l: &mut Link) -> Result<bool> {
        match self.get(l, 3)? {
            [0] => Ok(false),
            [1] => Ok(true),
            _ => bail!("Unknown calibration mode"),
        }
    }
    // The enable bit describes the applied configuration. It can lag a
    // successful SET and is not a readiness signal during measurement.
    fn wait_active(&self, l: &mut Link, expected: bool) -> Result<bool> {
        self.wait_stable(l, expected, 1)
    }
    fn wait_stable(&self, l: &mut Link, expected: bool, samples: u8) -> Result<bool> {
        let mut consecutive = 0;
        for attempt in 0..5 {
            if attempt != 0 {
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            if self.active(l)? == expected {
                consecutive += 1;
                if consecutive >= samples {
                    return Ok(true);
                }
            } else {
                consecutive = 0;
            }
        }
        Ok(false)
    }
    fn confirm_active(&self, l: &mut Link, expected: bool) -> Result<()> {
        ensure!(
            self.wait_active(l, expected)?,
            "The mouse did not confirm the calibration setting. Read controls again."
        );
        Ok(())
    }
    fn configuration(&self, l: &mut Link) -> Result<([u8; 8], Option<u8>)> {
        let reply = l.request(self.tx, CLASS, 0x85, 10, &self.address)?;
        // The configuration has eight writable bytes. Synapse's PixArt
        // decoder also reads parm8 for the measured surface quality.
        ensure!(
            (reply.len() == 10 || (reply.len() == 11 && self.spec.engine == Engine::Pixart))
                && reply[..2] == self.address,
            "Unexpected surface configuration reply"
        );
        Ok((reply[2..10].try_into()?, reply.get(10).copied()))
    }
    fn mode(&self, l: &mut Link) -> Result<Option<[u8; 2]>> {
        if self.spec.engine != Engine::Smart {
            return Ok(None);
        }
        let m = self.get(l, 11)?;
        ensure!(
            matches!(m, [1 | 2, 0..=2] | [3, 0] | [0, 0]),
            "Custom or asymmetric tracking is active. Restore default tracking first."
        );
        Ok(Some(m))
    }
    fn stored(&self, l: &mut Link) -> Result<Setting> {
        if !self.spec.laser() {
            return Ok(Setting::Optical(self.configuration(l)?.0));
        }
        let data: [u8; 48] = self.get(l, 8)?;
        let coefficients =
            std::array::from_fn(|i| u32::from_be_bytes(std::array::from_fn(|j| data[i * 4 + j])));
        let [a, b, 0, 0, 0, 0] = self.get(l, 2)? else {
            bail!("Unknown laser sensor thresholds")
        };
        Ok(Setting::Laser {
            coefficients,
            threshold: u16::from_be_bytes([a, b]),
        })
    }
    fn check_stored(&self, value: Setting, active: bool) -> Result<()> {
        // A preset-only mouse can retain a configuration while disabled.
        // Never replace unfamiliar parameters with a level or a mat preset.
        if self.spec.direct_lift() || (self.spec.engine == Engine::Pixart && !self.spec.custom) {
            ensure!(
                (!active && value == Setting::Optical([0; 8])) || self.spec.valid(value),
                "Unrecognized lift-off data. Read controls again."
            );
        }
        Ok(())
    }
    fn read(&self, l: &mut Link) -> Result<Setting> {
        if !self.active(l)? {
            return Ok(Setting::Automatic);
        }
        ensure!(
            self.mode(l)?.is_none_or(|m| m == [3, 0]),
            "Non-preset tracking is active"
        );
        let value = self.stored(l)?;
        self.check_stored(value, true)?;
        Ok(value)
    }
    fn snapshot(&self, l: &mut Link) -> Result<Snapshot> {
        Ok(Snapshot {
            active: self.active(l)?,
            mode: self.mode(l)?,
            data: self.stored(l)?,
        })
    }
}
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
struct Snapshot {
    active: bool,
    mode: Option<[u8; 2]>,
    data: Setting,
}
impl Snapshot {
    fn selection(self) -> Setting {
        if self.active {
            self.data
        } else {
            Setting::Automatic
        }
    }
    fn target(mut self, new: Setting) -> Result<Self> {
        self.active = new != Setting::Automatic;
        if self.active {
            if let Setting::Laser {
                coefficients: dst, ..
            } = new
            {
                let Setting::Laser {
                    coefficients: src, ..
                } = self.data
                else {
                    bail!("Expected a laser sensor")
                };
                // A mat can change only four reference heights by the same
                // distance. Never import offsets, gain or thermal correction
                // from another unit or an untrusted file.
                let offset = dst[3].wrapping_sub(src[3]) as i32;
                ensure!(
                    src != [0; 12]
                        && offset.unsigned_abs() <= 65535
                        && (0..12).all(|i| if matches!(i, 3 | 4 | 10 | 11) {
                            dst[i] == src[i].wrapping_add_signed(offset)
                        } else {
                            dst[i] == src[i]
                        }),
                    "The reference belongs to a different sensor. Recalibrate this mouse."
                );
            }
            if self.mode.is_some() {
                self.mode = Some([3, 0])
            }
            self.data = new;
        }
        Ok(self)
    }
    fn packets(self) -> Vec<(u8, Vec<u8>)> {
        let mut out = vec![(3, vec![u8::from(self.active)])];
        if let Some(m) = self.mode {
            out.push((11, m.to_vec()))
        }
        match self.data {
            Setting::Automatic => {}
            Setting::Focus(_) => unreachable!("separate tracking transaction"),
            Setting::Optical(values) => out.push((5, values.to_vec())),
            Setting::Laser {
                coefficients,
                threshold,
            } => {
                out.push((
                    8,
                    coefficients
                        .into_iter()
                        .flat_map(u32::to_be_bytes)
                        .collect(),
                ));
                let [a, b] = threshold.to_be_bytes();
                out.push((2, vec![a, b, 0, 0, 0, 0]));
            }
        }
        out
    }
}
pub fn read(l: &mut Link) -> Result<Setting> {
    let s = Sensor::open(l)?;
    ensure!(!s.spec.focus(), "Unsupported calibration mode");
    s.read(l)
}

fn exact(s: &Sensor, l: &mut Link, op: u8) -> Result<Vec<u8>> {
    Ok(match op {
        2 => s.get::<6>(l, op)?.to_vec(),
        3 => s.get::<1>(l, op)?.to_vec(),
        5 => s.configuration(l)?.0.to_vec(),
        8 => s.get::<48>(l, op)?.to_vec(),
        11 => s.get::<2>(l, op)?.to_vec(),
        _ => bail!("Unexpected calibration command"),
    })
}
pub fn change(l: &mut Link, old: Setting, new: Setting) -> Result<()> {
    ensure!(
        new != old && new.accepts(l.pid),
        "Choose a compatible surface"
    );
    let sensor = Sensor::open(l)?;
    ensure!(!sensor.spec.focus(), "Unsupported calibration mode");
    let start = sensor.snapshot(l)?;
    sensor.check_stored(start.data, start.active)?;
    ensure!(
        start.selection() == old,
        "Surface calibration changed. Read controls again."
    );
    let end = start.target(new)?;
    let before = start.packets();
    let after = end.packets();
    // At each step earlier fields should contain our edits and later
    // fields their original data. This holds in both directions. Only a
    // changing enable bit can legitimately lag behind a successful SET.
    let check_others = |l: &mut Link, index: usize| -> Result<()> {
        for (i, ((op, a), (_, b))) in before.iter().zip(&after).enumerate() {
            if i == index || *op == 3 && start.active != end.active {
                continue;
            }
            let expected = if i < index { b } else { a };
            ensure!(
                exact(&sensor, l, *op)? == *expected,
                "Sensor changed during calibration"
            );
        }
        Ok(())
    };
    let mut attempted = Vec::new();
    let applied = (|| -> Result<()> {
        for (i, ((op, a), (next, b))) in before.iter().zip(&after).enumerate() {
            ensure!(op == next, "Mismatched sensor settings");
            if a == b {
                continue;
            }
            check_others(l, i)?;
            ensure!(
                exact(&sensor, l, *op)? == *a,
                "Calibration settings changed. Read controls again."
            );
            sensor.set_tracked(l, *op, b, || attempted.push((i, *op, a, b)))?;
            if *op == 3 {
                // The active flag can stay clear until the mat data has
                // been supplied. Verify the complete selection below.
                continue;
            }
            ensure!(
                exact(&sensor, l, *op)? == *b,
                "Surface calibration readback mismatch ({op:02X})"
            );
        }
        sensor.confirm_active(l, end.active)?;
        ensure!(sensor.read(l)? == new, "Mouse mat readback mismatch");
        Ok(())
    })();
    if let Err(err) = applied {
        // A timeout can mean the device accepted a command. Undo only the
        // bytes we actually sent and only while each register still agrees.
        let rollback = (|| -> Result<()> {
            for (i, op, a, b) in attempted.into_iter().rev() {
                if op == 3 {
                    // A stale first read can still show the original state.
                    // Only compensate if we observe the attempted transition.
                    if sensor.wait_active(l, end.active)? {
                        check_others(l, i)?;
                        ensure!(
                            sensor.active(l)? == end.active,
                            "Sensor changed during calibration"
                        );
                        sensor.set(l, op, a)?;
                        sensor.confirm_active(l, start.active)?;
                    }
                    continue;
                }
                check_others(l, i)?;
                let value = exact(&sensor, l, op)?;
                if value == *a {
                    continue;
                }
                ensure!(value == *b, "Sensor changed during calibration");
                sensor.set(l, op, a)?;
                ensure!(exact(&sensor, l, op)? == *a, "Could not restore the sensor");
            }
            ensure!(sensor.read(l)? == old, "Check the previous surface");
            Ok(())
        })();
        if let Err(reason) = rollback {
            return Err(err.context(format!("Could not verify restoration. {reason:#}")));
        }
        return Err(err);
    }
    Ok(())
}
