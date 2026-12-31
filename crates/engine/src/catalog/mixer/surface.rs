//! USB mixer control surface. Input report 9 is the initial snapshot.
//! Interrupt report 5 carries changes. No feature writes, mic switching,
//! preamp changes, or 48 V requests are issued by this reader.
use super::PID;
use crate::catalog::units::{self, Scope, Unit};
use anyhow::{Context, Result, ensure};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    thread,
};

const INTERFACE: i32 = 6;
const INITIAL: u8 = 9;
const CHANGE: u8 = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Snapshot {
    pub down: u8,
    pub muted: u8,
    pub faders: [u8; 4],
    pub phantom: bool,
    pub mic_jack: bool,
    pub line_in: bool,
}
impl Snapshot {
    pub const MIC: u8 = 32;
    pub const HOLD: u8 = 64;
    pub const BLEEP: u8 = 128;
    fn parse(packet: &[u8], id: u8) -> Result<Self> {
        ensure!(
            packet.len() >= 8 && packet[0] == id,
            "Unexpected mixer status report"
        );
        let faders = [packet[3], packet[4], packet[5], packet[6]];
        ensure!(
            faders.iter().all(|v| *v <= 100),
            "Unexpected fader position"
        );
        Ok(Self {
            down: packet[1],
            muted: packet[2],
            faders,
            phantom: packet[7] & 1 != 0,
            mic_jack: packet[7] & 2 != 0,
            line_in: packet[7] & 8 != 0,
        })
    }
}

type Update = Result<Snapshot, String>;
pub struct Reader {
    rx: Receiver<Update>,
    stop: Arc<AtomicBool>,
}
impl Reader {
    #[cfg(feature = "test-support")]
    pub fn simulated() -> (Self, mpsc::Sender<Update>) {
        let (tx, rx) = mpsc::channel();
        (
            Self {
                rx,
                stop: Default::default(),
            },
            tx,
        )
    }

    pub fn start(unit: Unit) -> Result<Self> {
        Self::open(unit, true)
    }
    /// One GET_INPUT_REPORT. Stop before subscribing to any faders or
    /// buttons. Only the live surface can forward later changes.
    pub fn status(unit: Unit) -> Result<Self> {
        Self::open(unit, false)
    }
    fn open(unit: Unit, monitor: bool) -> Result<Self> {
        ensure!(
            !crate::TEST_SUPPORT
                && !unit.bluetooth
                && unit.pid == PID
                && units::accepts(PID, || Some(unit)),
            "Select the connected Audio Mixer."
        );
        let (tx, rx) = mpsc::sync_channel(256);
        let stop = Arc::new(AtomicBool::new(false));
        let canceled = stop.clone();
        thread::Builder::new()
            .name("audio-mixer-faders".into())
            .spawn(move || {
                Scope::Device(unit).run(|| {
                    if canceled.load(Ordering::Acquire) {
                        return;
                    }
                    if let Err(e) = listen(&canceled, |s| tx.try_send(Ok(s)).is_ok() && monitor) {
                        let _ = tx.try_send(Err(format!("{e:#}")));
                    }
                })
            })?;
        Ok(Self { rx, stop })
    }
    pub fn next(&self) -> Result<Option<Snapshot>> {
        match self.rx.try_recv() {
            Ok(Ok(s)) => Ok(Some(s)),
            Ok(Err(e)) => anyhow::bail!(e),
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) => anyhow::bail!("Mixer control reader stopped."),
        }
    }
}
impl Drop for Reader {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

fn listen(stop: &AtomicBool, mut send: impl FnMut(Snapshot) -> bool) -> Result<()> {
    #[cfg(target_os = "macos")]
    let device = crate::mac::Interrupt::open(PID, INTERFACE)?;
    #[cfg(not(target_os = "macos"))]
    let device = super::super::audio::open_usb(PID, INTERFACE)?;
    let mut initial = [0; 16];
    initial[0] = INITIAL;
    #[cfg(target_os = "macos")]
    let n = device.mixer_status(&mut initial)?;
    #[cfg(not(target_os = "macos"))]
    let n = device
        .get_input_report(&mut initial)
        .context("Cannot read mixer status")?;
    let mut last = Snapshot::parse(&initial[..n], INITIAL)?;
    if !send(last) {
        return Ok(());
    }
    let mut data = [0; 65];
    while !stop.load(Ordering::Acquire) {
        let n = device
            .read_timeout(&mut data, 40)
            .context("Cannot read mixer events")?;
        if n == 0 || data[0] != CHANGE {
            continue;
        }
        let next = Snapshot::parse(&data[..n], CHANGE)?;
        if next != last && !send(next) {
            break;
        }
        last = next;
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mixer_power_is_independent_of_jack_mute_and_levels() {
        let packet = [9, 0, 0, 100, 100, 100, 100, 0];
        let base = Snapshot::parse(&packet, INITIAL).unwrap();
        for flags in 0..=255 {
            let mut report = packet;
            report[7] = flags;
            assert_eq!(
                Snapshot::parse(&report, INITIAL).unwrap(),
                Snapshot {
                    phantom: flags & 1 != 0,
                    mic_jack: flags & 2 != 0,
                    line_in: flags & 8 != 0,
                    ..base
                }
            );
        }
        let unit = Unit::new(PID, b"mixer", 1);
        assert!(Reader::start(unit).is_err());
        assert!(Reader::status(unit).is_err());
    }
    #[test]
    fn mixer_snapshot_separates_presses_mute_lights_and_jack_flags() {
        let mut report = [9, 0x61, 0x8c, 0, 100, 33, 11, 9];
        let s = Snapshot::parse(&report, INITIAL).unwrap();
        assert_eq!(s.faders, [0, 100, 33, 11]);
        assert_eq!(s.down, Snapshot::MIC | Snapshot::HOLD | 1);
        assert!(s.phantom && !s.mic_jack && s.line_in);
        assert_eq!(s.muted, 0x8c);
        assert!(Snapshot::parse(&report, CHANGE).is_err());
        report[0] = 5;
        assert_eq!(Snapshot::parse(&report, CHANGE).unwrap(), s);
        assert!(Snapshot::parse(&report[..7], CHANGE).is_err());
        report[4] = 101;
        assert!(Snapshot::parse(&report, CHANGE).is_err());
    }
}
