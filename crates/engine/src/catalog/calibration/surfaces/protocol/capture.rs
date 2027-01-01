//! Capture is foreground-only. The worker owns the hardware until the
//! device finishes (or receives Stop), then disables calibration again.
//! Applying the result requires an explicit Save and a new device read.
use super::{Mat, Sample, Sensor, Setting, art};
use crate::catalog::{
    Control, Session, Value,
    calibration::{Distances, focus::Sampling},
    onboard::{
        self,
        local::{SurfaceEvent, SurfaceInput},
    },
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    sync::{
        Arc,
        atomic::{
            AtomicU8,
            Ordering::{Acquire, Release},
        },
    },
    time::{Duration, Instant},
};
const CANCEL: u8 = 1;
const FINISH: u8 = 2;
#[derive(Default)]
struct Signals {
    input: AtomicU8,
    phase: AtomicU8,
}
pub struct Request {
    pub pid: u16,
    mat: Mat,
    signals: Arc<Signals>,
}
pub struct Handle(Arc<Signals>);
impl Handle {
    pub fn cancel(&self) {
        self.0.input.store(CANCEL, Release)
    }
    pub fn finish(&self) {
        let _ = self.0.input.compare_exchange(0, FINISH, Release, Acquire);
    }
    pub fn phase(&self) -> u8 {
        self.0.phase.load(Acquire)
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        self.cancel()
    }
}
impl Request {
    pub fn new(pid: u16, mat: Mat) -> (Handle, Self) {
        let signals = Arc::new(Signals::default());
        (Handle(signals.clone()), Self { pid, mat, signals })
    }
    pub fn measure(self, session: &mut Session) -> Result<Mat> {
        let (mut l, allowed) = session
            .0
            .take()
            .context("Read this mouse before calibration.")?;
        let distance = allowed.iter().find_map(|v| match *v {
            (
                Control::Tracking,
                Value::Tracking(d @ (Distances::Standard(_) | Distances::Asymmetric { .. })),
            ) => Some(d),
            _ => None,
        });
        ensure!(
            self.pid == l.pid
                && (distance.is_some()
                    || allowed.contains(&(Control::Surface, Value::Mat(Setting::Automatic)))),
            "Select Default before calibrating."
        );
        onboard::guard(&mut l, session.2.take())?;
        let sensor = Sensor::open(&mut l)?;
        let spec = sensor.spec;
        let preset = art(&self.mat.key).is_some();
        ensure!(
            if preset {
                spec.laser() && spec.mats.contains(&self.mat.key)
            } else {
                spec.custom
            },
            "Unsupported calibration mode"
        );
        let data = SurfaceInput::open(self.pid, spec.laser())?;
        data.drain(|_| {})?;
        self.capture(l, &sensor, preset, distance, |consume| data.drain(consume))
    }
    fn capture(
        mut self,
        mut l: crate::link::Link,
        sensor: &Sensor,
        preset: bool,
        distance: Option<Distances>,
        mut drain: impl FnMut(&mut dyn FnMut(SurfaceEvent)) -> Result<()>,
    ) -> Result<Mat> {
        let spec = sensor.spec;
        ensure!(
            !sensor.active(&mut l)? && self.signals.input.load(Acquire) == 0,
            "Select Default before calibrating."
        );
        let mut smart = if spec.focus() {
            ensure!(spec.custom && !preset, "Unsupported calibration mode");
            Some(Sampling::prepare(
                &mut l,
                distance.context("Select Default before calibrating.")?,
            )?)
        } else {
            ensure!(distance.is_none(), "Unsupported calibration mode");
            None
        };
        let mut enabled = false;
        let mut started = false;
        let kind = u8::from(preset);
        let capture = (|| -> Result<Sample> {
            if let Some(s) = &mut smart {
                s.start(&mut l, || self.signals.input.load(Acquire) == CANCEL)?;
            } else {
                sensor.set_tracked(&mut l, 3, &[1], || enabled = true)?;
            }
            // PixArt and Philips engines advance on the SET acknowledgement.
            // Only the Start notification below means collection has begun.
            ensure!(
                self.signals.input.load(Acquire) != CANCEL,
                "Calibration canceled"
            );
            if spec.laser() {
                sensor.set(&mut l, 1, &[0, 10, 0, 0, 0, 0])?;
                ensure!(
                    self.signals.input.load(Acquire) != CANCEL,
                    "Calibration canceled"
                );
            }
            sensor.set_tracked(&mut l, 9, &[kind, 0], || {
                if let Some(s) = &mut smart {
                    s.measuring();
                }
                started = true;
            })?;
            let mut at = Instant::now();
            let mut collecting = false;
            let mut ended = false;
            let mut readings = Vec::new();
            let mut failed = false;
            let mut cutoff = Duration::from_secs(35);
            loop {
                let input = self.signals.input.load(Acquire);
                ensure!(input != CANCEL, "Calibration canceled");
                drain(&mut |ev| match ev {
                    SurfaceEvent::Status(0) if !collecting => {
                        at = Instant::now();
                        collecting = true;
                        cutoff = Duration::from_secs(if preset { 5 } else { 60 });
                        self.signals.phase.store(1, Release);
                    }
                    SurfaceEvent::Status(1) if collecting => ended = true,
                    SurfaceEvent::Status(2 | 3 | 6) => failed = true,
                    SurfaceEvent::Status(4) if collecting => self.signals.phase.store(1, Release),
                    SurfaceEvent::Status(5) if collecting => self.signals.phase.store(2, Release),
                    SurfaceEvent::Quality(z, q) if collecting && readings.len() < 31744 => {
                        readings.push((z, q))
                    }
                    _ => {}
                })?;
                ensure!(
                    !failed,
                    "The sensor stopped calibration. Try again on a flat surface."
                );
                if ended {
                    started = false;
                    break;
                }
                if started && collecting && (input == FINISH || preset && at.elapsed() >= cutoff) {
                    // Stop may have reached the sensor even on a lost
                    // acknowledgement. Never send it again during cleanup.
                    started = false;
                    sensor.set(&mut l, 9, &[kind, 1])?;
                    at = Instant::now();
                    cutoff = Duration::from_secs(5);
                    self.signals.phase.store(3, Release);
                }
                ensure!(
                    at.elapsed() < cutoff,
                    "The sensor timed out. Repeat the calibration."
                );
                std::thread::sleep(Duration::from_millis(6));
            }
            if let Some(s) = &mut smart {
                Ok(Sample::Focus(s.result(&mut l)?))
            } else if spec.laser() {
                let Setting::Laser { coefficients, .. } = sensor.stored(&mut l)? else {
                    bail!("Expected a laser sensor")
                };
                laser_sample(coefficients, &readings, preset)
            } else {
                let ([x, y, .., last], extra) = sensor.configuration(&mut l)?;
                let quality = extra.unwrap_or(last);
                if [x, y] != [0, 0] && quality != 0 {
                    return Ok(Sample::Optical {
                        shutter: [x, y],
                        quality,
                    });
                }
                // Older firmware can leave the configuration empty and
                // supply maxShutter and minSqual in Manual Calibration.
                let [state, _, a, b, quality] = sensor.get(&mut l, 6)?;
                let shutter = if [x, y] == [0, 0] { [a, b] } else { [x, y] };
                ensure!(
                    state == 134 && quality != 0 && shutter != [0, 0],
                    "The optical sensor did not return a complete calibration."
                );
                Ok(Sample::Optical { shutter, quality })
            }
        })();
        let stop = if started {
            sensor.set(&mut l, 9, &[kind, 1])
        } else {
            Ok(())
        };
        // Some sensors report a clear bit throughout collection. A clear
        // reading cannot excuse a rejected disable. Clean up only the
        // stages we may have started, then let the configuration settle.
        let disable = match smart {
            Some(s) => s.restore(&mut l),
            None if enabled => sensor.set(&mut l, 3, &[0]),
            None => Ok(()),
        };
        let restored = sensor.wait_stable(&mut l, false, 2).and_then(|stable| {
            ensure!(
                stable,
                "The mouse did not confirm the calibration setting. Read controls again."
            );
            Ok(())
        });
        if let Some(failure) = [stop, disable, restored]
            .into_iter()
            .filter_map(Result::err)
            .reduce(|first, next| first.context(format!("{next:#}")))
        {
            let error = match capture {
                Ok(_) => failure,
                Err(error) => error.context(format!("{failure:#}")),
            };
            return Err(
                error.context("Could not verify the return to Default. Read the mouse again.")
            );
        }
        self.mat.sample = Some(capture?);
        spec.setting(&self.mat)?;
        Ok(self.mat)
    }
}
#[cfg(test)]
mod focus_tests;

