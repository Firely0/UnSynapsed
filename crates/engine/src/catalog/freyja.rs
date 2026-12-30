//! USB seat haptics. Synapse products 3909 and 3949 (module 69427)
//! and 3942 (chunks 2812/1133) share region IDs. Soma has its own
//! 51-byte previews. A preview ends by itself and never changes gain.
use super::{Link, PRODUCTS, Value, accessory, levels::surround::spectrum::Meter};
mod games;
mod impact;
mod ownership;
#[cfg(test)]
mod seat;
use anyhow::{Result, ensure};
pub use impact::ImpactTarget;
use ownership::{Owner, Purpose};
use std::{
    sync::{Arc, Weak},
    time::{Duration, Instant},
};

pub const PID: u16 = 0x0f45;
pub const IMPACT_ENABLED: &str = "Impact pulses enabled.";
const SOMA: u16 = 0x0f6d;
const PRO: u16 = 0x0f66;
pub fn supported(pid: u16) -> bool {
    matches!(pid, PID | SOMA | PRO)
}
pub(crate) fn transaction(pid: u16) -> Result<u8> {
    ensure!(supported(pid), "Unsupported seat haptics connection");
    Ok(if pid == PRO { 31 } else { 0 })
}
const SAMPLE: Duration = Duration::from_millis(40);
const GAP: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Zone {
    UpperBack,
    LowerBack,
    LeftLeg,
    RightLeg,
}
impl Zone {
    pub const ALL: [Self; 4] = [
        Self::UpperBack,
        Self::LowerBack,
        Self::LeftLeg,
        Self::RightLeg,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Self::UpperBack => "Upper back",
            Self::LowerBack => "Lower back",
            Self::LeftLeg => "Left leg",
            Self::RightLeg => "Right leg",
        }
    }
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::UpperBack => "Upper back intensity",
            Self::LowerBack => "Lower back intensity",
            Self::LeftLeg => "Left leg intensity",
            Self::RightLeg => "Right leg intensity",
        }
    }
    pub fn region_id(self) -> u16 {
        match self {
            Self::UpperBack => 340,
            Self::LowerBack => 325,
            Self::LeftLeg => 226,
            Self::RightLeg => 126,
        }
    }
    // A region uses perception volume, not the global gain command.
    // Require the complete selector and echoed region before allowing edits.
    pub(super) fn read(self, link: &mut Link) -> Result<u8> {
        let [hi, lo] = self.region_id().to_be_bytes();
        let data = link.request(transaction(link.pid)?, 22, 0x89, 3, &[0, hi, lo])?;
        ensure!(
            data.len() == 5 && data[..4] == [0, hi, lo, 0] && data[4] <= 100,
            "Unexpected haptic region or intensity"
        );
        Ok(data[4])
    }
    pub(super) fn write(self, link: &mut Link, pct: u8) -> Result<()> {
        ensure!(pct <= 100, "Invalid region intensity");
        let [hi, lo] = self.region_id().to_be_bytes();
        link.request(transaction(link.pid)?, 22, 9, 5, &[0, hi, lo, 0, pct])?;
        Ok(())
    }

    // The four Synapse preview frames share a zero tail.
    // Keep them fixed. In particular, these are not raw PCM samples.
    pub fn frame(self, pid: u16) -> Result<[u8; 51]> {
        ensure!(supported(pid), "Unknown haptic preview");
        let mut frame = [0; 51];
        frame[..24].copy_from_slice(match (pid == PID, self) {
            (true, Self::UpperBack) => &[
                1, 61, 255, 255, 255, 207, 255, 255, 254, 64, 0, 0, 2, 0, 0, 0, 16, 0, 0, 0, 128,
                0, 0, 0,
            ],
            (true, Self::LowerBack) => &[
                1, 61, 0, 0, 0, 8, 0, 0, 0, 127, 255, 255, 243, 255, 255, 255, 144, 0, 0, 0, 128,
                0, 0, 0,
            ],
            (true, Self::LeftLeg) => &[
                1, 61, 0, 0, 0, 8, 0, 0, 0, 64, 0, 0, 2, 0, 0, 0, 16, 0, 0, 0, 255, 255, 255, 28,
            ],
            (true, Self::RightLeg) => &[
                1, 61, 0, 0, 0, 8, 0, 0, 0, 64, 0, 0, 2, 0, 0, 0, 31, 255, 255, 252, 128, 0, 0, 0,
            ],
            (false, Self::UpperBack) => &[
                1, 251, 252, 151, 228, 143, 228, 191, 36, 64, 0, 0, 2, 0, 0, 0, 16, 0, 0, 0, 128,
                0, 0, 0,
            ],
            (false, Self::LowerBack) => &[
                1, 251, 0, 0, 0, 8, 0, 0, 0, 127, 37, 249, 35, 249, 47, 201, 16, 0, 0, 0, 128, 0,
                0, 0,
            ],
            (false, Self::LeftLeg) => &[
                1, 251, 0, 0, 0, 8, 0, 0, 0, 64, 0, 0, 2, 0, 0, 0, 16, 0, 0, 0, 254, 75, 242, 64,
            ],
            (false, Self::RightLeg) => &[
                1, 251, 0, 0, 0, 8, 0, 0, 0, 64, 0, 0, 2, 0, 0, 0, 31, 201, 126, 72, 128, 0, 0, 0,
            ],
        });
        Ok(frame)
    }
}

