//! Direct Chroma LED devices. The 03/01 color latch is separate from
//! the on/off switch, effect and level. Only borrow an already lit,
//! static LED whose entire live state can be read. Never select a
//! device mode, write storage 1, set brightness or start an effect.
use super::{Link, Unit, device_lighting_allowed, require_device_management, same_arrival};
use crate::{
    catalog::units,
    chroma::{Frame, Kind},
    pairing::radio,
};
use anyhow::{Context, Result, ensure};
use std::time::{Duration, Instant};

const CHANGED: &str = "Lighting connection changed";
const DIFFERENT: &str = "Lighting changed since the last read";
const TX: u8 = 0x1f;

// These are the specific custom-matrix branches with a volatile RGB
// transfer in OpenRGB. In particular, the wireless 003F is not 003E.
// https://github.com/CalcProgrammer1/OpenRGB/blob/master/Controllers/RazerController/RazerController/RazerController.cpp
fn leds(pid: u16) -> &'static [u8] {
    match pid {
        0x0043 => &[1, 4], // wheel, logo
        0x003e => &[1, 5], // wheel, number pad
        0x0208 => &[5],    // keypad backlight only
        _ => &[],
    }
}

pub fn candidate(pid: u16) -> bool {
    !leds(pid).is_empty()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ready(Unit);

impl Ready {
    pub fn unit(self) -> Unit {
        self.0
    }

    #[cfg(feature = "test-support")]
    pub fn simulated(unit: Unit) -> Self {
        assert!(candidate(unit.pid) && !unit.bluetooth);
        Self(unit)
    }
}

/// The game service checks this once per attached unit, before it
/// advertises the legacy model. Opening the player repeats the check.
pub fn probe(pid: u16, routes: &radio::Routes) -> Result<Ready> {
    ensure!(candidate(pid) && !routes.contains_key(&pid), CHANGED);
    require_device_management(pid)?;
    let unit = units::selected().context(CHANGED)?;
    check_unit(unit, pid)?;
    Playback::open(&mut radio::controls(pid, routes)?)?;
    Ok(Ready(unit))
}

fn check_unit(unit: Unit, pid: u16) -> Result<()> {
    require_device_management(pid)?;
    ensure!(
        unit.pid == pid
            && !unit.bluetooth
            && same_arrival(pid, Some(unit))
            && device_lighting_allowed(unit),
        CHANGED
    );
    Ok(())
}

fn check(unit: Unit, link: &Link) -> Result<()> {
    check_unit(unit, link.pid)?;
    ensure!(link.io.paired_receiver().is_none(), CHANGED);
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Color {
    rgb: [u8; 3],
    level: u8,
}

// Standard GET formats from OpenRazer's razerchromacommon.c. Require
// the live selector AND zone on every reply, even on one-zone devices.
fn read(unit: Unit, link: &mut Link, zone: u8) -> Result<Color> {
    let mut get = |op, len| {
        check(unit, link)?;
        link.request(TX, 3, op, len, &[0, zone])
    };
    ensure!(
        get(0x80, 3)? == [0, zone, 1] && get(0x82, 3)? == [0, zone, 0],
        DIFFERENT
    );
    let level = get(0x83, 3)?;
    ensure!(
        level.len() == 3 && level[..2] == [0, zone] && level[2] > 0,
        DIFFERENT
    );
    let color = get(0x81, 5)?;
    ensure!(color.len() == 5 && color[..2] == [0, zone], DIFFERENT);
    check(unit, link)?;
    Ok(Color {
        rgb: [color[2], color[3], color[4]],
        level: level[2],
    })
}

struct Led {
    zone: u8,
    saved: Color,
    current: Color,
}

impl Led {
    fn set(&mut self, unit: Unit, link: &mut Link, rgb: [u8; 3]) -> Result<()> {
        ensure!(read(unit, link, self.zone)? == self.current, DIFFERENT);
        if self.current.rgb == rgb {
            return Ok(());
        }
        // Keep the attempted color for conditional recovery. Some devices
        // accept a transfer but lose the acknowledgement.
        check(unit, link)?;
        link.set_tracked(TX, (3, 1), &[0, self.zone, rgb[0], rgb[1], rgb[2]], || {
            self.current.rgb = rgb;
        })?;
        ensure!(read(unit, link, self.zone)? == self.current, DIFFERENT);
        Ok(())
    }
}

pub(super) struct Playback {
    unit: Unit,
    zones: Vec<Led>,
    last: Option<Instant>,
}

impl Playback {
    pub(super) fn open(link: &mut Link) -> Result<Self> {
        let unit = units::selected().context(CHANGED)?;
        let addresses = leds(link.pid);
        ensure!(!addresses.is_empty(), CHANGED);
        let mut zones = Vec::with_capacity(addresses.len());
        for &zone in addresses {
            let saved = read(unit, link, zone)?;
            ensure!(saved.rgb != [0; 3], "All lighting zones are off");
            zones.push(Led {
                zone,
                saved,
                current: saved,
            });
        }
        for led in &zones {
            ensure!(read(unit, link, led.zone)? == led.saved, DIFFERENT);
        }
        Ok(Self {
            unit,
            zones,
            last: None,
        })
    }

    pub(super) fn show(&mut self, link: &mut Link, frame: &Frame, now: Instant) -> Result<()> {
        check(self.unit, link)?;
        let kind = if self.unit.pid == 0x0208 {
            Kind::Keypad
        } else {
            Kind::Mouse
        };
        ensure!(frame.kind == kind, CHANGED);
        let elapsed = self.last.map(|t| now.saturating_duration_since(t));
        if elapsed.is_some_and(|d| d < Duration::from_millis(250)) {
            return Ok(());
        }
        let count = self.zones.len();
        for (index, led) in self.zones.iter_mut().enumerate() {
            let rgb = frame.zone(led.zone, index, count);
            if rgb != led.current.rgb || elapsed.is_none_or(|d| d >= Duration::from_secs(1)) {
                led.set(self.unit, link, rgb)?;
            }
        }
        self.last = Some(Instant::now().max(now));
        Ok(())
    }

    pub(super) fn stop(mut self, link: &mut Link) -> Result<()> {
        let mut result = Ok(());
        for led in &mut self.zones {
            if led.current != led.saved
                && let Err(e) = led.set(self.unit, link, led.saved.rgb)
            {
                // An external edit to one LED must neither be overwritten
                // nor prevent recovery of a second LED we still own.
                result = Err(e);
            }
        }
        result
    }
}