#[test]
fn sampled_tracking_restores_the_smart_mode_before_review_or_after_cancel() -> Result<()> {
    use super::super::tests::sensor;
    for cancel in [false, true] {
        let (mut link, writes) = sensor(0x7b, [0, 4], None);
        let dev = Sensor::open(&mut link)?;
        let (handle, request) = Request::new(
            link.pid,
            Mat {
                key: "Desk".into(),
                level: 5,
                landing: None,
                sample: None,
            },
        );
        let result = request.capture(link, &dev, false, Some(Distances::Standard(2)), |emit| {
            match handle.phase() {
                0 => {
                    emit(SurfaceEvent::Status(0));
                    if cancel {
                        handle.cancel()
                    } else {
                        handle.finish()
                    }
                }
                1 => {}
                3 => emit(SurfaceEvent::Status(1)),
                _ => unreachable!(),
            }
            Ok(())
        });
        assert_eq!(
            writes.borrow().as_slice(),
            &[
                (3, vec![1]),
                (11, vec![5, 0]),
                (9, vec![0, 0]),
                (9, vec![0, 1]),
                (5, vec![0; 8]),
                (11, vec![1, 1]),
                (3, vec![0]),
            ]
        );
        if cancel {
            assert!(result.is_err());
        } else {
            assert_eq!(result?.sample, Some(Sample::Focus([47, 3])));
        }
    }
    Ok(())
}

