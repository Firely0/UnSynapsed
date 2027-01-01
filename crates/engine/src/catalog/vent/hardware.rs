//! A fan authority is the mode and the requested speed, never the measured
//! RPM. Re-read after switching modes before issuing a speed command.
use super::super::fan_ports;
use super::*;

const CLASS: u8 = 13;
const CORE_FAN: u8 = 6;
// products/3907/mw/6259.1529b31132d0cecf69ed.js cycles a standalone
// pad's transaction ID through 00..1E. The 0D/10 Off report on hardware
// uses 02 (github.com/Benson5650/FanControl.RazerCoolingPadPlugin,
// Program.cs SendOff and github.com/ehog/razerpad, razerpad.c).
const PAD_TX: u8 = 2;
const LEGACY_PAD_TX: u8 = 0x1f;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Reading {
    Pad {
        software: bool,
        mode: u8,
        step: u8,
    },
    // Some firmware can report two targets. Neither is a tachometer or
    // an indication of which controller owns the fan at this instant.
    PadTargets {
        firmware: [u8; 2],
        software: [u8; 2],
    },
    // A successful 0D/90 can contain no restorable setpoint. Keep the
    // exact reply for the pre-write comparison, never as a command.
    PadUnknown([u8; 3]),
    Core {
        manual: bool,
        low: u16,
        high: u16,
        rpm: u16,
    },
    Pwm {
        port: u8,
        mode: u8,
        duty: u8,
    },
}
impl Reading {
    pub fn title(self) -> String {
        match self {
            Self::PadUnknown([owner, mode, step]) => {
                format!(
                    "Power on · fan setting unavailable (0D/90 {owner:02X} {mode:02X} {step:02X})"
                )
            }
            Self::PadTargets {
                firmware: [mode, level],
                software: [_, step],
            } => {
                let preset = Self::Pad {
                    software: false,
                    mode,
                    step: level,
                }
                .title();
                format!(
                    "Firmware setting {preset} · Software target {} RPM",
                    u16::from(step) * 50
                )
            }
            Self::Pad { mode: 6, .. } => "Off preset".into(),
            Self::Pad { mode, step, .. } => {
                let name = ["Low", "Medium", "High", "Quiet", "Balanced", "Performance"]
                    .get(usize::from(mode))
                    .copied()
                    .unwrap_or("Unknown");
                if step == 0 {
                    name.into()
                } else {
                    format!("{name} · Target {} RPM", u16::from(step) * 50)
                }
            }
            Self::Core { manual, rpm, .. } => {
                format!("{} · {rpm} RPM", if manual { "Manual" } else { "Auto" })
            }
            Self::Pwm { mode, duty, .. } => format!(
                "{} · {duty}%",
                match mode {
                    4 => "Manual",
                    5 => "Quiet",
                    6 => "Normal",
                    7 => "Performance",
                    _ => "Unknown",
                }
            ),
        }
    }
    pub fn initial(self, pid: u16) -> Program {
        let mut plan = Program::default_for(pid);
        match self {
            Self::PadTargets {
                software: [mode, step],
                ..
            } => {
                plan.fixed = mode.min(2);
                plan.levels[usize::from(plan.fixed)] = u16::from(step) * 50;
            }
            Self::Pad { mode: 6, .. } => plan.mode = Mode::Off,
            Self::Pad {
                mode: mode @ 0..=2,
                step,
                ..
            } => {
                plan.fixed = mode;
                if step >= 10 {
                    plan.levels[usize::from(mode)] = u16::from(step) * 50;
                }
            }
            Self::Pad { mode, .. } => {
                plan.mode = Mode::Auto;
                plan.index = mode.saturating_sub(3).min(2);
            }
            Self::Pwm { mode: 4, duty, .. } => {
                plan.mode = Mode::Fixed;
                plan.levels[0] = u16::from(duty.max(20));
            }
            Self::Pwm { mode, .. } => plan.index = mode.saturating_sub(5).min(2),
            Self::Core { .. } | Self::PadUnknown(_) => (),
        }
        plan
    }
    // The controller may freely change real-time speed in its own presets.
    pub fn same(self, other: Self) -> bool {
        match (self, other) {
            (
                Self::Pad {
                    mode: a @ 3..=6,
                    software: s,
                    ..
                },
                Self::Pad {
                    mode: b,
                    software: t,
                    ..
                },
            ) => a == b && s == t,
            (
                Self::Core {
                    manual: false,
                    low: a,
                    high: b,
                    ..
                },
                Self::Core {
                    manual: false,
                    low: c,
                    high: d,
                    ..
                },
            ) => a == c && b == d,
            (
                Self::Pwm {
                    mode: a @ 5..=7,
                    port: x,
                    ..
                },
                Self::Pwm {
                    mode: b, port: y, ..
                },
            ) => a == b && x == y,
            _ => self == other,
        }
    }
    // Check the destination of the command. When the two selectors
    // disagree, an unrelated change to the other target invalidates it.
    pub(in crate::catalog) fn confirms(self, target: Self, before: Self) -> bool {
        let (
            Self::PadTargets { firmware, software },
            Self::Pad {
                software: manual,
                mode,
                step,
            },
        ) = (self, target)
        else {
            return target.same(self);
        };
        let (changed, other) = if manual {
            (software, firmware)
        } else {
            (firmware, software)
        };
        changed == [mode, step]
            && match before {
                Self::PadTargets {
                    firmware: f,
                    software: s,
                } => other == if manual { f } else { s },
                // If we wrote the only target we saw, a new target on the
                // other selector is an additional, unapproved change.
                Self::Pad {
                    software: owner,
                    mode,
                    step,
                } => owner != manual && other == [mode, step],
                _ => true,
            }
    }

