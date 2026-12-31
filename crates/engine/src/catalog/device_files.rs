//! A proposed format with one file per device, see `docs/device-files.md`.
//! Only tests read it. Compare the files with the tables and the shared
//! connection rules without opening hardware or enabling a protocol.
use super::*;
use serde::{Deserialize, Deserializer, de::DeserializeOwned};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Device {
    format: u8,
    model: Id,
    name: String,
    kind: String,
    connections: Connections,
    #[serde(default)]
    features: Features,
    #[serde(default)]
    lighting: Lighting,
    /// Left out if nothing is recorded about onboard storage.
    memory: Option<Memory>,
    cooling: Option<Cooling>,
    #[serde(default)]
    quirks: Quirks,
    #[serde(default)]
    tests: Vec<Record>,
}

/// Four uppercase hexadecimal digits, as in the tables.
#[derive(Deserialize, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
#[serde(try_from = "String")]
struct Id(u16);
impl TryFrom<String> for Id {
    type Error = String;
    fn try_from(s: String) -> Result<Self, String> {
        match u16::from_str_radix(&s, 16) {
            Ok(id) if format!("{id:04X}") == s => Ok(Self(id)),
            _ => Err(format!("{s:?} is not an ID such as \"00AA\"")),
        }
    }
}

/// Says which part of the device answers a request. This is not a command.
#[derive(Deserialize, Clone, Copy)]
#[serde(try_from = "String")]
struct Transaction(u8);
impl TryFrom<String> for Transaction {
    type Error = String;
    fn try_from(s: String) -> Result<Self, String> {
        match u8::from_str_radix(&s, 16) {
            Ok(id @ (0 | 0x1f | 0x3f | 0x9f | 0xff)) if format!("{id:02X}") == s => Ok(Self(id)),
            _ => Err(format!("{s:?} is not a known transaction ID")),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Connections {
    built_in: Option<Connection>,
    cable: Option<Connection>,
    receiver: Option<Connection>,
    dock: Option<Connection>,
    hyperflux: Option<Connection>,
    bluetooth: Option<Connection>,
}
impl Connections {
    fn all(&self) -> impl Iterator<Item = (Via, &Connection)> {
        [
            (Via::BuiltIn, &self.built_in),
            (Via::Cable, &self.cable),
            (Via::Receiver, &self.receiver),
            (Via::Dock, &self.dock),
            (Via::Hyperflux, &self.hyperflux),
            (Via::Bluetooth, &self.bluetooth),
        ]
        .into_iter()
        .filter_map(|(via, c)| Some((via, c.as_ref()?)))
    }
}
#[derive(Deserialize, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
#[serde(rename_all = "snake_case")]
enum Via {
    BuiltIn,
    Cable,
    /// The receiver that comes with the device.
    Receiver,
    /// A dock or receiver that is a product of its own.
    Dock,
    /// The HyperFlux V2 mat. It has other limits than the docks.
    Hyperflux,
    Bluetooth,
}
impl Via {
    fn paired(self) -> bool {
        matches!(self, Self::Dock | Self::Hyperflux)
    }
}

/// One value for every connection, or one for each.
enum Per<T> {
    Same(T),
    Each(BTreeMap<Via, T>),
}
impl<T> Per<T> {
    fn on(&self, via: Via) -> Option<&T> {
        match self {
            Self::Same(value) => Some(value),
            Self::Each(each) => each.get(&via),
        }
    }
    /// A value for a connection without the feature is a mistake.
    fn check(&self, name: &str, offered: &BTreeSet<Via>, all: bool) -> Result<()> {
        if let Self::Each(each) = self {
            let named = each.keys().copied().collect::<BTreeSet<_>>();
            ensure!(
                named.is_subset(offered) && (!all || named == *offered),
                "{name} names {named:?}, but the connections are {offered:?}"
            );
        }
        Ok(())
    }
}
// Unlike an untagged enum, this keeps the parser's own error messages.
impl<'de, T: DeserializeOwned> Deserialize<'de> for Per<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let value = toml::Value::deserialize(d)?;
        if value.is_table() {
            value.try_into().map(Self::Each)
        } else {
            value.try_into().map(Self::Same)
        }
        .map_err(serde::de::Error::custom)
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Connection {
    id: Id,
    interface: Option<Interface>,
    /// The docks or receivers that can pair with this device.
    #[serde(default)]
    through: Vec<Id>,
    transaction_id: Option<Transaction>,
    #[serde(default)]
    gatt: BTreeMap<Gatt, Status>,
}

#[derive(Deserialize, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
enum Gatt {
    Battery,
    Sleep,
    LowBatteryWarning,
    DpiStages,
    Presets,
}

impl Gatt {
    fn feature(self) -> &'static str {
        match self {
            Self::Battery => "features.battery",
            Self::Sleep => "features.sleep",
            Self::LowBatteryWarning => "features.low_battery_warning",
            Self::DpiStages => "features.dpi_stages",
            Self::Presets => "lighting.presets",
        }
    }
}
#[derive(Deserialize)]
#[serde(untagged)]
enum Interface {
    Same(u8),
    Split(SplitInterface),
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SplitInterface {
    windows: u8,
    other: u8,
}

#[derive(Deserialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "snake_case")]
enum Status {
    /// Seen working on this model and connection. Needs a test record.
    Confirmed,
    /// Seen failing on this model and connection. Needs a test record.
    Broken,
    /// From a real source for this model, but nobody has shown it works.
    Known,
    /// Not backed by a source. The app must never send it.
    Guess,
    /// This connection does not offer the feature.
    None,
}
type Statuses = Per<Status>;

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Features {
    dpi: Option<Dpi>,
    dpi_stages: Option<Plain>,
    polling: Option<Polling>,
    battery: Option<Plain>,
    low_battery_warning: Option<Plain>,
    sleep: Option<Plain>,
    wheel: Option<Bare>,
    game_mode: Option<Bare>,
    switch_optimization: Option<Bare>,
    power_timers: Option<Plain>,
}
/// The code sets the transaction ID of these.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Bare {
    status: Statuses,
}
/// Uses the transaction ID of the connection unless it names another.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Plain {
    status: Statuses,
    transaction_id: Option<Per<Transaction>>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Dpi {
    status: Statuses,
    max: Per<u16>,
    transaction_id: Option<Per<Transaction>>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Polling {
    status: Statuses,
    protocol: Per<PollingProtocol>,
    /// Only fast polling has one.
    max: Option<Per<u16>>,
    /// A higher maximum from some firmware version of the device.
    #[serde(default)]
    newer_firmware: BTreeMap<Via, NewerFirmware>,
    transaction_id: Option<Per<Transaction>>,
}
#[derive(Deserialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "snake_case")]
enum PollingProtocol {
    Profile,
    Fast,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewerFirmware {
    from: [u8; 4],
    max: u16,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Lighting {
    chroma: Option<Plain>,
    brightness: Option<Brightness>,
    logo: Option<Logo>,
    map: Option<Map>,
    windows_lighting: Option<Bare>,
    smart_dimming: Option<SmartDimming>,
}
/// Several physical receivers can share a child ID. The firmware setting
/// can be available through just one of them.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SmartDimming {
    status: Statuses,
    #[serde(default)]
    through: Vec<Id>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Brightness {
    status: Statuses,
    protocol: Per<BrightnessProtocol>,
    lights: Option<Per<Vec<Light>>>,
    transaction_id: Option<Per<Transaction>>,
}
#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum BrightnessProtocol {
    Extended,
    Standard,
    Blade,
}
#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum Light {
    All = 0,
    Wheel = 1,
    Logo = 4,
    Backlight = 5,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Logo {
    status: Statuses,
    protocol: LogoProtocol,
}
#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum LogoProtocol {
    Blade,
}
/// Positions stay in `leds.tsv`. This names the keyboard layouts it covers.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Map {
    status: Statuses,
    layouts: Vec<u8>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Memory {
    status: Option<Statuses>,
    protocol: MemoryProtocol,
    #[serde(default)]
    profiles: u8,
    transaction_id: Option<Transaction>,
    #[serde(default)]
    switching: Vec<Switching>,
    #[serde(default)]
    actions: Vec<String>,
    source: String,
}
#[derive(Deserialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "snake_case")]
enum MemoryProtocol {
    None,
    Rz25,
}
#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum Switching {
    Up,
    Down,
    Next,
    Previous,
    Specific,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Cooling {
    status: Statuses,
    #[serde(default)]
    check_adapter: bool,
    modes: Vec<CoolingMode>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CoolingMode {
    name: String,
    code: u8,
    power: Power,
    /// Only if the mode has another number on battery.
    battery_code: Option<u8>,
    #[serde(default)]
    set_rpm: bool,
    #[serde(default)]
    set_levels: bool,
    #[serde(default)]
    cpu_boost: bool,
    rpm: Rpm,
    #[serde(default)]
    cooling_pad: bool,
}
#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum Power {
    Adapter,
    Battery,
    Both,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rpm {
    min: u16,
    default: u16,
    max: u16,
}

/// Exceptions that the code implements by name.
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Quirks {
    #[serde(default)]
    max_fan_switch: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    covers: Vec<String>,
    connection: Via,
    /// A successful test on one paired receiver cannot verify the others.
    through: Option<Id>,
    result: Outcome,
    by: String,
    app: String,
    os: String,
    firmware: Option<String>,
    date: String,
    how: String,
    /// What the app did unlike this file. Then the test proves nothing about
    /// the file, but it is still worth knowing.
    differs: Option<String>,
}
#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum Outcome {
    /// Used it and saw the result.
    Works,
    /// Only read from the device. Nothing was changed.
    Reads,
    Fails,
}

impl Device {
    fn parse(text: &str) -> Result<Self> {
        let device: Self = toml::from_str(text)?;
        device.check()?;
        Ok(device)
    }

    fn statuses(&self) -> BTreeMap<&'static str, &Statuses> {
        let mut all = BTreeMap::new();
        macro_rules! collect {
            ($($group:ident.$name:ident),*) => {$(
                if let Some(feature) = &self.$group.$name {
                    all.insert(
                        concat!(stringify!($group), ".", stringify!($name)),
                        &feature.status,
                    );
                }
            )*};
        }
        collect!(
            features.dpi,
            features.dpi_stages,
            features.polling,
            features.battery,
            features.low_battery_warning,
            features.sleep,
            features.wheel,
            features.game_mode,
            features.switch_optimization,
            features.power_timers,
            lighting.chroma,
            lighting.brightness,
            lighting.logo,
            lighting.map,
            lighting.windows_lighting,
            lighting.smart_dimming
        );
        if let Some(status) = self.memory.as_ref().and_then(|m| m.status.as_ref()) {
            all.insert("memory", status);
        }
        if let Some(cooling) = &self.cooling {
            all.insert("cooling", &cooling.status);
        }
        all
    }

    /// GATT controls have their own evidence and never inherit a USB setting.
    fn hid_connections(&self) -> BTreeSet<Via> {
        self.connections
            .all()
            .filter(|(via, c)| c.interface.is_some() || via.paired())
            .map(|(via, _)| via)
            .collect()
    }

    /// Whether the existing code implements the feature. A broken control
    /// still has a table entry. A guess can never supply one.
    fn offers(&self, name: &str, via: Via) -> bool {
        matches!(
            self.status(name, via),
            Some(Status::Known | Status::Confirmed | Status::Broken)
        )
    }

    fn status(&self, name: &str, via: Via) -> Option<Status> {
        if via == Via::Bluetooth {
            return self
                .connections
                .bluetooth
                .as_ref()?
                .gatt
                .iter()
                .find_map(|(cap, &s)| (cap.feature() == name).then_some(s));
        }
        if !self.hid_connections().contains(&via) {
            return None;
        }
        self.statuses().get(name)?.on(via).copied()
    }

    fn smart_dimming_on(&self, via: Via, through: Option<Id>) -> bool {
        self.offers("lighting.smart_dimming", via)
            && match through {
                None => !via.paired(),
                Some(id) => {
                    via.paired()
                        && self
                            .lighting
                            .smart_dimming
                            .as_ref()
                            .is_some_and(|feature| feature.through.contains(&id))
                        && self
                            .connections
                            .all()
                            .any(|(v, c)| v == via && c.through.contains(&id))
                }
            }
    }

    /// A shared maximum applies to fast links only. The same device may
    /// use profile polling or have no controls on another connection.
    fn fast_limit(&self, via: Via) -> Option<u16> {
        let p = self.features.polling.as_ref()?;
        if !self.offers("features.polling", via) || *p.protocol.on(via)? != PollingProtocol::Fast {
            return None;
        }
        p.max.as_ref()?.on(via).copied()
    }

    /// Values given per connection must fit the connections with the feature.
    fn check_values(&self) -> Result<()> {
        let live = self.hid_connections();
        let (f, l) = (&self.features, &self.lighting);
        let on = |name: &str| {
            live.iter()
                .copied()
                .filter(|&via| self.offers(name, via))
                .collect::<BTreeSet<_>>()
        };
        for (name, own) in [
            ("features.dpi", f.dpi.as_ref().map(|f| &f.transaction_id)),
            (
                "features.polling",
                f.polling.as_ref().map(|f| &f.transaction_id),
            ),
            (
                "lighting.brightness",
                l.brightness.as_ref().map(|f| &f.transaction_id),
            ),
        ]
        .into_iter()
        .chain(
            [
                ("features.dpi_stages", &f.dpi_stages),
                ("features.battery", &f.battery),
                ("features.low_battery_warning", &f.low_battery_warning),
                ("features.sleep", &f.sleep),
                ("features.power_timers", &f.power_timers),
                ("lighting.chroma", &l.chroma),
            ]
            .map(|(name, f)| (name, f.as_ref().map(|f| &f.transaction_id))),
        ) {
            if let Some(Some(own)) = own {
                own.check(name, &on(name), false)?;
            }
        }
        if let Some(dpi) = &f.dpi {
            dpi.max.check("dpi max", &on("features.dpi"), true)?;
        }
        if let Some(map) = &l.map {
            ensure!(
                !map.layouts.is_empty()
                    && map.layouts.iter().collect::<BTreeSet<_>>().len() == map.layouts.len(),
                "List each LED layout exactly once"
            );
        }
        if let Some(dimming) = &l.smart_dimming {
            let mut listed = 0;
            for (via, c) in self.connections.all().filter(|(v, _)| v.paired()) {
                let count = c
                    .through
                    .iter()
                    .filter(|id| dimming.through.contains(id))
                    .count();
                ensure!(
                    (count > 0) == self.offers("lighting.smart_dimming", via),
                    "Smart Dimming needs the exact receivers for {via:?}"
                );
                listed += count;
            }
            ensure!(
                listed == dimming.through.len(),
                "List each Smart Dimming receiver once and only if it can pair"
            );
        }
        if let Some(b) = &l.brightness {
            let on = on("lighting.brightness");
            b.protocol.check("brightness protocol", &on, true)?;
            if let Some(lights) = &b.lights {
                lights.check("brightness lights", &on, true)?;
            }
        }
        if let Some(p) = &f.polling {
            let on = on("features.polling");
            p.protocol.check("polling protocol", &on, true)?;
            let fast = on
                .into_iter()
                .filter(|&via| p.protocol.on(via) == Some(&PollingProtocol::Fast))
                .collect::<BTreeSet<_>>();
            ensure!(
                p.max.is_some() != fast.is_empty(),
                "Fast polling needs a maximum, profile polling has none"
            );
            if let Some(max) = &p.max {
                max.check("polling max", &fast, true)?;
            }
            for (via, newer) in &p.newer_firmware {
                ensure!(
                    newer.from != [0; 4] && newer.from != [255; 4],
                    "Invalid polling firmware threshold"
                );
                let max = p.max.as_ref().and_then(|m| m.on(*via));
                ensure!(
                    fast.contains(via) && max.is_some_and(|max| newer.max > *max),
                    "Newer firmware must raise the maximum of a fast connection"
                );
            }
        }
        Ok(())
    }

    /// What the newest test of a feature shows. A failure wins on one day.
    fn shown(&self, name: &str, via: Via, through: Option<Id>) -> Option<Status> {
        self.tests
            .iter()
            .filter(|r| {
                r.connection == via
                    && r.through == through
                    && r.differs.is_none()
                    && r.covers.iter().any(|n| n == name)
            })
            .filter_map(|r| match r.result {
                Outcome::Works => Some((&r.date, false)),
                Outcome::Fails => Some((&r.date, true)),
                Outcome::Reads => None,
            })
            .max()
            .map(|(_, failed)| {
                if failed {
                    Status::Broken
                } else {
                    Status::Confirmed
                }
            })
    }

    /// Grouped receivers need positive evidence for each path. Any verified
    /// failure prevents advertising the whole group as working.
    fn evidence(&self, name: &str, via: Via, c: &Connection) -> Option<Status> {
        if !via.paired() {
            return self.shown(name, via, None);
        }
        let mut confirmed = true;
        for &receiver in &c.through {
            match self.shown(name, via, Some(receiver)) {
                Some(Status::Broken) => return Some(Status::Broken),
                Some(Status::Confirmed) => (),
                _ => confirmed = false,
            }
        }
        confirmed.then_some(Status::Confirmed)
    }

    fn check(&self) -> Result<()> {
        ensure!(self.format == 1, "Unknown format {}", self.format);
        ensure!(
            self.connections.all().any(|(_, c)| c.id == self.model),
            "No connection has the model's own ID"
        );
        let mut paired = BTreeSet::new();
        for (via, c) in self.connections.all() {
            ensure!(
                if via == Via::Bluetooth {
                    c.interface.is_none()
                } else {
                    c.gatt.is_empty()
                },
                "Only Bluetooth uses GATT and it has no USB interface"
            );
            ensure!(
                c.interface.is_some() || via.paired() || c.transaction_id.is_none(),
                "{via:?} has a transaction ID but no interface"
            );
            // A dock passes requests on to the radio that the device's own
            // receiver uses too. The interface belongs to the dock.
            ensure!(
                via.paired() != c.through.is_empty()
                    && (!via.paired()
                        || c.interface.is_none()
                            && self.connections.receiver.as_ref().map(|r| r.id) == Some(c.id)),
                "Only a dock names what it goes through, and it uses the receiver's ID"
            );
            ensure!(
                c.through.iter().all(|id| paired.insert(*id)),
                "List each paired receiver once"
            );
            ensure!(
                via == Via::Bluetooth || (via == Via::BuiltIn) == (self.kind == "Laptop"),
                "Laptops are built_in, other devices are not"
            );
        }
        if let Some(m) = &self.memory {
            ensure!(
                (m.protocol == MemoryProtocol::None) == m.status.is_none(),
                "Onboard memory needs a status, unless there is none"
            );
            if m.protocol == MemoryProtocol::None {
                ensure!(
                    m.profiles == 0
                        && m.transaction_id.is_none()
                        && m.actions.is_empty()
                        && m.switching.is_empty(),
                    "A device without onboard memory cannot declare slots or actions"
                );
            } else {
                ensure!(
                    (1..=8).contains(&m.profiles) && m.transaction_id.is_some(),
                    "Onboard memory needs a transaction ID and a valid slot count"
                );
            }
            ensure!(
                !m.actions
                    .iter()
                    .any(|a| a.trim().is_empty() || a.contains(','))
                    && m.actions.iter().collect::<BTreeSet<_>>().len() == m.actions.len(),
                "List each action on its own and only once"
            );
        }
        let (live, statuses) = (self.hid_connections(), self.statuses());
        for r in &self.tests {
            ensure!(
                live.contains(&r.connection)
                    || r.connection == Via::Bluetooth
                        && self
                            .connections
                            .bluetooth
                            .as_ref()
                            .is_some_and(|c| !c.gatt.is_empty()),
                "A test names a connection without controls"
            );
            let (_, c) = self
                .connections
                .all()
                .find(|(via, _)| *via == r.connection)
                .context("Missing test connection")?;
            ensure!(
                match r.through {
                    Some(id) => c.through.contains(&id),
                    None => !r.connection.paired(),
                },
                "A paired test must name its receiver in through. Direct tests have none."
            );
            ensure!(is_date(&r.date), "Write a date as 2026-12-31");
            ensure!(
                !r.covers.is_empty()
                    && ![&r.by, &r.app, &r.os, &r.how]
                        .into_iter()
                        .chain(&r.firmware)
                        .chain(&r.differs)
                        .any(|s| s.trim().is_empty()),
                "A test needs a person, an app, a system, a description and what it covers"
            );
            for name in &r.covers {
                ensure!(
                    self.status(name, r.connection)
                        .is_some_and(|s| s != Status::None),
                    "A test covers {name}, which this connection does not have"
                );
                if name == "lighting.smart_dimming" && r.connection.paired() {
                    ensure!(
                        self.smart_dimming_on(r.connection, r.through),
                        "A Smart Dimming test must name a supported receiver"
                    );
                }
            }
        }
        let validate = |name: &str, status: Status, via: Via, c: &Connection| -> Result<()> {
            let shown = self.evidence(name, via, c);
            ensure!(
                match status {
                    Status::Confirmed | Status::Broken => shown == Some(status),
                    Status::Known | Status::Guess | Status::None => shown.is_none(),
                },
                "{name} is {status:?} on {via:?}, but its tests show {shown:?}"
            );

            Ok(())
        };
        if let Some(c) = &self.connections.bluetooth {
            for (cap, &status) in &c.gatt {
                validate(cap.feature(), status, Via::Bluetooth, c)?;
            }
        }
        for (name, status) in statuses {
            status.check(name, &live, true)?;
            for (via, c) in self.connections.all().filter(|(v, _)| live.contains(v)) {
                validate(name, *status.on(via).context("Missing status")?, via, c)?;
            }
        }
        self.check_values()
    }

    /// The lines of `catalog.tsv` for this device, ordered by ID. The table
    /// has no lines for docks, which reuse the line of the receiver.
    fn catalog(&self) -> Result<Vec<String>> {
        let mut rows = self
            .connections
            .all()
            .filter(|(via, _)| !via.paired())
            .map(|(via, c)| self.catalog_row(via, c))
            .collect::<Result<Vec<_>>>()?;
        rows.sort();
        Ok(rows)
    }

    fn catalog_row(&self, via: Via, c: &Connection) -> Result<String> {
        let variant = match via {
            Via::BuiltIn | Via::Cable => "Main",
            Via::Receiver => "Receiver",
            Via::Bluetooth => "BLE",
            Via::Dock | Via::Hyperflux => bail!("The table has no lines for docks"),
        };
        let (id, model) = (c.id.0, self.model.0);
        let start = format!("{id:04X}\t{model:04X}\t{variant}\t{}", self.kind);
        let interface = match &c.interface {
            None => {
                let features = [
                    (Gatt::Battery, "ble-battery"),
                    (Gatt::Sleep, "ble-sleep"),
                    (Gatt::LowBatteryWarning, "ble-threshold"),
                    (Gatt::DpiStages, "ble-stages"),
                    (Gatt::Presets, "ble-presets"),
                ];
                let option = features
                    .into_iter()
                    .filter_map(|(field, op)| self.offers(field.feature(), via).then_some(op))
                    .collect::<Vec<_>>()
                    .join(",");
                let option = if option.is_empty() { "-" } else { &option };
                return Ok(format!(
                    "{start}\t-\t0\t-\t-\t-\t-\t{option}\t{}",
                    self.name
                ));
            }
            Some(Interface::Same(n)) => n.to_string(),
            Some(Interface::Split(s)) => format!("{}/{}", s.other, s.windows),
        };
        let controls = self.controls(via, c, None)?;
        Ok(format!("{start}\t{interface}\t{controls}\t{}", self.name))
    }

    /// A dock routes the same controls as the receiver, with specific
    /// overrides in the shared protocols. Compare all columns, including
    /// controls which aren't printed separately in the catalog.
    fn controls(&self, via: Via, c: &Connection, master: Option<u16>) -> Result<String> {
        let tx = |own: &Option<Per<Transaction>>| -> Result<String> {
            let id = own.as_ref().and_then(|own| own.on(via));
            let id = id.copied().or(c.transaction_id);
            let id = id.context("A feature needs the connection's transaction ID")?;
            Ok(format!("{:02X}", id.0))
        };
        let offers = |name| self.offers(name, via);
        let plain = |name, f: &Option<Plain>| {
            f.as_ref()
                .filter(|_| offers(name))
                .map(|f| tx(&f.transaction_id))
                .transpose()
        };
        let (f, l) = (&self.features, &self.lighting);

        let mut lights = vec![];
        let mut options = vec![];
        if let Some(b) = &l.brightness
            && offers("lighting.brightness")
        {
            let named = b.lights.as_ref().and_then(|l| l.on(via));
            let named = named.map(Vec::as_slice).unwrap_or_default();
            let code = match b.protocol.on(via).context("No brightness protocol")? {
                BrightnessProtocol::Extended => "E",
                BrightnessProtocol::Standard => "S",
                BrightnessProtocol::Blade => {
                    ensure!(
                        named.is_empty() && b.transaction_id.is_none(),
                        "The code sets the light and transaction ID of a Blade"
                    );
                    options.push("blade".to_owned());
                    ""
                }
            };
            ensure!(
                code.is_empty() || !named.is_empty(),
                "Name the lights with a brightness"
            );
            for &light in named {
                let tx = tx(&b.transaction_id)?;
                lights.push(format!("{code}{tx}{:02X}", light as u8));
            }
        }
        if let Some(logo) = &l.logo
            && offers("lighting.logo")
        {
            options.push(match logo.protocol {
                LogoProtocol::Blade => "logo".into(),
            });
        }
        let (max, primary) = if let Some(dpi) = &f.dpi
            && offers("features.dpi")
        {
            let max = dpi.max.on(via).context("No DPI maximum")?;
            (*max, tx(&dpi.transaction_id)?)
        } else {
            ensure!(lights.len() <= 1, "Only mice have several lights");
            (0, lights.pop().unwrap_or("-".into()))
        };
        let polling = match (
            master.and_then(|id| polling::paired_mouse(c.id.0, id, false, None)),
            &f.polling,
        ) {
            (Some(Control::FastPolling { tx, max, .. }), _) => format!("{tx:02X}/{max}"),
            (None, Some(p)) if offers("features.polling") => {
                let tx = tx(&p.transaction_id)?;
                match p.protocol.on(via).context("No polling protocol")? {
                    PollingProtocol::Profile => format!("P{tx}"),
                    // One line serves the receiver and the docks, so it has
                    // the highest rate of them. The code lowers it again.
                    PollingProtocol::Fast => {
                        let max = self
                            .connections
                            .all()
                            .filter(|(_, other)| other.id == c.id)
                            .filter_map(|(via, _)| self.fast_limit(via))
                            .max()
                            .context("No polling maximum")?;
                        format!("{tx}/{max}")
                    }
                }
            }
            _ => "-".into(),
        };
        if offers("features.game_mode") {
            options.push("game".into());
        }
        if offers("features.switch_optimization") {
            options.push("switches".into());
        }
        for (option, name, feature) in [
            ("timers", "features.power_timers", &f.power_timers),
            ("stages", "features.dpi_stages", &f.dpi_stages),
            ("sleep", "features.sleep", &f.sleep),
            (
                "threshold",
                "features.low_battery_warning",
                &f.low_battery_warning,
            ),
        ] {
            let Some(mut address) = plain(name, feature)? else {
                continue;
            };
            if option == "threshold"
                && let Some(dock) = master
            {
                let link = Link {
                    pid: c.id.0,
                    io: Box::new(NoTraffic(Some(dock))),
                };
                let (get, set) =
                    power::threshold_transactions(&link, u8::from_str_radix(&address, 16)?)?;
                ensure!(
                    get == set,
                    "Separate read and write addresses need their own fields"
                );
                address = format!("{get:02X}");
            }
            options.push(format!("{option}={address}"));
        }
        if offers("features.wheel") {
            options.push("scroll".into());
        }
        options.extend(lights.iter().map(|code| format!("led={code}")));
        // The catalog records a protocol once per child PID even if only a
        // dock provides it. Check the individual routes separately below.
        if !via.paired()
            && master.is_none()
            && self
                .connections
                .all()
                .any(|(v, other)| other.id == c.id && self.offers("lighting.smart_dimming", v))
        {
            options.push("smart-dim".into());
        }
        if options.is_empty() {
            options.push("-".into());
        }
        Ok(format!(
            "{max}\t{primary}\t{polling}\t{}\t{}\t{}",
            plain("features.battery", &f.battery)?.unwrap_or("-".into()),
            plain("lighting.chroma", &l.chroma)?.unwrap_or("-".into()),
            options.join(","),
        ))
    }

    fn check_paired(&self, via: Via, c: &Connection, dock: u16) -> Result<()> {
        ensure!(
            self.smart_dimming_on(via, Some(Id(dock)))
                == smart_dimming::available(c.id.0, Some(dock)),
            "Smart Dimming differs on {via:?} via {dock:04X}"
        );
        let receiver = self
            .connections
            .receiver
            .as_ref()
            .context("Missing receiver")?;
        let expected = self.controls(Via::Receiver, receiver, Some(dock))?;
        let actual = self.controls(via, c, None)?;
        ensure!(
            expected == actual,
            "{via:?} via {dock:04X} has {actual:?}, expected {expected:?}"
        );
        Ok(())
    }

    /// The line of `onboard.tsv` for this model.
    fn onboard(&self) -> Option<String> {
        let m = self.memory.as_ref()?;
        let list = |s: String| if s.is_empty() { "-".into() } else { s };
        let protocol = match m.protocol {
            MemoryProtocol::None => "none",
            MemoryProtocol::Rz25 => "rz25",
        };
        let switching = m
            .switching
            .iter()
            .map(|s| match s {
                Switching::Up => 'U',
                Switching::Down => 'D',
                Switching::Next => 'N',
                Switching::Previous => 'P',
                Switching::Specific => 'S',
            })
            .collect();
        Some(format!(
            "{:04X}\t{protocol}\t{}\t{}\t{}\t{}\t{}",
            self.model.0,
            m.profiles,
            m.transaction_id
                .map_or("-".into(), |id| format!("{:02X}", id.0)),
            list(switching),
            list(m.actions.join(",")),
            m.source
        ))
    }

    /// The lines of `cooling.tsv` for this model.
    fn cooling(&self) -> Result<Vec<String>> {
        let Some(cooling) = &self.cooling else {
            return Ok(vec![]);
        };
        let hundreds = |rpm: u16| {
            ensure!(rpm.is_multiple_of(100), "Fan speeds go in steps of 100 RPM");
            Ok(rpm / 100)
        };
        let row = |m: &CoolingMode| {
            let name = match m.name.as_str() {
                "HyperBoost" => "Hyperboost",
                "Hyperboost" => bail!("Write HyperBoost, as the app does"),
                name => name,
            };
            let power = match (m.power, m.battery_code) {
                (Power::Adapter, None) => "AC",
                (Power::Battery, None) => "DC",
                (Power::Both, None) => "Both",
                (Power::Both, Some(6)) => "DC6",
                _ => bail!("Unexpected battery code"),
            };
            let mut flags = [
                (m.set_levels, "levels"),
                (m.cpu_boost, "cpu-boost"),
                (m.set_rpm, "fixed"),
                (m.cooling_pad, "pad"),
                (cooling.check_adapter, "adapter"),
            ]
            .into_iter()
            .filter_map(|(set, name)| set.then_some(name))
            .collect::<Vec<_>>();
            if flags.is_empty() {
                flags.push("-");
            }
            Ok(format!(
                "{:04X}\t{name}\t{}\t{power}\t{}\t{}\t{}\t{}",
                self.model.0,
                m.code,
                hundreds(m.rpm.min)?,
                hundreds(m.rpm.default)?,
                hundreds(m.rpm.max)?,
                flags.join(",")
            ))
        };
        cooling.modes.iter().map(row).collect()
    }
}

fn is_date(s: &str) -> bool {
    s.len() == 10
        && s.parse::<toml::value::Datetime>().is_ok_and(|value| {
            value
                .date
                .is_some_and(|date| (2020..=2099).contains(&date.year))
                && value.time.is_none()
        })
}

struct ModelFile {
    name: String,
    text: String,
    device: Device,
}

// Read each file once, including the fixtures for the rejection tests.
// The model ID is stable even if a contributor renames a file.
static FILES: LazyLock<BTreeMap<Id, ModelFile>> = LazyLock::new(|| {
    // A cross-built test binary can run on a host where the build-time
    // absolute path does not exist. Honor the test runner's crate path.
    let root =
        std::env::var_os("CARGO_MANIFEST_DIR").unwrap_or_else(|| env!("CARGO_MANIFEST_DIR").into());
    let folder = Path::new(&root).join("../../devices/models");
    assert!(
        folder.symlink_metadata().is_ok_and(|m| m.is_dir()),
        "Missing device model directory {}",
        folder.display()
    );
    let mut files = BTreeMap::new();
    for entry in std::fs::read_dir(folder).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().into_string().unwrap();
        assert!(
            entry.file_type().unwrap().is_file(),
            "{name} is not a regular file"
        );
        assert!(name.ends_with(".toml"), "{name} is not a device file");
        let text = std::fs::read_to_string(entry.path()).unwrap();
        let device = Device::parse(&text).unwrap_or_else(|e| panic!("{name}: {e:#}"));
        let id = device.model;
        let file = ModelFile { name, text, device };
        if let Some(other) = files.insert(id, file) {
            panic!(
                "{} and {} describe the same model",
                other.name, files[&id].name
            );
        }
    }
    files
});

fn files() -> impl Iterator<Item = (&'static str, &'static Device)> {
    FILES.values().map(|f| (f.name.as_str(), &f.device))
}

fn fixture(id: u16) -> &'static str {
    &FILES[&Id(id)].text
}