#[test]
fn viper_collects_by_notification_even_when_the_active_bit_stays_clear() -> Result<()> {
    use super::super::tests::measuring_sensor;
    for (config, shutter, quality) in [
        (vec![12, 13, 2, 0, 0, 0, 0, 54], [12, 13], 54),
        (vec![12, 13, 2, 0, 0, 0, 0, 16, 65], [12, 13], 65),
        (vec![0; 8], [21, 36], 72),
        (vec![0; 7], [0, 0], 0),
    ] {
        let (mut link, writes) = measuring_sensor(config);
        let sensor = Sensor::open(&mut link)?;
        let mat = Mat {
            landing: None,
            key: "Cloth".into(),
            level: 2,
            sample: None,
        };
        let (handle, request) = Request::new(link.pid, mat);
        let result = request.capture(link, &sensor, false, None, |emit| {
            match handle.phase() {
                0 => {
                    emit(SurfaceEvent::Status(0));
                    handle.finish();
                }
                1 => {}
                3 => emit(SurfaceEvent::Status(1)),
                _ => unreachable!(),
            }
            Ok(())
        });
        assert_eq!(
            writes.borrow().as_slice(),
            &[(3, vec![1]), (9, vec![0, 0]), (9, vec![0, 1]), (3, vec![0])]
        );
        if quality == 0 {
            assert!(
                result
                    .unwrap_err()
                    .to_string()
                    .contains("configuration reply")
            );
        } else {
            assert_eq!(result?.sample, Some(Sample::Optical { shutter, quality }));
        }
    }
    Ok(())
}

fn laser_sample(base: [u32; 12], readings: &[(u8, u8)], preset: bool) -> Result<Sample> {
    ensure!(
        readings.len() >= 2 && base != [0; 12],
        "The laser did not supply enough surface samples."
    );
    let mut power = [0.; 2];
    let mut counts = [0usize; 2];
    let mut mean = 0.;
    let mut sum = 0.;
    for (i, &(z, q)) in readings.iter().enumerate() {
        let channel = usize::from(q >> 7);
        counts[channel] += 1;
        power[channel] += (f64::from(q & 127) / 4.).exp2();
        let x = f64::from(z) * 32.;
        let delta = x - mean;
        mean += delta / (i + 1) as f64;
        sum += delta * (x - mean);
    }
    ensure!(
        preset || !counts.contains(&0),
        "Missing a laser quality channel. Repeat the calibration."
    );
    let strength = (power[0] / counts[0].max(1) as f64).min(power[1] / counts[1].max(1) as f64);
    let deviation = (sum / (readings.len() - 1) as f64).sqrt();
    let thresholds = thresholds(deviation, strength);
    Ok(Sample::Laser {
        base,
        mean: mean.trunc() as i32,
        thresholds,
    })
}
pub fn thresholds(deviation: f64, strength: f64) -> [u16; 10] {
    let mut height: f64 = 4.3;
    while height >= 2.8 && 179.65 * strength * (-2.06 * height).exp() <= 800. {
        height -= 0.1;
    }
    let low = (deviation * 0.6).clamp(100., 350.);
    let high = (1000. * (height - 2.3)).clamp(low + 50., 2000.);
    std::array::from_fn(|i| {
        let v = if i < 2 {
            low + i as f64 * 25.
        } else {
            low + 50. + (high - low - 50.) * ((i - 2) as f64 / 7.)
        };
        v as u16
    })
}

#[cfg(test)]
mod cleanup_tests {
    use super::*;
    use crate::catalog::calibration::surfaces::tests::measuring_sensor;
    use crate::link::Transport;

