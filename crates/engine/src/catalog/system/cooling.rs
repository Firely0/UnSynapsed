//! The system performance selector operates on the list returned by the EC.
//! Never switch modes to discover RPM ranges. Requests for the current mode
//! return the values actually supported by the installed cooling assembly.
use super::{
    Link, TX,
    banks::{Source, Supply},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, sync::LazyLock};

pub mod hyperboost;
pub mod profile;
mod saver;
pub use sensors::{Figures, Provider, Summary, TemperatureHistory};
pub(in crate::catalog) mod sensors;
pub mod session;
const THERMAL: u8 = 13;
const PROFILE: u8 = 1;
// The shared 07/8F power register also controls boost, one-time override
// and display dimming. Only bit 1 is the fan switch on these controllers.
const MAX_FAN: u8 = 1 << 1;

pub(in crate::catalog) fn supports_max_fan(pid: u16) -> bool {
    matches!(pid, 0x029d..=0x02a0 | 0x02b6..=0x02b8)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Limits {
    pub min: u8,
    pub default: u8,
    pub max: u8,
}

impl Limits {
    fn valid(self) -> bool {
        self.min > 0 && self.min <= self.default && self.default <= self.max && self.max < 255
    }
    pub fn allows(self, rpm: u8) -> bool {
        self.valid() && (self.min..=self.max).contains(&rpm)
    }
}
pub struct Mode {
    pub name: &'static str,
    code: u8,
    supply: &'static str,
    pub reference: Limits,
    pub levels: bool,
    presets: [&'static [&'static str]; 2],
    single_high: bool,
    pub fixed: bool,
    pub pad: bool,
    adapter: bool,
}
impl Mode {
    pub fn code(&self, battery: bool) -> u8 {
        if battery && self.supply == "DC6" {
            6
        } else {
            self.code
        }
    }
    pub fn shown(&self, battery: bool) -> bool {
        !matches!((self.supply, battery), ("DC", false) | ("AC", true))
    }
    /// The indices are both the profile values and the 0D/07 wire values.
    /// Custom CPU Boost is distinct from selector 4 (an external power
    /// override), battery boost in 07/8F and the paired HyperBoost mode.
    pub fn level_names(&self, index: usize) -> &'static [&'static str] {
        self.presets.get(index).copied().unwrap_or_default()
    }
    // The EC may already report High/High. Keep that pair readable and
    // allow lowering either level. External overrides remain read-only.
    pub fn standard_levels(&self, pair: [u8; 2]) -> bool {
        pair.into_iter()
            .enumerate()
            .all(|(i, v)| usize::from(v) < self.level_names(i).len())
    }
    pub fn allows_levels(&self, pair: [u8; 2]) -> bool {
        self.standard_levels(pair) && !(self.single_high && pair == [2, 2])
    }

    /// Both the single-change review and the power follower must use a
    /// permitted intermediate pair. For example, lower GPU before raising
    /// CPU from [1,2] to [2,1] on a single-High controller.
    fn next_levels(&self, current: [u8; 2], target: [u8; 2]) -> Result<[u8; 2]> {
        ensure!(
            self.standard_levels(current) && self.allows_levels(target),
            "Invalid CPU or GPU preset"
        );
        if current[0] != target[0] && self.allows_levels([target[0], current[1]]) {
            Ok([target[0], current[1]])
        } else {
            let next = [current[0], target[1]];
            ensure!(self.allows_levels(next), "Invalid CPU or GPU preset");
            Ok(next)
        }
    }
}
static MODES: LazyLock<BTreeMap<u16, Vec<Mode>>> = LazyLock::new(|| {
    let mut map = BTreeMap::<u16, Vec<Mode>>::new();
    for row in include_str!("../../../../../devices/cooling.tsv")
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
    {
        let words = row.split('\t').collect::<Vec<_>>();
        let &[id, name, code, source, min, default, max, flags] = words.as_slice() else {
            panic!("Invalid cooling table row")
        };
        let flag = |x: &str| flags.split(',').any(|f| f == x);
        let pid = u16::from_str_radix(id, 16).expect("Cooling PID");
        // The same 0D/07 value 3 means different things across models.
        // Read, save and review it against the active processor and mode.
        let levels = flag("levels");
        let presets = [
            (flag("cpu-max"), flag("cpu-boost")),
            (flag("gpu-max"), false),
        ]
        .map(|(max, boost)| -> &'static [&'static str] {
            if !levels {
                &[]
            } else if max {
                &["Low", "Medium", "High", "Max"]
            } else if boost {
                &["Low", "Medium", "High", "Boost"]
            } else {
                &["Low", "Medium", "High"]
            }
        });
        map.entry(pid).or_default().push(Mode {
            name: match name {
                "BatterySaver" => "Battery Saver",
                "LowPower" => "Low Power",
                "Hyperboost" => "HyperBoost",
                _ => name,
            },
            code: code.parse().expect("Cooling mode"),
            supply: source,
            reference: Limits {
                min: min.parse().unwrap(),
                default: default.parse().unwrap(),
                max: max.parse().unwrap(),
            },
            levels,
            presets,
            single_high: flag("single-high"),
            fixed: flag("fixed"),
            pad: flag("pad"),
            adapter: flag("adapter"),
        });
    }
    map
});
pub fn modes(pid: u16) -> &'static [Mode] {
    MODES.get(&pid).map_or(&[], Vec::as_slice)
}
fn mode(pid: u16, code: u8, battery: bool) -> Result<&'static Mode> {
    modes(pid).iter().find(|m|m.shown(battery)&&m.code(battery)==code)
        .context("Performance mode is unavailable on this power source. Refresh after connecting or disconnecting power.")
}
fn mode_name(pid: u16, code: u8) -> &'static str {
    modes(pid)
        .iter()
        .find(|m| m.code == code || m.code(true) == code)
        .map_or("Unknown", |m| m.name)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Fan {
    id: u8,
    target: u8,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Setting {
    pid: u16,
    pub battery: bool,
    /// Current and recommended ratings from 07/8C, in firmware units.
    #[serde(default)]
    adapter: Option<[u8; 2]>,
    pub code: u8,
    fans: [Fan; 4],
    pub limits: Option<Limits>,
    pub levels: Option<[u8; 2]>,
    /// The firmware Max fan override, where it is known to be readable.
    #[serde(default)]
    max_fan: Option<bool>,
    /// Only the Balanced battery panel on 028C exposes this status.
    /// Never persist it as a mode preference or accept it as an edit.
    #[serde(skip)]
    battery_boost: Option<bool>,
    /// A worker-side check for a controller from another Blade generation.
    /// Never store system identification or accept it from a saved plan.
    #[serde(skip)]
    hyperboost_mismatch: bool,
    #[serde(skip)]
    saver_verified: bool,
}
/// Available only with a worker observation on the same controller.
/// Legacy DC modes and models with unconditional support are unchanged.
pub fn saver_warning(pid: u16, live: Option<Setting>) -> Option<&'static str> {
    (saver::required(pid) && !live.is_some_and(|v| v.pid == pid && v.saver_verified))
        .then_some(saver::BLOCKED)
}
impl Setting {
    /// A stale Custom read cannot be interpreted on another system.
    pub fn belongs_to(self, pid: u16) -> bool {
        self.pid == pid
    }
    pub fn adequate(self) -> bool {
        !needs_rating(self.pid, self.battery) || self.adapter.is_some_and(enough_power)
    }
    pub fn adapter_warning(self) -> Option<String> {
        (!self.adequate()).then(|| self.adapter_description())
    }
    fn adapter_description(self) -> String {
        let [actual, recommended] = self.adapter.unwrap_or_default().map(watts);
        let rating = actual.map_or_else(
            || "Adapter rating unknown".into(),
            |n| format!("Adapter {n} W"),
        );
        let required = recommended.map_or_else(
            || "recommended rating unknown".into(),
            |n| format!("{n} W recommended"),
        );
        format!("{rating}, {required}")
    }
    pub fn fixed(self) -> bool {
        self.fans[0].target != 0
    }
    pub fn target(self) -> Option<u8> {
        let value = self.fans[0].target;
        (value != 0 && self.fans.iter().all(|f| f.id == 0 || f.target == value)).then_some(value)
    }
    pub fn set_rpm(&mut self, target: u8) {
        for f in &mut self.fans {
            if f.id != 0 {
                f.target = target;
            }
        }
    }
    pub fn select(&mut self, code: u8) {
        if self.code != code {
            self.code = code;
            self.set_rpm(0);
            self.levels = None;
            self.limits = None;
        }
    }
    pub fn name(self) -> &'static str {
        mode_name(self.pid, self.code)
    }
    pub fn battery_boost_status(self) -> Option<&'static str> {
        observes_battery_boost(self.pid, self.battery, self.code).then_some(
            match self.battery_boost {
                Some(true) => "Enabled",
                Some(false) => "Disabled",
                None => "Unavailable",
            },
        )
    }
    pub fn stop_max_fan(self) -> Option<Self> {
        (supports_max_fan(self.pid)
            && self.max_fan == Some(true)
            && !self.battery
            && self.adequate()
            && self.code == 4
            && !self.fixed())
        .then_some(Self {
            max_fan: Some(false),
            ..self
        })
    }
    pub fn fan_warning(self) -> Option<&'static str> {
        match self.max_fan {
            None if supports_max_fan(self.pid) => Some(
                "Could not read Max fan status. Refresh fan settings before changing the mode or fan speed.",
            ),
            Some(true) if self.stop_max_fan().is_some() => Some(
                "Max fan is on. Turn it off in Performance Modes before changing the mode or fan speed.",
            ),
            Some(true) => Some(
                "Max fan is on. It can only be turned off in Custom mode on the recommended power adapter. Check power and refresh fan settings.",
            ),
            _ => None,
        }
    }
    pub fn display(self) -> String {
        let control = if self.max_fan == Some(true) {
            "Max fan".into()
        } else if self.max_fan.is_none() && supports_max_fan(self.pid) {
            "Max fan status unavailable".into()
        } else if self.fixed() {
            self.target().map_or_else(
                || {
                    self.fans
                        .iter()
                        .filter(|f| f.id != 0)
                        .map(|f| {
                            format!(
                                "{} target {} RPM",
                                fan_name(f.id),
                                u16::from(f.target) * 100
                            )
                        })
                        .collect::<Vec<_>>()
                        .join(" / ")
                },
                |v| format!("Target {} RPM", u16::from(v) * 100),
            )
        } else {
            "Auto".into()
        };
        let missing = mode(self.pid, self.code, self.battery)
            .ok()
            .filter(|_| !self.battery);
        let levels = self.levels.map_or_else(String::new, |pair| {
            format!(" · {}", describe_levels(missing, pair))
        });
        let bounds = if missing.is_some_and(|m| m.fixed) {
            self.limits.map_or_else(
                || " · Fan limits unavailable".into(),
                |v| {
                    format!(
                        " · Range {}–{} RPM",
                        u16::from(v.min) * 100,
                        u16::from(v.max) * 100
                    )
                },
            )
        } else {
            String::new()
        };
        let presets = if missing.is_some_and(|m| m.levels) && self.levels.is_none() {
            " · CPU/GPU presets unavailable"
        } else {
            ""
        };
        let power = if self.battery {
            "Battery".into()
        } else if needs_rating(self.pid, false) {
            format!("AC · {}", self.adapter_description())
        } else {
            "AC".into()
        };
        format!(
            "{} · {control}{levels}{bounds}{presets} · {power}",
            self.name()
        )
    }
    pub fn validate_change(self, next: Self) -> Result<()> {
        ensure!(self != next, "No change");
        ensure!(
            self.battery_boost == next.battery_boost,
            "Invalid or read-only setting"
        );
        if self.max_fan != next.max_fan {
            ensure!(
                self.stop_max_fan() == Some(next),
                "Turn off Max fan separately while plugged in and in Custom mode."
            );
            return Ok(());
        }
        if let Some(reason) = self.fan_warning() {
            bail!("{reason}");
        }
        let m = mode(self.pid, next.code, self.battery)?;
        if next.code == 3
            && let Some(reason) = saver_warning(self.pid, Some(self))
        {
            bail!("{reason}");
        }
        ensure!(
            !m.pad && (self.code != hyperboost::MODE || (m.code == 0 && !next.fixed())),
            "HyperBoost requires a compatible cooling pad and its active power policy."
        );
        ensure!(
            self.adequate() || (next.code == 0 && !next.fixed()),
            "Use the recommended power adapter for this performance mode."
        );
        let mut allowed = self;
        if self.code != next.code {
            allowed.select(next.code);
        } else if self.fans != next.fans {
            if next.fixed() {
                let v = next.target().context("Select one speed for all fans")?;
                ensure!(
                    !self.battery && m.fixed && self.limits.is_some_and(|l| l.allows(v)),
                    "Check the current fan limits before changing speed"
                );
                allowed.set_rpm(v);
            } else {
                allowed.set_rpm(0);
            }
        } else if self.levels != next.levels {
            let current = self
                .levels
                .context("Read the current CPU and GPU settings first")?;
            let pair = next.levels.context("Choose CPU and GPU settings")?;
            ensure!(
                !self.battery
                    && m.standard_levels(current)
                    && m.allows_levels(pair)
                    && (current[0] == pair[0] || current[1] == pair[1]),
                "Change one standard CPU or GPU preset at a time"
            );
            allowed.levels = Some(pair);
        }
        ensure!(
            allowed == next,
            "Refresh the fan settings before making another change"
        );
        Ok(())
    }
}
fn describe_levels(mode: Option<&Mode>, [cpu, gpu]: [u8; 2]) -> String {
    let label = |i, v: u8| {
        mode.and_then(|m| m.level_names(i).get(usize::from(v)))
            .copied()
            .unwrap_or("Other")
    };
    format!("CPU {} / GPU {}", label(0, cpu), label(1, gpu))
}
pub fn fan_name(id: u8) -> &'static str {
    match id {
        1 => "CPU",
        2 => "GPU",
        3 => "Battery 1",
        4 => "Battery 2",
        _ => "Fan",
    }
}

