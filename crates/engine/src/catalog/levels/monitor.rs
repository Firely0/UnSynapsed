//! A sidetone branch exposed by the Windows adapter topology. It is
//! separate from both endpoint master controls and from audio capture.
//! Simple-service IDs identify candidate subunits only. The mixer checks
//! the entire signal graph before returning any actionable reading.
use super::outputs::Key;
use crate::catalog::units::Unit;

// Active ON_SET_MIC_SIDE_TONE dispatch and runtimeData.{muteId,volumeLevelId}:
// 0560 main.24b3fdaeb046a29e3aef 5736 AudioKrakenKittyT3
// 056D main.324e4357d1b0f97af616 6259 audioProtocol.simpleService
// 059F 1540.538f6befc2d0da09592f sideToneSupportType.simpleService
// 05B6 main.80ecb243861c73dae1ce sideToneSupportType.simpleservice
// On 05B6 that branch returns before the direct Valkyrie setter.
pub(in crate::catalog) fn controls(pid: u16) -> Option<(u32, u32)> {
    match pid {
        0x560 => Some((131073, 131074)),
        0x56d => Some((131082, 131083)),
        0x59f | 0x5b6 => Some((131081, 131082)),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// Windows exposes no path from this mic to the headset.
    Unavailable,
    /// A possible branch cannot be isolated from other controls.
    Ambiguous,
    Verified(Reading),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reading {
    pub(in crate::catalog) arrival: Unit,
    pub(in crate::catalog) input: Key,
    pub(in crate::catalog) output: Key,
    pub(in crate::catalog) connectors: (u32, u32),
    pub(in crate::catalog) muted: bool,
    pub(in crate::catalog) level: Level,
}

// Represent exactly the dB values reported by IPerChannelDbLevel, never
// the normalized volume of the capture endpoint. Reject fractional
// discrepancies instead of rounding a stale reading back onto a step.
const DB: i32 = 65_536;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::catalog) struct Level {
    current: i32,
    min: i32,
    max: i32,
    step: i32,
    channels: u8,
}

impl Level {
    pub(in crate::catalog) fn read(
        channels: u32,
        mut read: impl FnMut(u32) -> Option<[f32; 4]>,
    ) -> Option<Self> {
        if !(1..=2).contains(&channels) {
            return None;
        }
        let sample = read(0)?;
        if channels == 2 && sample != read(1)? {
            return None;
        }
        let mut values = [0; 4];
        for (value, db) in values.iter_mut().zip(sample) {
            let exact = db * DB as f32;
            if !(-192.0..=192.0).contains(&db) || exact.fract() != 0. {
                return None;
            }
            *value = exact as i32;
        }
        let [current, min, max, step] = values;
        (min < max
            && max <= 0
            && (min..=max).contains(&current)
            && step > 0
            && (max - min) % step == 0
            && (current - min) % step == 0)
            .then_some(Self {
                current,
                min,
                max,
                step,
                channels: channels as u8,
            })
    }
}

impl Reading {
    #[cfg(any(test, feature = "test-support"))]
    pub fn simulated(pid: u16, input: Key, output: Key, muted: bool, db: f32) -> Self {
        Self {
            arrival: Unit::new(pid, b"mock", 123),
            input,
            output,
            connectors: (1, 2),
            muted,
            level: Level::read(2, |_| Some([db, -60., 0., 0.5])).unwrap(),
        }
    }

    pub fn muted(self) -> bool {
        self.muted
    }
    pub fn db(self) -> f32 {
        self.level.current as f32 / DB as f32
    }
    pub fn output(self) -> Key {
        self.output
    }
}

/// Each button changes one control. This is never a profile target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Enable,
    Disable,
    Quieter,
    Louder,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target {
    action: Action,
    current: i32,
    muted: bool,
}

impl Reading {
    // Keep an already quiet setting. New increases are deliberate,
    // limited to 3 dB and never above -18 dB (12.6% amplitude).
    // These are app limits for this monitor, not exposure estimates.
    pub fn next(self, action: Action, mic_muted: Option<bool>) -> Option<Target> {
        const MAX: i32 = -18 * DB;
        let Level {
            current,
            min,
            max,
            step,
            ..
        } = self.level;
        let mut next = Target {
            action,
            current,
            muted: self.muted,
        };
        let amount = ((3 * DB) / step).max(1) * step;
        match action {
            Action::Disable if !self.muted => next.muted = true,
            Action::Enable if self.muted && current <= MAX && mic_muted == Some(false) => {
                next.muted = false;
            }
            Action::Quieter if current > min => next.current = (current - amount).max(min),
            Action::Louder
                if current < MAX.min(max)
                    && amount <= 3 * DB
                    && (self.muted || mic_muted == Some(false)) =>
            {
                let room = (MAX.min(max) - current) / step;
                if room == 0 {
                    return None;
                }
                next.current = current + amount.min(room * step);
            }
            _ => return None,
        }
        Some(next)
    }
    pub(in crate::catalog) fn channels(self) -> usize {
        self.level.channels.into()
    }
}

impl Target {
    pub fn db(self) -> f32 {
        self.current as f32 / DB as f32
    }
    pub fn muted(self) -> bool {
        self.muted
    }
    pub(super) fn matches(self, status: Option<Status>) -> bool {
        matches!(status, Some(Status::Verified(r)) if r.muted == self.muted && r.level.current == self.current)
    }

    pub(in crate::catalog) fn project(self, before: &super::Channel) -> Option<Reading> {
        let Status::Verified(mut r) = before.usb.sidetone? else {
            return None;
        };
        if controls(r.arrival.pid).is_none()
            || r.arrival.bluetooth
            || super::outputs::key(&before.id) != r.input
            || r.input == r.output
            || r.next(self.action, before.muted)? != self
        {
            return None;
        }
        r.muted = self.muted;
        r.level.current = self.current;
        Some(r)
    }

    pub(in crate::catalog) fn confirmed(
        self,
        before: &super::Channel,
        after: &super::Channel,
    ) -> bool {
        let Some(want) = self.project(before) else {
            return false;
        };
        let mut expected = before.clone();
        expected.usb.sidetone = Some(Status::Verified(want));
        after == &expected
    }
}

pub(super) fn permits_local(pid: u16, input: Key, output: Key, status: Option<Status>) -> bool {
    if controls(pid).is_none() {
        return status.is_none();
    }
    match status {
        Some(Status::Unavailable) => true,
        Some(Status::Verified(r)) => {
            r.arrival.pid == pid && r.input == input && r.output == output && r.muted
        }
        Some(Status::Ambiguous) | None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simple_service_candidates_are_model_specific_and_have_no_raw_command_fallback() {
        use crate::catalog::PRODUCTS;
        for &pid in PRODUCTS.keys() {
            let expected = match pid {
                0x560 => Some((0x20001, 0x20002)),
                0x56d => Some((0x2000a, 0x2000b)),
                0x59f | 0x5b6 => Some((0x20009, 0x2000a)),
                _ => None,
            };
            assert_eq!(controls(pid), expected);
            if expected.is_some() {
                assert!(super::super::surround::voice::local_sidetone(pid));
            }
        }
    }

    #[test]
    fn require_finite_equal_per_channel_db_and_valid_steps() {
        let sample = [-23.5, -60.0, 0.0, 0.5];
        for count in 0..=3 {
            assert_eq!(
                Level::read(count, |_| Some(sample)).is_some(),
                (1..=2).contains(&count)
            );
        }
        let level = Level::read(2, |_| Some(sample)).unwrap();
        assert_eq!(level.current, -23 * DB - DB / 2);
        for bad in [
            [-23.25, -60.0, 0.0, 0.5],
            [-61.0, -60.0, 0.0, 1.0],
            [-23.5, -60.0, 0.25, 0.5],
            [-23.5, -60.0, 0.0, 0.0],
            [f32::NAN, -60.0, 0.0, 0.5],
            [-23.5, f32::NEG_INFINITY, 0.0, 0.5],
            [-23.5, -60.0, 0.0, f32::INFINITY],
            [-23.5, -60.0, 0.0, 0.01],
        ] {
            assert!(Level::read(1, |_| Some(bad)).is_none());
        }
        assert!(
            Level::read(2, |i| Some(if i == 0 {
                sample
            } else {
                [-23., -60., 0., 0.5]
            }))
            .is_none()
        );
        assert!(Level::read(2, |i| (i == 0).then_some(sample)).is_none());
    }

    #[test]
    fn a_shadow_monitor_cannot_overlap_an_active_or_ambiguous_path() {
        for pid in [0x560, 0x56d, 0x59f, 0x5b6] {
            let input = [1; 32];
            let output = [2; 32];
            let r = Reading {
                arrival: Unit::new(pid, b"mock", 123),
                input,
                output,
                connectors: (1, 2),
                muted: true,
                level: Level::read(1, |_| Some([-18., -60., 0., 1.])).unwrap(),
            };
            let allowed = Some(Status::Verified(r));
            assert!(permits_local(pid, input, output, allowed));
            assert!(!permits_local(pid, output, input, allowed));
            assert!(!permits_local(0x521, input, output, allowed));
            for status in [
                Some(Status::Verified(Reading { muted: false, ..r })),
                Some(Status::Ambiguous),
                None,
            ] {
                assert!(!permits_local(pid, input, output, status));
            }
            assert!(permits_local(pid, input, output, Some(Status::Unavailable)));
        }
        assert!(permits_local(0x521, [1; 32], [2; 32], None));
    }

    #[test]
    fn monitor_commands_verify_pid_direction_and_the_original_endpoints_after_a_write() {
        use super::super::{Change, Channel, Edit, Flow, Request, outputs::key};
        for pid in [0x560, 0x56d, 0x59f, 0x5b6] {
            let mut row = Channel {
                usb: Default::default(),
                id: "exact".into(),
                label: "Input".into(),
                levels: vec![0.3],
                muted: Some(false),
            };
            let read = Reading::simulated(pid, key("exact"), key("output"), true, -39.);
            row.usb.sidetone = Some(Status::Verified(read));
            let target = read.next(Action::Enable, row.muted).unwrap();
            let request = Request {
                pid,
                flow: Flow::Capture,
                edit: Some(Edit {
                    before: row.clone(),
                    change: Change::Sidetone(target),
                }),
            };
            let never = |_: &Edit| panic!("unexpected write");
            for (pid, flow) in [
                (0x554, Flow::Capture),
                (pid, Flow::Playback),
                (pid + 1, Flow::Capture),
            ] {
                let mismatch = Request {
                    pid,
                    flow,
                    ..request.clone()
                };
                assert!(mismatch.execute(|| Ok(vec![row.clone()]), never).is_err());
            }
            assert!(
                request
                    .execute(|| Ok(vec![row.clone(), row.clone()]), never)
                    .is_err()
            );
            let next = target.project(&row).unwrap();
            for after in [
                next,
                Reading {
                    output: key("moved"),
                    ..next
                },
                Reading {
                    arrival: Unit::new(pid, b"mock", 124),
                    ..next
                },
                read,
            ] {
                let mut updated = row.clone();
                updated.usb.sidetone = Some(Status::Verified(after));
                let mut frames = [row.clone(), updated].into_iter();
                let mut writes = 0;
                let result = request.execute(
                    || Ok(vec![frames.next().unwrap()]),
                    |edit| {
                        writes += 1;
                        assert_eq!(edit.change, Change::Sidetone(target));
                        Ok(())
                    },
                );
                assert_eq!(writes, 1);
                assert_eq!(result.is_ok(), after == next);
            }
        }
    }
}