/// Every line of a table whose column holds this ID.
fn lines(table: &str, column: usize, id: Id) -> Vec<String> {
    let id = format!("{:04X}", id.0);
    table
        .lines()
        .filter(|l| !l.starts_with('#') && l.split('\t').nth(column) == Some(&id))
        .map(str::to_owned)
        .collect()
}

#[test]
fn device_files_say_exactly_what_the_tables_say() {
    for id in [0xaa, 0x226, 0x29f, 0x2d7] {
        assert!(FILES.contains_key(&Id(id)), "Missing example {id:04X}");
    }
    for (name, d) in files() {
        let table = include_str!("../../../../devices/catalog.tsv");
        assert_eq!(d.catalog().unwrap(), lines(table, 1, d.model), "{name}");
        let table = include_str!("../../../../devices/onboard.tsv");
        let onboard = Vec::from_iter(d.onboard());
        assert_eq!(onboard, lines(table, 0, d.model), "{name}");
        let table = include_str!("../../../../devices/cooling.tsv");
        assert_eq!(d.cooling().unwrap(), lines(table, 0, d.model), "{name}");
    }
}

#[test]
fn device_files_match_the_led_maps_and_shared_data() {
    for (name, d) in files() {
        let id = d.model.0;
        let layouts = crate::studio::layout::variants(id).map(|(layout, _)| layout);
        assert_eq!(
            layouts.collect::<BTreeSet<_>>(),
            d.lighting
                .map
                .as_ref()
                .map(|m| m.layouts.iter().copied().collect())
                .unwrap_or_default(),
            "{name}"
        );
        // Key positions, default assignments and settings pages stay in the
        // shared tables, which are looked up by model.
        let buttons = &PRODUCTS[&id].layout().buttons;
        assert!(
            buttons
                .iter()
                .any(|b| crate::product::defaults::menu(id, &b.id).is_some()),
            "{name}"
        );
        assert!(!crate::panels::for_tab(id, "Lighting").is_empty(), "{name}");
        // The format has no field for a stock fan curve yet.
        for mode in 0..=u8::MAX {
            assert!(
                system::cooling::profile::factory(id, mode).is_none(),
                "{name} cannot show its fan curve"
            );
        }
    }
}