fn read_ids(link: &mut Link) -> Result<[u8; 4]> {
    ensure!(
        !modes(link.pid).is_empty(),
        "Unsupported cooling controller"
    );
    let list = link.request(TX, THERMAL, 0x80, 80, &[])?;
    let &[count, ref rest @ ..] = list.as_slice() else {
        bail!("Empty fan list")
    };
    ensure!(
        (1..=4).contains(&count) && rest.len() >= count as usize,
        "Invalid fan count"
    );
    let mut ids = [0; 4];
    for (i, &id) in rest.iter().take(count.into()).enumerate() {
        ensure!(
            (1..=4).contains(&id) && !ids.contains(&id),
            "Invalid or repeated fan address"
        );
        ids[i] = id;
    }
    Ok(ids)
}
fn read_byte(link: &mut Link, op: u8, id: u8) -> Result<u8> {
    let r = link.request(TX, THERMAL, op, 3, &[PROFILE, id])?;
    let &[PROFILE, returned, v] = r.as_slice() else {
        bail!("Unexpected fan response")
    };
    ensure!(
        returned == id && v != 255,
        "Invalid fan reading for {}",
        fan_name(id)
    );
    Ok(v)
}
fn read_mode(link: &mut Link, id: u8) -> Result<(u8, bool)> {
    let r = link.request(TX, THERMAL, 0x82, 4, &[PROFILE, id])?;
    let &[PROFILE, returned, v, manual] = r.as_slice() else {
        bail!("Unexpected fan mode reply")
    };
    ensure!(
        returned == id,
        "Unexpected fan mode selector for {}",
        fan_name(id)
    );
    ensure!(
        manual != 2,
        "The controller is forcing automatic cooling for {}. Check power and refresh.",
        fan_name(id)
    );
    ensure!(
        manual <= 1,
        "Unknown control value {manual} for {}",
        fan_name(id)
    );
    Ok((v, manual == 1))
}
fn limits(link: &mut Link) -> Result<Option<Limits>> {
    let r = link.request(TX, THERMAL, 0x83, 12, &[0])?;
    ensure!(r.len() == 12 && r[0] == 0, "Invalid thermal information");
    let a = Limits {
        min: r[6],
        default: r[8],
        max: r[10],
    };
    Ok(a.valid().then_some(a))
}
// A shortcut observer needs only the active preset. Avoid probing
// sensors, changing power, or opening a cooling session for a key event.
pub(super) fn observed_preset(link: &mut Link) -> Result<&'static str> {
    let battery = source()?;
    let id = read_ids(link)?[0];
    let (code, _) = read_mode(link, id)?;
    Ok(mode(link.pid, code, battery)?.name)
}