    #[test]
    fn a_rejected_capture_does_not_stop_or_disable_another_measurement() -> Result<()> {
        use crate::catalog::calibration::surfaces::tests::{intercept, sensor};
        for focus in [false, true] {
            for refused in [3, 9, 11] {
                if !focus && refused == 11 {
                    continue;
                }
                let (link, writes) = if focus {
                    sensor(0x7b, [0, 4], None)
                } else {
                    measuring_sensor(vec![12, 13, 2, 0, 0, 0, 0, 54])
                };
                let mut link = intercept(link, move |reply| {
                    if reply[7] == refused {
                        reply[0] = 3;
                    }
                });
                let dev = Sensor::open(&mut link)?;
                let (_handle, request) = Request::new(
                    link.pid,
                    Mat {
                        key: "Cloth".into(),
                        level: 2,
                        landing: None,
                        sample: None,
                    },
                );
                let result = request.capture(
                    link,
                    &dev,
                    false,
                    focus.then_some(Distances::Standard(2)),
                    |_| panic!("a rejected capture never starts"),
                );
                assert!(result.is_err());
                let log = writes.borrow();
                assert_eq!(log.iter().filter(|w| w.0 == refused).count(), 1, "{log:?}");
                if refused == 9 {
                    assert_eq!(log.last(), Some(&(3, vec![0])));
                }
            }
        }
        Ok(())
    }

    #[derive(Clone, Copy)]
    enum Fault {
        RejectedDisable,
        LostDisable,
        LostStop,
        StaleClear,
        DelayedClear,
    }

    struct Replies {
        inner: Box<dyn Transport>,
        fault: Fault,
        checks: usize,
    }

    impl Transport for Replies {
        fn send(&mut self, packet: &[u8; 90]) -> Result<()> {
            self.inner.send(packet)
        }

        fn recv(&mut self) -> Result<[u8; 90]> {
            let mut frame = self.inner.recv()?;
            match (frame[7], frame[10], frame[11], self.fault) {
                (3, 0, _, Fault::RejectedDisable) => frame[0] = 3,
                (3, 0, _, Fault::LostDisable) => bail!("Missing disable acknowledgement"),
                (9, _, 1, Fault::LostStop) => bail!("Missing stop acknowledgement"),
                (0x83, _, _, fault) => {
                    // The first GET precedes capture and reports Default.
                    self.checks += 1;
                    frame[10] = u8::from(match fault {
                        Fault::StaleClear => self.checks >= 3,
                        Fault::DelayedClear => self.checks == 2 || self.checks == 3,
                        _ => false,
                    });
                    frame[88] = frame[2..88].iter().fold(0, |a, b| a ^ b);
                }
                _ => {}
            }
            Ok(frame)
        }
    }

    fn capture(fault: Fault, cancel: bool) -> Result<Mat> {
        let (mut link, writes) = measuring_sensor(vec![12, 13, 2, 0, 0, 0, 0, 54]);
        link.io = Box::new(Replies {
            inner: link.io,
            fault,
            checks: 0,
        });
        let sensor = Sensor::open(&mut link)?;
        let (handle, request) = Request::new(
            link.pid,
            Mat {
                landing: None,
                key: "Cloth".into(),
                level: 2,
                sample: None,
            },
        );
        let result = request.capture(link, &sensor, false, None, |emit| {
            match handle.phase() {
                0 => {
                    emit(SurfaceEvent::Status(0));
                    if cancel {
                        handle.cancel();
                    } else {
                        handle.finish();
                    }
                }
                1 => {}
                3 => emit(SurfaceEvent::Status(1)),
                _ => unreachable!(),
            }
            Ok(())
        });
        assert_eq!(
            writes.borrow().as_slice(),
            &[(3, vec![1]), (9, vec![0, 0]), (9, vec![0, 1]), (3, vec![0])]
        );
        result
    }

    #[test]
    fn a_clear_bit_does_not_mask_failed_cleanup() {
        for (fault, cause) in [
            (Fault::RejectedDisable, "device status 3"),
            (Fault::LostDisable, "Missing disable acknowledgement"),
            (Fault::StaleClear, "did not confirm"),
        ] {
            let error = format!("{:#}", capture(fault, false).unwrap_err());
            assert!(
                error.contains("return to Default") && error.contains(cause),
                "{error}"
            );
        }
    }

    #[test]
    fn slow_deactivation_can_still_confirm_a_valid_capture() -> Result<()> {
        assert!(capture(Fault::DelayedClear, false)?.sample.is_some());
        Ok(())
    }

    #[test]
    fn a_lost_stop_is_not_retried_and_cancellation_is_preserved() {
        for cancel in [false, true] {
            let error = format!("{:#}", capture(Fault::LostStop, cancel).unwrap_err());
            assert!(error.contains("Missing stop acknowledgement"));
            assert_eq!(error.contains("Calibration canceled"), cancel);
        }
    }
}