    pub fn allows(self, mode: Mode) -> bool {
        match self {
            Self::PadUnknown(_) | Self::PadTargets { .. } => {
                matches!(mode, Mode::Auto | Mode::Fixed | Mode::Off)
            }
            Self::Pad {
                mode: 0..=2, step, ..
            } => (10..=54).contains(&step),
            Self::Pwm { mode: 4, duty, .. } => duty >= 20,
            Self::Core {
                manual: true,
                low,
                high,
                rpm,
            } => (low..=high).contains(&rpm),
            _ => true,
        }
    }
    pub fn target(self, p: &Program, speed: Option<u16>) -> Result<Self> {
        Ok(match self {
            Self::Pad { .. } | Self::PadUnknown(_) | Self::PadTargets { .. } => match p.mode {
                Mode::Off => Self::Pad {
                    software: false,
                    mode: 6,
                    step: 0,
                },
                Mode::Auto => Self::Pad {
                    software: false,
                    mode: 3 + p.index,
                    step: 0,
                },
                Mode::Curve => Self::Pad {
                    software: true,
                    mode: p.fixed,
                    step: (speed.context("No curve target")? / 50) as u8,
                },
                Mode::Fixed => Self::Pad {
                    software: true,
                    mode: p.fixed,
                    step: (p
                        .fixed_speed()
                        .filter(|n| (500..=2700).contains(n) && n % 50 == 0)
                        .context("Missing fixed fan speed")?
                        / 50) as u8,
                },
            },
            Self::Pwm { port, duty, .. } => {
                if p.mode == Mode::Auto {
                    Self::Pwm {
                        port,
                        mode: 5 + p.index,
                        duty,
                    }
                } else {
                    Self::Pwm {
                        port,
                        mode: 4,
                        duty: speed.unwrap_or(p.levels[0]) as u8,
                    }
                }
            }
            Self::Core { low, high, rpm, .. } => Self::Core {
                manual: p.mode == Mode::Curve,
                low,
                high,
                rpm: speed.map_or(rpm, |t| t.clamp(low, high)),
            },
        })
    }
}
fn mode(l: &mut Link, tx: u8, class: u8, id: u8) -> Result<u8> {
    let m = l.request(tx, CLASS, 0x82, 4, &[class, id])?;
    ensure!(
        m.len() == 4 && m[..2] == [class, id] && m[3] == 0,
        "Fan mode selector changed or is not supported"
    );
    Ok(m[2])
}