#[test]
fn device_file_quirks_match_the_code() {
    for (name, d) in files() {
        assert_eq!(
            d.quirks.max_fan_switch,
            system::cooling::supports_max_fan(d.model.0),
            "{name}"
        );
    }
}

/// A direct or paired device. Nothing here may send a request.
struct NoTraffic(Option<u16>);
impl crate::link::Transport for NoTraffic {
    fn paired_receiver(&self) -> Option<(u16, bool)> {
        self.0.map(|id| (id, false))
    }
    fn send(&mut self, _: &[u8; 90]) -> Result<()> {
        panic!("Sent a request")
    }
    fn recv(&mut self) -> Result<[u8; 90]> {
        panic!("Read a reply")
    }
}

/// The table has one line for a device's receiver and all docks. What
/// differs between them is in code, and the files must agree with that.
#[test]
fn device_files_match_the_code_on_every_connection() {
    for (name, d) in files() {
        let polling = d.features.polling.as_ref();
        for (via, c) in d.connections.all() {
            let id = c.id.0;
            let at = format!("{name} {via:?}");
            assert_eq!(d.offers("memory", via), onboard::spec(id).is_some(), "{at}");
            assert_eq!(
                d.offers("cooling", via),
                !system::cooling::modes(id).is_empty(),
                "{at}"
            );
            assert_eq!(
                d.offers("lighting.map", via),
                PRODUCTS[&id].interface.is_some()
                    && crate::studio::layout::variants(d.model.0).next().is_some(),
                "{at}"
            );
            // Windows can only take over the lighting of a direct connection.
            assert_eq!(
                d.offers("lighting.windows_lighting", via),
                !via.paired() && dynamic_lighting::address(id).is_some(),
                "{at}"
            );
            let through = if via.paired() {
                c.through.iter().map(|r| Some(r.0)).collect()
            } else {
                assert_eq!(
                    d.smart_dimming_on(via, None),
                    smart_dimming::available(id, None),
                    "{at}"
                );
                vec![None]
            };
            for dock in through {
                let at = format!("{at} {dock:04X?}");
                let table = PRODUCTS[&id].controls.iter().copied().find(|c| {
                    matches!(c, Control::ProfilePolling(_) | Control::FastPolling { .. })
                });
                let with = |firmware| {
                    dock.and_then(|dock| polling::paired_mouse(id, dock, false, firmware))
                        .or(table)
                };
                let rate = |control| match control {
                    Some(Control::FastPolling { max, .. }) => {
                        Some(max.min(polling::limit(id, dock, false)))
                    }
                    _ => None,
                };
                let file = d.fast_limit(via);
                assert_eq!(rate(with(None)), file, "{at}");
                assert_eq!(
                    with(None).is_some(),
                    d.offers("features.polling", via),
                    "{at}"
                );
                match polling.and_then(|p| p.newer_firmware.get(&via)) {
                    None => assert_eq!(rate(with(Some([254; 4]))), file, "{at}"),
                    Some(newer) => {
                        let version = u32::from_be_bytes(newer.from);
                        let older = (version - 1).to_be_bytes();
                        assert_eq!(rate(with(Some(older))), file, "{at}");
                        assert_eq!(rate(with(Some(newer.from))), Some(newer.max), "{at}");
                    }
                }
                if let Some(dock) = dock {
                    d.check_paired(via, c, dock)
                        .unwrap_or_else(|e| panic!("{name}: {e:#}"));
                }
            }
        }
        // Every dock that can pair is listed, and under the right name.
        if let Some(receiver) = &d.connections.receiver {
            let listed = |c: &Option<Connection>| {
                let ids = c.iter().flat_map(|c| &c.through).map(|r| r.0);
                ids.collect::<BTreeSet<_>>()
            };
            let (mats, others) = crate::pairing::RECEIVERS
                .iter()
                .map(|r| r.0)
                .filter(|&r| crate::pairing::supports(r, receiver.id.0))
                .partition::<BTreeSet<_>, _>(|&r| r == 0xcf);
            assert_eq!(listed(&d.connections.dock), others, "{name}");
            assert_eq!(listed(&d.connections.hyperflux), mats, "{name}");
        }
    }
}

