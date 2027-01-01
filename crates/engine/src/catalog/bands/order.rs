//! BlackShark V3's nine playback positions. A position is not a preset
//! identifier. The spoken prompt, curve and enabled state travel with it.
//! Only the local hardware table is used. No online preset store is queried.
use super::{
    Link,
    v4::{decode, encode},
};
use crate::catalog::WriteEvidence;
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};

pub fn supports(pid: u16) -> bool {
    super::mic::valkyrie(pid)
}
const N: usize = 9;
pub const PRESETS: [(u8, &str); 10] = [
    (0, "Default"),
    (1, "Game"),
    (2, "Music"),
    (3, "Movie"),
    (10, "Valorant"),
    (11, "Counter-Strike 2"),
    (12, "Fortnite"),
    (13, "Call of Duty"),
    (14, "Apex Legends"),
    (15, "Halo Infinite"),
];
pub fn name(id: u8) -> Option<&'static str> {
    PRESETS.iter().find(|(i, _)| *i == id).map(|r| r.1)
}
fn defaults(pid: u16, id: u8) -> Result<[i8; 10]> {
    let product = crate::catalog::PRODUCTS
        .get(&pid)
        .context("Unknown headset")?;
    let key = name(id).context("Unknown headset preset")?;
    let curve = crate::panels::for_tab(product.model, "Sound")
        .iter()
        .find(|p| p.title == "Audio Equalizer")
        .and_then(|p| p.equalizer.as_ref())
        .and_then(|spec| {
            spec.modes
                .iter()
                .flat_map(|m| &m.curves)
                .find(|(s, _)| s == key)
        })
        .context("Missing headset preset")?;
    ensure!(
        curve.1.len() == 10 && curve.1.iter().all(|n| n.unsigned_abs() <= 6),
        "Invalid stored curve"
    );
    Ok(std::array::from_fn(|i| curve.1[i] as i8))
}
fn mask(id: u8) -> [u8; 10] {
    match id {
        11 => [0, 0, 0, 1, 1, 1, 0, 0, 0, 0],
        12 => [0, 1, 1, 1, 0, 0, 0, 0, 0, 0],
        10 | 13..=15 => [0, 0, 1, 1, 1, 0, 0, 0, 0, 0],
        _ => [0, 0, 1, 1, 0, 0, 0, 0, 0, 0],
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Board {
    pub ids: [u8; N],
    enabled: u16,
    modified: u16,
    pub active: u8,
    pub gains: [i8; 10],
    /// Separate from the enabled entries in the headset's preset cycle.
    /// Some firmware revisions do not answer the processing status request.
    #[serde(default)]
    pub processing: Option<bool>,
}
impl Board {
    pub fn is_enabled(self, id: u8) -> bool {
        self.ids
            .iter()
            .position(|&v| v == id)
            .is_some_and(|i| self.enabled & (1 << i) != 0)
    }
    pub fn edited(self, id: u8) -> bool {
        self.ids
            .iter()
            .position(|&v| v == id)
            .is_some_and(|i| self.modified & (1 << i) != 0)
    }
    pub fn title(self) -> &'static str {
        name(self.active).unwrap_or("Unknown")
    }
    pub fn can_remove(self, id: u8) -> bool {
        id >= 10
            || self
                .ids
                .iter()
                .any(|&v| v != id && v < 4 && self.is_enabled(v))
    }
    pub fn count(self) -> u32 {
        self.enabled.count_ones()
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Edit {
    Activate(u8),
    // Insert before another preset, or at the end of the chosen list.
    Place {
        id: u8,
        enabled: bool,
        before: Option<u8>,
    },
    Replace {
        out: u8,
        with: u8,
    },
    Curve([i8; 10]),
    Power(bool),
    // Explicit selection with the switch off. Linked games and restored
    // selections use Activate and leave the processing switch alone.
    Play(u8),
}
impl Edit {
    pub fn label(self) -> &'static str {
        match self {
            Self::Activate(_) | Self::Play(_) => "Select preset",
            Self::Power(_) => "Onboard EQ",
            Self::Place { .. } => "Reorder EQ presets",
            Self::Replace { .. } => "Swap Esports EQ",
            Self::Curve(_) => "Edit EQ bands",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Slot {
    voice: u8,
    enabled: bool,
    active: bool,
    id: u8,
    edited: bool,
}
impl Slot {
    fn from(b: &[u8], i: u8) -> Result<Self> {
        let [position, voice, on, active, id, edited] =
            *<&[u8; 6]>::try_from(b).context("Expected six preset fields")?;
        ensure!(
            position == i
                && i < 9
                && (voice < 9 || voice == 255 && on == 0)
                && on <= 1
                && active <= 1
                && edited <= 1
                && name(id).is_some(),
            "Unsupported playback slot {}. Read the headset again.",
            i + 1
        );
        Ok(Self {
            voice,
            enabled: on != 0,
            active: active != 0,
            id,
            edited: edited != 0,
        })
    }
    fn bytes(self, i: u8) -> [u8; 6] {
        [
            i,
            self.voice,
            self.enabled.into(),
            self.active.into(),
            self.id,
            self.edited.into(),
        ]
    }
}
type Curve = [i8; 10];
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Table {
    slots: [Slot; N],
    bands: [Curve; N],
}
impl Table {
    fn board(&self) -> Result<Board> {
        let i = self
            .slots
            .iter()
            .position(|s| s.active)
            .context("No active EQ preset")?;
        let mut b = Board {
            ids: self.slots.map(|s| s.id),
            enabled: 0,
            modified: 0,
            active: self.slots[i].id,
            gains: self.bands[i],
            processing: None,
        };
        for (j, s) in self.slots.iter().enumerate() {
            ensure!(
                !b.ids[..j].contains(&s.id) && (!s.active || j == i && s.enabled),
                "Invalid active headset preset or repeated preset ID"
            );
            b.enabled |= u16::from(s.enabled) << j;
            b.modified |= u16::from(s.edited) << j;
        }
        ensure!(
            b.ids.iter().filter(|n| **n < 4).count() == 4
                && b.ids.iter().any(|&id| id < 4 && b.is_enabled(id)),
            "Invalid preset order"
        );
        Ok(b)
    }
    fn apply(mut self, pid: u16, cmd: Edit) -> Result<Self> {
        let board = self.board()?;
        let position = |id: u8| {
            board
                .ids
                .iter()
                .position(|&n| n == id)
                .context("Missing playback preset")
        };
        let mut active = board.active;
        match cmd {
            Edit::Power(_) => bail!("The EQ switch is separate from the preset table"),
            Edit::Activate(id) | Edit::Play(id) => {
                ensure!(board.is_enabled(id), "Add this preset to the headset first");
                active = id;
            }
            Edit::Place {
                id,
                enabled,
                before,
            } => {
                let i = position(id)?;
                ensure!(
                    enabled || board.can_remove(id),
                    "Keep at least one standard EQ preset"
                );
                ensure!(before != Some(id), "Select a different position");
                self.slots[i].enabled = enabled;
                let mut pairs = self.slots.into_iter().zip(self.bands).collect::<Vec<_>>();
                let item = pairs.remove(i);
                pairs.sort_by_key(|(s, _)| !s.enabled);
                let j = match before {
                    None if enabled => pairs.iter().filter(|(s, _)| s.enabled).count(),
                    None => pairs.len(),
                    Some(other) => pairs
                        .iter()
                        .position(|(s, _)| s.id == other && s.enabled == enabled)
                        .context("EQ drop position changed")?,
                };
                pairs.insert(j, item);
                let mut voice = 4;
                for (j, (mut s, g)) in pairs.into_iter().enumerate() {
                    s.voice = if !s.enabled {
                        255
                    } else if s.id < 4 {
                        s.id
                    } else {
                        voice += 1;
                        voice - 1
                    };
                    self.slots[j] = s;
                    self.bands[j] = g;
                }
                if id == active && !enabled {
                    active = self.slots[0].id;
                }
            }
            Edit::Replace { out, with } => {
                let i = position(out)?;
                ensure!(
                    out >= 10 && with >= 10 && !board.ids.contains(&with),
                    "Choose an unused esports EQ"
                );
                self.bands[i] = defaults(pid, with)?;
                self.slots[i].id = with;
                self.slots[i].edited = false;
                if active == out {
                    active = with
                }
            }
            Edit::Curve(g) => {
                ensure!(
                    g.iter().all(|n| n.unsigned_abs() <= 6),
                    "Invalid equalizer gain"
                );
                let i = position(active)?;
                self.bands[i] = g;
                self.slots[i].edited = g != defaults(pid, active)?;
            }
        }
        for s in &mut self.slots {
            s.active = s.id == active;
        }
        self.board()?;
        Ok(self)
    }
}

// Translate only this model family's validated operations. The inner
// direction bit is the inverse of the canonical Link command bit.
pub fn inner(pid: u16, p: &[u8; 90]) -> Result<(u8, Vec<u8>, usize)> {
    let n = usize::from(p[5]);
    ensure!(
        supports(pid)
            && p[..5] == [0, 31, 0, 0, 0]
            && p[6] == 24
            && n <= 11
            && p[8 + n..88].iter().all(|v| *v == 0),
        "Invalid stored EQ header"
    );
    let a = &p[8..8 + n];
    let size = match (p[7], a) {
        (158, []) | (30, [0 | 1]) => 1,
        (224, [0..=8]) => 6,
        (149, [0..=8]) | (235, []) => 11,
        (21, [0..=8, g @ ..]) if decode(g).is_ok() => 1,
        (96, [i, ..]) if Slot::from(a, *i).is_ok() => 1,
        (97, [1 | 2]) => 1,
        (107, [0..=8, m @ ..]) if m.len() == 10 && m.iter().all(|v| *v <= 1) => 1,
        _ => bail!("Invalid stored EQ command"),
    };
    Ok((
        p[7] ^ 128,
        if p[7] == 235 { Vec::new() } else { a.to_vec() },
        size,
    ))
}
trait Device {
    fn pid(&self) -> u16;
    fn call(&mut self, op: u8, data: &[u8]) -> Result<Vec<u8>>;
}
impl Device for Link {
    fn pid(&self) -> u16 {
        self.pid
    }
    fn call(&mut self, op: u8, data: &[u8]) -> Result<Vec<u8>> {
        self.request(31, 24, op, data.len() as u8, data)
    }
}
fn read_slot(d: &mut impl Device, i: u8) -> Result<Slot> {
    Slot::from(&d.call(224, &[i])?, i)
}
fn levels(d: &mut impl Device, i: u8) -> Result<Curve> {
    let r = d.call(149, &[i])?;
    let [j, g @ ..] = r.as_slice() else {
        bail!("Empty playback curve")
    };
    ensure!(*j == i, "Unexpected playback curve position");
    decode(g)
}
// Always verify the whole directory. A user selecting a preset only needs
// its curve and the previous one. Keep that pair stable across activation,
// readback and recovery, even when the active flag moves. Reordering or
// replacing presets can move any curve and still requires a full snapshot.
#[derive(Clone, Copy)]
enum Curves {
    Active,
    Pair(u8, u8),
    All,
}
impl Curves {
    fn includes(self, slot: Slot) -> bool {
        match self {
            Self::Active => slot.active,
            Self::Pair(a, b) => slot.id == a || slot.id == b,
            Self::All => true,
        }
    }
}
fn table(d: &mut impl Device, curves: Curves) -> Result<Table> {
    ensure!(supports(d.pid()), "Expected stored EQ support");
    let mut t = Table {
        slots: [Slot::default(); N],
        bands: [[0; 10]; N],
    };
    for i in 0..N {
        let s = read_slot(d, i as u8)?;
        t.slots[i] = s;
        if curves.includes(s) {
            t.bands[i] = levels(d, i as u8)?;
        }
    }
    Ok(t)
}
// Synapse uses the inherited speaker EQ status command to bypass the
// headset DSP during THX playback. A selected bank alone cannot tell us
// whether the user can hear it.
fn processing(d: &mut impl Device) -> Result<bool> {
    match d.call(158, &[])?.as_slice() {
        [0] => Ok(false),
        [1] => Ok(true),
        _ => bail!("Unknown onboard EQ state"),
    }
}
fn set_processing(d: &mut impl Device, on: bool) -> Result<()> {
    let sent = d.call(30, &[on.into()]);
    if processing(d)? != on {
        sent?;
        bail!("Onboard equalizer switch was not confirmed");
    }
    Ok(())
}
fn read_board(d: &mut impl Device) -> Result<Board> {
    let t = table(d, Curves::Active)?;
    let mut b = t.board()?;
    // A missing optional switch must not take away previously usable
    // presets. Only a valid, current reading permits changing the switch.
    b.processing = processing(d).ok();
    let i = t.slots.iter().position(|s| s.active).unwrap();
    ensure!(
        read_slot(d, i as u8)? == t.slots[i],
        "Active playback preset changed"
    );
    Ok(b)
}
pub fn read(l: &mut Link) -> Result<Board> {
    read_board(l)
}
fn steps(d: &mut impl Device) -> Result<[u8; 11]> {
    let data: [u8; 11] = d
        .call(235, &[])?
        .try_into()
        .ok()
        .context("Expected a position and ten footstep bands")?;
    ensure!(
        data[0] < 9 && data[1..].iter().all(|n| *n <= 1),
        "Unexpected footstep equalizer"
    );
    Ok(data)
}
fn active_mask(t: &Table) -> [u8; 11] {
    let mut b = [0; 11];
    if let Some(i) = t.slots.iter().position(|s| s.active) {
        b[0] = i as u8;
        b[1..].copy_from_slice(&mask(t.slots[i].id));
    }
    b
}
/// Fixed labels for copied reports. Never expose gains, preset IDs or
/// arbitrary device errors in diagnostics.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Begin,
    Curve,
    Order,
    Commit,
    Footsteps,
    Verify,
    VerifyCurve,
    VerifyFootsteps,
    Processing,
}
fn batch(d: &mut impl Device, a: &Table, b: &Table, step: &mut Step) -> Result<()> {
    if a == b {
        return Ok(());
    }
    // The stereo SET_CLOUD_EQ path in the BlackShark V3 middleware stages
    // one position's stored bands, then marks that position active. The
    // headset retires the old position. Writing two order flags alone can
    // be acknowledged without switching the DSP. Use the same sequence to
    // restore a selection, never substituting defaults for an edited curve.
    let selection = a.bands == b.bands
        && a.slots.iter().zip(&b.slots).all(|(old, new)| {
            Slot {
                active: new.active,
                ..*old
            } == *new
        });
    // Always close a batch after an ambiguous acknowledgement, including
    // on the begin report. Do not retry a write before reading the table.
    let attempt = (|| -> Result<()> {
        *step = Step::Begin;
        d.call(97, &[1])?;
        for i in 0..N {
            if selection && !b.slots[i].active {
                continue;
            }
            let send_curve = selection || a.bands[i] != b.bands[i];
            if send_curve {
                let mut g = [i as u8; 11];
                g[1..].copy_from_slice(&b.bands[i].map(encode));
                *step = Step::Curve;
                d.call(21, &g)?;
            }
            if send_curve || a.slots[i] != b.slots[i] {
                *step = Step::Order;
                d.call(96, &b.slots[i].bytes(i as u8))?;
            }
        }
        Ok(())
    })();
    let closed = d.call(97, &[2]).context("EQ batch close not confirmed");
    attempt?;
    *step = Step::Commit;
    closed?;
    Ok(())
}

fn consistent(t: &Table, a: &Table, b: &Table) -> bool {
    (0..N).all(|i| {
        (t.slots[i] == a.slots[i] || t.slots[i] == b.slots[i])
            && (t.bands[i] == a.bands[i] || t.bands[i] == b.bands[i])
    })
}

fn transition(
    d: &mut impl Device,
    before: &Table,
    after: &Table,
    curves: Curves,
    old: Option<[u8; 11]>,
    new: Option<[u8; 11]>,
    step: &mut Step,
) -> Result<()> {
    ensure!(
        (0..N).all(
            |i| (before.slots[i] == after.slots[i] && before.bands[i] == after.bands[i])
                || curves.includes(before.slots[i]) && curves.includes(after.slots[i])
        ),
        "Playback curve changed. Read again."
    );
    batch(d, before, after, step)?;
    if let Some(mask) = new
        && old != new
    {
        *step = Step::Footsteps;
        d.call(107, &mask)?;
    }
    // A directory scan can straddle the moment the headset activates
    // the new preset. Allow one more read of a known intermediate state.
    // Never retry a SET, accept a partial result or ignore an outside edit.
    for _ in 0..2 {
        *step = Step::Verify;
        let observed = table(d, curves)?;
        *step = Step::VerifyFootsteps;
        let mask = new.map(|_| steps(d)).transpose()?;
        *step = if observed.slots != after.slots {
            Step::Verify
        } else if observed.bands != after.bands {
            Step::VerifyCurve
        } else if mask != new {
            Step::VerifyFootsteps
        } else {
            return Ok(());
        };
        if !consistent(&observed, before, after) || (mask != old && mask != new) {
            break;
        }
    }
    bail!("Headset did not confirm EQ changes")
}
fn change_device_observed(
    d: &mut impl Device,
    previous: Board,
    cmd: Edit,
    evidence: &mut Option<WriteEvidence>,
) -> Result<()> {
    if let Edit::Power(on) = cmd {
        let before = previous.processing.context("Read onboard EQ first")?;
        ensure!(
            read_board(d)? == previous,
            "Headset EQ changed. Read again."
        );
        if before != on {
            set_processing(d, on)?;
        }
        return Ok(());
    }
    if matches!(cmd, Edit::Play(_)) {
        ensure!(previous.processing == Some(false), "Read onboard EQ first");
    }
    let enable =
        previous.processing == Some(false) && matches!(cmd, Edit::Play(_) | Edit::Curve(_));
    let curves = match cmd {
        Edit::Activate(id) | Edit::Play(id) => Curves::Pair(previous.active, id),
        Edit::Curve(_) => Curves::Pair(previous.active, previous.active),
        _ => Curves::All,
    };
    let a = table(d, curves)?;
    ensure!(
        a.board()?
            == Board {
                processing: None,
                ..previous
            },
        "Headset presets changed. Read again."
    );
    let b = a.apply(d.pid(), cmd)?;
    if a == b {
        if enable {
            ensure!(!processing(d)?, "Onboard EQ changed. Read again.");
            set_processing(d, true)?;
        }
        return Ok(());
    }
    // Editing gains in place never changes the footstep preset or position.
    let old = (!matches!(cmd, Edit::Curve(_)))
        .then(|| steps(d))
        .transpose()?;
    let new = if active_mask(&a) == active_mask(&b) {
        old
    } else {
        Some(active_mask(&b))
    };
    for (i, s) in a.slots.iter().enumerate() {
        if s.active || *s != b.slots[i] || a.bands[i] != b.bands[i] {
            ensure!(
                read_slot(d, i as u8)? == *s && levels(d, i as u8)? == a.bands[i],
                "Playback curve changed. Read again."
            );
        }
    }
    if let Some(previous) = previous.processing {
        ensure!(
            processing(d)? == previous,
            "Onboard EQ changed. Read again."
        );
    }
    let mut power_sent = false;
    let mut step = Step::Begin;
    let result = transition(d, &a, &b, curves, old, new, &mut step).and_then(|()| {
        if enable {
            step = Step::Processing;
            // Enable only after the requested bank was confirmed. Never
            // enable a stale curve while an upload is still in progress.
            ensure!(!processing(d)?, "Onboard EQ changed. Read again.");
            power_sent = true;
            set_processing(d, true)?;
        }
        Ok(())
    });
    if let Err(e) = result {
        let repair = (|| -> Result<()> {
            let observed = table(d, curves)?;
            let h = old.map(|_| steps(d)).transpose()?;
            ensure!(
                (h == old || h == new) && consistent(&observed, &a, &b),
                "The headset also changed outside this edit"
            );
            if power_sent && processing(d)? {
                set_processing(d, false)?;
            }
            transition(d, &observed, &a, curves, h, old, &mut Step::Begin)
        })();
        *evidence = Some(WriteEvidence::Equalizer {
            step,
            recovered: repair.is_ok(),
        });
        match repair {
            Ok(()) => bail!("{e:#}. Previous EQ table verified."),
            Err(err) => {
                bail!("{e:#}. Could not confirm recovery ({err:#}). Read the headset again.")
            }
        }
    }
    Ok(())
}
pub(in crate::catalog) fn change(
    l: &mut Link,
    b: Board,
    cmd: Edit,
    evidence: &mut Option<WriteEvidence>,
) -> Result<()> {
    change_device_observed(l, b, cmd, evidence)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn change_device(d: &mut impl Device, b: Board, cmd: Edit) -> Result<()> {
        change_device_observed(d, b, cmd, &mut None)
    }
    struct Fake {
        t: Table,
        delayed: Option<Slot>,
        inaccessible: Option<u8>,
        supports_steps: bool,
        batch: bool,
        mask: [u8; 11],
        inject: Option<u8>,
        gate: Option<u8>,
        ignore_gate: bool,
        ignore_selection: bool,
        ignore_mask: bool,
        writes: Vec<u8>,
    }
    fn mock() -> Fake {
        let t = Table {
            slots: std::array::from_fn(|i| Slot {
                id: PRESETS[i].0,
                voice: i as u8,
                active: i == 0,
                edited: false,
                enabled: i < 5,
            }),
            bands: std::array::from_fn(|i| [i as i8 - 4; 10]),
        };
        Fake {
            t,
            delayed: None,
            inaccessible: None,
            supports_steps: true,
            batch: false,
            mask: active_mask(&t),
            inject: None,
            gate: None,
            ignore_gate: false,
            ignore_selection: false,
            ignore_mask: false,
            writes: Vec::new(),
        }
    }
    impl Device for Fake {
        fn pid(&self) -> u16 {
            0x577
        }
        fn call(&mut self, op: u8, data: &[u8]) -> Result<Vec<u8>> {
            let mut p = [0; 90];
            p[1] = 31;
            p[5..8].copy_from_slice(&[data.len() as u8, 24, op]);
            p[8..8 + data.len()].copy_from_slice(data);
            inner(self.pid(), &p)?;
            let pos = data.first().copied().unwrap_or(0);
            let i = usize::from(pos);
            match op {
                158 => return Ok(vec![self.gate.context("Unsupported EQ switch")?]),
                30 => {
                    assert!(!self.batch && self.gate.is_some());
                    if !self.ignore_gate {
                        self.gate = Some(pos);
                    }
                }
                224 => {
                    if i == 0
                        && !self.batch
                        && self.writes.contains(&97)
                        && let Some(s) = self.delayed.take()
                    {
                        return Ok(s.bytes(pos).to_vec());
                    }
                    return Ok(self.t.slots[i].bytes(pos).to_vec());
                }
                149 => {
                    ensure!(self.inaccessible != Some(pos), "Unused curve unavailable");
                    return Ok([&[pos][..], &self.t.bands[i].map(encode)].concat());
                }
                235 => {
                    ensure!(self.supports_steps, "Footstep settings unavailable");
                    return Ok(self.mask.to_vec());
                }
                97 => {
                    assert_ne!(self.batch, pos == 1);
                    self.batch = pos == 1;
                }
                96 => {
                    assert!(self.batch);
                    let slot = Slot::from(data, pos)?;
                    if !self.ignore_selection {
                        if slot.active {
                            for s in &mut self.t.slots {
                                s.active = false;
                            }
                        }
                        self.t.slots[i] = slot;
                    }
                }
                21 => {
                    assert!(self.batch);
                    self.t.bands[i] = decode(&data[1..])?;
                }
                107 => {
                    assert!(!self.batch);
                    if !self.ignore_mask {
                        self.mask.copy_from_slice(data);
                    }
                }
                _ => unreachable!(),
            }
            self.writes.push(op);
            if self.inject == Some(op) {
                self.inject = None;
                bail!("Lost acknowledgement");
            }
            Ok(Vec::new())
        }
    }
    #[test]
    fn unchanged_directory_or_footstep_mask_after_acks_cannot_confirm_a_switch() -> Result<()> {
        for (selection, step) in [(true, Step::Verify), (false, Step::VerifyFootsteps)] {
            let mut io = mock();
            let prior = io.t;
            io.ignore_selection = selection;
            io.ignore_mask = !selection;
            let mut evidence = None;
            assert!(
                change_device_observed(&mut io, prior.board()?, Edit::Activate(1), &mut evidence)
                    .is_err()
            );
            assert_eq!(
                evidence,
                Some(WriteEvidence::Equalizer {
                    step,
                    recovered: true
                })
            );
            assert_eq!(io.t, prior);
            assert_eq!(io.mask, active_mask(&prior));
            let restore = if selection {
                &[107][..]
            } else {
                &[97, 21, 96, 97][..]
            };
            assert_eq!(io.writes[5..], *restore);
        }
        Ok(())
    }

    #[test]
    fn switching_preserves_an_edited_preset_in_both_directions_and_recovers_on_a_lost_reply()
    -> Result<()> {
        for failure in [None, Some(21), Some(96), Some(107)] {
            let mut io = mock();
            io.t.slots[2].edited = true;
            io.t.bands[2] = [-6, -5, -2, -1, 0, 1, 2, 4, 5, 6];
            let original = io.t;
            io.inject = failure;
            let activated = change_device(&mut io, original.board()?, Edit::Activate(2));
            if failure.is_some() {
                assert!(activated.is_err());
                assert!(io.inject.is_none());
            } else {
                activated?;
                let current = io.t.board()?;
                assert_eq!(current.active, 2);
                assert!(current.edited(2));
                assert_eq!(current.gains, original.bands[2]);
                assert_eq!(io.writes, [97, 21, 96, 97, 107]);
                io.writes.clear();
                change_device(&mut io, current, Edit::Activate(0))?;
                assert_eq!(io.writes, [97, 21, 96, 97, 107]);
            }
            assert!(!io.batch);
            assert_eq!(io.t, original);
            assert_eq!(io.mask, active_mask(&original));
        }
        Ok(())
    }

    #[test]
    fn one_previous_directory_row_after_batch_close_triggers_a_read_not_a_second_batch()
    -> Result<()> {
        let mut io = mock();
        let before = read_board(&mut io)?;
        io.delayed = Some(io.t.slots[0]);
        change_device(&mut io, before, Edit::Activate(1))?;
        assert_eq!(read_board(&mut io)?.active, 1);
        assert_eq!(io.writes, [97, 21, 96, 97, 107]);
        Ok(())
    }
    #[test]
    fn ordinary_edits_do_not_depend_on_unrelated_curves_or_rewrite_other_banks() -> Result<()> {
        let mut io = mock();
        io.inaccessible = Some(8);
        let before = read_board(&mut io)?;
        let bands = io.t.bands;
        change_device(&mut io, before, Edit::Activate(1))?;
        assert_eq!(io.t.bands, bands);
        assert_eq!(io.writes, [97, 21, 96, 97, 107]);
        let current = read_board(&mut io)?;
        assert_eq!(current.active, 1);
        io.supports_steps = false;
        io.writes.clear();
        change_device(&mut io, current, Edit::Curve([4; 10]))?;
        let mut expected = bands;
        expected[1] = [4; 10];
        assert_eq!(io.t.bands, expected);
        assert_eq!(io.writes, [97, 21, 96, 97]);
        Ok(())
    }

    #[test]
    fn inaccessible_affected_rows_still_block_edits_and_reordering() -> Result<()> {
        let mut io = mock();
        let before = read_board(&mut io)?;
        for (slot, edit) in [
            (0, Edit::Curve([1; 10])),
            (1, Edit::Activate(1)),
            (
                8,
                Edit::Place {
                    id: 2,
                    enabled: true,
                    before: Some(0),
                },
            ),
        ] {
            io.inaccessible = Some(slot);
            assert!(change_device(&mut io, before, edit).is_err());
            assert!(io.writes.is_empty());
        }
        io.inaccessible = None;
        io.supports_steps = false;
        assert!(change_device(&mut io, before, Edit::Activate(1)).is_err());
        assert!(io.writes.is_empty());
        Ok(())
    }
    #[test]
    fn user_playback_edits_enable_the_dsp_after_success_without_replacing_stored_curves()
    -> Result<()> {
        let mut io = mock();
        io.gate = Some(0);
        let a = read_board(&mut io)?;
        assert_eq!(a.processing, Some(false));
        let stored = io.t;
        assert!(io.writes.is_empty());
        change_device(&mut io, a, Edit::Play(1))?;
        assert_eq!(io.writes.last(), Some(&30));
        assert_eq!(io.t.bands, stored.bands);
        let b = read_board(&mut io)?;
        assert_eq!((b.active, b.processing), (1, Some(true)));
        io.writes.clear();
        change_device(&mut io, b, Edit::Power(false))?;
        assert_eq!(io.writes, [30]);
        let c = read_board(&mut io)?;
        change_device(&mut io, c, Edit::Curve([3; 10]))?;
        assert_eq!(io.gate, Some(1));
        assert_eq!(io.t.bands[1], [3; 10]);
        Ok(())
    }
    #[test]
    fn never_force_processing_on_for_unreadable_stale_or_background_edits() -> Result<()> {
        let mut io = mock();
        for status in [None, Some(255)] {
            io.gate = status;
            let b = read_board(&mut io)?;
            assert!(b.processing.is_none());
            assert!(change_device(&mut io, b, Edit::Power(true)).is_err());
            assert!(change_device(&mut io, b, Edit::Play(1)).is_err());
        }
        io.gate = Some(0);
        let b = read_board(&mut io)?;
        io.gate = Some(1);
        assert!(change_device(&mut io, b, Edit::Play(1)).is_err());
        assert!(io.writes.is_empty());
        io.gate = Some(0);
        change_device(&mut io, b, Edit::Activate(1))?;
        assert!(!io.writes.contains(&30));
        assert_eq!(io.gate, Some(0));
        Ok(())
    }
    #[test]
    fn a_failed_switch_restores_the_prior_preset_and_lost_acks_are_read_back() -> Result<()> {
        let mut io = mock();
        io.gate = Some(0);
        io.ignore_gate = true;
        let prior = read_board(&mut io)?;
        assert!(change_device(&mut io, prior, Edit::Play(2)).is_err());
        assert_eq!(read_board(&mut io)?, prior);
        io.ignore_gate = false;
        io.inject = Some(30);
        change_device(&mut io, prior, Edit::Power(true))?;
        assert_eq!(io.gate, Some(1));
        Ok(())
    }
    #[test]
    fn reorder_keeps_curves_prompts_and_active_identity_together() -> Result<()> {
        let mut io = mock();
        let prior = io.t.board()?;
        change_device(&mut io, prior, Edit::Activate(10))?;
        assert_eq!(io.writes, [97, 21, 96, 97, 107]);
        let b = io.t.board()?;
        assert_eq!(b.active, 10);
        assert_eq!(io.mask[0], 4);
        change_device(
            &mut io,
            b,
            Edit::Place {
                id: 11,
                enabled: true,
                before: Some(0),
            },
        )?;
        assert_eq!(io.t.slots[0].voice, 4);
        assert_eq!(io.t.slots[5].voice, 5);
        assert_eq!(io.t.bands[0], [1; 10]);
        assert_eq!(io.t.slots[0].id, 11);
        assert!(io.t.slots[5].active);
        assert_eq!(io.mask[0], 5);
        let b = io.t.board()?;
        change_device(
            &mut io,
            b,
            Edit::Place {
                id: 10,
                enabled: false,
                before: None,
            },
        )?;
        let a = io.t.board()?;
        assert_eq!(a.active, 11);
        assert!(!a.is_enabled(10));
        assert_eq!(io.t.slots[8].voice, 255);
        change_device(&mut io, a, Edit::Curve([-3; 10]))?;
        assert_eq!(io.t.bands[0], [-3; 10]);
        let b = io.t.board()?;
        change_device(&mut io, b, Edit::Replace { out: 11, with: 15 })?;
        assert_eq!(io.t.board()?.title(), "Halo Infinite");
        assert_eq!(io.t.bands[0], defaults(io.pid(), 15)?);
        assert_eq!(&io.mask[1..], mask(15));
        assert!(!io.batch);
        Ok(())
    }
    #[test]
    fn active_curves_are_checked_and_last_standard_preset_cannot_be_removed() -> Result<()> {
        let io = mock();
        let mut t = io.t;
        for id in 1..4 {
            t = t.apply(
                io.pid(),
                Edit::Place {
                    id,
                    enabled: false,
                    before: None,
                },
            )?;
        }
        assert!(
            t.apply(
                io.pid(),
                Edit::Place {
                    id: 0,
                    enabled: false,
                    before: None
                }
            )
            .is_err()
        );
        assert!(t.apply(io.pid(), Edit::Activate(3)).is_err());
        for p in crate::catalog::PRODUCTS
            .values()
            .filter(|p| supports(p.pid))
        {
            for (i, _) in PRESETS {
                defaults(p.pid, i)?;
            }
        }
        let mut io = mock();
        let old = io.t.board()?;
        io.t.bands[0] = [6; 10];
        assert!(change_device(&mut io, old, Edit::Curve([2; 10])).is_err());
        assert!(io.writes.is_empty());
        Ok(())
    }
    #[test]
    fn partial_table_assignment_closes_batch_and_restores_previous_data() -> Result<()> {
        for (op, step) in [
            (97, Step::Begin),
            (21, Step::Curve),
            (96, Step::Order),
            (107, Step::Footsteps),
        ] {
            let mut io = mock();
            let a = io.t;
            let mask = io.mask;
            io.inject = Some(op);
            let c = Edit::Place {
                id: 12,
                enabled: true,
                before: Some(0),
            };
            let mut evidence = None;
            assert!(change_device_observed(&mut io, a.board()?, c, &mut evidence).is_err());
            assert_eq!(
                evidence,
                Some(WriteEvidence::Equalizer {
                    step,
                    recovered: true
                })
            );
            assert!(!io.batch);
            assert_eq!(io.t, a);
            assert_eq!(io.mask, mask);
            assert_eq!(io.inject, None);
        }
        Ok(())
    }
}