fn source() -> Result<bool> {
    match Supply::sample().source {
        Some(Source::Battery) => Ok(true),
        Some(Source::Plugged) => Ok(false),
        _ => bail!("Cannot determine the laptop power source"),
    }
}
fn needs_rating(pid: u16, battery: bool) -> bool {
    !battery && modes(pid).iter().any(|m| m.adapter)
}
fn watts(code: u8) -> Option<u16> {
    [
        0, 40, 45, 60, 65, 80, 90, 100, 120, 130, 150, 180, 200, 230, 250, 310, 0, 280, 330, 400,
    ]
    .get(usize::from(code))
    .copied()
    .filter(|v| *v > 0)
}
fn enough_power([a, b]: [u8; 2]) -> bool {
    watts(a).zip(watts(b)).is_some_and(|(a, b)| a >= b)
}
fn adapter_rating(link: &mut Link, battery: bool) -> Result<Option<[u8; 2]>> {
    if !needs_rating(link.pid, battery) {
        return Ok(None);
    }
    // The EC can report zero during adapter negotiation after reconnect.
    // Never substitute the catalog rating for an unknown power source.
    let mut v = link.request(TX, 7, 0x8c, 2, &[])?;
    for delay in [500, 1000] {
        if !matches!(v.as_slice(), [0, _] | [_, 0]) {
            break;
        }
        settle(delay);
        v = link.request(TX, 7, 0x8c, 2, &[])?;
    }
    let &[a, b] = v.as_slice() else {
        bail!("Invalid adapter power response")
    };
    Ok(Some([a, b]))
}
pub fn current_rpm(l: &mut Link) -> Result<[u16; 4]> {
    let mut result = [u16::MAX; 4];
    for id in read_ids(l)?.into_iter().filter(|x| *x != 0) {
        result[id as usize - 1] = u16::from(read_byte(l, 0x88, id)?) * 100;
    }
    Ok(result)
}
pub fn rpms(rpm: [u16; 4]) -> String {
    rpm.into_iter()
        .enumerate()
        .filter(|(_, v)| *v != u16::MAX)
        .map(|(i, v)| format!("{}  {v} RPM", fan_name(i as u8 + 1)))
        .collect::<Vec<_>>()
        .join("   ·   ")
}