fn active(port: u8, available: &[u8]) -> Result<u8> {
    ensure!(
        ports(PWM).contains(&port) && available.get(usize::from(port - 1)) == Some(&1),
        "No supported PWM fan on port {port}"
    );
    Ok(port + 4)
}
pub(in crate::catalog) fn pwm(l: &mut Link, port: u8, list: &[u8]) -> Result<Reading> {
    ensure!(l.pid == PWM, "Wrong fan controller");
    let id = active(port, list)?;
    let m = mode(l, port, 1, id)?;
    ensure!((4..=7).contains(&m), "Unknown fan mode");
    let level = l.request(port, CLASS, 0x8d, 3, &[1, id])?;
    ensure!(
        level.len() == 3 && level[..2] == [1, id] && level[2] <= 100,
        "Invalid fan duty cycle"
    );
    Ok(Reading::Pwm {
        port,
        mode: m,
        duty: level[2],
    })
}
pub(in crate::catalog) fn pad_power(l: &mut Link, bound: Option<u8>) -> Result<u8> {
    let mut tx = bound.unwrap_or(PAD_TX);
    for (op, message) in [
        (
            0xb7,
            "Connect the cooling pad’s external power supply and refresh.",
        ),
        (
            0xd7,
            "Turn on the cooling pad with its physical power button and refresh.",
        ),
    ] {
        // Only the first GET may select the legacy transaction. Never
        // bypass a reported Off, invalid status or later failed check.
        let reply = match l.request(tx, 0, op, 1, &[]) {
            Err(_) if bound.is_none() && op == 0xb7 => {
                tx = LEGACY_PAD_TX;
                l.request(tx, 0, op, 1, &[])?
            }
            result => result?,
        };
        match reply.as_slice() {
            [1] => (),
            [0] => bail!("{message}"),
            other => bail!("Invalid cooling pad power status (00/{op:02X} {other:02X?})"),
        }
    }
    Ok(tx)
}

fn pad_read(l: &mut Link, bound: Option<u8>) -> Result<(u8, Reading)> {
    let tx = pad_power(l, bound)?;
    // rzDevice25 getThermalFanCoolingMode writes the owner into byte 0.
    // UI fixed/curve speeds are sent to selector 1. Firmware presets and
    // Off use 0. Some revisions return one shared setting for both GETs.
    let first = pad_setting(l, tx, 0)?;
    let Reading::Pad {
        software: false, ..
    } = first
    else {
        return Ok((tx, first));
    };
    let second = match pad_setting(l, tx, 1) {
        Ok(
            software @ Reading::Pad {
                software: true,
                mode: fixed @ 0..=2,
                step: speed,
            },
        ) => {
            // A delayed shared setting now matches the software query.
            // Otherwise preserve both banks, even when the first preset
            // report still referred to the previous mode.
            let current = pad_setting(l, tx, 0)?;
            if current == software {
                return Ok((tx, current));
            }
            let Reading::Pad {
                software: false,
                mode,
                step,
            } = current
            else {
                bail!("Cooling pad speed changed outside UnSynapsed.");
            };
            ensure!(
                pad_setting(l, tx, 1)? == software
                    && (first == current || pad_setting(l, tx, 0)? == current),
                "Cooling pad speed changed outside UnSynapsed."
            );
            return Ok((
                tx,
                Reading::PadTargets {
                    firmware: [mode, step],
                    software: [fixed, speed],
                },
            ));
        }
        Ok(
            other @ Reading::Pad {
                software: false, ..
            },
        ) => other,
        // The software query is optional. A missing or unusable reply
        // cannot corroborate the first GET, so sample the primary again.
        _ => pad_setting(l, tx, 0)?,
    };
    // Two firmware replies refer to the same bank. If they disagree,
    // accept the transition only after the primary confirms it.
    ensure!(
        first == second || second == pad_setting(l, tx, 0)?,
        "Cooling pad speed changed outside UnSynapsed."
    );
    Ok((tx, second))
}

