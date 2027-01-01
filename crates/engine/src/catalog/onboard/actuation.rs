//! Per-switch actuation on analog layouts. Switch IDs
//! refer to the physical board, even when its output has been remapped.
//! Never use firmware's all-keys ID. A recorded edit lists each switch.
use super::{Link, PRODUCTS, Product, active, active_key, buttons, keymap, spec};
use crate::product::{Input, Preference, Preferences};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub mod behavior;
mod diagnostic;
pub(in crate::catalog) use diagnostic::summary;
pub mod gaming;
mod legacy;
pub mod magnetic;
pub mod modtap;
pub mod presets;
pub mod priority;
pub mod travel;
use legacy::ASSIGNMENT;
const POINT: u8 = 0x19;
const RAPID: u8 = 0x1a;
const CONTINUOUS: u8 = 0x20;
pub const TENTH: u16 = 1_638;
pub const MIN_RELEASE: u16 = 256;
const PREF: &str = "Actuation\u{1f}Switches\u{1f}Per-key settings";

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rapid {
    pub enabled: bool,
    pub up: u8,
    pub down: u8,
}
impl Default for Rapid {
    fn default() -> Self {
        Self {
            enabled: false,
            up: 4,
            down: 4,
        }
    }
}
impl Rapid {
    fn valid(self) -> bool {
        (1..=10).contains(&self.up) && (1..=10).contains(&self.down)
    }
}
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Key {
    /// Press depth and trigger sensitivity use tenths of a millimetre.
    pub point: Option<u8>,
    /// Preserve an independent break distance imported from a keyboard.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub release: Option<u16>,
    pub rapid: Option<Rapid>,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Tuning {
    pub keys: BTreeMap<String, Key>,
    pub continuous: Option<bool>,
    pub dead_zone: Option<behavior::Zone>,
    pub interruption: Option<behavior::Interrupt>,
    #[serde(skip_serializing_if = "gaming::Filter::empty")]
    pub gaming: gaming::Filter,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modtap: Option<bool>,
    pub priority: BTreeMap<priority::Feature, priority::Rule>,
}

// Reclusa X Mini, products/739/ui/static/js/main.68e930d9.js, sets
// isOBMDevice to false. The shared middleware provides these switch
// rules on table 1 without a user profile directory or macro storage.
pub fn fixed(pid: u16) -> bool {
    pid == 0x2e3
}
fn switch_feature(pid: u16, name: &str) -> bool {
    if fixed(pid) {
        super::MODELS.get(&pid).is_some_and(|s| s.feature(name))
    } else {
        spec(pid).is_some_and(|s| s.protocol == "rz25" && s.feature(name))
    }
}
pub fn priority_on_customize(pid: u16) -> bool {
    !supported(pid) && switch_feature(pid, "snapTap")
}
pub fn configurable(pid: u16) -> bool {
    supported(pid) || priority_on_customize(pid)
}
/// These two Huntsman dispatchers edit table 1 for Dual-Keypress Priority
/// and custom Gaming Mode keys. Neither feature is in their slot export.
/// Keep this separate from the ordinary PC shortcut and Snap Tap flags.
pub fn active_table_only(pid: u16) -> bool {
    matches!(pid, 0x02e5 | 0x02e6)
}
const ACTIVE_TABLE: &str = "Switch to onboard slot 1 to edit this setting.";
pub fn supported(pid: u16) -> bool {
    rapid(pid) || legacy(pid)
}
pub fn legacy(pid: u16) -> bool {
    spec(pid).is_some_and(|s| {
        s.protocol == "rz25" && s.feature("analogKeyboard") && !s.feature("analogKeyboardV3")
    })
}
pub fn rapid(pid: u16) -> bool {
    spec(pid).is_some_and(|s| s.protocol == "rz25" && s.feature("analogKeyboardV3"))
}
pub fn maximum(model: u16) -> u8 {
    match model {
        580 | 614 | 642 => 36,
        742 => 28,
        _ => 40,
    }
}
pub fn standard(model: u16) -> u8 {
    match model {
        580 | 614 | 642 => 15,
        678 | 679 | 688 | 728 | 742 => 12,
        _ => 24,
    }
}
pub fn address(p: &Product, b: &Input) -> Option<u8> {
    if !configurable(p.pid) || !b.enabled || !b.input.starts_with("KEY_") {
        return None;
    }
    if p.family == "Keypad"
        && !crate::product::defaults::menu(p.model, &b.id)
            .is_some_and(|m| m.has("DYNAMIC_KEY_STROKE"))
    {
        return None;
    }
    if fixed(p.pid) {
        return buttons::keyboard_switch(p.model, &b.input).filter(|id| *id > 0 && *id < 255);
    }
    buttons::stored_address(p, b).filter(|id| *id > 0 && *id < 255)
}
fn keyset(p: &Product) -> Result<BTreeMap<u8, &str>> {
    ensure!(configurable(p.pid), "No switch table on this connection");
    let mut found = BTreeMap::new();
    for key in &p.layout().buttons {
        if let Some(id) = address(p, key) {
            ensure!(
                found.insert(id, key.id.as_str()).is_none(),
                "Ambiguous analog switch ID {id}"
            );
        }
    }
    ensure!(!found.is_empty(), "No editable analog switches");
    Ok(found)
}

impl Tuning {
    pub fn empty(&self) -> bool {
        self.keys.is_empty()
            && self.continuous.is_none()
            && self.priority.is_empty()
            && self.dead_zone.is_none()
            && self.interruption.is_none()
            && self.gaming.empty()
            && self.modtap.is_none()
    }
    pub fn get(prefs: &Preferences) -> Option<&Self> {
        match prefs.get(PREF) {
            Some(Preference::Actuation(t)) => Some(t),
            _ => None,
        }
    }
    /// Older local profiles stored a single choice for the board. Show it
    /// in a preview without implicitly scheduling any device reports.
    pub fn local(p: &Product, prefs: &Preferences) -> Self {
        if let Some(current) = Self::get(prefs) {
            return current.clone();
        }
        let field = |group: &str, label: &str| {
            prefs.get(&crate::product::preference_key("Actuation", group, label))
        };
        let enabled = |group: &str| match field(group, "Enabled") {
            Some(Preference::Toggle(b)) => Some(*b),
            _ => None,
        };
        let mm = |group: &str, label: &str, max: u8| {
            let Preference::Choice(name) = field(group, label)? else {
                return None;
            };
            (1..=max).find(|n| format!("{}.{} mm", n / 10, n % 10) == *name)
        };
        let point = mm("Actuation", "Actuation Point", maximum(p.model));
        let sensitivity = mm("Rapid Trigger", "Sensitivity", 10);
        let rapid = enabled("Rapid Trigger")
            .or(sensitivity.map(|_| false))
            .filter(|_| rapid(p.pid))
            .map(|enabled| {
                let s = sensitivity.unwrap_or(4);
                Rapid {
                    enabled,
                    up: s,
                    down: s,
                }
            });
        let mut result = Self {
            continuous: enabled("Continuous Rapid Trigger").filter(|_| !legacy(p.pid)),
            ..Self::default()
        };
        if behavior::zones(p.pid)
            && let Some(Preference::Choice(s)) = prefs.get(&crate::product::preference_key(
                "Customize",
                "Switch Dead-Zone",
                "Response",
            ))
        {
            result.dead_zone = behavior::Zone::parse(s);
        }
        if behavior::interrupts(p.pid) {
            let field = |label: &str| {
                prefs.get(&crate::product::preference_key(
                    "Customize",
                    "Macro & Keystroke Interruption",
                    label,
                ))
            };
            if let (Some(Preference::Toggle(enabled)), Some(Preference::Choice(name))) =
                (field("Enabled"), field("Interruption"))
                && name == "Any"
            {
                result.interruption = Some(behavior::Interrupt {
                    enabled: *enabled,
                    ..Default::default()
                });
            }
        }
        result.gaming = gaming::Filter::local(p, prefs);
        if modtap::available(p.pid)
            && let Some(Preference::Toggle(v)) = prefs.get(&crate::product::preference_key(
                "Customize",
                "Dual-Purpose Modifier Keys",
                "Enabled",
            ))
        {
            result.modtap = Some(*v);
        }
        if supported(p.pid)
            && (point.is_some() || rapid.is_some())
            && let Ok(keys) = keyset(p)
        {
            for id in keys.values() {
                result.keys.insert(
                    (*id).into(),
                    Key {
                        point,
                        rapid,
                        release: None,
                    },
                );
            }
        }
        result
    }
    pub fn save(self, prefs: &mut Preferences) {
        if self.empty() {
            prefs.remove(PREF);
        } else {
            prefs.insert(PREF.into(), Preference::Actuation(Box::new(self)));
        }
    }
    pub fn patch(&mut self, delta: &Self) {
        self.priority.extend(delta.priority.clone());
        self.gaming.patch(&delta.gaming);
        if delta.modtap.is_some() {
            self.modtap = delta.modtap;
        }
        if delta.interruption.is_some() {
            self.interruption.clone_from(&delta.interruption);
        }
        if delta.dead_zone.is_some() {
            self.dead_zone = delta.dead_zone;
        }
        if delta.continuous.is_some() {
            self.continuous = delta.continuous;
        }
        for (k, v) in &delta.keys {
            let old = self.keys.entry(k.clone()).or_default();
            if v.point.is_some() {
                old.point = v.point;
                old.release = v.release;
            }
            if v.rapid.is_some() {
                old.rapid = v.rapid;
            }
        }
    }
    fn check(&self, p: &Product, ids: &BTreeMap<u8, &str>) -> Result<()> {
        self.gaming.validate(p.pid, ids)?;
        ensure!(
            self.modtap.is_none() || modtap::available(p.pid),
            "This keyboard has no dual-purpose modifier keys"
        );
        ensure!(
            supported(p.pid) || (self.keys.is_empty() && self.continuous.is_none()),
            "This board has no analog actuation table"
        );
        if self.dead_zone.is_some() {
            ensure!(
                behavior::zones(p.pid),
                "No switch dead-zone control on this connection"
            );
        }
        if let Some(rule) = &self.interruption {
            rule.validate(p.pid, ids)?;
        }
        for (&kind, rule) in &self.priority {
            rule.validate(kind, p.pid, ids)?;
        }
        let min = if legacy(p.pid) { 15 } else { 1 };
        ensure!(
            !legacy(p.pid)
                || self.continuous.is_none() && self.keys.values().all(|k| k.rapid.is_none()),
            "This keyboard has no onboard Rapid Trigger table"
        );
        ensure!(
            self.keys.len() <= ids.len()
                && self.keys.iter().all(|(k, v)| {
                    ids.values().any(|name| *name == k)
                        && (v.point.is_some() || v.rapid.is_some())
                        && v.point
                            .is_none_or(|x| (min..=maximum(p.model)).contains(&x))
                        && v.release.is_none_or(|r| {
                            !legacy(p.pid)
                                && r >= MIN_RELEASE
                                && v.point.is_some_and(|n| r <= u16::from(n) * TENTH)
                        })
                        && v.rapid.is_none_or(Rapid::valid)
                }),
            "Invalid switch or actuation setting for {}",
            p.name
        );
        Ok(())
    }
    pub fn validate(&self, p: &Product) -> Result<()> {
        self.check(p, &keyset(p)?)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Packet {
    op: u8,
    prior: Vec<u8>,
    next: Vec<u8>,
}
fn tx(l: &Link, slot: u8) -> Result<u8> {
    if fixed(l.pid) {
        ensure!(slot == 1, "Invalid fixed switch table");
        return Ok(0x1f);
    }
    let s = spec(l.pid).context("Unknown switch connection")?;
    ensure!(
        configurable(l.pid) && (1..=s.slots).contains(&slot),
        "Invalid actuation profile"
    );
    Ok(s.tx)
}
fn stride(op: u8) -> usize {
    if op == POINT { 5 } else { 6 }
}
fn decode(op: u8, row: &[u8], max: u8) -> Result<Key> {
    let amount = |v: u16, limit: u8| {
        let n = ((u32::from(v) + u32::from(TENTH) / 2) / u32::from(TENTH)) as u8;
        ensure!((1..=limit).contains(&n), "Invalid switch distance");
        Ok(n)
    };
    let mut key = Key::default();
    match (op, row) {
        (POINT, [_, hi, lo, ph, pl]) => {
            let release = u16::from_be_bytes([*hi, *lo]);
            let press = u16::from_be_bytes([*ph, *pl]);
            ensure!(
                press >= TENTH && release >= MIN_RELEASE && release <= press,
                "Invalid actuation or release depth"
            );
            key.point = Some(amount(press, max)?);
            if release != press.saturating_sub(TENTH).max(MIN_RELEASE) {
                key.release = Some(release.min(u16::from(key.point.unwrap()) * TENTH));
            }
        }
        (RAPID, [_, enabled @ 0..=1, a, b, c, d]) => {
            let sensitivity = |value| {
                if value == 0 && *enabled == 0 {
                    Ok(4)
                } else {
                    amount(value, 10)
                }
            };
            key.rapid = Some(Rapid {
                enabled: *enabled != 0,
                up: sensitivity(u16::from_be_bytes([*a, *b]))?,
                down: sensitivity(u16::from_be_bytes([*c, *d]))?,
            });
        }
        _ => bail!("Invalid analog response"),
    }
    Ok(key)
}
fn encode(op: u8, id: u8, k: Key, out: &mut Vec<u8>) -> Result<()> {
    out.push(id);
    match op {
        POINT => {
            let raw = u16::from(k.point.context("Missing actuation point")?)
                .checked_mul(TENTH)
                .context("Invalid actuation")?;
            let release = k
                .release
                .unwrap_or_else(|| raw.saturating_sub(TENTH).max(MIN_RELEASE));
            out.extend(release.to_be_bytes());
            out.extend(raw.to_be_bytes());
        }
        RAPID => {
            let r = k.rapid.context("Missing Rapid Trigger")?;
            ensure!(r.valid(), "Invalid Rapid Trigger sensitivity");
            out.push(r.enabled.into());
            out.extend((u16::from(r.up) * TENTH).to_be_bytes());
            out.extend((u16::from(r.down) * TENTH).to_be_bytes());
        }
        _ => bail!("Unknown adjustment"),
    }
    Ok(())
}
fn read(l: &mut Link, op: u8, slot: u8, ids: &[u8]) -> Result<Vec<u8>> {
    let tx = tx(l, slot)?;
    if op == CONTINUOUS {
        let r = l.request(tx, 2, op | 0x80, 2, &[slot])?;
        ensure!(
            matches!(r.as_slice(),[echo,0|1] if *echo==slot),
            "Invalid Continuous Rapid Trigger reply"
        );
        return Ok(r);
    }
    let size = stride(op);
    let bytes = 2 + size * ids.len();
    ensure!(
        matches!(op, POINT | RAPID) && !ids.is_empty() && bytes <= 80,
        "Invalid analog batch"
    );
    let mut query = vec![0; bytes];
    query[1] = slot;
    for (row, &id) in query[2..].chunks_exact_mut(size).zip(ids) {
        ensure!(id != 0 && id != 255, "Reserved switch ID");
        row[0] = id;
    }
    let r = l.request(tx, 2, op | 0x80, bytes as u8, &query)?;
    ensure!(
        r.len() == bytes
            && r[..2] == [0, slot]
            && r[2..]
                .chunks_exact(size)
                .zip(ids)
                .all(|(row, id)| row[0] == *id),
        "Actuation response has a different slot, table or key order"
    );
    Ok(r)
}

// Synapse rzDevice25 getMultiAnalogKeyActuationPoint and
// getMultiAnalogKeyRapidTrigger use 15 and 13 switches per GET. Diagnostics
// and the editor must validate exactly the same addresses and distances.
fn read_switches(
    l: &mut Link,
    slot: u8,
    op: u8,
    keys: &[u8],
    mut visit: impl FnMut(&[u8], Key),
) -> Result<()> {
    let max = maximum(PRODUCTS[&l.pid].model);
    for group in keys.chunks(78 / stride(op)) {
        let table = read(l, op, slot, group)?;
        for row in table[2..].chunks_exact(stride(op)) {
            let key = decode(op, row, max)
                .with_context(|| format!("Key {} returned invalid switch data", row[0]))?;
            visit(row, key);
        }
    }
    Ok(())
}

impl Packet {
    fn current(&self, l: &mut Link, slot: u8) -> Result<Vec<u8>> {
        if self.op == modtap::OP {
            return modtap::read(l, slot);
        }
        if gaming::packet(self.op) {
            return gaming::read(l, slot, self.op);
        }
        if self.op == ASSIGNMENT {
            return legacy::read_key(l, slot, self.prior[1], self.prior[2]);
        }
        if !matches!(self.op, POINT | RAPID | CONTINUOUS) {
            return priority::current(l, slot, self.op)
                .or_else(|| behavior::current(l, slot, self.op))
                .context("Unknown switch feature")?;
        }
        let keys = if self.op == CONTINUOUS {
            vec![]
        } else {
            self.prior[2..]
                .chunks_exact(stride(self.op))
                .map(|r| r[0])
                .collect::<Vec<_>>()
        };
        read(l, self.op, slot, &keys)
    }
    fn send(&self, l: &mut Link, slot: u8, data: &[u8], record: impl FnOnce()) -> Result<()> {
        let (class, payload) = if gaming::packet(self.op) {
            (
                0,
                gaming::payload(l.pid, self.op, &self.prior, &self.next, data),
            )
        } else {
            (2, data)
        };
        l.set_tracked(tx(l, slot)?, (class, self.op), payload, record)?;
        ensure!(
            self.current(l, slot)? == data,
            "Switch settings did not match after saving"
        );
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pid: u16,
    slot: u8,
    requested: Tuning,
    packets: Vec<Packet>,
    pub summary: Vec<String>,
}

enum CommitIntent {
    Edit,
    /// One packet restores the original table. Rolling it back would
    /// reapply the temporary setting we are trying to remove.
    RestoreOriginal,
}

impl Plan {
    pub fn review(l: &mut Link, slot: u8, desired: &Tuning) -> Result<Self> {
        ensure!(
            !active_table_only(l.pid)
                || (desired.gaming.combos.is_none()
                    && !desired.priority.contains_key(&priority::Feature::Dual)),
            "This setting is available only in the live editor."
        );
        Self::prepare(l, slot, desired)
    }
    fn prepare(l: &mut Link, slot: u8, desired: &Tuning) -> Result<Self> {
        let mut plan = Self {
            pid: l.pid,
            slot,
            requested: desired.clone(),
            packets: vec![],
            summary: vec![],
        };
        if desired.empty() {
            return Ok(plan);
        }
        let p = &PRODUCTS[&l.pid];
        let ids = keyset(p)?;
        desired.check(p, &ids)?;
        if legacy(p.pid) {
            plan.legacy_records(l, &ids)?;
            return Ok(plan);
        }
        for (op, name) in [(POINT, "Actuation"), (RAPID, "Rapid Trigger")] {
            let records: Vec<_> = ids
                .iter()
                .filter_map(|(&id, &k)| {
                    let patch = *desired.keys.get(k)?;
                    let touched = if op == POINT {
                        patch.point.is_some()
                    } else {
                        patch.rapid.is_some()
                    };
                    touched.then_some((id, patch))
                })
                .collect();
            if records.is_empty() {
                continue;
            }
            plan.summary
                .push(format!("{name} · {} keys", records.len()));
            for group in records.chunks(78 / stride(op)) {
                let wanted: Vec<_> = group.iter().map(|k| k.0).collect();
                let prior = read(l, op, slot, &wanted)?;
                let mut next = vec![0, slot];
                for (r, &(id, k)) in prior[2..].chunks_exact(stride(op)).zip(group) {
                    let original = decode(op, r, maximum(p.model))?;
                    // Preserve raw values for untouched or already equal keys.
                    if (op == POINT && original.point == k.point && k.release == original.release)
                        || (op == RAPID && original.rapid == k.rapid)
                    {
                        next.extend(r);
                    } else {
                        encode(op, id, k, &mut next)?;
                    }
                }
                plan.packets.push(Packet { op, prior, next });
            }
        }
        if let Some(enabled) = desired.continuous {
            let prior = read(l, CONTINUOUS, slot, &[])?;
            plan.summary.push(format!(
                "Continuous Rapid Trigger · {}",
                if enabled { "On" } else { "Off" }
            ));
            plan.packets.push(Packet {
                op: CONTINUOUS,
                prior,
                next: vec![slot, enabled.into()],
            });
        }
        plan.review_priority(l, &ids)?;
        plan.review_behavior(l, &ids)?;
        plan.review_gaming(l, &ids)?;
        plan.review_modtap(l)?;
        Ok(plan)
    }
    pub fn same_scope(&self, other: &Self) -> bool {
        self.pid == other.pid && self.requested == other.requested
    }
    pub fn commit(&self, l: &mut Link, check: impl FnMut(&mut Link) -> Result<()>) -> Result<()> {
        self.commit_tracked(l, check, || Ok(()), || {}, CommitIntent::Edit)
    }
    // Only a packet handed to the transport creates an uncertain write.
    // A stale read before that point must never make an unrelated byte
    // change eligible for a later automatic restore.
    fn commit_tracked(
        &self,
        l: &mut Link,
        mut check: impl FnMut(&mut Link) -> Result<()>,
        mut before_send: impl FnMut() -> Result<()>,
        mut record: impl FnMut(),
        intent: CommitIntent,
    ) -> Result<()> {
        ensure!(l.pid == self.pid, "Different device for actuation settings");
        let mut attempted = Vec::new();
        let result = (|| -> Result<()> {
            for packet in &self.packets {
                check(l)?;
                ensure!(
                    packet.current(l, self.slot)? == packet.prior,
                    "Switch settings changed since review"
                );
                if packet.prior != packet.next {
                    check(l)?;
                    before_send()?;
                    packet.send(l, self.slot, &packet.next, || {
                        attempted.push(packet);
                        record();
                    })?;
                }
            }
            if !attempted.is_empty() {
                check(l)?;
            }
            Ok(())
        })();
        if let Err(e) = result {
            if let CommitIntent::RestoreOriginal = intent {
                // A lost ACK can still mean the original table was restored.
                // Confirm exact bytes on the same connection and slot. No
                // second SET, including when the original remains uncertain.
                if let [packet] = attempted.as_slice() {
                    check(l)?;
                    if packet.current(l, self.slot)? == packet.next {
                        check(l)?;
                        return Ok(());
                    }
                }
                return Err(e);
            }
            let mut failed = 0;
            for packet in attempted.into_iter().rev() {
                let rollback = (|| -> Result<()> {
                    check(l)?;
                    let now = packet.current(l, self.slot)?;
                    if now == packet.prior {
                        return Ok(());
                    }
                    ensure!(now == packet.next, "Switch changed externally");
                    check(l)?;
                    packet.send(l, self.slot, &packet.prior, || {})
                })();
                if rollback.is_err() {
                    failed += 1;
                }
            }
            if failed > 0 {
                return Err(e.context(format!(
                    "Could not restore {failed} actuation reports. Read the device again"
                )));
            }
            return Err(e);
        }
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub pid: u16,
    pub slot: crate::model::Slot,
    /// True only when the worker owns a verified native Snap Tap session.
    pub snap_tap_gated: bool,
    driver: bool,
    map: Option<keymap::Address>,
    edition: Option<u8>,
    pub values: Tuning,
    pub unavailable: BTreeMap<priority::Feature, String>,
    pub gaming_error: Option<String>,
    pub modtap_error: Option<String>,
    pub combo_error: Option<String>,
    fixed_serial: Option<[u8; 22]>,
    pub zone_error: Option<String>,
    pub interruption_error: Option<String>,
    pub mixed_interruption: bool,
    raw: BTreeMap<(u8, u8, u8), Vec<u8>>,
}
impl Snapshot {
    fn serial(l: &mut Link) -> Result<[u8; 22]> {
        let bytes = l.request(tx(l, 1)?, 0, 0x82, 22, &[])?;
        ensure!(
            bytes
                .iter()
                .any(|b| b.is_ascii_alphanumeric() && *b != b'0'),
            "No keyboard identity"
        );
        bytes
            .try_into()
            .map_err(|_| anyhow::anyhow!("Invalid keyboard identity"))
    }
    fn check(&self, l: &mut Link) -> Result<()> {
        if let Some(serial) = self.fixed_serial {
            ensure!(
                self.pid == l.pid && Self::serial(l)? == serial,
                "The keyboard changed"
            );
            return Ok(());
        }
        ensure!(
            self.pid == l.pid && active_key(l, self.slot.id)? == (self.slot.clone(), self.driver),
            "The active keyboard profile changed. Read actuation again."
        );
        keymap::check(l, self.map)
    }
    fn load(l: &mut Link) -> Result<Self> {
        let p = &PRODUCTS[&l.pid];
        let ids = keyset(p)?;
        let (slot, driver, map, fixed_serial) = if fixed(p.pid) {
            (
                crate::model::Slot::named(1, "Keyboard"),
                false,
                None,
                Some(Self::serial(l)?),
            )
        } else {
            let id = active(l)?;
            let (slot, driver) = active_key(l, id)?;
            (slot, driver, keymap::Address::read(l, id)?, None)
        };
        let id = slot.id;
        let mut snap = Self {
            pid: l.pid,
            slot,
            snap_tap_gated: false,
            driver,
            map,
            edition: presets::edition(l, id),
            values: Tuning::default(),
            unavailable: Default::default(),
            gaming_error: None,
            modtap_error: None,
            combo_error: None,
            fixed_serial,
            zone_error: None,
            interruption_error: None,
            mixed_interruption: false,
            raw: BTreeMap::new(),
        };
        keymap::with_target(l, map, false, |l| {
            if legacy(l.pid) {
                return snap.load_legacy(l, &ids);
            }
            if rapid(p.pid) {
                let keys = ids.keys().copied().collect::<Vec<_>>();
                for op in [POINT, RAPID] {
                    read_switches(l, id, op, &keys, |row, key| {
                        let state = snap.values.keys.entry(ids[&row[0]].into()).or_default();
                        if op == POINT {
                            state.point = key.point;
                            state.release = key.release;
                        } else {
                            state.rapid = key.rapid;
                        }
                        snap.raw.insert((op, row[0], 0), row.to_vec());
                    })?;
                }
                let c = read(l, CONTINUOUS, id, &[])?;
                snap.values.continuous = Some(c[1] != 0);
                snap.raw.insert((CONTINUOUS, 0, 0), c);
            }
            snap.load_priority(l, &ids);
            snap.load_behavior(l, &ids);
            snap.load_gaming(l, &ids);
            snap.load_modtap(l);
            snap.check(l)
        })?;
        Ok(snap)
    }
    fn update(&self, l: &mut Link, delta: Tuning) -> Result<Self> {
        self.check(l)?;
        if !delta.keys.is_empty() && self.edition.is_some() {
            ensure!(
                self.edition == presets::edition(l, self.slot.id),
                "The keyboard changed"
            );
        }
        let plan = Plan::prepare(l, self.slot.id, &delta)?;
        let stale = "Another editor changed these switches. Read actuation again.";
        for packet in &plan.packets {
            if packet.op == ASSIGNMENT {
                ensure!(
                    self.raw
                        .get(&(ASSIGNMENT, packet.prior[1], packet.prior[2]))
                        == Some(&packet.prior),
                    stale
                );
            } else if !matches!(packet.op, POINT | RAPID) {
                ensure!(
                    self.raw.get(&(packet.op, 0, 0)) == Some(&packet.prior),
                    stale
                );
            } else {
                for row in packet.prior[2..].chunks_exact(stride(packet.op)) {
                    ensure!(
                        self.raw
                            .get(&(packet.op, row[0], 0))
                            .is_some_and(|bytes| bytes == row),
                        stale
                    );
                }
            }
        }
        plan.commit(l, |l| self.check(l))?;
        let mut after = self.clone();
        for packet in plan.packets {
            if packet.op == ASSIGNMENT {
                after
                    .raw
                    .insert((ASSIGNMENT, packet.next[1], packet.next[2]), packet.next);
            } else if !matches!(packet.op, POINT | RAPID) {
                after.raw.insert((packet.op, 0, 0), packet.next);
            } else {
                for row in packet.next[2..].chunks_exact(stride(packet.op)) {
                    after.raw.insert((packet.op, row[0], 0), row.to_vec());
                }
            }
        }
        if delta.interruption.is_some() {
            after.mixed_interruption = false;
        }
        after.values.patch(&delta);
        Ok(after)
    }
}

pub struct Request {
    pub pid: u16,
    pub edit: Option<(Box<Snapshot>, Tuning)>,
    /// Explicit user gesture, never set by an ordinary read or profile preview.
    pub gate: Option<priority::GateRequest>,
}
impl Request {
    pub fn run(self, routes: &crate::pairing::radio::Routes) -> Result<Box<Snapshot>> {
        ensure!(
            self.gate.is_none(),
            "Native Snap Tap automation requires the device worker"
        );
        ensure!(
            configurable(self.pid),
            "This keyboard has no switch control table"
        );
        let mut l = crate::pairing::radio::controls(self.pid, routes)?;
        ensure!(l.pid == self.pid, "Keyboard disconnected");
        Ok(Box::new(if let Some((before, edit)) = self.edit {
            before.update(&mut l, edit)?
        } else {
            Snapshot::load(&mut l)?
        }))
    }
}

#[cfg(test)]
mod tests;