// 028C has a separate supportCpuBoostEnabled on-battery switch.
// Similar middleware defaults on 029D and 02B6 are insufficient. Their
// final panels omit this setting. Never use the unmasked whole-byte
// CPU boost SET on a shared power register.
fn observes_battery_boost(pid: u16, battery: bool, code: u8) -> bool {
    pid == 0x028c && battery && code == 6
}

pub fn read(link: &mut Link) -> Result<Setting> {
    // Generic catalog fixtures simulate AC power. The EC tests supply both sources.
    read_with(
        link,
        if crate::TEST_SUPPORT {
            || Ok(false)
        } else {
            source
        },
    )
}
type Power = fn() -> Result<bool>;
fn read_with(link: &mut Link, power: Power) -> Result<Setting> {
    let battery = power()?;
    let ids = read_ids(link)?;
    let adapter = adapter_rating(link, battery)?;
    let mut fans = ids.map(|id| Fan { id, target: 0 });
    let (code, fixed) = read_mode(link, ids[0])?;
    // The EC may still be on an AC-only mode just after unplugging.
    // Read that state for comparison, but validate every target against
    // the actual source in validate_change.
    let m = mode(link.pid, code, battery).or_else(|_| mode(link.pid, code, !battery))?;
    for f in &mut fans {
        if f.id == 0 {
            break;
        }
        if f.id != ids[0] {
            ensure!(
                read_mode(link, f.id)? == (code, fixed),
                "Fan modes differ. Refresh once power settles."
            );
        }
        if fixed {
            f.target = read_byte(link, 0x81, f.id)?;
            ensure!(f.target > 0, "No fixed speed reported");
        }
    }
    // A missing mode-specific property must not strand a user in Custom
    // or prevent returning to automatic cooling. Reconfirm the controller
    // and current mode on a partial read. Never substitute catalog values
    // for the missing property during a write.
    let limits = if m.fixed && !battery {
        limits(link).ok().flatten()
    } else {
        None
    };
    let levels = if m.levels && !battery {
        read_byte(link, 0x87, 1)
            .ok()
            .zip(read_byte(link, 0x87, 2).ok())
            .map(Into::into)
    } else {
        None
    };
    if !battery && ((m.fixed && limits.is_none()) || (m.levels && levels.is_none())) {
        ensure!(read_ids(link)? == ids, "The cooling controller changed");
        for id in ids.into_iter().filter(|id| *id != 0) {
            ensure!(
                read_mode(link, id)? == (code, fixed),
                "Fan mode changed during the read"
            );
        }
    }
    // Keep the other readings available if this firmware does not expose
    // the optional register. Unknown is distinct from a confirmed Auto.
    let max_fan = if supports_max_fan(link.pid) {
        super::get_byte(link, 15).ok().map(|v| v & MAX_FAN != 0)
    } else {
        None
    };
    let battery_boost = if observes_battery_boost(link.pid, battery, code) {
        super::get_byte(link, 15).ok().map(|flags| flags & 1 != 0)
    } else {
        None
    };
    let saver_verified = saver::verified(link.pid);
    ensure!(power()? == battery, "Power changed. Refresh and try again.");
    Ok(Setting {
        pid: link.pid,
        code,
        battery,
        adapter,
        fans,
        limits,
        levels,
        max_fan,
        battery_boost,
        saver_verified,
        hyperboost_mismatch: hyperboost::supported(link.pid)
            && hyperboost::check_host_model(link.pid).is_err(),
    })
}