#[test]
fn gatt_never_inherits_usb_features_or_evidence() -> Result<()> {
    let sample = fixture(0xaa);
    let battery = r#", gatt = { battery = "known", sleep = "known", low_battery_warning = "known", dpi_stages = "known" }"#;
    assert!(sample.contains(battery));
    let d = Device::parse(sample)?;
    for name in [
        "features.battery",
        "features.sleep",
        "features.low_battery_warning",
        "features.dpi_stages",
    ] {
        assert!(d.offers(name, Via::Bluetooth));
    }
    assert!(!d.offers("features.polling", Via::Bluetooth));
    let id_only = Device::parse(&sample.replace(battery, ""))?;
    assert!(!id_only.offers("features.battery", Via::Bluetooth));
    assert!(!id_only.offers("features.sleep", Via::Bluetooth));
    assert!(!id_only.offers("features.low_battery_warning", Via::Bluetooth));
    assert!(!id_only.offers("features.dpi_stages", Via::Bluetooth));
    assert!(id_only.offers("features.battery", Via::Receiver));
    for invalid in [
        sample.replace(battery, r#", gatt = { battery = "confirmed" }"#),
        sample.replace(battery, r#", gatt = { polling = "known" }"#),
        sample.replace(battery, ", interface = 1"),
        sample.replace("cable = {", r#"cable = { gatt = { battery = "known" },"#),
    ] {
        assert!(Device::parse(&invalid).is_err());
    }
    Ok(())
}

#[test]
fn a_connection_can_lack_a_feature_or_have_its_own_settings() {
    let mouse = fixture(0xaa);
    let edit = |from: &str, to: &str| {
        assert!(mouse.contains(from), "{from}");
        Device::parse(&mouse.replacen(from, to, 1)).map(|d| d.catalog().unwrap())
    };
    let columns = |row: &str| row.split('\t').map(str::to_owned).collect::<Vec<_>>();
    let rows = edit(
        r#"battery = { status = "known" }"#,
        r#"battery = { status = { cable = "none", receiver = "known", dock = "known", hyperflux = "known" } }"#,
    )
    .unwrap();
    assert_eq!(columns(&rows[0])[8], "-", "No battery reading on a cable");
    assert_eq!(columns(&rows[1])[8], "1F");
    let rows = edit(
        "max = 30000",
        "max = { cable = 30000, receiver = 20000, dock = 20000, hyperflux = 20000 }",
    )
    .unwrap();
    assert_eq!(columns(&rows[0])[5], "30000");
    assert_eq!(columns(&rows[1])[5], "20000");
    let error = edit("max = 30000", "max = { cable = 30000 }").unwrap_err();
    assert!(error.to_string().contains("dpi max names"), "{error}");
    let d = Device::parse(&mouse.replace("max = { dock = 4000 }", "max = 4000")).unwrap();
    assert_eq!(d.fast_limit(Via::Dock), Some(4000));
    assert_eq!(d.fast_limit(Via::Receiver), None);
    assert_eq!(d.fast_limit(Via::Bluetooth), None);
    assert_eq!(
        d.catalog().unwrap(),
        lines(include_str!("../../../../devices/catalog.tsv"), 1, d.model)
    );
}

#[test]
fn device_files_with_mistakes_are_refused() {
    let mouse = fixture(0xaa);
    let laptop = fixture(0x29f);
    let keyboard = fixture(0x226);
    let dpi = r#"["features.dpi"]"#;
    for (good, from, to, message) in [
        (mouse, "max = 30000", "maximum = 30000", "unknown field"),
        (mouse, "dpi_stages = {", "dpi_steps = {", "unknown field"),
        (
            mouse,
            r#"dpi_stages = "known""#,
            r#"dpi_steps = "known""#,
            "unknown variant",
        ),
        (mouse, r#""profile""#, r#""turbo""#, "unknown variant"),
        (mouse, r#""rz25""#, r#""rz52""#, "unknown variant"),
        (
            mouse,
            r#"wheel = { status = "known" }"#,
            "wheel = {}",
            "missing field",
        ),
        (mouse, r#"id = "00AB""#, r#"id = "AB""#, "is not an ID"),
        (mouse, r#"= "FF""#, r#"= "42""#, "known transaction ID"),
        (
            mouse,
            r#"model = "00AA""#,
            r#"model = "00AF""#,
            "model's own ID",
        ),
        (mouse, "format = 1", "format = 2", "Unknown format"),
        (mouse, r#""CycleDown", ""#, r#""CycleDown,"#, "each action"),
        (keyboard, "cable = {", "built_in = {", "built_in"),
        // A status can neither exceed nor hide what the tests show.
        (
            mouse,
            r#"cable = "known""#,
            r#"cable = "confirmed""#,
            "show None",
        ),
        (mouse, r#"cable = "known", "#, "", "names {Receiver"),
        (
            mouse,
            r#"dock = "fast""#,
            r#"dock = "profile""#,
            "needs a maximum",
        ),
        (mouse, "max = 8000", "max = 2000", "must raise the maximum"),
        (mouse, r#", through = ["00CF"]"#, "", "Only a dock"),
        (
            mouse,
            r#"receiver = "confirmed""#,
            r#"receiver = "guess""#,
            "Some(Confirmed)",
        ),
        (
            mouse,
            r#"receiver = "confirmed""#,
            r#"receiver = "none""#,
            "this connection does not have",
        ),
        (
            mouse,
            r#"result = "works""#,
            r#"result = "reads""#,
            "show None",
        ),
        (
            mouse,
            r#"result = "works""#,
            r#"result = "fails""#,
            "Some(Broken)",
        ),
        (
            laptop,
            r#"status = "known""#,
            r#"status = "broken""#,
            "show None",
        ),
        (
            mouse,
            r#"connection = "receiver""#,
            r#"connection = "bluetooth""#,
            "features.dpi, which this connection does not have",
        ),
        (mouse, dpi, r#"["features.game_mode"]"#, "does not have"),
        (mouse, dpi, "[]", "what it covers"),
        (mouse, "2026-12-20", "2026-20-12", "Write a date"),
        (mouse, "2026-12-20", "2026-02-29", "Write a date"),
        (mouse, "2026-12-20", "2026-04-31", "Write a date"),
        (
            mouse,
            "from = [2, 0, 2, 0]",
            "from = [0, 0, 0, 0]",
            "firmware threshold",
        ),
        (
            mouse,
            "from = [2, 0, 2, 0]",
            "from = [255, 255, 255, 255]",
            "firmware threshold",
        ),
        (mouse, "layouts = [0]", "layouts = [0, 0]", "LED layout"),
        (
            mouse,
            r#"["00CF"]"#,
            r#"["00CF", "00CF"]"#,
            "paired receiver once",
        ),
        (mouse, r#"["00CF"]"#, r#"["00F1"]"#, "paired receiver once"),
        (mouse, "profiles = 5", "profiles = 0", "slot count"),
        (
            mouse,
            r#"connection = "receiver""#,
            "connection = \"dock\"",
            "name its receiver",
        ),
        (
            mouse,
            r#"connection = "receiver""#,
            "connection = \"receiver\"\nthrough = \"00F1\"",
            "Direct tests",
        ),
        (
            mouse,
            r#"connection = "receiver""#,
            "connection = \"dock\"\nthrough = \"00CF\"",
            "name its receiver",
        ),
    ] {
        assert!(good.contains(from), "{from}");
        let error = match Device::parse(&good.replacen(from, to, 1)) {
            Ok(_) => panic!("Accepted {to}"),
            Err(e) => format!("{e:#}"),
        };
        assert!(error.contains(message), "{to}: {error}");
    }
}

#[test]
fn a_dock_cannot_invent_controls_or_change_their_addresses() -> Result<()> {
    let mouse = fixture(0xaa);
    for (from, to) in [
        (
            "max = 30000",
            "max = { cable = 30000, receiver = 30000, dock = 20000, hyperflux = 30000 }",
        ),
        (
            r#"battery = { status = "known" }"#,
            r#"battery = { status = { cable = "known", receiver = "known", dock = "none", hyperflux = "known" } }"#,
        ),
        (
            r#"wheel = { status = "known" }"#,
            r#"wheel = { status = { cable = "known", receiver = "known", dock = "guess", hyperflux = "known" } }"#,
        ),
        (
            r#"lights = ["all", "logo", "wheel"]"#,
            r#"lights = ["all", "logo", "wheel"], transaction_id = { dock = "FF" }"#,
        ),
        (
            r#"max = { dock = 4000 }"#,
            "max = { dock = 4000 }\ntransaction_id = { dock = \"3F\" }",
        ),
        (r#"receiver = "FF""#, r#"receiver = "FF", dock = "FF""#),
    ] {
        let d = Device::parse(&mouse.replacen(from, to, 1))?;
        let dock = d.connections.dock.as_ref().unwrap();
        assert!(
            d.check_paired(Via::Dock, dock, 0xf1).is_err(),
            "Accepted {to}"
        );
        let mat = d.connections.hyperflux.as_ref().unwrap();
        d.check_paired(Via::Hyperflux, mat, 0xcf)?;
    }
    Ok(())
}

#[test]
fn smart_dimming_evidence_does_not_follow_the_shared_mouse_id() -> Result<()> {
    let text = fixture(0xaa);
    let d = Device::parse(text)?;
    let name = "lighting.smart_dimming";
    let dock = d.connections.dock.as_ref().unwrap();
    assert_eq!(d.shown(name, Via::Cable, None), Some(Status::Confirmed));
    assert_eq!(
        d.shown(name, Via::Dock, Some(Id(0xa4))),
        Some(Status::Confirmed)
    );
    assert_eq!(d.evidence(name, Via::Dock, dock), None);
    assert_eq!(d.statuses()[name].on(Via::Dock), Some(&Status::Known));
    assert!(d.smart_dimming_on(Via::Cable, None));
    assert!(d.smart_dimming_on(Via::Dock, Some(Id(0xa4))));
    for (via, pid, through) in [
        (Via::Receiver, 0xab, None),
        (Via::Bluetooth, 0xac, None),
        (Via::Dock, 0xab, Some(0xf1)),
        (Via::Dock, 0xab, Some(0xb3)),
        (Via::Hyperflux, 0xab, Some(0xcf)),
    ] {
        assert!(!d.smart_dimming_on(via, through.map(Id)));
        assert_eq!(d.shown(name, via, through.map(Id)), None);
        let mut link = Link {
            pid,
            io: Box::new(NoTraffic(through)),
        };
        assert!(smart_dimming::read(&mut link).is_err());
        assert!(smart_dimming::Review::read(&mut link).is_err());
    }
    // Neither a misattributed test nor a broader declaration can grant
    // another receiver access to the active-slot command.
    let wrong = text.replace(r#"through = "00A4""#, r#"through = "00F1""#);
    assert!(Device::parse(&wrong).is_err());
    let extra = text.replace(r#"through = ["00A4"]"#, r#"through = ["00A4", "00F1"]"#);
    let extra = Device::parse(&extra)?;
    assert!(extra.check_paired(Via::Dock, dock, 0xf1).is_err());
    Ok(())
}

#[test]
fn evidence_tracks_the_physical_receiver_and_the_tested_control() -> Result<()> {
    let mouse = fixture(0xaa);
    let record = |through: &str, result: &str| {
        format!(
            r#"
[[tests]]
covers = ["features.dpi"]
connection = "dock"
through = "{through}"
result = "{result}"
by = "tester"
app = "UnSynapsed"
os = "Windows"
date = "2024-02-29"
how = "Compared both live axes"
"#
        )
    };
    let one = format!("{mouse}{}", record("00A4", "works"));
    Device::parse(&one)?;
    let confirmed = one.replacen(r#"dock = "known""#, r#"dock = "confirmed""#, 1);
    assert!(Device::parse(&confirmed).is_err());
    let all = confirmed + &record("00F1", "works") + &record("00B3", "works");
    Device::parse(&all)?;
    // A later read cannot prove that a write succeeded. A same-day
    // conflicting result still has to be recorded as a failure.
    let later_read = record("00A4", "reads").replace("2024-02-29", "2024-03-01");
    let conflict = all + &record("00A4", "fails") + &later_read;
    assert!(Device::parse(&conflict).is_err());
    Device::parse(&conflict.replacen(r#"dock = "confirmed""#, r#"dock = "broken""#, 1))?;
    let unsupported = record("00A4", "reads").replace("features.dpi", "lighting.windows_lighting");
    assert!(Device::parse(&format!("{mouse}{unsupported}")).is_err());
    Ok(())
}