// The numbered Soma Pro interface also carries audio and RGB commands.
// Accept only the exact haptic requests this module generates.
pub(super) fn chair_report(p: &[u8; 90]) -> bool {
    match p[5..8] {
        [3, 22, 0x89] | [5, 22, 9] => {
            p[8] == 0
                && Zone::ALL
                    .iter()
                    .any(|z| p[9..11] == z.region_id().to_be_bytes())
                && p[11] == 0
                && p[12] <= if p[7] == 9 { 100 } else { 0 }
                && p[13..88].iter().all(|&v| v == 0)
        }
        [51, 22, 14] => {
            Zone::ALL
                .iter()
                .any(|z| z.frame(PRO).is_ok_and(|f| p[8..59] == f))
                && p[59..88].iter().all(|&v| v == 0)
        }
        _ => false,
    }
}

// The UI owns the sole permit. Stop, tray hide and shutdown revoke both
// pending requests and an active monitor even if the job queue is busy.
#[derive(Default)]
pub struct Playback {
    permit: Option<Arc<()>>,
    test: Option<Instant>,
    owner: Weak<Owner>,
}
pub struct Request {
    pub pid: u16,
    owner: Arc<Owner>,
    action: Action,
    created: Instant,
}
enum Action {
    Preview(Zone),
    Audio,
    Game(crate::chroma::haptics::Connection),
    Impact(ImpactTarget, crate::meter::ImpactSource),
}

impl Request {
    pub fn matches_seat(&self, unit: super::units::Unit) -> bool {
        supported(self.pid)
            && self.pid == unit.pid
            && !unit.bluetooth
            && unit != unit.persistent()
            && match &self.action {
                Action::Preview(_) | Action::Audio => true,
                Action::Game(connection) => connection.unit == unit,
                Action::Impact(target, _) => target.unit == unit,
            }
    }
}
impl Playback {
    pub fn request(&mut self, pid: u16, zone: Option<Zone>) -> Result<Request> {
        match zone {
            Some(z) => self.authorize(pid, Purpose::Preview, |_| Ok(Action::Preview(z))),
            None => self.authorize(pid, Purpose::Audio, |_| Ok(Action::Audio)),
        }
    }
    pub fn ready(&self) -> bool {
        self.test.is_none_or(|t| t.elapsed() >= GAP)
    }
    pub fn stop(&mut self) {
        self.permit = None;
    }
}

// Trigger on low-frequency attacks, not on every loud sample. The meter
// returns relative dB levels over a 60 dB range. Decay the peak by 3 dB
// per tick so sustained audio and a stalled monitor cannot retrigger.
#[derive(Default)]
struct Beats {
    peak: u8,
    next: usize,
}
impl Beats {
    fn sample(&mut self, low: u8, ready: bool) -> Option<Zone> {
        let attack = low >= 30 && low >= self.peak.saturating_add(8);
        self.peak = low.max(self.peak.saturating_sub(3));
        if !ready || !attack {
            return None;
        }
        let zone = Zone::ALL[self.next];
        self.next = (self.next + 1) % Zone::ALL.len();
        Some(zone)
    }
}

struct Monitor {
    owner: Arc<Owner>,
    unit: super::units::Unit,
    source: Meter,
    link: Link,
    beats: Beats,
    next: Instant,
}
#[derive(Default)]
pub struct Player {
    monitor: Option<Monitor>,
    last: Option<Instant>,
    game: Option<games::Game>,
    impact: Option<impact::Impact>,
    recent: std::collections::VecDeque<Instant>,
}

fn enabled(link: &mut Link) -> Result<()> {
    ensure!(supported(link.pid), "USB seat haptics required");
    ensure!(
        matches!(accessory::read(link)?, Value::Haptics { enabled: true, .. }),
        "Haptic intensity is off. Enable it on the device first."
    );
    Ok(())
}

fn pulse(
    link: &mut Link,
    zone: Zone,
    permit: &Weak<()>,
    last: &mut Option<Instant>,
) -> Result<bool> {
    ensure!(
        last.is_none_or(|t| t.elapsed() >= GAP),
        "Wait a moment before testing again."
    );
    enabled(link)?;
    let muted = zone.read(link)? == 0;
    ensure!(permit.strong_count() != 0, "Haptic request cancelled.");
    // A muted beat still uses the cooldown. Never retry it in another zone.
    *last = Some(Instant::now());
    if muted {
        return Ok(false);
    }
    link.freyja_pulse(zone)?;
    Ok(true)
}