pub(super) fn pad_setting(l: &mut Link, tx: u8, owner: u8) -> Result<Reading> {
    // The default query is zero-filled, but its reply can indicate
    // either owner. A second GET specifically requests the software target.
    let args: &[u8] = if owner == 0 { &[] } else { &[1] };
    let reply = l.request(tx, CLASS, 0x90, 3, args)?;
    // The 0F43 can report just [00, 06] when switched off. Synapse's
    // setThermalFanCoolingMode sends no speed target for presets or Off.
    // A short fixed-speed reply cannot confirm or restore a requested RPM.
    let [owner, mode, step] = match *reply.as_slice() {
        [owner @ 0..=1, mode @ 3..=6] => [owner, mode, 0],
        [owner, mode, step] => [owner, mode, step],
        _ => bail!("Invalid cooling pad response (0D/90 {reply:02X?})"),
    };
    let reading = if owner > 1 || mode > 6 || (mode < 3 && !(10..=54).contains(&step)) {
        Reading::PadUnknown([owner, mode, step])
    } else {
        // Only fixed modes encode a target in units of 50 RPM.
        Reading::Pad {
            software: owner == 1,
            mode,
            step: if mode < 3 { step } else { 0 },
        }
    };
    Ok(reading)
}

pub(in crate::catalog) fn read(l: &mut Link, port: u8) -> Result<Reading> {
    ensure!(ports(l.pid).contains(&port), "Unsupported fan channel");
    match l.pid {
        PAD => pad_read(l, None).map(|(_, reading)| reading),
        CORE => {
            let info = l.request(0, CLASS, 0x83, 12, &[CORE_FAN])?;
            ensure!(
                info.len() == 12 && info[0] == CORE_FAN,
                "Unknown chassis fan"
            );
            let low = u16::from(info[6]) * 100;
            let high = u16::from(info[10]) * 100;
            ensure!(
                low > 0 && low < high && low <= 3000 && high >= 1000,
                "Invalid enclosure speed limits"
            );
            let m = mode(l, 0, 0, CORE_FAN)?;
            let b = l.request(0, CLASS, 0x81, 6, &[0, CORE_FAN])?;
            ensure!(
                m <= 1 && b.len() == 6 && b[..2] == [0, CORE_FAN],
                "Invalid chassis fan state"
            );
            let rpm = u16::from_be_bytes([b[2], b[3]]);
            ensure!(rpm <= high, "Invalid chassis speed");
            Ok(Reading::Core {
                manual: m == 1,
                low,
                high,
                rpm,
            })
        }
        PWM => {
            let list = fan_ports(l)?;
            pwm(l, port, &list)
        }
        _ => bail!("Unknown controller"),
    }
}
pub(super) fn chassis(l: &mut Link) -> Result<u16> {
    ensure!(l.pid == CORE, "Wrong enclosure");
    let data = l.request(0, CLASS, 0x85, 80, &[])?;
    ensure!(
        data.len() >= 2
            && data[0] > 0
            && usize::from(data[0]) < data.len()
            && (1..=110).contains(&data[1]),
        "Chassis temperature unavailable"
    );
    Ok(u16::from(data[1]) * 10)
}

// Keep the last confirmed result and the exact pending change separately.
// A timeout may mean a write succeeded. Never reset a channel that is now
// in somebody else's mode or has moved to a different speed.
pub(super) struct Driver {
    pub port: u8,
    pad_tx: Option<u8>,
    start: Reading,
    current: Reading,
    pending: Option<Reading>,
    changed: bool,
}
impl Driver {
    pub fn new(port: u8, start: Reading) -> Self {
        Self {
            port,
            pad_tx: None,
            start,
            current: start,
            pending: None,
            changed: false,
        }
    }
    // A key press is a single verified change, never a curve lease.
    // Keep the approved transaction even if a later read loses power.
    pub(super) fn advance(
        l: &mut Link,
        tx: u8,
        old: Reading,
        plan: Program,
        awake: &dyn Fn() -> bool,
    ) -> Result<Reading> {
        plan.validate(PAD)?;
        let target = old.target(&plan, None)?;
        let mut driver = Self::new(1, old);
        driver.pad_tx = Some(tx);
        driver.write(l, target, Some(awake))?;
        ensure!(
            target.same(driver.current),
            "Cooling pad speed changed outside UnSynapsed."
        );
        Ok(target)
    }