fn settle(ms: u64) {
    if !crate::TEST_SUPPORT {
        std::thread::sleep(std::time::Duration::from_millis(ms));
    }
}
fn send_mode(link: &mut Link, id: u8, code: u8, manual: bool) -> Result<()> {
    link.request(TX, THERMAL, 2, 4, &[PROFILE, id, code, u8::from(manual)])?;
    Ok(())
}
fn confirm_mode(link: &mut Link, id: u8, before: (u8, bool), after: (u8, bool)) -> Result<()> {
    let mut state = read_mode(link, id)?;
    // The controller can acknowledge both selectors before committing.
    // Allow one more GET of the old state. Never resend a SET or accept
    // another preset as an alias of the requested one.
    if state == before {
        settle(200);
        state = read_mode(link, id)?;
    }
    ensure!(
        state == after,
        "{} fan reported mode {} ({}) instead of {} ({})",
        fan_name(id),
        state.0,
        if state.1 { "manual" } else { "auto" },
        after.0,
        if after.1 { "manual" } else { "auto" },
    );
    Ok(())
}
fn set_mode(link: &mut Link, id: u8, code: u8, manual: bool) -> Result<()> {
    let r = send_mode(link, id, code, manual);
    settle(200);
    r?;
    ensure!(
        read_mode(link, id)? == (code, manual),
        "{} fan did not accept the mode",
        fan_name(id)
    );
    Ok(())
}
fn confirm_byte(link: &mut Link, op: u8, id: u8, value: u8) -> Result<()> {
    if read_byte(link, op | 0x80, id)? == value {
        return Ok(());
    }
    // Acknowledge once. Only repeat the read if the EC is still settling.
    settle(200);
    ensure!(
        read_byte(link, op | 0x80, id)? == value,
        "{} did not accept the new setting",
        fan_name(id)
    );
    Ok(())
}
fn set_byte(link: &mut Link, op: u8, id: u8, value: u8) -> Result<()> {
    link.request(TX, THERMAL, op, 3, &[PROFILE, id, value])?;
    confirm_byte(link, op, id, value)
}
fn ensure_power(link: &mut Link, power: Power, target: Setting) -> Result<()> {
    ensure!(power()? == target.battery, "Power source changed");
    // Recheck before both selectors, including any attempted rollback.
    // A readable but unsupported Battery Saver can always be left.
    if target.code == 3 && saver::required(link.pid) {
        ensure!(
            target.saver_verified && saver::verified(link.pid),
            saver::BLOCKED
        );
    }
    ensure!(
        target.code == 0 && !target.fixed()
            || adapter_rating(link, target.battery)?.is_none_or(enough_power),
        "Check the power adapter"
    );
    ensure!(power()? == target.battery, "Power source changed");
    Ok(())
}