impl Player {
    pub fn start(&mut self, request: Request) -> Result<&'static str> {
        // A stale queued start must never replace a later active owner.
        ensure!(
            request.owner.valid() && request.created.elapsed() < Duration::from_secs(2),
            "Haptic request expired."
        );
        ensure!(supported(request.pid), "USB seat haptics required");
        let selected = super::units::selected();
        ensure!(
            match selected {
                Some(unit) => request.matches_seat(unit),
                None => matches!(request.action, Action::Game(_) | Action::Impact(..)),
            },
            "Haptic device disconnected."
        );
        ensure!(
            self.game.as_ref().is_none_or(|g| !g.owner.valid())
                && self.monitor.as_ref().is_none_or(|m| !m.owner.valid())
                && self.impact.as_ref().is_none_or(|m| !m.owner.valid()),
            ownership::BUSY
        );
        self.monitor = None;
        self.game = None;
        self.impact = None;
        let owner = request.owner;
        match request.action {
            Action::Game(connection) => {
                ensure!(
                    connection.unit.pid == request.pid,
                    "Haptic device disconnected."
                );
                self.game = Some(games::Game::new(connection, owner)?);
                return Ok("Game haptics enabled.");
            }
            Action::Impact(target, source) => {
                ensure!(
                    target.unit.pid == request.pid,
                    "Haptic device disconnected."
                );
                self.impact = Some(impact::Impact::start(target, source, owner)?);
                return Ok(IMPACT_ENABLED);
            }
            Action::Preview(zone) => {
                let mut link = PRODUCTS[&request.pid].open_controls()?;
                ensure!(
                    pulse(&mut link, zone, &owner.permit, &mut self.last)?,
                    "Raise this region’s intensity to test it."
                );
                return Ok("Sent one haptic test pulse.");
            }
            Action::Audio => {}
        }
        let unit = selected.ok_or_else(|| anyhow::anyhow!("Haptic device disconnected."))?;
        let mut link = PRODUCTS[&request.pid].open_controls()?;
        enabled(&mut link)?;
        ensure!(owner.valid(), "Haptic request cancelled.");
        self.monitor = Some(Monitor {
            owner,
            unit,
            source: Meter::start()?,
            link,
            beats: Beats::default(),
            next: Instant::now() + SAMPLE,
        });
        Ok("Started monitoring the default audio output.")
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.monitor
            .as_ref()
            .map(|m| m.next)
            .or_else(|| self.game.as_ref().map(|m| m.next))
            .or_else(|| self.impact.as_ref().map(|m| m.next))
    }
    pub fn tick(
        &mut self,
        usb: &[u16],
        arrivals: &std::collections::BTreeMap<u16, super::units::Unit>,
        pairing: bool,
    ) -> Result<()> {
        if self.game.is_some() {
            return self.tick_game(usb, arrivals, pairing);
        }
        if self.impact.is_some() {
            return self.tick_impact(usb, arrivals, pairing);
        }
        // Only put the session back if the route and meter stay valid.
        let Some(mut monitor) = self.monitor.take() else {
            return Ok(());
        };
        if !monitor.owner.valid() {
            return Ok(());
        }
        ensure!(!pairing, "Receiver pairing started.");
        ensure!(
            usb.iter().filter(|&&pid| pid == monitor.link.pid).count() == 1
                && arrivals.get(&monitor.link.pid) == Some(&monitor.unit)
                && super::units::accepts(monitor.link.pid, || Some(monitor.unit)),
            "Haptic device disconnected."
        );
        let now = Instant::now();
        if now >= monitor.next {
            monitor.next = now + SAMPLE;
            if let Some(levels) = monitor.source.levels()?
                && let Some(zone) = monitor.beats.sample(
                    levels.bars(60)[0],
                    self.last.is_none_or(|t| t.elapsed() >= GAP),
                )
            {
                pulse(
                    &mut monitor.link,
                    zone,
                    &monitor.owner.permit,
                    &mut self.last,
                )?;
            }
        }
        self.monitor = Some(monitor);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::link::Transport;
    use std::{cell::RefCell, rc::Rc};

    #[derive(Default)]
    struct Receiver {
        gain: u8,
        regional: u8,
        waiting: Option<[u8; 90]>,
        frames: Rc<RefCell<Vec<[u8; 90]>>>,
    }
    impl Transport for Receiver {
        fn send(&mut self, packet: &[u8; 90]) -> Result<()> {
            assert!(self.waiting.is_none());
            match packet[7] {
                0x88 => {
                    assert_eq!(&packet[5..11], &[3, 22, 136, 0, 0, 0]);
                    self.waiting = Some(*packet);
                }
                0x89 => {
                    assert!(chair_report(packet));
                    self.waiting = Some(*packet);
                }
                0x0e => self.frames.borrow_mut().push(*packet),
                _ => panic!("Unexpected control write"),
            }
            Ok(())
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            let mut response = self.waiting.take().expect("Stream frames have no reply");
            response[0] = 2;
            response[5] = 5;
            response[12] = if response[7] == 0x88 {
                self.gain
            } else {
                self.regional
            };
            response[88] = response[2..88].iter().fold(0, |crc, byte| crc ^ byte);
            Ok(response)
        }
    }
    #[test]
    fn fixed_reports_are_single_shot_and_never_change_gain() -> Result<()> {
        let receiver = Receiver {
            gain: 67,
            regional: 100,
            ..Default::default()
        };
        let frames = receiver.frames.clone();
        let mut link = Link {
            pid: PID,
            io: Box::new(receiver),
        };
        let mut ui = Playback::default();
        for zone in Zone::ALL {
            let request = ui.request(PID, Some(zone))?;
            let mut last = None;
            pulse(&mut link, zone, &request.owner.permit, &mut last)?;
            assert!(pulse(&mut link, zone, &request.owner.permit, &mut last).is_err());
        }
        let reports = frames.borrow();
        assert_eq!(reports.len(), 4);
        for (p, checksum) in reports.iter().zip([0x0b, 0x7c, 0xae, 0x3e]) {
            assert_eq!(&p[..10], &[0, 0, 0, 0, 0, 51, 22, 14, 1, 61]);
            assert!(p[32..88].iter().all(|&b| b == 0));
            assert_eq!(&p[88..], &[checksum, 0]);
        }
        Ok(())
    }
    #[test]
    fn muted_region_skips_the_beat_without_bypassing_the_cooldown() -> Result<()> {
        let receiver = Receiver {
            gain: 67,
            regional: 0,
            ..Default::default()
        };
        let frames = receiver.frames.clone();
        let mut link = Link {
            pid: PID,
            io: Box::new(receiver),
        };
        let mut ui = Playback::default();
        let request = ui.request(PID, None)?;
        let mut last = None;
        assert!(!pulse(
            &mut link,
            Zone::LeftLeg,
            &request.owner.permit,
            &mut last
        )?);
        assert!(last.is_some());
        assert!(frames.borrow().is_empty());
        Ok(())
    }
    #[test]
    fn soma_previews_use_separate_transports_and_fixed_model_frames() -> Result<()> {
        for (pid, tx) in [(SOMA, 0), (PRO, 31)] {
            let receiver = Receiver::default();
            let frames = receiver.frames.clone();
            let mut link = Link {
                pid,
                io: Box::new(receiver),
            };
            for zone in Zone::ALL {
                link.freyja_pulse(zone)?;
            }
            let reports = frames.borrow();
            assert_eq!(reports.len(), 4);
            for (p, checksum) in reports.iter().zip([0x7c, 0xd6, 0x8c, 0xfb]) {
                assert_eq!(&p[..10], &[0, tx, 0, 0, 0, 51, 22, 14, 1, 251]);
                assert!(chair_report(p));
                assert_eq!(&p[88..], &[checksum, 0]);
            }
        }
        assert!(Zone::LeftLeg.frame(0xf6e).is_err());
        Ok(())
    }
    #[test]
    fn off_unknown_bluetooth_and_cancelled_requests_cannot_pulse() {
        let mut ui = Playback::default();
        let request = ui.request(PID, None).unwrap();
        assert!(ui.active());
        for (pid, gain) in [(PID, 0), (PID, 5), (0x0f46, 100), (PID, 100)] {
            if pid == PID && gain == 100 {
                ui.stop();
                assert!(!ui.active());
            }
            let receiver = Receiver {
                gain,
                ..Default::default()
            };
            let frames = receiver.frames.clone();
            let mut link = Link {
                pid,
                io: Box::new(receiver),
            };
            assert!(pulse(&mut link, Zone::LowerBack, &request.owner.permit, &mut None).is_err());
            assert!(frames.borrow().is_empty());
        }
    }
    #[test]
    fn only_new_bass_hits_rotate_zones_and_no_hits_queue_during_cooldown() {
        let mut beats = Beats::default();
        assert_eq!(beats.sample(0, true), None);
        assert_eq!(beats.sample(18, true), None);
        for expected in Zone::ALL {
            assert_eq!(beats.sample(40, true), Some(expected));
            assert_eq!(beats.sample(60, false), None);
            for _ in 0..25 {
                assert_eq!(beats.sample(60, true), None);
            }
            for _ in 0..17 {
                assert_eq!(beats.sample(0, true), None);
            }
        }
    }
}
