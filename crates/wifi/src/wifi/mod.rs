//! Opt-in, link-local lighting. The saved list contains identities and optional private names.
//! No scan or reconnect on startup, no service running between operations.
use crate::catalog::room_lights;
use anyhow::{Context, Result, ensure};
use protocol::Session;
use serde::{Deserialize, Serialize};
use std::net::{Ipv4Addr, TcpStream};
use zeroize::Zeroizing;
mod device;
mod effects;
pub mod hue;
mod inventory;
mod key_light;
mod network;
mod network_name;
mod protocol;
pub mod room;
pub mod scenes;
pub mod strip;
#[cfg(test)]
mod tests;

pub use inventory::{Lights, load, save, save_after};
#[cfg(test)]
use inventory::{load_at, save_at};
pub use key_light::{KEY_LIGHT, KeyAccess, KeyChange, KeyPlan, KeyResults, KeyReview, MAX_LINKED};
pub use network_name::{NETWORK_NAME_HINT, valid_network_name};
pub use unsynapsed_engine::chroma::GameLink;

pub struct Candidate {
    pub ip: Ipv4Addr,
    pub pid: Option<u16>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Light {
    pub ip: Ipv4Addr,
    pub pid: u16,
    mac: [u8; 6],
}

impl Light {
    fn valid(self) -> bool {
        room_lights::supported(self.pid) && self.mac != [0; 6] && self.mac != [255; 6]
    }
    fn saved(self) -> bool {
        self.valid() && (self.ip.is_private() || self.ip.is_link_local())
    }
    pub fn name(self) -> &'static str {
        crate::catalog::PRODUCTS[&self.pid].name
    }
    pub fn key(self) -> String {
        format!(
            "{:04x}-{:012x}",
            self.pid,
            self.mac
                .iter()
                .fold(0u64, |acc, b| acc << 8 | u64::from(*b))
        )
    }
    pub fn suffix(self) -> String {
        format!("{:02X}{:02X}", self.mac[4], self.mac[5])
    }
    pub fn same(self, other: Self) -> bool {
        self.mac == other.mac && self.pid == other.pid
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Setting {
    Power(bool),
    ColorMode(u8),
    Temperature(u16),
    White(u8),
    Chroma(u8),
    Effect(effects::Effects, crate::catalog::Value),
}
#[derive(Default, Clone)]
pub struct Controls {
    pub key_access: KeyAccess,
    pub strip: Option<u8>,
    pub kind: Option<u8>,
    pub power: Option<bool>,
    /// Editable only when the panel's own reading falls in the model range.
    pub temperature: Option<u16>,
    /// The unmodified 03/81 reply, including values outside that range.
    pub reported_temperature: Option<u16>,
    pub limits: [u8; 2],
    pub white: Option<u8>,
    pub chroma: Option<u8>,
    pub effects: Option<effects::Effects>,
}

pub fn kelvin(pid: u16) -> Option<std::ops::RangeInclusive<u16>> {
    match pid {
        0x30c | 0x30f => Some(3000..=7000),
        0x30d | 0x30e | 0x316 => Some(2700..=6500),
        _ => None,
    }
}
fn raw_level(percent: u8) -> u8 {
    ((u16::from(percent) * 255 + 50) / 100) as u8
}
fn percent(raw: u8) -> u8 {
    ((u16::from(raw) * 100 + 127) / 255) as u8
}
impl<T: std::io::Read + std::io::Write> Session<T> {
    fn temperature(&mut self) -> Result<u16> {
        let r = self.command(3, 0x81, &[0, 32])?;
        ensure!(
            r.len() >= 4 && r[..2] == [0, 32],
            "Missing color temperature"
        );
        Ok(u16::from_be_bytes([r[2], r[3]]))
    }
    fn limits(&mut self, pid: u16) -> Result<[u8; 2]> {
        if matches!(pid, 0x316 | 0x317) {
            let source = self.command(0x14, 0x80, &[1])?;
            ensure!(
                matches!(source.as_slice(), [1, 0..=3, ..]),
                "Unknown power source"
            );
            if source[1] != 0 {
                let lim = self.command(0x14, 0x81, &[2])?;
                ensure!(lim.len() >= 3 && lim[0] == 2, "Unknown brightness limits");
                return Ok([percent(lim[1]), percent(lim[2])]);
            }
        }
        Ok([100, 100])
    }
    fn raw_brightness(&mut self, white: bool) -> Result<u8> {
        let (class, op, input): (u8, u8, &[u8]) = if white {
            (3, 0x83, &[0, 32, 0])
        } else {
            (0x0f, 0x84, &[0, 0])
        };
        let r = self.command(class, op, input)?;
        ensure!(
            r.len() >= 3 && r[..2] == input[..2],
            "Unexpected light zone"
        );
        Ok(r[2])
    }
    fn brightness(&mut self, white: bool) -> Result<u8> {
        self.raw_brightness(white).map(percent)
    }
    fn read(&mut self, pid: u16) -> Result<Controls> {
        let mut limits = self.limits(pid)?;
        let chroma = self.raw_brightness(false).ok();
        if pid == KEY_LIGHT && chroma != Some(0) {
            limits[0] = 15;
        }
        let status = (pid != 0x30c).then(|| self.status().ok()).flatten();
        let reported_temperature = kelvin(pid).and_then(|_| self.temperature().ok());
        let result = Controls {
            limits,
            power: status.map(|m| m.power),
            kind: status.map(|m| m.kind),
            strip: (pid == room_lights::STRIP)
                .then(|| self.strip_length().ok())
                .flatten(),
            temperature: kelvin(pid)
                .and_then(|range| reported_temperature.filter(|k| range.contains(k))),
            reported_temperature,
            chroma: chroma.map(percent),
            white: kelvin(pid).and_then(|_| self.brightness(true).ok()),
            effects: self.effects(pid).ok(),
            key_access: if pid == KEY_LIGHT {
                self.key_access()
            } else {
                KeyAccess::Unknown
            },
        };
        // Manual reads may show partial settings. An override also uses
        // this result to arm streaming, which needs a live control channel.
        if self.owner.is_some() {
            self.check_connection()?;
        }
        ensure!(
            result.chroma.is_some()
                || result.white.is_some()
                || result.power.is_some()
                || result.reported_temperature.is_some()
                || result.effects.is_some(),
            "The light did not return any supported settings"
        );
        Ok(result)
    }
    fn write_temperature(&mut self, k: u16) -> Result<()> {
        let [hi, lo] = k.to_be_bytes();
        self.command(3, 1, &[0, 32, hi, lo])?;
        ensure!(
            self.temperature()? == k,
            "Color temperature was not confirmed"
        );
        Ok(())
    }
    fn write_brightness(&mut self, pid: u16, white: bool, level: u8) -> Result<()> {
        let raw = raw_level(level);
        if white {
            self.command(3, 3, &[0, 32, raw])?;
        } else {
            self.command(0x0f, 4, &[0, 0, raw])?;
        }
        let actual = self.raw_brightness(white)?;
        ensure!(
            percent(actual) == level && (pid != KEY_LIGHT || actual == raw),
            "Brightness was not confirmed"
        );
        Ok(())
    }
    fn apply(&mut self, pid: u16, setting: Setting) -> Result<()> {
        ensure!(
            self.owner.is_none(),
            "Read lighting again before making this change."
        );
        if pid == KEY_LIGHT {
            let change = self.prepare_key(setting, false)?;
            return self.write_key(change);
        }
        self.apply_aether(pid, setting, || Ok(()))
    }
    fn apply_aether(
        &mut self,
        pid: u16,
        setting: Setting,
        authorize: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        ensure!(
            pid != KEY_LIGHT,
            "Read lighting again before making this change."
        );
        match setting {
            Setting::Power(on) => {
                let mode = self.checked_mode(pid)?;
                authorize()?;
                self.change_mode(self.owner, Some(on), Some(mode.kind))?;
            }
            Setting::ColorMode(v) => {
                ensure!(
                    matches!(pid, 0x30d..=0x30f) && v <= 1,
                    "This light has no white / color switch"
                );
                let mode = self.checked_mode(pid)?;
                ensure!(mode.kind <= 1, "This light has no white / color switch");
                authorize()?;
                self.change_mode(self.owner, Some(mode.power), Some(v))?;
            }
            Setting::Temperature(k) => {
                let range = kelvin(pid).context("No white panel")?;
                ensure!(
                    range.contains(&k)
                        && k.is_multiple_of(100)
                        && range.contains(&self.temperature()?),
                    "Check the panel temperature range"
                );
                self.checked_mode(pid)?.require_white(pid)?;
                authorize()?;
                self.write_temperature(k)?;
            }
            Setting::White(level) | Setting::Chroma(level) => {
                ensure!(level <= 100, "Brightness must be between 0 and 100");
                let white = matches!(setting, Setting::White(_));
                ensure!(!white || kelvin(pid).is_some(), "No white panel");
                let limit = self.limits(pid)?[usize::from(!white)];
                ensure!(
                    level <= limit,
                    "Power source restricts brightness to {limit}%"
                );
                self.brightness(white)?;
                let mode = self.checked_mode(pid)?;
                if white {
                    mode.require_white(pid)?;
                } else {
                    ensure!(
                        mode.kind != 0,
                        "Switch to Chroma before changing color lighting."
                    );
                }
                authorize()?;
                self.write_brightness(pid, white, level)?;
            }
            Setting::Effect(expected, value) => self.set_effect(pid, expected, value, authorize)?,
        }
        Ok(())
    }
    fn verify(&mut self, expected: Light) -> Result<()> {
        self.verified = None;
        ensure!(
            self.identity(expected.ip)? == expected,
            "The device at this address has changed. Add it again."
        );
        self.verified = Some(expected);
        Ok(())
    }
}

pub enum Request {
    Discover,
    Add(Ipv4Addr),
    IdentifySetup,
    Join(Light, String, Zeroizing<String>),
    Identify(Light),
    ReadName(Light),
    Rename(Light, String, String),
    Read(Light),
    Apply(Light, Setting),
    ReviewKeys(KeyPlan),
    ApplyKeys(KeyReview),
}
pub enum Response {
    Found(Vec<Candidate>),
    Added(Light),
    Identified(Light),
    NetworkName(Light, String, bool),
    Setup(Light),
    Joined,
    Read(Light, Controls, bool),
    ReviewedKeys(KeyReview),
    AppliedKeys(KeyResults),
}
fn connect(ip: Ipv4Addr, setup: bool) -> Result<Session<TcpStream>> {
    Session::start(network::connect(ip, setup)?)
        .context("Could not identify the Razer lighting protocol")
}
impl Request {
    pub fn run(self) -> Result<Response> {
        match self {
            Self::ReviewKeys(plan) => Ok(Response::ReviewedKeys(
                plan.review_with(|light| connect(light.ip, false)),
            )),
            Self::ApplyKeys(review) => Ok(Response::AppliedKeys(
                review.apply_with(|light| connect(light.ip, false)),
            )),
            Self::Discover => Ok(Response::Found(network::discover()?)),
            Self::Add(ip) => Ok(Response::Added(connect(ip, false)?.identity(ip)?)),
            Self::IdentifySetup => {
                let mut s = connect(network::AP, true)?;
                let light = s.identity(network::AP)?;
                ensure!(
                    light.pid == 0x30c,
                    "Use a commissioned home network for Aether lights"
                );
                s.identify()?;
                Ok(Response::Setup(light))
            }
            Self::Join(light, ssid, password) => {
                ensure!(
                    light.pid == 0x30c && light.ip == network::AP,
                    "Identify the Key Light first"
                );
                let mut s = connect(network::AP, true)?;
                s.verify(light)?;
                s.join(&ssid, &password)?;
                Ok(Response::Joined)
            }
            Self::ReadName(light) | Self::Rename(light, ..) => {
                ensure!(light.saved(), "No saved Wi-Fi light");
                let mut s = connect(light.ip, false)?;
                s.verify(light)?;
                if let Self::Rename(_, expected, next) = self {
                    let confirmed = s.rename_network(light, &expected, &next)?;
                    Ok(Response::NetworkName(light, confirmed, true))
                } else {
                    Ok(Response::NetworkName(light, s.network_name()?, false))
                }
            }
            Self::Read(light) | Self::Apply(light, _) | Self::Identify(light) => {
                ensure!(light.saved(), "No saved Wi-Fi light");
                let mut s = connect(light.ip, false)?;
                s.verify(light)?;
                if matches!(self, Self::Identify(_)) {
                    if light.pid == KEY_LIGHT {
                        s.check_key_write()?;
                    } else {
                        s.status()?;
                    }
                    s.identify()?;
                    return Ok(Response::Identified(light));
                }
                if let Self::Apply(_, setting) = self {
                    s.apply(light.pid, setting).context(
                        "Could not verify the change. Read the light again before retrying",
                    )?;
                }
                Ok(Response::Read(
                    light,
                    s.read(light.pid)?,
                    matches!(self, Self::Apply(..)),
                ))
            }
        }
    }
}