// Synapse's taskRunnerSetActivePerformanceMode dispatches 0D/02 for
// every reported fan. A controller can mirror the first selector, or
// wait for the second. Confirm the whole set before sending any 0D/01.
fn apply_modes(
    link: &mut Link,
    power: Power,
    from: Setting,
    to: Setting,
    touched: &mut [bool; 4],
) -> Result<()> {
    apply_modes_checked(link, power, from, to, touched, |_| Ok(()))
}

fn apply_modes_checked(
    link: &mut Link,
    power: Power,
    from: Setting,
    to: Setting,
    touched: &mut [bool; 4],
    mut check_accessory: impl FnMut(&mut Link) -> Result<()>,
) -> Result<()> {
    let before = (from.code, from.fixed());
    let after = (to.code, to.fixed());
    if before == after {
        return Ok(());
    }
    let submitted = (|| -> Result<()> {
        for (i, fan) in from.fans.into_iter().enumerate().filter(|(_, f)| f.id != 0) {
            let current = read_mode(link, fan.id)?;
            ensure!(
                current == before || (i != 0 && current == after),
                "Fan mode changed externally"
            );
            if current == before && from.fixed() {
                ensure!(
                    read_byte(link, 0x81, fan.id)? == fan.target,
                    "Fan speed changed externally"
                );
            }
            check_accessory(link)?;
            ensure_power(link, power, to)?;
            touched[i] = true;
            send_mode(link, fan.id, after.0, after.1)?;
        }
        Ok(())
    })();
    // Also let an uncertain submission settle before the recovery read.
    settle(200);
    submitted?;
    for fan in from.fans.into_iter().filter(|f| f.id != 0) {
        confirm_mode(link, fan.id, before, after)?;
    }
    Ok(())
}

fn apply_targets(
    link: &mut Link,
    power: Power,
    from: Setting,
    to: Setting,
    touched: &mut [bool; 4],
) -> Result<()> {
    if !to.fixed() {
        return Ok(());
    }
    ensure!(
        from.code == to.code && read_ids(link)? == from.fans.map(|f| f.id),
        "The cooling controller changed"
    );
    ensure!(
        from.limits
            .is_some_and(|l| to.fans.iter().all(|f| f.id == 0 || l.allows(f.target))),
        "Fan speed outside the verified range"
    );
    // Synapse's fixed-speed and curve paths both send a complete set,
    // even if only one side of a curve changed since the last sample.
    for (i, fan) in to.fans.into_iter().enumerate() {
        let id = fan.id;
        if id == 0 {
            continue;
        }
        ensure!(
            limits(link)? == from.limits,
            "Fan limits changed. Refresh to see the current range."
        );
        ensure!(
            read_mode(link, id)? == (to.code, true),
            "Fan mode changed before setting speed"
        );
        if from.fixed() {
            let current = read_byte(link, 0x81, id)?;
            ensure!(
                current == from.fans[i].target
                    || (touched.contains(&true) && current == fan.target),
                "Fan speed changed externally"
            );
        }
        // The charger can renegotiate while the EC reports the current
        // range and mode. Check its rating immediately before each SET.
        ensure_power(link, power, to)?;
        touched[i] = true;
        link.request(TX, THERMAL, 1, 3, &[PROFILE, id, fan.target])?;
    }
    for fan in to.fans.into_iter().filter(|f| f.id != 0) {
        confirm_byte(link, 1, fan.id, fan.target)?;
    }
    Ok(())
}