    fn observe(&mut self, l: &mut Link) -> Result<Reading> {
        if l.pid == PAD && self.port == 1 {
            let (tx, reading) = pad_read(l, self.pad_tx)?;
            self.pad_tx = Some(tx);
            Ok(reading)
        } else {
            read(l, self.port)
        }
    }
    pub fn check(&mut self, l: &mut Link) -> Result<()> {
        let v = self.observe(l)?;
        ensure!(
            self.current.same(v),
            "Fan {} changed outside UnSynapsed. Refresh before continuing.",
            self.port
        );
        self.current = v;
        Ok(())
    }
    // A software setting can come from just one primary GET. Repeat that
    // GET before it can authorize a different speed or end recovery.
    fn recheck_manual_pad(&self, l: &mut Link, observed: Reading) -> Result<Reading> {
        if matches!(observed, Reading::Pad { software: true, .. }) {
            let tx = self.pad_tx.context("Check the cooling pad first")?;
            pad_setting(l, tx, 0)
        } else {
            Ok(observed)
        }
    }
    pub fn apply(&mut self, l: &mut Link, p: &Program, n: Option<u16>) -> Result<Reading> {
        ensure!(self.start.allows(p.mode), "Cannot restore this fan setting");
        let target = self.start.target(p, n)?;
        self.check(l)?;
        if !self.current.same(target) {
            ensure!(
                self.recheck_manual_pad(l, self.current)? == self.current,
                "Cooling pad speed changed outside UnSynapsed."
            );
        }
        self.write(l, target, None)?;
        Ok(self.current)
    }
    // Some controllers acknowledge a command before the new setting
    // becomes visible. Retry only the read, and only for the old state.
    fn after_write(&mut self, l: &mut Link) -> Result<Reading> {
        let mut observed = self.observe(l)?;
        let delays: &[u64] = if l.pid == PAD {
            &[200, 400, 600]
        } else {
            &[200]
        };
        for &delay in delays {
            if self
                .pending
                .is_none_or(|target| observed.confirms(target, self.current))
                || !self.current.same(observed)
            {
                break;
            }
            if !crate::TEST_SUPPORT {
                std::thread::sleep(std::time::Duration::from_millis(delay));
            }
            observed = self.observe(l)?;
        }
        Ok(observed)
    }
    fn submit(
        &mut self,
        l: &mut Link,
        tx: u8,
        op: u8,
        payload: &[u8],
        target: Reading,
    ) -> Result<()> {
        // A refused SET cannot claim a matching change made elsewhere.
        // Keep ownership of any earlier confirmed mode on this channel.
        l.set_tracked(tx, (CLASS, op), payload, || {
            self.pending = Some(target);
            self.changed = !matches!(
                self.start,
                Reading::PadUnknown(_) | Reading::PadTargets { .. }
            );
        })
    }
    fn write(
        &mut self,
        l: &mut Link,
        target: Reading,
        shortcut_awake: Option<&dyn Fn() -> bool>,
    ) -> Result<()> {
        // A controller can expose the Off preset even while a software
        // target is running. Honor an explicit Off request once. Curves
        // cannot issue Off and the verification path never replays a SET.
        let explicit_off = l.pid == PAD && matches!(target, Reading::Pad { mode: 6, .. });
        if !explicit_off && self.current.same(target) {
            return Ok(());
        }
        match (self.current, target) {
            (
                Reading::Pad { .. } | Reading::PadUnknown(_) | Reading::PadTargets { .. },
                Reading::Pad {
                    software,
                    mode,
                    step,
                },
            ) if l.pid == PAD && mode <= 6 && step <= 54 => {
                ensure!(mode >= 3 || step >= 10, "Invalid cooling pad target");
                let tx = self.pad_tx.context("Check the cooling pad first")?;
                pad_power(l, Some(tx))?;
                // USB reads can span a suspend and resume with the same
                // pair attached. Recheck the shortcut without another scan.
                if let Some(awake) = shortcut_awake {
                    ensure!(
                        awake(),
                        "The cooling pad shortcut expired. Check the pad again."
                    );
                }
                let payload = [software as u8, mode, if mode < 3 { step } else { 0 }];
                if let Err(error) = self.submit(l, tx, 0x10, &payload, target) {
                    if self.changed || self.pending.is_none() {
                        // The session will read back before restoring a known setting.
                        return Err(error);
                    }
                    // An unknown original skips restoration. Observe the
                    // bound pad here without replaying the command.
                    let status = match self.after_write(l) {
                        Ok(observed) => format!("The pad now reports {}.", observed.title()),
                        Err(read) => format!("Could not read the current setting ({read:#})."),
                    };
                    return Err(error.context(format!(
                        "Cooling pad command unacknowledged. {status} The previous setting is unknown and cannot be restored."
                    )));
                }
            }
            (
                Reading::Core {
                    manual: was,
                    low,
                    high,
                    rpm: previous_rpm,
                },
                Reading::Core {
                    manual,
                    low: a,
                    high: b,
                    rpm,
                },
            ) if l.pid == CORE && low == a && high == b => {
                ensure!(
                    !manual || (low..=high).contains(&rpm),
                    "Chassis speed is outside the reported range"
                );
                if manual != was {
                    // A lost reply here cannot mean we already sent the speed.
                    let mode = Reading::Core {
                        manual,
                        low,
                        high,
                        rpm: previous_rpm,
                    };
                    self.submit(l, 0, 2, &[0, CORE_FAN, u8::from(manual), 0, 0, 0], mode)?;
                    let v = self.after_write(l)?;
                    ensure!(
                        matches!(
                            v,
                            Reading::Core { manual: m, low: x, high: y, .. }
                                if m == manual && x == low && y == high
                        ),
                        "The enclosure did not confirm fan control"
                    );
                    self.current = v;
                    self.pending = None;
                }
                if manual && !self.current.same(target) {
                    let [hi, lo] = rpm.to_be_bytes();
                    self.submit(l, 0, 1, &[0, CORE_FAN, hi, lo, 0, 0], target)?;
                }
            }
            (
                Reading::Pwm {
                    port: k,
                    mode: was,
                    duty: previous_duty,
                },
                Reading::Pwm { port, mode, duty },
            ) if l.pid == PWM && port == self.port && k == port => {
                let id = port + 4;
                ensure!(
                    (4..=7).contains(&mode) && (mode != 4 || (20..=100).contains(&duty)),
                    "Invalid fan target"
                );
                if mode != was {
                    let pending = Reading::Pwm {
                        port,
                        mode,
                        duty: previous_duty,
                    };
                    self.submit(l, port, 2, &[1, id, mode, 0], pending)?;
                    // Allow the mode transition to settle before requesting
                    // a manual duty cycle on this port.
                    if !crate::TEST_SUPPORT {
                        std::thread::sleep(std::time::Duration::from_millis(200));
                    }
                    let v = self.after_write(l)?;
                    ensure!(
                        matches!(v, Reading::Pwm { mode: m, .. } if m == mode),
                        "The controller did not confirm mode on fan {port}"
                    );
                    self.current = v;
                    self.pending = None;
                }
                if mode == 4 && !self.current.same(target) {
                    self.submit(l, port, 13, &[1, id, duty], target)?;
                }
            }
            _ => bail!("Fan connection changed"),
        }
        let observed = self.after_write(l)?;
        ensure!(
            observed.confirms(target, self.current),
            "Fan {} did not confirm {}. Device reported {}.",
            self.port,
            target.title(),
            observed.title()
        );
        self.current = observed;
        self.pending = None;
        Ok(())
    }
    pub fn restore(&mut self, l: &mut Link) -> Result<()> {
        if !self.changed {
            return Ok(());
        }
        // A timed-out SET can still commit after the first GET. Wait for
        // the pending transition just as we do for an acknowledged write.
        let mut observed = self.after_write(l)?;
        if self.start.same(observed) {
            observed = self.recheck_manual_pad(l, observed)?;
        }
        if !self.start.same(observed) {
            ensure!(
                self.current.same(observed)
                    || self
                        .pending
                        .is_some_and(|pending| observed.confirms(pending, self.current)),
                "Fan {} changed externally. Check its current mode.",
                self.port
            );
            self.current = observed;
            if l.pid == PAD {
                // One stale manual report can match a pending command even
                // after the user has selected another setting on the pad.
                self.check(l)?;
            }
            self.write(l, self.start, None)?;
        }
        self.changed = false;
        Ok(())
    }
}