// Stop a live curve or unwind a failed switch from Auto. Check ownership
// separately for each selector. A failed check for one must not strand the
// other fan in manual mode. As for normal writes, verify after the group.
fn return_auto(
    link: &mut Link,
    current: Setting,
    mut code_for: impl FnMut(&mut Link, usize, Fan) -> Result<Option<u8>>,
) -> Vec<&'static str> {
    let mut failed = Vec::new();
    let mut submitted = Vec::new();
    for (i, fan) in current
        .fans
        .into_iter()
        .enumerate()
        .filter(|(_, f)| f.id != 0)
    {
        match code_for(link, i, fan) {
            Ok(None) => (),
            Ok(Some(code)) if send_mode(link, fan.id, code, false).is_ok() => {
                submitted.push((fan.id, code));
            }
            _ => failed.push(fan_name(fan.id)),
        }
    }
    if !submitted.is_empty() {
        settle(200);
    }
    for (id, code) in submitted {
        if confirm_mode(link, id, (current.code, current.fixed()), (code, false)).is_err() {
            failed.push(fan_name(id));
        }
    }
    failed
}

// A failed exchange might have taken effect. Restore only an attributable
// intermediate state on the same controller, source and physical fan.
fn restore_fixed(
    link: &mut Link,
    power: Power,
    from: Setting,
    to: Setting,
    index: usize,
) -> Result<()> {
    let fan = from.fans[index];
    let id = fan.id;
    ensure_power(link, power, from)?;
    ensure!(
        read_ids(link)? == from.fans.map(|x| x.id),
        "Fan list changed"
    );
    let now = read_mode(link, id)?;
    if now == (from.code, true) && read_byte(link, 0x81, id)? == fan.target {
        return Ok(());
    }
    ensure!(now == (to.code, to.fixed()), "Another mode was selected");
    if to.fixed() {
        ensure!(
            read_byte(link, 0x81, id)? == to.fans[index].target,
            "Fan speed changed"
        );
    }
    // Switching modes invalidates the previous RPM range. Return to
    // automatic control before considering any previous fixed speed.
    if now.0 != from.code {
        set_mode(link, id, from.code, false)?;
    }
    ensure!(
        limits(link)?.is_some_and(|v| v.allows(fan.target)),
        "Previous speed is outside the new range"
    );
    if !now.1 || now.0 != from.code {
        set_mode(link, id, from.code, true)?;
    }
    if let Err(e) = set_byte(link, 1, id, fan.target) {
        if read_mode(link, id)? == (from.code, true) {
            set_mode(link, id, from.code, false)?;
        }
        return Err(e);
    }
    Ok(())
}

// A controller that latches only a complete pair also needs a complete
// pair on rollback. Return to the original mode in Auto first, then
// require its actual limits and adapter before restoring fixed targets.
fn restore_group(link: &mut Link, power: Power, mut now: Setting, old: Setting) -> Result<()> {
    ensure!(
        now.adapter == old.adapter
            && now.battery == old.battery
            && now.max_fan == old.max_fan
            && now.adequate()
            && !now.battery,
        "Power or fan override changed"
    );
    if now.code != old.code {
        let mut auto = old;
        auto.set_rpm(0);
        apply_fans(link, power, now, auto, &mut [false; 4])?;
        now = read_with(link, power)?;
        ensure!(now == auto, "Original automatic fan settings changed");
    }
    ensure!(
        now == Setting {
            fans: now.fans,
            ..old
        } && now.limits.is_some_and(|limits| old
            .fans
            .iter()
            .all(|f| f.id == 0 || limits.allows(f.target))),
        "Cannot verify the previous speed range"
    );
    apply_fans(link, power, now, old, &mut [false; 4])
}

fn restore(link: &mut Link, power: Power, old: Setting, new: Setting, touched: [bool; 4]) -> usize {
    if old.fixed() {
        if old
            .fans
            .iter()
            .zip(touched)
            .all(|(f, sent)| f.id == 0 || sent)
        {
            // A lost final ACK may be followed by one delayed selector.
            // Retry only the observation, never the original write.
            let observed = read_with(link, power).or_else(|_| {
                settle(200);
                read_with(link, power)
            });
            if let Ok(now) = observed
                && now.code == new.code
                && now.fans == new.fans
            {
                if restore_group(link, power, now, old).is_ok()
                    || read_with(link, power).is_ok_and(|s| s == old)
                {
                    return 0;
                }
                return touched.into_iter().filter(|sent| *sent).count();
            }
        }
        return touched
            .into_iter()
            .enumerate()
            .rev()
            .filter(|&(i, changed)| changed && restore_fixed(link, power, old, new, i).is_err())
            .count();
    }
    return_auto(link, new, |link, i, fan| {
        if !touched[i] {
            return Ok(None);
        }
        ensure_power(link, power, old)?;
        ensure!(
            read_ids(link)? == old.fans.map(|f| f.id),
            "Fan list changed"
        );
        let mut now = read_mode(link, fan.id)?;
        if now == (old.code, false) {
            // A lost acknowledgement can coincide with a deferred commit.
            settle(200);
            now = read_mode(link, fan.id)?;
            if now == (old.code, false) {
                return Ok(None);
            }
        }
        ensure!(now == (new.code, new.fixed()), "Another mode was selected");
        Ok(Some(old.code))
    })
    .len()
}
const CHANGED: &str = "Fan settings changed. Refresh before applying this edit.";

// Adapter negotiation and firmware checks can outlast an external mode
// switch. Check the live selectors after those waits. Read the opposing
// level last so a switch to High cannot rely on a stale lower value.
fn confirm_levels(link: &mut Link, old: Setting, pair: [u8; 2], edited: usize) -> Result<()> {
    let ids = read_ids(link)?;
    ensure!(ids == old.fans.map(|f| f.id), CHANGED);
    for id in ids.into_iter().filter(|id| *id != 0) {
        ensure!(read_mode(link, id)? == (old.code, old.fixed()), CHANGED);
    }
    if supports_max_fan(old.pid) {
        ensure!(super::get_byte(link, 15)? & MAX_FAN == 0, CHANGED);
    }
    for i in [edited, 1 - edited] {
        ensure!(read_byte(link, 0x87, i as u8 + 1)? == pair[i], CHANGED);
    }
    Ok(())
}

fn change_with(link: &mut Link, power: Power, old: Setting, new: Setting) -> Result<()> {
    old.validate_change(new)?;
    ensure!(
        old.pid == link.pid && read_with(link, power)? == old,
        CHANGED
    );
    if old.max_fan != new.max_fan {
        // Read the whole shared byte on both sides of the final AC check.
        // Never replay this write or restore a stale copy of unrelated bits.
        let before = super::get_byte(link, 15).context("Could not read Max fan status")?;
        ensure_power(link, power, old)?;
        ensure!(
            before & MAX_FAN != 0 && super::get_byte(link, 15)? == before && !power()?,
            "Power controls changed. Refresh before turning off Max fan."
        );
        let after = before & !MAX_FAN;
        let unconfirmed = "Could not confirm Max fan was turned off. Refresh before trying again.";
        link.request(TX, 7, 15, 1, &[after]).context(unconfirmed)?;
        ensure!(
            super::get_byte(link, 15).context(unconfirmed)? == after
                && read_with(link, power).context(unconfirmed)? == new,
            "{unconfirmed}"
        );
        return Ok(());
    }
    if old.code == new.code && old.levels != new.levels {
        let a = old.levels.context("Read CPU and GPU levels")?;
        let b = new.levels.context("Select CPU or GPU level")?;
        let idx = usize::from(a[0] == b[0]);
        ensure_power(link, power, new)?;
        confirm_levels(link, old, a, idx)?;
        ensure!(!power()?, "Power source changed");
        set_byte(link, 7, idx as u8 + 1, b[idx])
            .context("Performance preset could not be confirmed. Refresh before trying again.")?;
        ensure!(
            read_with(link, power)? == new,
            "The system adjusted the performance preset. Refresh to see the current levels."
        );
        return Ok(());
    }
    let mut touched = [false; 4];
    if let Err(e) = apply_fans(link, power, old, new, &mut touched) {
        // The dedicated policy is the only owner allowed to enter
        // HyperBoost. Recovery from an interrupted session is one-way.
        if old.code == hyperboost::MODE {
            return Err(e.context("Check the fan settings and refresh the controller"));
        }
        let failures = restore(link, power, old, new, touched);
        if failures > 0 {
            bail!(
                "{e}. Could not confirm restoration on {failures} fan(s). Check power and refresh the controller immediately."
            )
        }
        return Err(e.context("Check the fan settings and refresh the controller"));
    }
    Ok(())
}

// A reviewed setting and an active curve both arrive here with a fresh
// matching baseline. Curves may have a different target for each fan.
fn apply_fans(
    link: &mut Link,
    power: Power,
    old: Setting,
    new: Setting,
    touched: &mut [bool; 4],
) -> Result<()> {
    apply_modes(link, power, old, new, touched)?;
    apply_targets(link, power, old, new, touched)?;
    let now = read_with(link, power)?;
    // A mode change updates its limits and presets, so the full setting
    // cannot be compared here. Still require a suitable adapter after
    // the last selector, including when no fixed speed was requested.
    ensure!(
        now.adequate() || (now.code == 0 && !now.fixed()),
        "The adapter no longer supplies the recommended power"
    );
    ensure!(
        now.code == new.code
            && now.fans == new.fans
            && now.battery == new.battery
            && (!new.fixed() || now == new),
        "Controller did not retain the requested fan settings"
    );
    Ok(())
}
pub fn change(link: &mut Link, old: Setting, new: Setting) -> Result<()> {
    change_with(link, source, old, new)
}

#[cfg(test)]
mod tests;
