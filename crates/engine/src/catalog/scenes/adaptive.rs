//! Display, sleep, idle and movement rules never touch stored profile brightness.
//! Own only live decorative zones that were present on the reviewed connection.
//! A Studio player already owns its zones and scales its own frames instead.
mod headset;
mod playback;
#[cfg(test)]
pub(in crate::catalog) use headset::exercise_headset_rule;
pub use headset::headset_effect;
#[cfg(target_os = "linux")]
mod power;
use super::*;
use crate::activity::{self, Activity};
use crate::catalog::Product;
use crate::lighting::{ActivityGaps, WAKE_GRACE};
#[cfg(test)]
pub(super) use playback::exercise_playback;
use std::collections::BTreeSet;

/// The original Kitty has two independent USB functions. Reuse the
/// switch definitions from the audio profile on Chroma Control. Never
/// infer a pairing or copy settings between the two profiles.
pub fn companion_switch(model: u16) -> Option<&'static crate::panels::Panel> {
    if model != crate::catalog::legacy_matrix::KITTY {
        return None;
    }
    crate::panels::for_tab(0x0521, "Lighting")
        .iter()
        .find(|p| p.title == "Switch Off Lighting")
}

fn ranges(model: u16) -> Option<(u8, u8)> {
    const OFF: &str = "Switch Off Lighting";
    crate::panels::for_tab(model, "Lighting")
        .iter()
        .chain(companion_switch(model))
        .find(|p| p.title == OFF)?
        .fields
        .iter()
        .find(|f| f.label == "Idle Timeout")
        .map(|f| (f.min.clamp(1, 60) as u8, f.max.clamp(1, 60) as u8))
}
/// Use the existing live lighting route, never a stored brightness writer.
pub fn idle_range(pid: u16) -> Option<(u8, u8)> {
    let p = PRODUCTS.get(&pid)?;
    if !supports_rules(pid) || super::super::system::dual_power(pid) {
        return None;
    }
    ranges(p.model).or_else(|| idle_fallback(pid).then_some((1, 15)))
}

/// Existing catalog rules are software rules; actual firmware timers are
/// identified by their hardware controls, not by the panel labels.
fn native_idle(p: &Product) -> bool {
    p.controls
        .iter()
        .any(|c| matches!(c, Control::Timer(field, _) if field.dim()))
}

fn brightness_available(p: &Product) -> bool {
    p.controls.iter().any(|c| {
        c.tab_for(p.pid) == "Lighting"
            && matches!(
                c,
                Control::Brightness { .. } | Control::Zone { .. } | Control::CoolingLights
            )
    }) || crate::panels::for_tab(p.model, "Lighting")
        .iter()
        .any(|panel| {
            panel.title.eq_ignore_ascii_case("Brightness")
                && panel.fields.iter().any(|field| field.kind == "range")
        })
}

/// Only supplement missing idle rules, never replace a firmware timer.
pub fn idle_fallback(pid: u16) -> bool {
    PRODUCTS.get(&pid).is_some_and(|p| {
        candidate(pid)
            && !super::super::system::dual_power(pid)
            && !native_idle(p)
            && ranges(p.model).is_none()
            && brightness_available(p)
    })
}

/// The monitor stand keeps this switch on Customize, including in
/// existing local profiles and portable backups.
pub fn display_tab(pid: u16) -> &'static str {
    if pid == 0x0f59 {
        "Customize"
    } else {
        "Lighting"
    }
}
pub fn display_key(pid: u16) -> String {
    crate::product::preference_key(display_tab(pid), "Switch Off Lighting", "Display Off")
}

fn display_rule_defined(pid: u16) -> bool {
    PRODUCTS.get(&pid).is_some_and(|p| {
        crate::panels::for_tab(p.model, display_tab(pid))
            .iter()
            .chain(companion_switch(p.model))
            .any(|panel| {
                panel.title == "Switch Off Lighting"
                    && panel.fields.iter().any(|f| f.label == "Display Off")
            })
    })
}

pub fn power_rule(pid: u16) -> bool {
    candidate(pid)
        && !super::super::system::dual_power(pid)
        && (display_rule_defined(pid) || idle_range(pid).is_some())
}

pub fn options(pid: u16, values: &crate::product::Preferences, motion: bool) -> Options {
    use crate::product::{Preference, preference_key};
    const OFF: &str = "Switch Off Lighting";
    const DIM: &str = "Smart Dimming";
    let pref = |group, label| preference_key("Lighting", group, label);
    let enabled = |group, name| {
        matches!(
            values.get(&pref(group, name)),
            Some(Preference::Toggle(true))
        )
    };
    let minutes = idle_range(pid)
        .filter(|_| enabled(OFF, "Idle"))
        .map(|(lo, hi)| {
            if let Some(Preference::Number(n)) = values.get(&pref(OFF, "Idle Timeout")) {
                (*n).clamp(i32::from(lo), i32::from(hi)) as u8
            } else {
                lo
            }
        });
    let model = PRODUCTS.get(&pid).map_or(0, |p| p.model);
    let moving = if motion
        && enabled(DIM, "Enabled")
        && (official_dimming(model) || unofficial_model(model))
    {
        Some(match values.get(&pref(DIM, "Dimming")) {
            Some(Preference::Choice(v)) if v == "0%" => 0,
            Some(Preference::Choice(v)) if v == "50%" => 50,
            _ => 25,
        })
    } else {
        None
    };
    Options {
        display: supports_rules(pid)
            && display_rule_defined(pid)
            && matches!(
                values.get(&display_key(pid)),
                Some(Preference::Toggle(true))
            ),
        #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
        sleep: power_rule(pid) && enabled(OFF, "Sleep or Shutdown"),
        minutes,
        moving,
    }
}
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Options {
    pub display: bool,
    #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sleep: bool,
    pub minutes: Option<u8>,
    pub moving: Option<u8>,
}
impl Options {
    pub fn enabled(self) -> bool {
        self != Self::default()
    }
    fn needs_activity(self) -> bool {
        self.display || self.minutes.is_some() || self.moving.is_some()
    }
    fn check(self, a: Activity) -> Result<()> {
        ensure!(
            !self.display || a.display_off.is_some(),
            "The desktop did not report its display state."
        );
        if let Some(n) = self.minutes {
            ensure!((1..=60).contains(&n), "Choose a valid idle timeout.");
            ensure!(
                a.idle.is_some(),
                "The desktop did not report its idle time."
            );
        }
        if let Some(n) = self.moving {
            ensure!(matches!(n, 0 | 25 | 50), "Unknown Smart Dimming level.");
            ensure!(
                a.pointer.is_some(),
                "The desktop did not report cursor motion."
            );
        }
        Ok(())
    }
    pub fn sleep(self) -> bool {
        #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
        {
            self.sleep
        }
        #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
        {
            false
        }
    }
    fn percent(self, a: Activity, moving: bool) -> u8 {
        if self.display && a.display_off == Some(true)
            || self
                .minutes
                .zip(a.idle)
                .is_some_and(|(m, d)| d >= Duration::from_secs(60 * u64::from(m)))
        {
            0
        } else if moving {
            self.moving.unwrap_or(100)
        } else {
            100
        }
    }
}
pub(super) fn scale(level: u8, percent: u8) -> u8 {
    ((u16::from(level) * u16::from(percent.min(100)) + 50) / 100) as u8
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub profile: String,
    pub slot: Option<Slot>,
    pub options: Options,
}
pub type Status = BTreeMap<u16, Settings>;

#[derive(Clone)]
pub struct Request {
    pub pid: u16,
    pub target: Option<Settings>,
    /// Bind an app-only rule to the exact playing scene. Never persisted.
    pub scene: Option<u64>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Level {
    control: Control,
    normal: u8,
    last: u8,
    pending: Option<u8>,
    // A confirmed external edit permanently revokes this channel even if
    // the same number reappears before cleanup.
    relinquished: bool,
}
// Only extended brightness supports a volatile selector. Check all GETs
// before handing this address to the writer, so an unreadable channel can
// be recovered without ever scheduling another SET after a lost reply.
struct LiveChannel {
    tx: u8,
    zone: u8,
}
impl LiveChannel {
    fn verified(l: &mut Link, c: Control) -> Result<Option<Self>> {
        Ok(match c {
            Control::Brightness {
                tx,
                zone,
                extended: true,
            } if fixed(l.pid).any(|declared| declared == c) => Some(Self { tx, zone }),
            Control::Zone { tx, zone } if regions(l, tx)?.contains(&c) => Some(Self { tx, zone }),
            _ => None,
        })
    }
    fn write(self, l: &mut Link, next: u8) -> Result<()> {
        l.request(self.tx, 15, 4, 3, &[0, self.zone, next])?;
        Ok(())
    }
}

impl Level {
    fn read(l: &mut Link, c: Control) -> Result<u8> {
        let Value::Brightness(n) = c.read_at(l, 0)? else {
            bail!("Invalid live brightness")
        };
        Ok(n)
    }
    fn prepare(
        &mut self,
        l: &mut Link,
        profile: &Profile,
        next: u8,
    ) -> Result<Option<LiveChannel>> {
        let raw = Self::read(l, self.control)?;
        self.confirm(raw)?;
        if self.last == next {
            return Ok(None);
        }
        let Some(channel) = LiveChannel::verified(l, self.control)? else {
            self.relinquished = true;
            bail!("Unverified live brightness channel");
        };
        if &Profile::current(l)? != profile {
            self.relinquished = true;
            bail!("Lighting profile changed");
        }
        Ok(Some(channel))
    }
    fn send(
        &mut self,
        l: &mut Link,
        profile: &Profile,
        channel: LiveChannel,
        next: u8,
    ) -> Result<()> {
        let (sent, _, possible) = crate::link::track_edit(l.pid, || channel.write(l, next));
        // Only an uncertain transfer can leave a pending level for wake.
        // A rejected SET leaves our previous level as the only receipt.
        if !possible {
            return sent;
        }
        self.pending = Some(next);
        // A write may have succeeded even if its confirmation read failed.
        // Retry only the read, never the write. A readable different level
        // is not a transport failure and must not be retried.
        let mut result = Self::read(l, self.control);
        for _ in 0..2 {
            if result.is_ok() {
                break;
            }
            profile.check(l, false)?;
            result = Self::read(l, self.control);
        }
        if matches!(result,Ok(n)if n==next) {
            self.last = next;
            self.pending = None;
            return Ok(());
        }
        // A readable mismatch is not an uncertain transport result.
        if let Ok(actual) = result.as_ref() {
            self.pending = None;
            self.relinquished = *actual != self.last;
        }
        sent?;
        result?;
        bail!("{} did not confirm the live level", self.control.label())
    }
    fn confirm(&mut self, raw: u8) -> Result<()> {
        if self.relinquished || (raw != self.last && self.pending != Some(raw)) {
            self.relinquished = true;
            bail!("{} changed outside UnSynapsed", self.control.label());
        }
        self.last = raw;
        self.pending = None;
        Ok(())
    }
}
struct Rule {
    link: Link,
    arrival: Option<Unit>,
    legacy_size: Option<(u8, u8)>,
    profile: Profile,
    settings: Settings,
    controls: Vec<Control>,
    changed: Vec<Level>,
    scale: u8,
    motion: Motion,
    resume_until: Option<Instant>,
}
// These keyboards and mice list brightness regions directly. This can work
// without zone discovery. Only extended 0F/84 and 0F/04 accept the
// volatile selector used here. Never fall back to a stored or legacy write.
fn fixed(pid: u16) -> impl Iterator<Item = Control> {
    PRODUCTS
        .get(&pid)
        .into_iter()
        .filter(|p| {
            !p.dedicated()
                && !p.bluetooth
                && p.interface.is_some()
                && p.variant != "Shared"
                && matches!(p.family, "Keyboard" | "Mouse")
                && (!super::candidate(p.pid)
                    || p.pid == super::elite_lighting::PID
                    || crate::catalog::keyboard_backlight(p.pid).is_some())
        })
        .flat_map(|p| p.controls.iter().copied())
        .filter(|c| {
            matches!(
                c,
                Control::Brightness {
                    extended: true,
                    zone: 0 | 1 | 4 | 5,
                    ..
                }
            )
        })
}
pub fn candidate(pid: u16) -> bool {
    !playback_only(pid) && (super::candidate(pid) || fixed(pid).next().is_some())
}

pub fn supports_rules(pid: u16) -> bool {
    candidate(pid) || playback_only(pid) || headset_effect(pid)
}

fn transient_options(pid: u16, settings: &Settings, activity: Activity) -> Result<Options> {
    let opts = settings.options;
    ensure!(
        settings.slot.is_none()
            && opts.enabled()
            && !opts.sleep()
            && opts.moving.is_none()
            && (!opts.display || display_rule_defined(pid))
            && opts
                .minutes
                .is_none_or(|n| idle_range(pid).is_some_and(|(lo, hi)| (lo..=hi).contains(&n))),
        "Choose a lighting rule."
    );
    opts.check(activity)?;
    Ok(opts)
}

/// Only the currently reviewed scene can darken its own RGB data on
/// these connections. There is no live brightness channel for a dial,
/// independent power management or an automatic reconnect approval.
pub fn playback_only(pid: u16) -> bool {
    super::nommo::supported(pid) || pid == super::kraken::HUB || super::frame_effects_only(pid)
}
/// Desktop power rules require both a live lighting route and a working listener.
#[cfg(any(target_os = "windows", target_os = "macos"))]
pub fn desktop_power_supported(
    pid: u16,
    caps: unsynapsed_base::power_events::Capabilities,
) -> bool {
    candidate(pid) && (caps.sleep || caps.shutdown)
}
// A catalog panel is evidence of existing software support, not native firmware.
pub fn official_dimming(model: u16) -> bool {
    crate::panels::for_tab(model, "Lighting")
        .iter()
        .any(|p| p.title == "Smart Dimming")
}
fn unofficial_model(model: u16) -> bool {
    !official_dimming(model)
        && PRODUCTS.values().any(|p| {
            p.model == model
                && p.family == "Mouse"
                && p.mouse_receiver()
                && !p.bluetooth
                && candidate(p.pid)
        })
}
pub fn unofficial_dimming(pid: u16) -> bool {
    PRODUCTS.get(&pid).is_some_and(|p| {
        p.family == "Mouse"
            && !p.bluetooth
            && matches!(p.variant, "Main" | "Receiver")
            && candidate(pid)
            && unofficial_model(p.model)
    })
}
fn open_levels(pid: u16, routes: &radio::Routes) -> Result<Link> {
    ensure!(candidate(pid), "No live brightness route");
    radio::controls(pid, routes)
}
fn controls(l: &mut Link) -> Result<Vec<Control>> {
    let mut result = Vec::new();
    let mut used = BTreeSet::new();
    for c in fixed(l.pid) {
        let Control::Brightness { zone, .. } = c else {
            unreachable!()
        };
        ensure!(used.insert(zone), "Duplicate brightness address");
        result.push(c);
    }
    if !result.is_empty() {
        // Some direct keyboards explicitly report no list. Only those
        // may use their declared live backlight instead of a verified zone.
        if let Some((tx, _)) = crate::catalog::keyboard_backlight(l.pid) {
            match regions(l, tx) {
                Err(e) if e.is::<crate::link::RegionsUnavailable>() => {}
                other => return other,
            }
        }
        return Ok(result);
    }
    for tx in addresses(l.pid) {
        for c in regions(l, tx)? {
            let Control::Zone { zone, .. } = c else {
                bail!("Unknown light")
            };
            ensure!(used.insert(zone), "Duplicate lighting address");
            result.push(c);
        }
    }
    ensure!(!result.is_empty(), "No live lighting zones");
    Ok(result)
}
// The two descriptions of 0F/84 have the same live selector. Studio
// owns this address even when a rule began without a region table.
fn live_selector(c: Control) -> Control {
    match c {
        Control::Brightness {
            tx,
            zone,
            extended: true,
        } => Control::Zone { tx, zone },
        _ => c,
    }
}
impl Rule {
    fn same_route(&mut self) -> Result<bool> {
        if let Some(expected) = self.legacy_size {
            let [Control::Zone { tx, .. }] = self.controls.as_slice() else {
                return Ok(false);
            };
            let matrix =
                crate::catalog::legacy_matrix::find(self.link.pid).context("Unknown light")?;
            let (control, size) = matrix.region(&mut self.link, *tx)?;
            return Ok(expected == size && self.controls == [control]);
        }
        // A verified region must stay verifiable. If the list disappears
        // at wake, defer recovery on this link, keeping the original level.
        let current = match self.controls.as_slice() {
            [Control::Zone { tx, .. }]
                if crate::catalog::keyboard_backlight(self.link.pid).is_some() =>
            {
                regions(&mut self.link, *tx)?
            }
            _ => controls(&mut self.link)?,
        };
        Ok(current.into_iter().map(live_selector).eq(self
            .controls
            .iter()
            .copied()
            .map(live_selector)))
    }

    fn start(mut l: Link, settings: Settings, signal: Activity) -> Result<Self> {
        settings.options.check(signal)?;
        let arrival = super::lighting_arrival(l.pid);
        ensure!(same_arrival(l.pid, arrival), "Lighting connection changed");
        let profile = Profile::current(&mut l)?;
        ensure!(
            match (&settings.slot, &profile.0) {
                (None, None) => true,
                (Some(expected), Some((actual, _))) =>
                    expected.identifies_bank() && expected == actual,
                _ => false,
            },
            "Check the active onboard profile first."
        );
        let (controls, legacy_size) =
            if let Some(matrix) = crate::catalog::legacy_matrix::find(l.pid) {
                let tx = addresses(l.pid).next().context("No live lighting zones")?;
                let (control, size) = matrix.region(&mut l, tx)?;
                (vec![control], Some(size))
            } else {
                (controls(&mut l)?, None)
            };
        for &c in &controls {
            Level::read(&mut l, c)?;
        }
        profile.check(&mut l, true)?;
        Ok(Self {
            link: l,
            arrival,
            legacy_size,
            profile,
            settings,
            controls,
            changed: Vec::new(),
            scale: 100,
            motion: Motion::default(),
            resume_until: None,
        })
    }
    fn override_value(&self, c: Control, value: &mut Value) {
        // A fixed channel's editor reads a stored profile. Its live
        // override is already isolated by selector and must not mask it.
        if !matches!(c, Control::Zone { .. }) {
            return;
        }
        if let Some(v) = self.changed.iter().find(|v| {
            !v.relinquished && live_selector(v.control) == c && *value == Value::Brightness(v.last)
        }) {
            *value = Value::Brightness(v.normal);
        }
    }
    fn interrupt_ambient(&self, scenes: &mut Bank) {
        for player in scenes.players.values_mut() {
            if player.link.pid == self.link.pid
                && player.arrival == self.arrival
                && player.key == self.profile
            {
                player.ambient.interrupt();
            }
        }
    }
    fn apply(&mut self, scenes: &mut Bank, percent: u8) -> Result<()> {
        self.apply_at(scenes, percent, Instant::now())
    }
    fn apply_at(&mut self, scenes: &mut Bank, percent: u8, now: Instant) -> Result<()> {
        self.check_arrival()?;
        if self.scale == percent {
            return Ok(());
        }
        // A wake can beat the next frame, even if a device check fails
        // before the dimmer gets to apply its scale.
        if percent == 0 {
            self.interrupt_ambient(scenes);
        }
        let waking = self.resume_until.is_some_and(|end| now < end);
        if !self.route_ready(waking)? {
            return Ok(());
        }
        let mut scene = scenes
            .players
            .values_mut()
            .find(|p| p.link.pid == self.link.pid);
        if let Some(s) = scene.as_ref() {
            ensure!(
                s.key == self.profile && s.arrival == self.arrival,
                "The active lighting scene belongs to a different profile"
            );
            if let Some(mouse) = &s.elite {
                // Its player owns only the effects. Check both live levels
                // before dimming them on the rule's separate handle.
                mouse.check(&mut self.link)?;
            }
        }
        // Capture the latest user brightness only when an override begins.
        // Changing between two dimmed states always starts from that base.
        let mut levels = Vec::new();
        for &c in &self.controls {
            if scene.as_ref().is_some_and(|s| {
                s.zones
                    .values()
                    .any(|z| live_selector(c) == z.region.level())
            }) {
                continue;
            }
            let raw = match Level::read(&mut self.link, c) {
                Err(_) if waking => return Ok(()),
                value => value?,
            };
            let mut level = self
                .changed
                .iter()
                .find(|v| v.control == c)
                .copied()
                .unwrap_or(Level {
                    control: c,
                    normal: raw,
                    last: raw,
                    pending: None,
                    relinquished: false,
                });
            // A zone can resume at exactly its original level before
            // the first GET. That already satisfies this restore. Keep
            // independent scene receipts and all later checks intact.
            if self.resume_until.is_some()
                && percent == 100
                && level.last == 0
                && raw == level.normal
            {
                level.last = raw;
            }
            if level.relinquished || level.pending.is_some() || raw != level.last {
                if let Some(owned) = self.changed.iter_mut().find(|v| v.control == c) {
                    owned.relinquished = true;
                }
                bail!("{} was changed by another controller", c.label());
            }
            levels.push(level);
        }
        if let Some(mouse) = scene.as_deref_mut().and_then(|s| s.elite.as_mut()) {
            for level in &levels {
                ensure!(
                    *mouse.live_level(level.control)? == level.last,
                    "Lighting changed since the last read"
                );
            }
        }
        self.changed = levels;
        for index in 0..self.changed.len() {
            let level = &mut self.changed[index];
            let next = scale(level.normal, percent);
            if let Some(channel) = level.prepare(&mut self.link, &self.profile, next)?
                && let Err(error) = level.send(&mut self.link, &self.profile, channel, next)
            {
                // A failed wake SET already attempted the restore. Cleanup
                // may retry an unreadable preflight and recover other zones,
                // but must never submit this same SET a second time.
                if next == level.normal {
                    self.changed.remove(index);
                }
                return Err(error);
            }
        }
        if let Some(s) = scene.as_ref().filter(|s| s.elite.is_some()) {
            s.check_arrival()?;
        }
        if let Some(mouse) = scene.as_deref_mut().and_then(|s| s.elite.as_mut()) {
            for level in &self.changed {
                *mouse.live_level(level.control)? = level.last;
            }
        }
        self.changed
            .retain(|v| v.normal != v.last || v.pending.is_some());
        if let Some(s) = scene {
            ensure!(
                s.key == self.profile,
                "The active lighting scene belongs to a different profile"
            );
            playback::set_scale(s, percent);
            // Deliver the dark frame immediately, even if Display Off
            // wins the race with a pending shutdown. A zero scale alone
            // does not mean Studio has written the frame yet.
            if percent == 0 && self.settings.options.sleep() {
                s.flush_dark()?;
            }
        }
        self.scale = percent;
        self.resume_until = None;
        Ok(())
    }
    fn check_arrival(&self) -> Result<()> {
        ensure!(
            same_arrival(self.link.pid, self.arrival),
            "Lighting connection changed"
        );
        Ok(())
    }
    // Only an unreadable route can be deferred. A positive mismatch
    // retires the old receipts, even if it occurs during the first GET.
    fn route_ready(&mut self, waking: bool) -> Result<bool> {
        self.check_arrival()?;
        let profile = match Profile::current(&mut self.link) {
            Err(_) if waking => return Ok(false),
            current => current?,
        };
        if profile != self.profile {
            self.changed.clear();
            bail!("Lighting profile changed");
        }
        match self.same_route() {
            Err(_) if waking => Ok(false),
            Ok(false) => {
                self.changed.clear();
                bail!("The set of lighting zones changed.");
            }
            same => same,
        }
    }
    fn restore(&mut self, scenes: &mut Bank) -> Result<()> {
        self.check_arrival()?;
        let saved = if self.link.pid == super::elite_lighting::PID {
            self.changed
                .iter()
                .map(|l| (l.control, l.normal))
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        for p in scenes.players.values_mut().filter(|p| {
            p.link.pid == self.link.pid && p.key == self.profile && p.arrival == self.arrival
        }) {
            playback::set_scale(p, 100);
        }
        self.scale = 100;
        self.restore_levels()
            .inspect_err(|_| self.interrupt_ambient(scenes))?;
        if let Some(mouse) = scenes
            .players
            .values_mut()
            .find(|p| {
                p.link.pid == self.link.pid && p.key == self.profile && p.arrival == self.arrival
            })
            .and_then(|p| p.elite.as_mut())
        {
            for (c, n) in saved {
                *mouse.live_level(c)? = n;
            }
        }
        Ok(())
    }
    fn restore_levels(&mut self) -> Result<()> {
        if self.changed.is_empty() {
            return Ok(());
        }
        self.route_ready(false)?;
        let mut error = None;
        for mut level in std::mem::take(&mut self.changed) {
            let normal = level.normal;
            match level.prepare(&mut self.link, &self.profile, normal) {
                Ok(None) => {}
                Ok(Some(channel)) => {
                    if let Err(e) = level.send(&mut self.link, &self.profile, channel, normal) {
                        error = Some(e);
                    }
                }
                Err(e) => {
                    if !level.relinquished {
                        self.changed.push(level);
                    }
                    error = Some(e);
                }
            }
        }
        error.map_or(Ok(()), Err)
    }
}

#[cfg(test)]
pub(super) fn exercise_kitty_rule(link: Link, change: impl FnOnce()) -> Result<()> {
    let pid = link.pid;
    assert!(companion_switch(pid).is_some());
    assert!(candidate(pid) && power_rule(pid) && display_rule_defined(pid));
    assert!(!candidate(0x0521) && companion_switch(0x0521).is_none());
    let settings = Settings {
        profile: "USB".into(),
        slot: None,
        options: Options {
            display: true,
            minutes: Some(idle_range(pid).unwrap().0),
            ..Default::default()
        },
    };
    let mut rule = Rule::start(
        link,
        settings,
        Activity {
            display_off: Some(false),
            idle: Some(Duration::ZERO),
            pointer: None,
        },
    )?;
    let mut bank = Bank::default();
    rule.apply(&mut bank, 0)?;
    rule.apply(&mut bank, 100)?;
    rule.apply(&mut bank, 0)?;
    change();
    assert!(rule.restore(&mut bank).is_err());
    assert!(rule.changed.is_empty());
    Ok(())
}

#[cfg(test)]
pub(in crate::catalog) fn exercise_elite_dimmer(link: Link, bank: &mut Bank) -> Result<()> {
    let mut rule = Rule::start(
        link,
        Settings {
            profile: "Studio".into(),
            options: Options {
                display: true,
                ..Default::default()
            },
            slot: None,
        },
        Activity {
            display_off: Some(false),
            ..Default::default()
        },
    )?;
    rule.apply(bank, 0)?;
    let pid = super::elite_lighting::PID;
    let p = bank.players.get_mut(&Output::Product(pid)).unwrap();
    p.elite.as_ref().unwrap().check(&mut p.link)?;
    rule.restore(bank)
}

// A power event should never start or stop another device's display
// or idle rule, especially while the desktop is no longer responding.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Update {
    Desktop,
    Sleep,
    #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
    Wake,
}
impl Update {
    fn includes(self, options: Options) -> bool {
        self == Self::Desktop || options.sleep()
    }
    #[cfg(target_os = "linux")]
    fn transition(preparing: bool) -> Self {
        if preparing { Self::Sleep } else { Self::Wake }
    }
}
#[derive(Default)]
pub struct Rules {
    active: BTreeMap<u16, Rule>,
    playback: BTreeMap<u16, playback::Playback>,
    headsets: BTreeMap<u16, headset::Headset>,
    recovery: BTreeMap<u16, (Rule, Instant, Instant)>,
    #[cfg(target_os = "linux")]
    power: Option<power::Monitor>,
    #[cfg(target_os = "linux")]
    power_wake: crate::wake::Wake,
    // Last transition delivered to both editors. The listener may drain
    // a wake during pairing, before either editor may touch hardware.
    desktop_preparing: bool,
    gaps: ActivityGaps,
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    desktop_capabilities: unsynapsed_base::power_events::Capabilities,
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    desktop_shutdown: bool,
    cooler: Option<(Settings, Box<hanbo::Levels>)>,
}

// Each rule owns its motion window. A newly activated profile must not
// inherit a previous rule's three-second hold. The cursor is still global.
#[derive(Default)]
struct Motion {
    pointer: Option<(i32, i32)>,
    moved: Option<Instant>,
}
impl Motion {
    fn sample(&mut self, pointer: Option<(i32, i32)>, now: Instant) -> bool {
        let Some(xy) = pointer else {
            *self = Self::default();
            return false;
        };
        if self.pointer.replace(xy).is_some_and(|old| old != xy) {
            self.moved = Some(now);
        }
        self.moved
            .is_some_and(|t| now.saturating_duration_since(t) < Duration::from_secs(3))
    }
}

fn check_slot(scope: &mut crate::brightness::Scope<'_>, profile: &Profile) -> Result<()> {
    scope.observe(profile.slot(), None)
}

fn brightness(
    l: &mut Link,
    profile: &Profile,
    available: &[Control],
    percent: u8,
    changed: &mut Vec<Level>,
    memory: &mut crate::brightness::Memory,
    scope: crate::brightness::Scope<'_>,
) -> Result<u8> {
    let mut bases = Vec::new();
    let mut owned = BTreeMap::new();
    for &c in available {
        let (Control::Zone { zone, .. }
        | Control::Brightness {
            extended: true,
            zone,
            ..
        }) = c
        else {
            bail!("Not a brightness channel");
        };
        let raw = Level::read(l, c)?;
        let level = changed
            .iter()
            .copied()
            .find(|v| v.control == c)
            .unwrap_or(Level {
                control: c,
                normal: raw,
                last: raw,
                pending: None,
                relinquished: false,
            });
        if level.relinquished || level.pending.is_some() || raw != level.last {
            if let Some(owned) = changed.iter_mut().find(|v| v.control == c) {
                owned.relinquished = true;
            }
            bail!("{} changed in another controller", c.label());
        }
        bases.push((zone, level.normal));
        owned.insert(zone, level);
    }
    let result = memory.adjust_live(scope, &bases, |id, before, next, undo| {
        let level = owned.get_mut(&id).context("Lighting zone missing")?;
        profile.check(l, false)?;
        let raw = Level::read(l, level.control)?;
        let expected = if level.normal == before {
            level.last
        } else {
            scale(before, percent)
        };
        let target = scale(next, percent);
        if level.relinquished || (raw != expected && !(undo && raw == target)) {
            level.relinquished = true;
            bail!(
                "{} changed while adjusting brightness",
                level.control.label()
            );
        }
        level.last = raw;
        if let Some(channel) = level.prepare(l, profile, target)? {
            level.send(l, profile, channel, target)?;
        }
        // A replacement profile can report the same level. Never use
        // its readback to commit this gesture or roll back over it.
        profile
            .check(l, true)
            .inspect_err(|_| level.relinquished = true)?;
        level.normal = next;
        Ok(())
    });
    *changed = owned
        .into_values()
        .filter(|v| v.relinquished || v.normal != v.last || v.pending.is_some())
        .collect();
    let values = result?;
    Ok(crate::brightness::percent(values[0].1))
}

impl Player {
    // A lock or shutdown can close interactive input before the worker
    // receives its power notification. An already-owned Custom keyboard
    // needs only its existing live level for this transition. Do not
    // sample keys, render rows, clear an input error or enter Custom.
    fn flush_dark(&mut self) -> Result<()> {
        if self.game.is_some()
            || self.stream.as_ref().is_none_or(|s| s.reactive.is_none())
            || frame_effects_only(self.link.pid)
        {
            return self.frame();
        }
        ensure!(
            self.scale == 0
                && !self.zones.is_empty()
                && self.zones.values().all(|z| z.last.color == matrix::CUSTOM
                    && matches!(z.last.level, Value::Brightness(_))),
            "Lighting changed during playback"
        );
        with_device_target(self.link.pid, || {
            require_management()?;
            self.check_arrival()?;
            self.key.check(&mut self.link, true)?;
            self.verify_frame_map()?;
            for zone in self.zones.values_mut() {
                zone.put(
                    &mut self.link,
                    &self.key,
                    Frame {
                        color: matrix::CUSTOM,
                        level: Value::Brightness(0),
                    },
                )?;
            }
            Ok(())
        })
    }
}

impl Bank {
    // The shutdown option must keep the LEDs off. A controller may retain
    // Custom Frame across a warm restart, so release a fully confirmed
    // dark stream's native effect while leaving its live brightness at 0.
    // Other players have their own stop semantics and stay dark as before.
    fn stop_dark(&mut self, pid: u16) -> Result<()> {
        let mut error = None;
        for (_, mut player) in self.players.extract_if(.., |_, p| p.link.pid == pid) {
            if player.scale != 0
                || player.stream.is_none()
                || frame_effects_only(pid)
                || player.zones.is_empty()
                || !player.zones.values().all(|z| {
                    z.last.color == matrix::CUSTOM
                        && z.last.level == Value::Brightness(0)
                        && if z.region.shared_argb {
                            shared_argb_restorable(z.region.mask, z.saved.color)
                        } else {
                            super::super::presets::supported(z.region.mask, z.saved.color)
                        }
                })
            {
                continue;
            }
            for zone in player.zones.values_mut() {
                zone.saved.level = zone.last.level;
            }
            if let Err(e) = player.restore() {
                error = Some(e);
            }
        }
        error.map_or(Ok(()), Err)
    }
}

impl Rules {
    /// Modify the normal level behind a temporary idle or motion rule.
    /// No profile, effect or color write is involved. A playing scene owns
    /// its output until playback stops, including its restoration snapshot.
    pub fn brightness(
        &mut self,
        scenes: &mut Bank,
        routes: &radio::Routes,
        memory: &mut crate::brightness::Memory,
        mut scope: crate::brightness::Scope<'_>,
    ) -> Result<u8> {
        let pid = scope.pid;
        ensure!(!self.recovering(pid), "Lighting recovery is pending");
        if pid == hanbo::PID {
            ensure!(scope.slot.is_none(), "No lighting memory on the cooler");
            if let Some(l) = scenes.cooler.as_mut() {
                return memory.program(scope, l.token, 255, l.program.brightness()?, |n| {
                    l.program.set_brightness(n)?;
                    l.frame()
                });
            }
            if let Some((_, levels)) = self.cooler.as_mut() {
                return levels.adjust(memory, scope);
            }
            return hanbo::Levels::open()?.adjust(memory, scope);
        }
        if let Some(player) = scenes.players.values_mut().find(|p| p.link.pid == pid) {
            // A failed check of the player's own device ends capture. A
            // stale gesture for a different slot must leave it alone.
            player
                .key
                .check(&mut player.link, true)
                .inspect_err(|_| player.ambient.interrupt())?;
            check_slot(&mut scope, &player.key)?;
            if let Program::Catalog(profile) = &player.program {
                let mut levels = Vec::new();
                for (&id, zone) in &player.zones {
                    let Value::Brightness(raw) = profile.frame(id, zone.saved)?.level else {
                        bail!("Unknown profile brightness");
                    };
                    levels.push((id, raw));
                }
                let next = memory.adjust(scope, Some(player.token), &levels, |id, _, raw| {
                    let Program::Catalog(profile) = &mut player.program else {
                        bail!("Lighting program changed");
                    };
                    profile.set_level(id, raw)?;
                    player.frame()
                })?;
                return Ok(crate::brightness::percent(next[0].1));
            }
            // A refresh can update some layers before a later read fails.
            // Roll back only to the last complete frame, without sampling.
            let mut previous = player.program.screen().then(|| player.program.clone());
            return memory.program(
                scope,
                player.token,
                255,
                player.program.brightness()?,
                |n| {
                    let result = player
                        .program
                        .set_brightness(n)
                        .and_then(|()| player.frame());
                    if result.is_err()
                        && let Some(program) = previous.take()
                    {
                        player.ambient.interrupt();
                        player.program = program;
                    }
                    result
                },
            );
        }
        if let Some(rule) = self.active.get_mut(&pid) {
            rule.profile.check(&mut rule.link, true)?;
            check_slot(&mut scope, &rule.profile)?;
            ensure!(rule.same_route()?, "Lighting zones changed");
            return brightness(
                &mut rule.link,
                &rule.profile,
                &rule.controls,
                rule.scale,
                &mut rule.changed,
                memory,
                scope,
            );
        }
        let mut l = open_levels(pid, routes)?;
        ensure!(l.pid == pid, "Lighting connection changed");
        let profile = Profile::current(&mut l)?;
        check_slot(&mut scope, &profile)?;
        let all = controls(&mut l)?;
        brightness(&mut l, &profile, &all, 100, &mut vec![], memory, scope)
    }

    #[cfg(all(target_os = "linux", feature = "test-support"))]
    pub fn simulate_power(&mut self) -> impl Fn(Option<std::os::fd::OwnedFd>) + use<> {
        let (monitor, send) = power::Monitor::simulated();
        self.power = Some(monitor);
        move |delay| send.send(delay.map(Into::into)).unwrap()
    }

    #[cfg(target_os = "linux")]
    pub fn wake_on_power(&mut self, wake: crate::wake::Wake) {
        self.power_wake = wake;
    }
    // Relinquish the device without restoring it. Keep the worker's
    // wake channel so the user can turn lighting management back on.
    pub fn relinquish(&mut self) {
        *self = Self {
            #[cfg(target_os = "linux")]
            power_wake: self.power_wake.clone(),
            #[cfg(any(target_os = "windows", target_os = "macos"))]
            desktop_capabilities: self.desktop_capabilities,
            ..Default::default()
        };
    }
    // A motion override is still armed while the pointer is stationary.
    // Releasing its current levels does not relinquish ownership.
    pub fn check_native_dimming(&self, pid: u16) -> Result<()> {
        ensure!(
            !self.recovering(pid)
                && self
                    .active
                    .get(&pid)
                    .is_none_or(|r| r.settings.options.moving.is_none()),
            "Another lighting session is active"
        );
        Ok(())
    }
    #[cfg(windows)]
    pub fn has_sessions(&self) -> bool {
        !self.active.is_empty()
            || !self.playback.is_empty()
            || !self.headsets.is_empty()
            || !self.recovery.is_empty()
            || self.cooler.is_some()
    }
    pub fn has_session(&self, pid: u16) -> bool {
        self.active.contains_key(&pid)
            || self.playback.contains_key(&pid)
            || self.headsets.contains_key(&pid)
            || self.recovery.contains_key(&pid)
            || (pid == hanbo::PID && self.cooler.is_some())
    }

    pub fn status(&self) -> Status {
        self.active
            .iter()
            .map(|(&id, r)| (id, r.settings.clone()))
            .chain(
                self.playback
                    .iter()
                    .map(|(&id, r)| (id, r.settings.clone())),
            )
            .chain(
                self.headsets
                    .iter()
                    .map(|(&id, h)| (id, h.settings.clone())),
            )
            .chain(self.cooler.iter().map(|(s, _)| (hanbo::PID, s.clone())))
            .collect()
    }
    pub fn retain(&mut self, ids: &[u16]) {
        self.active.retain(|id, _| ids.contains(id));
        self.playback.retain(|id, _| ids.contains(id));
        self.headsets.retain(|_, h| h.attached(ids));
        self.recovery.retain(|id, _| ids.contains(id));
        if !ids.contains(&hanbo::PID) {
            self.cooler = None
        }
    }
    pub fn overlay(&self, pid: u16, session: &mut Session, rows: &mut Readings) {
        if let Some(h) = self.headsets.get(&pid) {
            h.overlay(session, rows);
            return;
        }
        if pid == hanbo::PID
            && let Some((_, levels)) = &self.cooler
            && let Some(super::super::SpecialSession::Hanbo(c)) = &mut session.1
        {
            levels.override_levels(c, rows);
            return;
        }
        if let Some(rule) = self.active.get(&pid)
            && rule.check_arrival().is_ok()
            && rule.profile.id() == session.2
            && let Some((l, allowed)) = &mut session.0
            && l.pid == pid
        {
            for (c, v) in allowed {
                rule.override_value(*c, v);
            }
            for (c, v) in rows {
                if let Ok(v) = v {
                    rule.override_value(*c, v);
                }
            }
        }
    }
    pub fn before_scene_stop(
        &mut self,
        scenes: &mut Bank,
        token: u64,
        target: Option<Output>,
    ) -> Result<()> {
        let ids: Vec<_> = scenes
            .players
            .iter()
            .filter_map(|(t, s)| {
                (s.token == token && target.is_none_or(|a| a == *t)).then_some(s.link.pid)
            })
            .collect();
        for pid in ids {
            self.release(pid, scenes)?;
        }
        Ok(())
    }
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    pub fn set_desktop_capabilities(
        &mut self,
        caps: unsynapsed_base::power_events::Capabilities,
        scenes: &mut Bank,
    ) -> Result<()> {
        let previous = self.desktop_capabilities;
        self.desktop_capabilities = caps;
        if caps.sleep || caps.shutdown || !(previous.sleep || previous.shutdown) {
            return Ok(());
        }

        // No matching wake or cancellation can arrive after listener loss.
        // Keep unrelated display, idle and motion rules at their current
        // level until their next activity sample. Only a sleep-only rule
        // needs to restore now, on the original verified connection.
        self.desktop_preparing = false;
        self.desktop_shutdown = false;
        if !self.options().any(|(_, opts)| opts.sleep) {
            return Ok(());
        }
        for rule in self.active.values_mut() {
            rule.settings.options.sleep = false;
            rule.resume_until = None;
        }
        if let Some((settings, _)) = &mut self.cooler {
            settings.options.sleep = false;
        }
        let inactive: Vec<_> = self
            .options()
            .filter_map(|(pid, opts)| (!opts.enabled()).then_some(pid))
            .collect();
        let mut failure = None;
        for pid in inactive {
            if let Err(error) = self.stop(Some(pid), scenes) {
                failure = Some(error);
            }
        }
        let message = "Sleep lighting stopped. Check the connection and active profile.";
        if let Some(error) = failure {
            return Err(error).context(message);
        }
        bail!(message)
    }
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    pub fn desktop_power_available(&self, pid: u16) -> bool {
        desktop_power_supported(pid, self.desktop_capabilities)
    }
    /// All lighting editors share one listener and, on Linux, one delay
    /// inhibitor. Establish it before applying any part of a profile.
    pub fn prepare_sleep(&mut self) -> Result<()> {
        #[cfg(target_os = "linux")]
        if self.power.is_none() {
            self.power = Some(power::Monitor::start(self.power_wake.clone())?);
        }
        #[cfg(any(target_os = "windows", target_os = "macos"))]
        ensure!(
            self.desktop_capabilities.sleep || self.desktop_capabilities.shutdown,
            "Power lighting needs a live lighting route and an available desktop power listener."
        );
        #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
        return Err(anyhow::anyhow!(
            "Power lighting needs a live lighting route and an available desktop power listener."
        ));
        #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
        Ok(())
    }

    pub fn change(&mut self, r: Request, scenes: &mut Bank, routes: &radio::Routes) -> Result<()> {
        ensure!(!self.recovering(r.pid), "Lighting recovery is pending");
        if playback_only(r.pid) || headset_effect(r.pid) {
            ensure!(!routes.contains_key(&r.pid), "Lighting connection changed");
            let signal = r
                .target
                .as_ref()
                .map(|_| sample_activity())
                .unwrap_or_default();
            if headset_effect(r.pid) {
                return self.change_headset(r, signal);
            }
            return self.change_playback(r, scenes, signal);
        }
        ensure!(r.scene.is_none(), "The lighting target changed.");
        if let Some(minutes) = r.target.as_ref().and_then(|s| s.options.minutes) {
            ensure!(
                idle_range(r.pid).is_some_and(|(lo, hi)| (lo..=hi).contains(&minutes)),
                "Idle lighting is unavailable or the timeout is invalid."
            );
        }
        #[cfg(any(target_os = "windows", target_os = "macos"))]
        ensure!(
            !r.target.as_ref().is_some_and(|s| s.options.sleep())
                || self.desktop_power_available(r.pid),
            "Power lighting needs a live lighting route and an available desktop power listener."
        );
        if r.target.as_ref().is_some_and(|s| s.options.sleep()) {
            self.prepare_sleep()?;
        }
        let signal = if r
            .target
            .as_ref()
            .is_some_and(|s| s.options.needs_activity())
        {
            sample_activity()
        } else {
            Activity::default()
        };
        if r.pid == hanbo::PID {
            let next = if let Some(s) = r.target {
                ensure!(
                    s.slot.is_none() && s.options.enabled() && s.options.moving.is_none(),
                    "Select display or idle dimming for the cooler"
                );
                s.options.check(signal)?;
                Some((s, Box::new(hanbo::Levels::open()?)))
            } else {
                None
            };
            self.stop(Some(r.pid), scenes)?;
            self.cooler = next;
            return self.tick(scenes);
        }
        let pid = r.pid;
        self.change_rule(r, scenes, routes, signal, || open_levels(pid, routes))
    }
    fn change_rule(
        &mut self,
        r: Request,
        scenes: &mut Bank,
        routes: &radio::Routes,
        signal: Activity,
        open: impl FnOnce() -> Result<Link>,
    ) -> Result<()> {
        let next = if let Some(settings) = r.target {
            ensure!(settings.options.enabled(), "Choose a lighting rule.");
            ensure!(
                settings.options.moving.is_none()
                    || (wireless(r.pid, routes)
                        && PRODUCTS.get(&r.pid).is_some_and(
                            |p| official_dimming(p.model) || unofficial_dimming(r.pid)
                        )),
                "Smart Dimming needs a wireless mouse."
            );
            settings.options.check(signal)?;
            if let Some(rule) = self.active.get(&r.pid) {
                rule.check_arrival()?;
                if rule.settings == settings {
                    return Ok(());
                }
            }
            // Rule::start only reads the original scoped device and
            // validates the complete profile and live channels. Do this
            // before stopping the working rule. The new rule captures its
            // brightness baseline only when it first applies an override.
            Some(Rule::start(open()?, settings, signal)?)
        } else {
            None
        };
        self.stop(Some(r.pid), scenes)?;
        if let Some(rule) = next {
            self.active.insert(r.pid, rule);
        }
        Ok(())
    }
    // A brightness edit or a Studio transition must see the original level.
    // The next desktop sample can resume from the user's new value.
    pub fn release(&mut self, pid: u16, scenes: &mut Bank) -> Result<()> {
        ensure!(!self.recovering(pid), "Lighting recovery is pending");
        self.release_playback(Some(pid), scenes);
        self.stop_headsets(Some(pid))?;
        if pid == hanbo::PID
            && let Some((_, c)) = self.cooler.as_mut()
            && let Err(e) = c.release()
        {
            self.cooler = None;
            return Err(e).context("Check cooler brightness before continuing");
        }
        if let Some(r) = self.active.get_mut(&pid)
            && let Err(e) = r.restore(scenes)
        {
            if let Some(rule) = self.active.remove(&pid) {
                self.defer_restore(pid, rule, Instant::now());
            }
            return Err(e).context("Check live brightness before continuing");
        }
        if let Some(r) = self.active.get_mut(&pid) {
            r.motion = Motion::default();
        }
        Ok(())
    }
    /// A committed Windows session end is final. Apply the shutdown rule
    /// once during stop, without passing through wake or retry recovery.
    #[cfg(windows)]
    pub fn stop_on_shutdown(&mut self, scenes: &mut Bank) -> Result<()> {
        self.desktop_preparing = true;
        self.desktop_shutdown = true;
        self.stop(None, scenes)
    }

    pub fn stop(&mut self, pid: Option<u16>, scenes: &mut Bank) -> Result<()> {
        self.stop_rules(
            pid,
            scenes,
            #[cfg(target_os = "linux")]
            Some(|_| ()),
        )
    }

    /// Share the final logind sample with the dedicated mouse and dock.
    /// The receiver is off limits if pairing owned it at exit.
    #[cfg(target_os = "linux")]
    pub fn stop_on_exit(
        &mut self,
        scenes: &mut Bank,
        pairing: bool,
        notify: impl FnOnce(crate::lighting::PowerEvent),
    ) -> Result<()> {
        self.stop_rules(None, scenes, (!pairing).then_some(notify))
    }

    fn stop_rules(
        &mut self,
        pid: Option<u16>,
        scenes: &mut Bank,
        #[cfg(target_os = "linux")] notify: Option<impl FnOnce(crate::lighting::PowerEvent)>,
    ) -> Result<()> {
        let mut error = self.stop_headsets(pid).err();
        self.release_playback(pid, scenes);
        if let Some(id) = pid {
            ensure!(!self.recovering(id), "Lighting recovery is pending");
        } else {
            // One final attempt on the original connection; never carry recovery across exit.
            #[cfg(any(target_os = "windows", target_os = "macos"))]
            if !self.desktop_preparing && !self.desktop_shutdown {
                self.retry_restore(scenes, Instant::now(), true);
            }
            // Linux shutdown state is sampled below; do not relight here.
            self.recovery.clear();
        }
        // A prepare or cancellation can arrive during cleanup, after the
        // worker's last poll. Drain once for both editors and keep the
        // delay through the dedicated writes and the final Studio frame.
        #[cfg(target_os = "linux")]
        let final_power = if pid.is_none()
            && let Some(mut monitor) = self.power.take()
            && let Some(notify) = notify
            && let Ok(sample) = monitor.sample()
        {
            if let Some(event) = self.power_transition(sample.preparing, sample.delay.is_some()) {
                notify(event);
            }
            Some((sample.preparing, sample.delay))
        } else {
            None
        };
        #[cfg(target_os = "linux")]
        if let Some((true, _delay)) = final_power {
            for (id, mut rule) in self.active.extract_if(.., |_, r| r.settings.options.sleep) {
                if let Err(e) = rule.apply(scenes, 0) {
                    scenes.players.retain(|_, player| player.link.pid != id);
                    error = Some(e);
                } else if let Err(e) = scenes.stop_dark(id) {
                    error = Some(e);
                }
            }
            if let Some((_, mut c)) = self.cooler.take_if(|(s, _)| s.options.sleep)
                && let Err(e) = c.apply(0)
            {
                error = Some(e);
            }
        }
        #[cfg(any(target_os = "windows", target_os = "macos"))]
        if pid.is_none() && self.desktop_shutdown {
            for (id, mut rule) in self
                .active
                .extract_if(.., |_, r| r.settings.options.sleep())
            {
                if let Err(e) = rule.apply(scenes, 0) {
                    // Do not let a subsequent Bank::stop relight a partly
                    // darkened player or repeat an uncertain transfer.
                    scenes.players.retain(|_, player| player.link.pid != id);
                    error = Some(e);
                } else if let Err(e) = scenes.stop_dark(id) {
                    error = Some(e);
                }
            }
            if let Some((_, mut c)) = self.cooler.take_if(|(s, _)| s.options.sleep())
                && let Err(e) = c.apply(0)
            {
                error = Some(e);
            }
        }
        if pid.is_none_or(|n| n == hanbo::PID)
            && let Some((_, mut c)) = self.cooler.take()
        {
            error = c.release().err().or(error)
        }
        let stopped: Vec<_> = self
            .active
            .extract_if(.., |&id, _| pid.is_none_or(|p| p == id))
            .collect();
        for (id, mut rule) in stopped {
            if let Err(e) = rule.restore(scenes) {
                if pid.is_some() {
                    self.defer_restore(id, rule, Instant::now());
                }
                error = Some(e);
            }
        }
        error.map_or(Ok(()), Err)
    }
    pub fn recovering(&self, pid: u16) -> bool {
        self.recovery.contains_key(&pid)
    }
    fn defer_restore(&mut self, pid: u16, rule: Rule, now: Instant) {
        if rule.check_arrival().is_ok() && rule.changed.iter().any(|level| !level.relinquished) {
            self.recovery.insert(
                pid,
                (
                    rule,
                    now + Duration::from_secs(4),
                    now + Duration::from_secs(20),
                ),
            );
        }
    }
    fn retry_restore(&mut self, scenes: &mut Bank, now: Instant, final_attempt: bool) {
        self.recovery.retain(|_, (rule, next, deadline)| {
            if now >= *deadline || rule.check_arrival().is_err() {
                return false;
            }
            if !final_attempt && now < *next {
                return true;
            }
            *next = now + Duration::from_secs(4);
            if scenes.players.values().any(|p| p.link.pid == rule.link.pid) {
                return false;
            }
            // restore_levels verifies the original profile and layout, then
            // checks ownership per channel. An external edit to one zone
            // must not strand the remaining zones at zero on wake. Only a
            // failed preflight can leave a channel eligible for another try.
            rule.restore_levels().is_err() && !rule.changed.is_empty() && !final_attempt
        });
    }
    fn options(&self) -> impl Iterator<Item = (u16, Options)> + '_ {
        self.active
            .iter()
            .map(|(&id, r)| (id, r.settings.options))
            .chain(
                self.playback
                    .iter()
                    .map(|(&id, r)| (id, r.settings.options)),
            )
            .chain(
                self.headsets
                    .iter()
                    .map(|(&id, h)| (id, h.settings.options)),
            )
            .chain(self.cooler.iter().map(|(s, _)| (hanbo::PID, s.options)))
    }
    #[cfg(target_os = "linux")]
    fn power_state(&mut self, scenes: &mut Bank, dedicated: bool) -> Result<power::Sample> {
        if !dedicated && !self.options().any(|(_, opts)| opts.sleep) {
            self.power = None;
            return Ok(power::Sample::default());
        }
        let Some(monitor) = &mut self.power else {
            bail!("Sleep lighting stopped. Check the connection and active profile.");
        };
        match monitor.sample() {
            Ok(state) => Ok(state),
            Err(e) => {
                self.power = None;
                // Keep independent rules running. The next activity sample
                // decides their level without briefly relighting a dark display.
                for rule in self.active.values_mut() {
                    rule.settings.options.sleep = false;
                    rule.resume_until = None;
                }
                if let Some((settings, _)) = &mut self.cooler {
                    settings.options.sleep = false;
                }
                let inactive: Vec<_> = self
                    .options()
                    .filter_map(|(pid, o)| (!o.enabled()).then_some(pid))
                    .collect();
                let mut failure = e;
                for pid in inactive {
                    if let Err(restore) = self.stop(Some(pid), scenes) {
                        failure = restore.context("Check device brightness");
                    }
                }
                Err(failure)
                    .context("Sleep lighting stopped. Check the connection and active profile.")
            }
        }
    }
    /// Only the verified live dimmer and cooler routes can own a sleep blackout.
    pub fn sleep_rule(&self, pid: u16) -> Option<&Settings> {
        let settings = if pid == hanbo::PID {
            &self.cooler.as_ref()?.0
        } else {
            &self.active.get(&pid)?.settings
        };
        settings.options.sleep().then_some(settings)
    }

    /// Query after the power event so exit and queued edits cannot restore
    /// brightness over a pending sleep or shutdown.
    pub fn power_preparing(&self) -> bool {
        self.desktop_preparing
    }

    /// Poll only the channel when a request wakes a busy worker. Ordinary
    /// lighting stays on schedule. Returns true if a prepare was skipped
    /// and the previous dock reading must expire.
    #[cfg(target_os = "linux")]
    pub fn power_event(
        &mut self,
        scenes: &mut Bank,
        pairing: bool,
        dedicated: bool,
        notify: impl FnOnce(crate::lighting::PowerEvent),
    ) -> Result<bool> {
        use crate::lighting::PowerEvent;
        if self.power.is_none() && !dedicated {
            self.desktop_preparing = false;
            return Ok(false);
        }
        if pairing {
            return Ok(self
                .power
                .as_mut()
                .is_some_and(power::Monitor::skip_during_pairing));
        }
        let sample = match self.power_state(scenes, dedicated) {
            Ok(state) => state,
            Err(e) => {
                self.desktop_preparing = false;
                if dedicated {
                    notify(PowerEvent::Unavailable);
                }
                return Err(e);
            }
        };
        // Keep the inhibitor through *both* sets of live writes. One
        // unresponsive device must not prevent the others from dimming.
        if let Some(event) = self.power_transition(sample.preparing, sample.delay.is_some()) {
            if dedicated {
                notify(event);
            }
            self.update(scenes, Update::transition(sample.preparing))?;
        }
        Ok(sample.missed)
    }

    #[cfg(target_os = "linux")]
    fn power_transition(
        &mut self,
        preparing: bool,
        renewed: bool,
    ) -> Option<crate::lighting::PowerEvent> {
        use crate::lighting::PowerEvent;
        // A queued wake followed by shutdown can leave the boolean
        // unchanged. A fresh delay fd marks a new transition even then.
        // Never interpose a stale wake between two dark states.
        if preparing == self.desktop_preparing && !renewed {
            return None;
        }
        self.desktop_preparing = preparing;
        Some(if preparing {
            PowerEvent::Sleep
        } else {
            PowerEvent::Wake
        })
    }
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    pub fn desktop_power_event(
        &mut self,
        scenes: &mut Bank,
        sleeping: bool,
        shutting_down: bool,
        resumed: bool,
    ) -> Result<()> {
        self.desktop_shutdown = shutting_down;
        let preparing = sleeping || shutting_down;
        if self.desktop_preparing == preparing && (preparing || !resumed) {
            return Ok(());
        }
        self.desktop_preparing = preparing;
        self.update(
            scenes,
            if preparing {
                Update::Sleep
            } else {
                Update::Wake
            },
        )
    }
    pub fn tick(&mut self, scenes: &mut Bank) -> Result<()> {
        // Only power_event consumes notifications. A second drain here
        // could steal a wake from the other editor.
        self.update(
            scenes,
            if self.desktop_preparing {
                Update::Sleep
            } else {
                Update::Desktop
            },
        )
    }
    fn update(&mut self, scenes: &mut Bank, event: Update) -> Result<()> {
        if event == Update::Desktop {
            self.retry_restore(scenes, Instant::now(), false);
        }
        if self.active.is_empty()
            && self.playback.is_empty()
            && self.headsets.is_empty()
            && self.cooler.is_none()
        {
            return Ok(());
        }
        let signal = if event != Update::Sleep
            && self
                .options()
                .any(|(_, o)| event.includes(o) && o.needs_activity())
        {
            sample_activity()
        } else {
            Activity::default()
        };
        self.advance(scenes, signal, Instant::now(), event)
    }
    fn advance(
        &mut self,
        scenes: &mut Bank,
        a: Activity,
        now: Instant,
        event: Update,
    ) -> Result<()> {
        let mut error = self.advance_playback(scenes, a, event).err();
        if let Err(e) = self.advance_headsets(a, event) {
            error = Some(e);
        }
        if event != Update::Desktop {
            self.gaps = ActivityGaps::default();
        }
        if event != Update::Sleep {
            self.gaps.sample(a, now);
        }
        let percent = |opts: Options, motion| -> Result<Option<u8>> {
            if event == Update::Sleep {
                return Ok(Some(0));
            }
            let n = opts.percent(a, motion);
            if !opts.sleep() {
                opts.check(a)?;
            } else if n != 0
                && self.gaps.waiting(
                    now,
                    opts.display,
                    opts.minutes.is_some(),
                    opts.moving.is_some(),
                )
            {
                return Ok(None);
            }
            Ok(Some(n))
        };
        if let Some((settings, c)) = self.cooler.as_mut()
            && event.includes(settings.options)
            && let Err(e) =
                percent(settings.options, false).and_then(|n| n.map_or(Ok(()), |n| c.apply(n)))
        {
            let restore = c.release();
            self.cooler = None;
            error = Some(
                restore
                    .err()
                    .unwrap_or(e)
                    .context("Check cooler lighting before restarting the rule"),
            )
        }
        for (id, mut rule) in self
            .active
            .extract_if(.., |_, r| {
                let opts = r.settings.options;
                if !event.includes(opts) {
                    return false;
                }
                if event != Update::Desktop {
                    r.motion = Motion::default();
                    r.resume_until =
                        (event != Update::Sleep && r.scale == 0).then_some(now + WAKE_GRACE);
                }
                let moving = event != Update::Sleep
                    && opts.moving.is_some()
                    && r.motion.sample(a.pointer, now);
                let result = percent(opts, moving).and_then(|n| {
                    let Some(n) = n else {
                        return r.check_arrival();
                    };
                    r.apply_at(scenes, n, now)
                });
                match result {
                    Ok(()) => false,
                    Err(e) => {
                        r.interrupt_ambient(scenes);
                        error = Some(e.context(format!(
                            "Lighting rule stopped for {}",
                            PRODUCTS[&r.link.pid].name
                        )));
                        true
                    }
                }
            })
            .collect::<Vec<_>>()
        {
            if let Err(e) = rule.restore(scenes) {
                self.defer_restore(id, rule, now);
                error = Some(e.context("Check live brightness before restarting this rule"));
            }
        }
        error.map_or(Ok(()), Err)
    }
}
// The base crate is a dependency and does not inherit the engine's test
// configuration. Tests supply synthetic activity directly to advance().
fn sample_activity() -> Activity {
    if crate::TEST_SUPPORT {
        Activity::default()
    } else {
        activity::sample()
    }
}

pub fn wireless(pid: u16, routes: &radio::Routes) -> bool {
    PRODUCTS.get(&pid).is_some_and(|p| {
        !p.bluetooth && p.family == "Mouse" && (p.mouse_receiver() || routes.contains_key(&pid))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::tests::fake;

    #[test]
    fn idle_fallback_uses_live_routes_and_keeps_existing_ranges() {
        assert_eq!(idle_range(0x7e), Some((1, 15)));
        assert!(idle_fallback(0x7e));
        assert!(!idle_fallback(0xaf));
        assert!(!idle_fallback(0));
        assert_eq!(idle_range(0xaf), Some((1, 15)));
        assert_eq!(idle_range(0xb1), None);
        assert_eq!(idle_range(0x233), None);
        assert_eq!(idle_range(0), None);
    }

    #[test]
    fn fallback_never_duplicates_native_timers_or_invents_display_rules() {
        use crate::product::{Preference, Preferences, preference_key};
        let prefs = Preferences::from([
            (
                preference_key("Lighting", "Switch Off Lighting", "Display Off"),
                Preference::Toggle(true),
            ),
            (
                preference_key("Lighting", "Switch Off Lighting", "Idle"),
                Preference::Toggle(true),
            ),
        ]);
        for p in PRODUCTS.values() {
            if native_idle(p) {
                assert!(!idle_fallback(p.pid));
            }
            if idle_fallback(p.pid) {
                assert!(candidate(p.pid) && brightness_available(p));
                assert_eq!(idle_range(p.pid), Some((1, 15)));
                assert_eq!(options(p.pid, &prefs, false).minutes, Some(1));
                assert_eq!(
                    options(p.pid, &prefs, false).display,
                    display_rule_defined(p.pid)
                );
            }
        }
    }

    #[test]
    fn motion_windows_are_independent_and_expire() {
        let t = Instant::now();
        let mut old = Motion::default();
        let mut new = Motion::default();
        assert!(!old.sample(Some((0, 0)), t));
        assert!(old.sample(Some((1, 0)), t));
        assert!(!new.sample(Some((1, 0)), t));
        assert!(old.sample(Some((1, 0)), t + Duration::from_secs(2)));
        assert!(!old.sample(Some((1, 0)), t + Duration::from_secs(3)));
        assert!(!old.sample(None, t));
        assert!(!old.sample(Some((9, 0)), t));
    }

    #[test]
    fn a_stale_replacement_does_not_drop_or_restore_an_active_rule() -> Result<()> {
        let mut rules = Rules::default();
        let mut bank = Bank::default();
        let pid = 0xf2c;
        let mut current = rule()?;
        current.apply(&mut bank, 25)?;
        let before = levels(&mut current)?;
        let original = current.settings.clone();
        rules.active.insert(pid, current);
        let target = Settings {
            profile: "Stale".into(),
            slot: Some(Slot::named(1, "Stale")),
            options: Options {
                display: true,
                ..Default::default()
            },
        };
        let request = Request {
            pid,
            scene: None,
            target: Some(target),
        };
        let result = rules.change_rule(
            request,
            &mut bank,
            &Default::default(),
            signal(0, false, 0),
            || Ok(fake(pid)),
        );
        assert!(result.is_err());
        let retained = rules.active.get_mut(&pid).unwrap();
        assert_eq!(retained.settings, original);
        assert_eq!(levels(retained)?, before);
        Ok(())
    }

    #[test]
    fn native_dimming_waits_until_motion_ownership_ends() -> Result<()> {
        let mut rules = Rules::default();
        let mut bank = Bank::default();
        rules.active.insert(0xf2c, rule()?);
        assert!(rules.check_native_dimming(0xf2c).is_err());
        assert!(rules.check_native_dimming(0xb0).is_ok());
        rules.release(0xf2c, &mut bank)?;
        assert!(rules.check_native_dimming(0xf2c).is_err());
        // Display and idle rules are independent of motion.
        rules
            .active
            .get_mut(&0xf2c)
            .unwrap()
            .settings
            .options
            .moving = None;
        assert!(rules.check_native_dimming(0xf2c).is_ok());
        Ok(())
    }

    #[test]
    fn dial_respects_adaptive_brightness_and_yields_to_external_levels() -> Result<()> {
        use crate::brightness::{Memory, Scope, Turns};
        let mut r = rule()?;
        let mut bank = Bank::default();
        r.apply(&mut bank, 25)?;
        let mut rules = Rules::default();
        rules.active.insert(0xf2c, r);
        let mut memory = Memory::default();
        let mut turns = Turns::default();
        turns.push(crate::catalog::backlight::Action::Up);
        let scope = Scope {
            pid: 0xf2c,
            slot: None,
            turns: &turns,
            origin: Default::default(),
        };
        assert_eq!(
            rules.brightness(&mut bank, &Default::default(), &mut memory, scope)?,
            51
        );
        let r = rules.active.get_mut(&0xf2c).unwrap();
        assert_eq!(levels(r)?, [33, 33]);
        r.apply(&mut bank, 100)?;
        assert_eq!(levels(r)?, [130, 130]);
        r.apply(&mut bank, 0)?;
        let c = r.controls[1];
        c.write_at(&mut r.link, 0, Value::Brightness(0), Value::Brightness(183))?;
        assert!(
            rules
                .brightness(&mut bank, &Default::default(), &mut memory, scope)
                .is_err()
        );
        let r = rules.active.get_mut(&0xf2c).unwrap();
        assert_eq!(levels(r)?, [0, 183]);
        Ok(())
    }
    fn display_rule(l: Link, slot: Option<Slot>) -> Result<Rule> {
        Rule::start(
            l,
            Settings {
                profile: "Work".into(),
                options: Options {
                    display: true,
                    ..Default::default()
                },
                slot,
            },
            signal(0, false, 0),
        )
    }

    #[test]
    fn a_missing_region_list_cannot_abandon_a_verified_live_level() -> Result<()> {
        let pid = 0x21e;
        let (l, state) = super::super::mode_tests::device(pid, &[3]);
        let mut rules = Rules::default();
        let mut bank = Bank::default();
        let mut current = display_rule(l, None)?;
        current.apply(&mut bank, 0)?;
        let regions = std::mem::take(&mut state.borrow_mut().regions);
        rules.active.insert(pid, current);
        assert!(rules.stop(Some(pid), &mut bank).is_err());
        assert!(rules.recovering(pid));
        let now = Instant::now() + Duration::from_secs(5);
        rules.retry_restore(&mut bank, now, false);
        assert!(rules.recovering(pid));
        assert_eq!(state.borrow().writes, [vec![15, 4, 0, 5, 0]]);
        state.borrow_mut().regions = regions;
        rules.retry_restore(&mut bank, now + Duration::from_secs(5), false);
        assert!(!rules.recovering(pid));
        assert_eq!(
            state.borrow().writes,
            [vec![15, 4, 0, 5, 0], vec![15, 4, 0, 5, 127]]
        );
        Ok(())
    }

    #[test]
    fn a_rejected_live_level_does_not_authorize_wake_or_dial_rollback() -> Result<()> {
        use crate::brightness::{Memory, Scope, Turns};
        let pid = 0x21e;
        for dial in [false, true] {
            for status in [3, 4, 5] {
                let (link, state) = super::super::mode_tests::device(pid, &[3]);
                let mut rules = Rules::default();
                let mut bank = Bank::default();
                rules.active.insert(pid, display_rule(link, None)?);
                // A competing controller can choose the same value as our
                // rejected SET. Status 4 still allows a verified readback.
                state.borrow_mut().set_status = Some((4, status));
                let result = if dial {
                    let mut turns = Turns::default();
                    turns.push(crate::catalog::backlight::Action::Toggle);
                    let scope = Scope {
                        pid,
                        slot: None,
                        turns: &turns,
                        origin: Default::default(),
                    };
                    rules
                        .brightness(
                            &mut bank,
                            &Default::default(),
                            &mut Memory::default(),
                            scope,
                        )
                        .map(drop)
                } else {
                    rules.advance(
                        &mut bank,
                        signal(0, true, 0),
                        Instant::now(),
                        Update::Desktop,
                    )
                };
                state.borrow_mut().set_status = None;
                assert_eq!(result.is_ok(), status == 4, "dial={dial}, status={status}");
                rules.stop(Some(pid), &mut bank)?;
                let mut expected = vec![vec![15, 4, 0, 5, 0]];
                if !dial && status == 4 {
                    expected.push(vec![15, 4, 0, 5, 127]);
                }
                assert_eq!(state.borrow().writes, expected);
                assert!(!rules.recovering(pid));
            }
        }
        Ok(())
    }

    #[test]
    fn a_lost_wake_set_is_not_repeated_by_automatic_cleanup() -> Result<()> {
        let pid = 0x21e;
        let (link, state) = super::super::mode_tests::device(pid, &[3]);
        let mut rules = Rules::default();
        let mut bank = Bank::default();
        let mut rule = display_rule(link, None)?;
        rule.apply(&mut bank, 0)?;
        rules.active.insert(pid, rule);
        // The mock interrupts the first SET in transport, before storing
        // it. A retry would visibly raise the level in the write log.
        state.borrow_mut().fail_lighting = Some((4, 1));
        let wake = rules.advance(
            &mut bank,
            signal(0, false, 0),
            Instant::now(),
            Update::Desktop,
        );
        assert!(wake.is_err());
        assert_eq!(state.borrow().fail_lighting, Some((4, 0)));
        assert_eq!(state.borrow().writes, [vec![15, 4, 0, 5, 0]]);
        assert!(!rules.recovering(pid));
        Ok(())
    }

    #[test]
    fn stopping_retries_only_unreadable_preflight_and_never_repeats_a_set() -> Result<()> {
        let pid = 0x21e;
        // First ownership GET, final zone GET, first readback after SET, SET itself.
        for (op, nth, recover, succeeds) in [
            (0x84, 1, true, false),
            (0x80, 2, true, false),
            (0x84, 2, false, true),
            (0x04, 1, false, false),
        ] {
            let (l, state) = super::super::mode_tests::device(pid, &[3]);
            let mut rules = Rules::default();
            let mut bank = Bank::default();
            let mut current = display_rule(l, None)?;
            current.apply(&mut bank, 0)?;
            rules.active.insert(pid, current);
            state.borrow_mut().fail_lighting = Some((op, nth));
            assert_eq!(rules.stop(Some(pid), &mut bank).is_ok(), succeeds);
            assert_eq!(state.borrow().fail_lighting, Some((op, 0)));
            assert_eq!(rules.recovering(pid), recover);
            let before = vec![15, 4, 0, 5, 0];
            if recover {
                assert_eq!(state.borrow().writes, std::slice::from_ref(&before));
            }
            rules.retry_restore(&mut bank, Instant::now() + Duration::from_secs(5), false);
            assert!(!rules.recovering(pid));
            if op == 4 {
                assert_eq!(state.borrow().writes, [before]);
            } else {
                assert_eq!(state.borrow().writes, [before, vec![15, 4, 0, 5, 127]]);
            }
        }
        Ok(())
    }

    #[test]
    fn a_fixed_backlight_and_studio_share_one_volatile_address() -> Result<()> {
        use super::super::mode_tests::{device, keyboard_player};
        let pid = 0x21e;
        let (l, state) = device(pid, &[3]);
        let regions = std::mem::take(&mut state.borrow_mut().regions);
        let mut rule = display_rule(l, None)?;
        let mut bank = Bank::default();
        rule.apply(&mut bank, 0)?;
        state.borrow_mut().regions = regions;
        rule.restore(&mut bank)?;
        assert_eq!(levels(&mut rule)?, [127]);
        state.borrow_mut().writes.clear();
        let (player, _) = keyboard_player(pid, 6, 22, 0x62)?;
        let target = Output::Product(pid);
        bank.players.insert(target, player);
        rule.apply(&mut bank, 25)?;
        assert_eq!(bank.players[&target].scale, 25);
        assert!(state.borrow().writes.is_empty());
        rule.restore(&mut bank)?;
        assert_eq!(bank.players[&target].scale, 100);
        state.borrow_mut().regions = vec![5, 1, 3, 20, 6];
        assert!(rule.apply(&mut bank, 0).is_err());
        assert!(state.borrow().writes.is_empty());
        let (l, state) = device(pid, &[3]);
        state.borrow_mut().regions = vec![5, 1, 3];
        assert!(display_rule(l, None).is_err());
        Ok(())
    }

    #[test]
    fn lighting_rules_pin_the_slot_identity_and_complete_lighting_mode() -> Result<()> {
        use super::super::mode_tests::device;
        for (pid, mode) in [(0xa7, &[3, 7][..]), (0x295, &[3, 7]), (0x26b, &[3])] {
            let (mut l, state) = device(pid, mode);
            let (key, _) = Profile::current(&mut l)?.0.unwrap();
            if key.identity.is_some() {
                let (other, _) = device(pid, mode);
                assert!(display_rule(other, Some(Slot::named(key.id, &key.label))).is_err());
            }
            let mut rule = display_rule(l, Some(key.clone()))?;
            assert!(rule.route_ready(false)?);
            state.borrow_mut().mode = vec![3, 8];
            assert!(rule.route_ready(false).is_err());
            if key.identity.is_some() {
                state.borrow_mut().mode = mode.to_vec();
                state.borrow_mut().identity += 1;
                assert!(rule.route_ready(false).is_err());
            }
            assert!(state.borrow().writes.is_empty());
        }
        Ok(())
    }

    #[test]
    fn smart_dimming_uses_direct_radio_ids_but_never_bluetooth() {
        for pid in [0xab, 0xb9, 0xdd] {
            assert!(wireless(pid, &Default::default()));
        }
        assert!(!wireless(0xaa, &Default::default()));
        assert!(wireless(0xaa, &BTreeMap::from([(0xaa, 0xa4)])));
        for pid in [0xac, 0xba] {
            assert!(!wireless(pid, &BTreeMap::from([(pid, 0xa4)])));
        }
    }

    #[test]
    fn fixed_channels_use_only_the_live_selector_and_restore_each_level() -> Result<()> {
        for (pid, count) in [
            (0x6e, 2),
            (0x21e, 1),
            (0x250, 1),
            (0x25d, 1),
            (0x25e, 1),
            (0x2e3, 1),
        ] {
            assert!(candidate(pid));
            assert_eq!(
                super::super::candidate(pid),
                matches!(pid, 0x21e | 0x25d | 0x25e | 0x2e3)
            );
            let mut r = Rule::start(
                crate::catalog::tests::without_region_list(pid),
                Settings {
                    profile: "Test".into(),
                    slot: None,
                    options: Options {
                        display: true,
                        ..Default::default()
                    },
                },
                signal(0, false, 0),
            )?;
            let mut bank = Bank::default();
            assert_eq!(r.controls.len(), count);
            let c = r.controls[0];
            let original = Value::Brightness(127);
            let different = Value::Brightness(201);
            assert!(c.write_at(&mut r.link, 0, original, different).is_err());
            LiveChannel::verified(&mut r.link, c)?
                .unwrap()
                .write(&mut r.link, 201)?;
            r.apply(&mut bank, 0)?;
            assert_eq!(levels(&mut r)?, vec![0; count]);
            assert_eq!(c.read_at(&mut r.link, 1)?, original);
            let mut stored = Value::Brightness(0);
            r.override_value(c, &mut stored);
            assert_eq!(stored, Value::Brightness(0));
            r.restore(&mut bank)?;
            let mut expected = vec![127; count];
            expected[0] = 201;
            assert_eq!(levels(&mut r)?, expected);
            r.apply(&mut bank, 0)?;
            LiveChannel::verified(&mut r.link, c)?
                .unwrap()
                .write(&mut r.link, 55)?;
            assert!(r.restore(&mut bank).is_err());
            assert_eq!(levels(&mut r)?[0], 55);
        }
        Ok(())
    }
    #[test]
    fn brightness_only_does_not_publish_unsupported_effects_or_legacy_commands() {
        for pid in [0x46, 0x50, 0x53, 0x203, 0xf51, 0x59f, 0x5ad] {
            assert!(!candidate(pid), "{pid:04X}");
        }
        let mut models = BTreeSet::new();
        for p in PRODUCTS.values().filter(|p| fixed(p.pid).next().is_some()) {
            assert!(!p.dedicated());
            let fallback = matches!(p.pid, 0x21e | 0x25d | 0x25e | 0x2e3);
            assert_eq!(
                super::super::candidate(p.pid),
                fallback || p.pid == super::super::elite_lighting::PID
            );
            assert_eq!(
                p.controls.iter().any(|c| matches!(c, Control::Chroma(_))),
                fallback
            );
            if fallback {
                // While the live backlight is readable, Studio and dimming
                // must share a single selector and restore the same level.
                let tx = if p.pid == 0x21e { 0x3f } else { 0x1f };
                assert_eq!(
                    controls(&mut fake(p.pid)).unwrap(),
                    [Control::Zone { tx, zone: 5 }]
                );
            }
            models.insert(p.model);
        }
        assert!(models.len() >= 15);
    }
    fn signal(idle: u64, off: bool, x: i32) -> Activity {
        Activity {
            idle: Some(Duration::from_secs(idle)),
            display_off: Some(off),
            pointer: Some((x, 0)),
        }
    }
    fn rule() -> Result<Rule> {
        Rule::start(
            fake(0xf2c),
            Settings {
                profile: "Reading".into(),
                slot: None,
                options: Options {
                    display: true,
                    minutes: Some(2),
                    moving: Some(25),
                    #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
                    sleep: false,
                },
            },
            signal(0, false, 0),
        )
    }
    fn levels(rule: &mut Rule) -> Result<Vec<u8>> {
        rule.controls
            .iter()
            .map(|&c| Level::read(&mut rule.link, c))
            .collect()
    }
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    #[test]
    fn desktop_power_requires_live_route_and_listener() {
        use unsynapsed_base::power_events::Capabilities;
        for &pid in PRODUCTS.keys() {
            for sleep in [false, true] {
                for shutdown in [false, true] {
                    assert_eq!(
                        desktop_power_supported(pid, Capabilities { sleep, shutdown }),
                        candidate(pid) && (sleep || shutdown)
                    );
                }
            }
        }
    }
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    #[test]
    fn desktop_listener_loss_preserves_other_rules_without_relighting_a_dark_display() -> Result<()>
    {
        use unsynapsed_base::power_events::Capabilities;
        let mut rules = Rules::default();
        let mut scenes = Bank::default();
        let mut r = rule()?;
        r.settings.options.sleep = true;
        let mut remaining = r.settings.options;
        remaining.sleep = false;
        let both = Capabilities {
            sleep: true,
            shutdown: true,
        };
        rules.set_desktop_capabilities(both, &mut scenes)?;
        rules.active.insert(0xf2c, r);
        rules.desktop_power_event(&mut scenes, true, false, false)?;
        rules.set_desktop_capabilities(
            Capabilities {
                sleep: true,
                shutdown: false,
            },
            &mut scenes,
        )?;
        assert!(rules.status()[&0xf2c].options.sleep);
        let error = rules
            .set_desktop_capabilities(Capabilities::default(), &mut scenes)
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            "Sleep lighting stopped. Check the connection and active profile."
        );
        assert!(!rules.desktop_preparing && !rules.desktop_shutdown);
        assert!(!rules.desktop_power_available(0xf2c));
        assert_eq!(rules.status()[&0xf2c].options, remaining);
        rules.desktop_power_event(&mut scenes, false, false, true)?;
        rules.set_desktop_capabilities(Capabilities::default(), &mut scenes)?;
        assert_eq!(levels(rules.active.get_mut(&0xf2c).unwrap())?, [0; 2]);
        for (off, idle, expected) in [(true, 0, 0), (false, 121, 0), (false, 0, 127)] {
            rules.advance(
                &mut scenes,
                signal(idle, off, 0),
                Instant::now(),
                Update::Desktop,
            )?;
            assert_eq!(
                levels(rules.active.get_mut(&0xf2c).unwrap())?,
                [expected; 2]
            );
        }
        rules.set_desktop_capabilities(both, &mut scenes)?;
        assert_eq!(rules.status()[&0xf2c].options, remaining);
        Ok(())
    }

    #[cfg(any(target_os = "windows", target_os = "macos"))]
    #[test]
    fn desktop_listener_loss_stops_sleep_only_and_restores_just_owned_levels() -> Result<()> {
        use unsynapsed_base::power_events::Capabilities;
        let pid = 0x21e;
        for (shutdown, external) in [(false, false), (true, false), (false, true)] {
            let mut rules = Rules::default();
            let mut scenes = Bank::default();
            let (link, state) = super::super::mode_tests::device(pid, &[3]);
            let mut r = display_rule(link, None)?;
            r.settings.options = Options {
                sleep: true,
                ..Default::default()
            };
            rules.set_desktop_capabilities(
                Capabilities {
                    sleep: true,
                    shutdown,
                },
                &mut scenes,
            )?;
            rules.active.insert(pid, r);
            rules.desktop_power_event(&mut scenes, !shutdown, shutdown, false)?;
            assert_eq!(state.borrow().writes, [vec![15, 4, 0, 5, 0]]);
            if external {
                let r = rules.active.get_mut(&pid).unwrap();
                LiveChannel::verified(&mut r.link, r.controls[0])?
                    .unwrap()
                    .write(&mut r.link, 93)?;
            }
            state.borrow_mut().writes.clear();
            assert!(
                rules
                    .set_desktop_capabilities(Capabilities::default(), &mut scenes)
                    .is_err()
            );
            assert!(rules.status().is_empty());
            assert!(!rules.recovering(pid));
            rules.set_desktop_capabilities(Capabilities::default(), &mut scenes)?;
            rules.desktop_power_event(&mut scenes, false, false, true)?;
            rules.stop(None, &mut scenes)?;
            if external {
                assert!(state.borrow().writes.is_empty());
            } else {
                assert_eq!(state.borrow().writes, [vec![15, 4, 0, 5, 127]]);
            }
        }
        Ok(())
    }

    #[cfg(any(target_os = "windows", target_os = "macos"))]
    #[test]
    fn desktop_listener_loss_retries_an_unreadable_level_only_on_the_original_link() -> Result<()> {
        use unsynapsed_base::power_events::Capabilities;
        let pid = 0x21e;
        for disconnected in [false, true] {
            let mut rules = Rules::default();
            let mut scenes = Bank::default();
            let (link, state) = super::super::mode_tests::device(pid, &[3]);
            let mut r = display_rule(link, None)?;
            r.settings.options = Options {
                sleep: true,
                ..Default::default()
            };
            rules.set_desktop_capabilities(
                Capabilities {
                    sleep: true,
                    shutdown: false,
                },
                &mut scenes,
            )?;
            rules.active.insert(pid, r);
            rules.desktop_power_event(&mut scenes, true, false, false)?;
            let regions = std::mem::take(&mut state.borrow_mut().regions);
            assert!(
                rules
                    .set_desktop_capabilities(Capabilities::default(), &mut scenes)
                    .is_err()
            );
            assert!(rules.status().is_empty() && rules.recovering(pid));
            rules.set_desktop_capabilities(Capabilities::default(), &mut scenes)?;
            rules.desktop_power_event(&mut scenes, false, false, true)?;
            assert_eq!(state.borrow().writes, [vec![15, 4, 0, 5, 0]]);
            state.borrow_mut().writes.clear();
            if disconnected {
                rules.retain(&[]);
            }
            state.borrow_mut().regions = regions;
            rules.retry_restore(&mut scenes, Instant::now() + Duration::from_secs(5), false);
            assert!(!rules.recovering(pid));
            if disconnected {
                assert!(state.borrow().writes.is_empty());
            } else {
                assert_eq!(state.borrow().writes, [vec![15, 4, 0, 5, 127]]);
            }
        }
        Ok(())
    }

    #[cfg(any(target_os = "windows", target_os = "macos"))]
    #[test]
    fn desktop_listener_unavailable_keeps_non_sleep_rules_and_writes_nothing() -> Result<()> {
        use unsynapsed_base::power_events::Capabilities;
        let pid = 0x21e;
        let mut rules = Rules::default();
        let mut scenes = Bank::default();
        let (link, state) = super::super::mode_tests::device(pid, &[3]);
        let r = display_rule(link, None)?;
        let original = r.settings.clone();
        rules.active.insert(pid, r);
        for sleep in [false, true, false] {
            rules.set_desktop_capabilities(
                Capabilities {
                    sleep,
                    shutdown: false,
                },
                &mut scenes,
            )?;
        }
        assert_eq!(rules.status()[&pid], original);
        assert!(state.borrow().writes.is_empty());
        Ok(())
    }

    #[cfg(any(target_os = "windows", target_os = "macos"))]
    #[test]
    fn desktop_power_only_darkens_opted_in_rules() -> Result<()> {
        for enabled in [false, true] {
            let mut rules = Rules::default();
            let mut r = rule()?;
            r.settings.options = Options {
                sleep: enabled,
                ..Default::default()
            };
            rules.active.insert(0xf2c, r);
            let mut scenes = Bank::default();
            rules.desktop_power_event(&mut scenes, true, false, false)?;
            assert_eq!(
                levels(rules.active.get_mut(&0xf2c).unwrap())?,
                if enabled { [0; 2] } else { [127; 2] }
            );
            rules.desktop_power_event(&mut scenes, false, false, false)?;
            assert_eq!(levels(rules.active.get_mut(&0xf2c).unwrap())?, [127; 2]);
        }
        Ok(())
    }

    #[test]
    fn keyboard_dim_and_wake_reject_a_new_profile_during_the_level_read() -> Result<()> {
        let pid = 0x026c;
        for wake in [false, true] {
            let (mut link, state) = super::super::mode_tests::device(pid, &[3]);
            state.borrow_mut().regions = vec![5, 1, 3, 6, 22];
            let slot = Profile::current(&mut link)?.0.map(|(slot, _)| slot);
            let mut rule = display_rule(link, slot)?;
            let mut scenes = Bank::default();
            if wake {
                rule.apply(&mut scenes, 0)?;
            }
            let before = state.borrow().writes.len();
            state.borrow_mut().replace_profile = Some((0x84, 1));
            let result = rule.apply(&mut scenes, if wake { 100 } else { 0 });
            let state = state.borrow();
            assert_eq!(state.identity, 8);
            assert_eq!(state.writes.len(), before, "{wake} {result:?}");
            assert!(result.is_err());
        }
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn closing_the_desktop_cannot_strand_an_owned_caps_lock_scene_on_shutdown() -> Result<()> {
        use super::super::mode_tests::{device, keyboard_player};
        let pid = 0x026c;
        for case in [
            "sleep",
            "ordinary",
            "unstarted",
            "geometry",
            "effect",
            "level",
            "profile",
            "disabled",
        ] {
            let (mut link, status) = device(pid, &[3]);
            status.borrow_mut().regions = vec![5, 1, 3, 6, 22];
            let slot = Profile::current(&mut link)?.0.map(|(slot, _)| slot);
            let mut rule = display_rule(link, slot)?;
            rule.settings.options.sleep = case != "ordinary";
            let mut rules = Rules::default();
            rules.active.insert(pid, rule);
            let (mut player, state) = keyboard_player(pid, 6, 22, 0x61)?;
            if case != "unstarted" {
                player.frame()?;
            }
            player.stream.as_mut().unwrap().reactive = Some(reactive::Input::closed_desktop());
            match case {
                "geometry" => state.borrow_mut().regions = vec![5, 1, 3, 1, 1],
                "effect" => {
                    state.borrow_mut().custom_echo = Some(vec![0, 5, 1, 0, 0, 1, 9, 10, 11])
                }
                "level" => {
                    let zone = &player.zones[&5];
                    zone.region.level().write_at(
                        &mut player.link,
                        0,
                        zone.last.level,
                        Value::Brightness(213),
                    )?;
                }
                "profile" => state.borrow_mut().identity += 1,
                _ => {}
            }
            let before = state.borrow().writes.len();
            let mut scenes = Bank::default();
            scenes.players.insert(Output::Product(pid), player);
            let revoked =
                std::sync::Arc::new(std::sync::atomic::AtomicBool::new(case == "disabled"));
            let result = with_management(&revoked, || {
                with_recovery_deadline(Instant::now() + Duration::from_secs(5), || {
                    rules.stop_on_shutdown(&mut scenes)?;
                    scenes.stop(None, None, None)
                })
            });
            assert!(scenes.players.is_empty());
            assert!(status.borrow().writes.is_empty());
            let state = state.borrow();
            let received = &state.writes[before..];
            let color = vec![15, 2, 0, 5, 1, 0, 0, 1, 0, 255, 0];
            match case {
                "sleep" => {
                    result?;
                    assert_eq!(received, [vec![15, 4, 0, 5, 0], color]);
                }
                "ordinary" => {
                    result?;
                    assert_eq!(received, [color, vec![15, 4, 0, 5, 127]]);
                }
                _ => {
                    assert!(result.is_err(), "{case}");
                    assert!(received.is_empty(), "{case}");
                }
            }
        }
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn committed_shutdown_releases_an_opted_in_keyboard_even_before_the_first_sleep_tick()
    -> Result<()> {
        use super::super::mode_tests::{device, keyboard_player};
        let pid = 0x026c;
        for failed in [false, true] {
            let (mut link, rule_state) = device(pid, &[3]);
            rule_state.borrow_mut().regions = vec![5, 1, 3, 6, 22];
            let slot = Profile::current(&mut link)?.0.map(|(slot, _)| slot);
            let mut rule = display_rule(link, slot)?;
            rule.settings.options.sleep = true;
            let mut rules = Rules::default();
            rules.active.insert(pid, rule);
            let (mut player, state) = keyboard_player(pid, 6, 22, 0x61)?;
            player.frame()?;
            let before = state.borrow().writes.len();
            if failed {
                rule_state.borrow_mut().identity += 1;
            }
            let mut scenes = Bank::default();
            scenes.players.insert(Output::Product(pid), player);
            let result = with_recovery_deadline(Instant::now() + Duration::from_secs(5), || {
                rules.stop_on_shutdown(&mut scenes)
            });
            assert_eq!(result.is_err(), failed, "{result:?}");
            assert!(scenes.players.is_empty());
            scenes.stop(None, None, None)?;
            assert!(rule_state.borrow().writes.is_empty());
            let state = state.borrow();
            let received = &state.writes[before..];
            if failed {
                assert!(received.is_empty());
            } else {
                assert!(received.iter().any(|w| w.as_slice() == [15, 4, 0, 5, 0]));
                assert_eq!(
                    received.last().unwrap().as_slice(),
                    [15, 2, 0, 5, 1, 0, 0, 1, 0, 255, 0]
                );
                assert!(received.iter().all(|w| w[1] != 4 || w[4] == 0));
            }
        }
        Ok(())
    }

    #[test]
    fn shutdown_releases_custom_for_dark_keyboards_without_relighting_them() -> Result<()> {
        for (pid, address) in [(0x026c, 0x61), (0x02d7, 0x62)] {
            for change in ["unchanged", "controller", "geometry", "timeout"] {
                let (mut player, state) =
                    super::super::mode_tests::keyboard_player(pid, 6, 22, address)?;
                player.frame()?;
                player.scale = 0;
                player.frame()?;
                assert_eq!(player.zones[&5].last.level, Value::Brightness(0));
                let mut scenes = Bank::default();
                scenes
                    .players
                    .insert(Output::Product(PRODUCTS[&pid].model), player);
                let before = state.borrow().writes.len();
                match change {
                    "controller" => {
                        state.borrow_mut().custom_echo = Some(vec![0, 5, 1, 0, 0, 1, 10, 11, 12])
                    }
                    "geometry" => state.borrow_mut().regions = vec![5, 1, 3, 1, 1],
                    _ => (),
                }
                let result = if change == "timeout" {
                    with_recovery_deadline(Instant::now(), || scenes.stop_dark(pid))
                } else {
                    scenes.stop_dark(pid)
                };
                assert!(scenes.players.is_empty());
                let state = state.borrow();
                let restored = &state.writes[before..];
                if change == "unchanged" {
                    result?;
                    assert_eq!(restored, &[vec![15, 2, 0, 5, 1, 0, 0, 1, 0, 255, 0]]);
                } else {
                    assert!(result.is_err(), "{pid:04X} {change}");
                    assert!(restored.is_empty(), "{pid:04X} {change}");
                }
            }
        }
        Ok(())
    }

    #[cfg(any(target_os = "windows", target_os = "macos"))]
    #[test]
    fn desktop_shutdown_keeps_studio_dark_but_cancel_and_sleep_exit_restore() -> Result<()> {
        for (sleeping, shutting_down, cancel, explicit_stop) in [
            (false, true, false, false),
            (false, true, true, false),
            (true, false, false, false),
            (false, true, false, true),
            (true, true, false, false),
        ] {
            let mut rules = Rules::default();
            let mut r = rule()?;
            r.settings.options = Options {
                sleep: true,
                ..Default::default()
            };
            rules.active.insert(0xf2c, r);
            let mut scenes = Bank::default();
            let (_, _, mut player) = super::super::tests::fixture()?;
            player.frame()?;
            let target = Output::Product(0xf2c);
            scenes.players.insert(target, player);
            rules.desktop_power_event(&mut scenes, sleeping, shutting_down, false)?;
            if cancel {
                rules.desktop_power_event(&mut scenes, false, false, false)?;
            }
            rules.stop(explicit_stop.then_some(0xf2c), &mut scenes)?;
            if shutting_down && !cancel && !explicit_stop {
                assert!(!scenes.players.contains_key(&target));
            } else {
                assert_eq!(scenes.players[&target].scale, 100);
            }
            scenes.stop(None, None, None)?;
        }
        Ok(())
    }

    fn pending_capture() -> Result<Bank> {
        use crate::studio::quick::{Area, Live};
        let (_, panel, mut player) = super::super::tests::fixture()?;
        let Program::Layers(t) = &mut player.program else {
            unreachable!()
        };
        t.layers[0].kind = crate::studio::Kind::Static;
        t.layers[0].quick = Some(Live {
            rate: Default::default(),
            screen: Some(Area([0, 0, 100, 100])),
            random: false,
            argb_fps: None,
        });
        let mut scenes = Bank::default();
        scenes.players.insert(Output::Product(panel.pid), player);
        Ok(scenes)
    }
    #[test]
    fn failed_display_off_preflight_cannot_restart_pending_capture() -> Result<()> {
        let mut scenes = pending_capture()?;
        let mut dimmer = rule()?;
        dimmer.controls.clear();
        let mut rules = Rules::default();
        rules.active.insert(dimmer.link.pid, dimmer);
        assert!(
            rules
                .advance(
                    &mut scenes,
                    signal(0, true, 0),
                    Instant::now(),
                    Update::Desktop
                )
                .is_err()
        );
        assert!(rules.active.is_empty());
        assert_eq!(
            scenes.tick().unwrap_err().root_cause().to_string(),
            "Ambient screen capture failed. The desktop closed the session."
        );
        Ok(())
    }
    #[test]
    fn failed_dimmer_release_preserves_the_external_level_and_ends_capture() -> Result<()> {
        let mut scenes = pending_capture()?;
        let mut dimmer = rule()?;
        dimmer.apply(&mut scenes, 25)?;
        assert_eq!(levels(&mut dimmer)?, [127, 32]);
        dimmer.controls[1].write_at(
            &mut dimmer.link,
            0,
            Value::Brightness(32),
            Value::Brightness(224),
        )?;
        assert!(dimmer.restore(&mut scenes).is_err());
        assert_eq!(levels(&mut dimmer)?, [127, 224]);
        assert_eq!(
            scenes.tick().unwrap_err().root_cause().to_string(),
            "Ambient screen capture failed. The desktop closed the session."
        );
        Ok(())
    }
    #[test]
    fn wake_before_the_next_frame_cannot_restart_pending_capture() -> Result<()> {
        let mut dimmer = rule()?;
        let mut scenes = pending_capture()?;
        dimmer.apply(&mut scenes, 0)?;
        dimmer.apply(&mut scenes, 100)?;
        assert_eq!(
            scenes.tick().unwrap_err().root_cause().to_string(),
            "Ambient screen capture failed. The desktop closed the session."
        );
        assert!(scenes.players.is_empty());
        Ok(())
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn sleep_rule_flushes_studio_if_display_off_arrives_just_before_shutdown() -> Result<()> {
        let mut r = rule()?;
        r.settings.options.sleep = true;
        let mut rules = Rules::default();
        rules.active.insert(0xf2c, r);
        let mut scenes = Bank::default();
        let (_, _, mut player) = super::super::tests::fixture()?;
        player.frame()?;
        let target = Output::Product(0xf2c);
        scenes.players.insert(target, player);
        for event in [Update::Desktop, Update::Sleep] {
            rules.advance(&mut scenes, signal(0, true, 0), Instant::now(), event)?;
            // No regular Studio frame in between the two events.
            assert_eq!(
                scenes.players[&target].zones[&26].last.level,
                Value::Brightness(0)
            );
        }
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn sleep_rule_keeps_studio_dark_only_during_shutdown() -> Result<()> {
        for (tick_first, cancelled, explicit_stop) in [
            (true, false, false),
            (false, false, false),
            (true, true, false),
            (true, false, true),
        ] {
            let (monitor, send) = power::Monitor::simulated();
            let mut rules = Rules {
                power: Some(monitor),
                ..Default::default()
            };
            let mut r = rule()?;
            r.settings.options = Options {
                sleep: true,
                ..Default::default()
            };
            rules.active.insert(0xf2c, r);
            let mut scenes = Bank::default();
            let (_, _, mut player) = super::super::tests::fixture()?;
            player.frame()?;
            let target = Output::Product(0xf2c);
            scenes.players.insert(target, player);
            let (fd, _) = std::os::unix::net::UnixStream::pair()?;
            send.send(Some(std::os::fd::OwnedFd::from(fd).into()))?;
            if tick_first {
                rules.power_event(&mut scenes, false, false, |_| unreachable!())?;
                rules.tick(&mut scenes)?;
                assert_eq!(
                    scenes.players[&target].zones[&26].last.level,
                    Value::Brightness(0)
                );
            }
            if cancelled {
                send.send(None)?;
            }
            rules.stop(explicit_stop.then_some(0xf2c), &mut scenes)?;
            if cancelled || explicit_stop {
                assert_eq!(scenes.players[&target].scale, 100);
            } else {
                // Worker cleanup would otherwise write the saved brightness.
                assert!(!scenes.players.contains_key(&target));
            }
            scenes.stop(None, None, None)?;
        }
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn sleep_rule_losing_logind_keeps_display_off_until_the_screen_returns() -> Result<()> {
        let (monitor, send) = power::Monitor::simulated();
        let mut rules = Rules {
            power: Some(monitor),
            ..Default::default()
        };
        let mut r = rule()?;
        r.settings.options = Options {
            sleep: true,
            display: true,
            ..Default::default()
        };
        rules.active.insert(0xf2c, r);
        let mut scenes = Bank::default();
        let (fd, _) = std::os::unix::net::UnixStream::pair()?;
        send.send(Some(std::os::fd::OwnedFd::from(fd).into()))?;
        rules.power_event(&mut scenes, false, false, |_| unreachable!())?;
        rules.tick(&mut scenes)?;
        drop(send);
        assert!(
            rules
                .power_event(&mut scenes, false, false, |_| unreachable!())
                .is_err()
        );
        let opts = rules.status()[&0xf2c].options;
        assert!(opts.display && !opts.sleep);
        assert_eq!(levels(rules.active.get_mut(&0xf2c).unwrap())?, [0; 2]);
        for (off, expected) in [(true, 0), (false, 127)] {
            rules.advance(
                &mut scenes,
                signal(0, off, 0),
                Instant::now(),
                Update::Desktop,
            )?;
            assert_eq!(
                levels(rules.active.get_mut(&0xf2c).unwrap())?,
                [expected; 2]
            );
        }
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn sleep_rule_holds_one_delay_across_both_editors_and_delivers_cancellation() -> Result<()> {
        use crate::lighting::PowerEvent;
        use std::{
            io::{ErrorKind, Read},
            os::unix::net::UnixStream,
        };
        for catalog in [false, true] {
            let (monitor, send) = power::Monitor::simulated();
            let mut rules = Rules {
                power: Some(monitor),
                ..Default::default()
            };
            rules.prepare_sleep()?;
            if catalog {
                let mut r = rule()?;
                r.settings.options = Options {
                    sleep: true,
                    ..Default::default()
                };
                rules.active.insert(0xf2c, r);
            }
            let mut scenes = Bank::default();
            let mut events = vec![];
            for pairing in [true, false] {
                let (fd, mut probe) = UnixStream::pair()?;
                probe.set_nonblocking(true)?;
                send.send(Some(std::os::fd::OwnedFd::from(fd).into()))?;
                rules.power_event(&mut scenes, pairing, true, |event| {
                    assert_eq!(
                        probe.read(&mut [0]).unwrap_err().kind(),
                        ErrorKind::WouldBlock
                    );
                    events.push(event);
                })?;
                assert_eq!(probe.read(&mut [0])?, 0);
                assert_eq!(events.len(), usize::from(!pairing));
            }
            if catalog {
                assert_eq!(levels(rules.active.get_mut(&0xf2c).unwrap())?, [0; 2]);
            }
            send.send(None)?;
            rules.tick(&mut scenes)?; // Must not swallow a queued wake.
            if catalog {
                // A cancelled shutdown can also arrive during receiver pairing.
                rules.power_event(&mut scenes, true, true, |_| unreachable!())?;
                assert!(rules.power_preparing());
                assert_eq!(levels(rules.active.get_mut(&0xf2c).unwrap())?, [0; 2]);
            }
            rules.power_event(&mut scenes, false, true, |e| events.push(e))?;
            assert_eq!(events, [PowerEvent::Sleep, PowerEvent::Wake]);
            if catalog {
                assert_eq!(levels(rules.active.get_mut(&0xf2c).unwrap())?, [127; 2]);
            }
            drop(send);
            assert!(
                rules
                    .power_event(&mut scenes, false, true, |e| events.push(e))
                    .is_err()
            );
            assert_eq!(events.last(), Some(&PowerEvent::Unavailable));
            assert!(!rules.power_preparing());
        }
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_queued_wake_and_shutdown_refresh_the_sleep_reading_once_without_relighting() -> Result<()>
    {
        use crate::lighting::PowerEvent;
        use std::{
            io::{ErrorKind, Read},
            os::unix::net::UnixStream,
        };
        let (monitor, send) = power::Monitor::simulated();
        let mut rules = Rules {
            power: Some(monitor),
            ..Default::default()
        };
        let mut scenes = Bank::default();
        let mut events = vec![];
        for transition in 1..=2 {
            if transition == 2 {
                send.send(None)?;
            }
            let (fd, mut probe) = UnixStream::pair()?;
            probe.set_nonblocking(true)?;
            send.send(Some(std::os::fd::OwnedFd::from(fd).into()))?;
            rules.power_event(&mut scenes, false, true, |event| {
                assert_eq!(
                    probe.read(&mut [0]).unwrap_err().kind(),
                    ErrorKind::WouldBlock
                );
                events.push(event);
            })?;
            assert_eq!(probe.read(&mut [0])?, 0);
            assert_eq!(events, vec![PowerEvent::Sleep; transition]);
            rules.power_event(&mut scenes, false, true, |_| unreachable!())?;
        }
        send.send(None)?;
        rules.power_event(&mut scenes, false, true, |e| events.push(e))?;
        assert_eq!(
            events,
            [PowerEvent::Sleep, PowerEvent::Sleep, PowerEvent::Wake]
        );
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn sleep_rule_handles_busy_worker_and_skips_pairing_without_holding_the_lock() -> Result<()> {
        use std::{io::Read, os::unix::net::UnixStream};
        let (monitor, send) = power::Monitor::simulated();
        let mut rules = Rules {
            power: Some(monitor),
            ..Default::default()
        };
        let mut r = rule()?;
        r.settings.options = Options {
            sleep: true,
            ..Default::default()
        };
        rules.active.insert(0xf2c, r);
        let mut scenes = Bank::default();
        for (pairing, expected) in [(true, 127), (false, 0)] {
            let (fd, mut probe) = UnixStream::pair()?;
            probe.set_nonblocking(true)?;
            send.send(Some(std::os::fd::OwnedFd::from(fd).into()))?;
            rules.power_event(&mut scenes, pairing, false, |_| unreachable!())?;
            assert_eq!(rules.power_preparing(), !pairing);
            assert_eq!(probe.read(&mut [0])?, 0);
            rules.tick(&mut scenes)?;
            assert_eq!(
                levels(rules.active.get_mut(&0xf2c).unwrap())?,
                [expected; 2]
            );
            send.send(None)?;
            rules.power_event(&mut scenes, false, false, |_| unreachable!())?;
            assert!(!rules.power_preparing());
            assert_eq!(levels(rules.active.get_mut(&0xf2c).unwrap())?, [127; 2]);
        }
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn sleep_rule_skips_unrelated_desktop_rules_and_keeps_the_waker_across_opt_out() -> Result<()> {
        let mut rules = Rules::default();
        let (tx, rx) = std::sync::mpsc::channel();
        rules.wake_on_power(crate::wake::Wake::new(move || {
            let _ = tx.send(());
        }));
        let mut scenes = Bank::default();
        let mut r = rule()?;
        r.apply(&mut scenes, 25)?;
        rules.active.insert(0xf2c, r);
        for event in [Update::Sleep, Update::Wake] {
            rules.advance(&mut scenes, Activity::default(), Instant::now(), event)?;
            assert_eq!(levels(rules.active.get_mut(&0xf2c).unwrap())?, [32; 2]);
        }
        rules.relinquish();
        assert!(rules.active.is_empty());
        rules.power_wake.now();
        rx.try_recv()?;
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn sleep_rule_does_not_need_display_state_or_override_an_external_change() -> Result<()> {
        let mut r = rule()?;
        r.settings.options = Options {
            sleep: true,
            ..Default::default()
        };
        let mut scenes = Bank::default();
        let mut rules = Rules::default();
        rules.active.insert(0xf2c, r);
        let sample = Activity::default();
        let now = Instant::now();
        for (preparing, expected) in [(true, 0), (true, 0), (false, 127), (true, 0)] {
            rules.advance(&mut scenes, sample, now, Update::transition(preparing))?;
            assert_eq!(
                levels(rules.active.get_mut(&0xf2c).unwrap())?,
                [expected; 2]
            );
        }
        let r = rules.active.get_mut(&0xf2c).unwrap();
        r.controls[0].write_at(&mut r.link, 0, Value::Brightness(0), Value::Brightness(213))?;
        // Simulate the worker dropping the rule when ownership changes.
        assert!(r.apply(&mut scenes, 100).is_err());
        assert!(r.restore(&mut scenes).is_err());
        assert_eq!(levels(r)?, [213, 127]);
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn sleep_rule_respects_opt_in_and_the_display_rule_on_wake() -> Result<()> {
        let legacy: Options =
            serde_json::from_str(r#"{"display":true,"minutes":null,"moving":null}"#)?;
        assert!(!legacy.sleep);
        let mut r = rule()?;
        r.settings.options = legacy;
        let mut rules = Rules::default();
        rules.active.insert(0xf2c, r);
        let mut scenes = Bank::default();
        for (enabled, preparing, off, expected) in [
            (false, true, false, 127),
            (true, true, false, 0),
            (true, false, true, 0),
            (true, false, false, 127),
        ] {
            rules.active.get_mut(&0xf2c).unwrap().settings.options.sleep = enabled;
            rules.advance(
                &mut scenes,
                signal(0, off, 0),
                Instant::now(),
                Update::transition(preparing),
            )?;
            assert_eq!(
                levels(rules.active.get_mut(&0xf2c).unwrap())?,
                [expected; 2]
            );
        }
        Ok(())
    }

    #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
    #[test]
    fn wake_waits_for_the_desktop_without_losing_sleep_on_the_next_cycle() -> Result<()> {
        let mut r = rule()?;
        r.settings.options.sleep = true;
        let mut rules = Rules::default();
        rules.active.insert(0xf2c, r);
        let mut scenes = Bank::default();
        let now = Instant::now();
        for _ in 0..2 {
            for (event, sample, expected) in [
                (Update::Sleep, Activity::default(), 0),
                (Update::Wake, Activity::default(), 0),
                (Update::Desktop, signal(0, true, 0), 0),
                (Update::Desktop, Activity::default(), 0),
                (Update::Desktop, signal(0, false, 0), 127),
            ] {
                rules.advance(&mut scenes, sample, now, event)?;
                assert_eq!(
                    levels(rules.active.get_mut(&0xf2c).unwrap())?,
                    [expected; 2]
                );
            }
        }
        Ok(())
    }

    #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
    #[test]
    fn wake_keeps_only_the_original_levels_after_a_radio_gap() -> Result<()> {
        let pid = 0xf2c;
        for (op, level, restored) in [(0x84, 127, true), (0x80, 127, true), (0x84, 190, false)] {
            let (link, state) = super::super::mode_tests::device(pid, &[3]);
            state.borrow_mut().regions = vec![26, 1, 3, 1, 1, 28, 1, 3, 1, 1];
            let mut r = display_rule(link, None)?;
            r.settings.options.sleep = true;
            let mut bank = Bank::default();
            r.apply(&mut bank, 0)?;
            r.controls[0].write_at(
                &mut r.link,
                0,
                Value::Brightness(0),
                Value::Brightness(level),
            )?;
            let mut rules = Rules::default();
            rules.active.insert(pid, r);
            state.borrow_mut().writes.clear();
            state.borrow_mut().fail_lighting = Some((op, 1));
            let now = Instant::now();
            let on = signal(0, false, 0);
            rules.advance(&mut bank, on, now, Update::Wake)?;
            assert!(state.borrow().writes.is_empty());
            assert!(rules.has_session(pid));
            let resume =
                rules.advance(&mut bank, on, now + Duration::from_secs(1), Update::Desktop);
            assert_eq!(resume.is_ok(), restored, "{resume:?}");
            assert_eq!(rules.has_session(pid), restored);
            assert_eq!(state.borrow().writes, [vec![15, 4, 0, 28, 127]]);
        }
        Ok(())
    }

    #[test]
    fn display_idle_and_motion_restore_exact_levels_without_compounding() -> Result<()> {
        let mut r = rule()?;
        let mut scenes = Bank::default();
        let alt = r.controls[1];
        alt.write_at(
            &mut r.link,
            0,
            Value::Brightness(127),
            Value::Brightness(63),
        )?;
        let mut rules = Rules::default();
        rules.active.insert(0xf2c, r);
        let t = Instant::now();
        for (seconds, signal, expected) in [
            (0, signal(0, false, 1), [127, 63]),
            (1, signal(0, false, 10), [32, 16]),
            (2, signal(0, true, 10), [0, 0]),
            (3, signal(1, false, 10), [32, 16]),
            (4, signal(2, false, 10), [127, 63]),
            (5, signal(119, false, 10), [127, 63]),
            (6, signal(120, false, 10), [0, 0]),
            (7, signal(0, false, 10), [127, 63]),
        ] {
            rules.advance(
                &mut scenes,
                signal,
                t + Duration::from_secs(seconds),
                Update::Desktop,
            )?;
            let r = rules.active.get_mut(&0xf2c).unwrap();
            assert_eq!(levels(r)?, expected);
            let mut value = Value::Brightness(expected[0]);
            r.override_value(r.controls[0], &mut value);
            assert_eq!(value, Value::Brightness(127));
        }
        Ok(())
    }
    #[test]
    fn deferred_wake_restores_only_zones_still_owned_after_a_competing_edit() -> Result<()> {
        let pid = 0xf2c;
        let (link, state) = super::super::mode_tests::device(pid, &[3]);
        state.borrow_mut().regions = vec![26, 1, 3, 1, 1, 28, 1, 3, 1, 1];
        let mut current = display_rule(link, None)?;
        let mut rules = Rules::default();
        let mut bank = Bank::default();
        current.apply(&mut bank, 0)?;
        current.controls[0].write_at(
            &mut current.link,
            0,
            Value::Brightness(0),
            Value::Brightness(224),
        )?;
        state.borrow_mut().writes.clear();
        // Wake arrived before the connection could report its layout.
        rules.active.insert(pid, current);
        state.borrow_mut().fail_lighting = Some((0x80, 1));
        assert!(rules.stop(Some(pid), &mut bank).is_err());
        assert!(rules.recovering(pid));
        assert!(state.borrow().writes.is_empty());
        rules.retry_restore(&mut bank, Instant::now() + Duration::from_secs(5), false);
        assert!(!rules.recovering(pid));
        assert_eq!(state.borrow().writes, [vec![15, 4, 0, 28, 127]]);
        Ok(())
    }

    #[test]
    fn deferred_restore_keeps_original_level_and_yields_to_external_change() -> Result<()> {
        let mut rules = Rules::default();
        let mut scenes = Bank::default();
        let now = Instant::now();
        let mut r = rule()?;
        r.apply(&mut scenes, 0)?;
        rules.defer_restore(0xf2c, r, now);
        assert!(rules.recovering(0xf2c));
        rules.retry_restore(&mut scenes, now, false);
        assert!(rules.recovering(0xf2c));
        rules.retry_restore(&mut scenes, now + Duration::from_secs(4), false);
        assert!(!rules.recovering(0xf2c));
        let mut r = rule()?;
        r.apply(&mut scenes, 0)?;
        r.controls[0].write_at(&mut r.link, 0, Value::Brightness(0), Value::Brightness(224))?;
        rules.defer_restore(0xf2c, r, now);
        rules.retry_restore(&mut scenes, now + Duration::from_secs(4), false);
        assert!(!rules.recovering(0xf2c));
        Ok(())
    }
    #[test]
    fn observing_an_external_edit_revokes_restore_even_when_the_old_value_returns() -> Result<()> {
        let mut r = rule()?;
        let mut scenes = Bank::default();
        r.apply(&mut scenes, 0)?;
        let c = r.controls[0];
        c.write_at(&mut r.link, 0, Value::Brightness(0), Value::Brightness(224))?;
        assert!(r.apply(&mut scenes, 100).is_err());
        c.write_at(&mut r.link, 0, Value::Brightness(224), Value::Brightness(0))?;
        assert!(r.restore(&mut scenes).is_err());
        assert_eq!(levels(&mut r)?, [0, 127]);
        let mut rules = Rules::default();
        rules.defer_restore(0xf2c, r, Instant::now());
        assert!(!rules.recovering(0xf2c));
        Ok(())
    }
    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn shutdown_cannot_relight_a_deferred_channel_when_no_rules_remain() -> Result<()> {
        let mut r = rule()?;
        let mut scenes = Bank::default();
        r.apply(&mut scenes, 0)?;
        let mut rules = Rules::default();
        rules.defer_restore(0xf2c, r, Instant::now() - Duration::from_secs(5));
        rules.desktop_power_event(&mut scenes, false, true, false)?;
        rules.tick(&mut scenes)?;
        assert!(rules.recovering(0xf2c));
        assert_eq!(
            levels(&mut rules.recovery.get_mut(&0xf2c).unwrap().0)?,
            [0, 0]
        );
        Ok(())
    }
    #[test]
    fn external_brightness_is_never_replaced_by_a_restore() -> Result<()> {
        let mut r = rule()?;
        let mut scenes = Bank::default();
        r.apply(&mut scenes, 0)?;
        r.controls[0].write_at(&mut r.link, 0, Value::Brightness(0), Value::Brightness(224))?;
        assert!(r.restore(&mut scenes).is_err());
        assert_eq!(levels(&mut r)?, [224, 127]);
        Ok(())
    }
    #[test]
    fn a_display_wake_cannot_restore_a_substituted_connection_or_schedule_a_retry() -> Result<()> {
        let pid = 0x0f2c;
        let unit = Unit::new(pid, b"dock", 1);
        let replacement = Unit::new(pid, b"dock", 2);
        super::super::with_device_lighting(Default::default(), || -> Result<()> {
            super::super::device_lighting_routes([(pid, unit)].into());
            let mut r = rule()?;
            let mut bank = Bank::default();
            let mut rules = Rules::default();
            r.apply(&mut bank, 0)?;
            let now = Instant::now();
            rules.defer_restore(pid, r, now);
            assert!(rules.recovering(pid));
            super::super::device_lighting_routes([(pid, replacement)].into());
            let r = &mut rules.recovery.get_mut(&pid).unwrap().0;
            assert!(r.apply(&mut bank, 100).is_err());
            assert!(r.restore(&mut bank).is_err());
            assert_eq!(levels(r)?, [0; 2]);
            rules.retry_restore(&mut bank, now + Duration::from_secs(5), false);
            assert!(!rules.recovering(pid));
            let mut r = rule()?;
            r.apply(&mut bank, 0)?;
            rules.active.insert(pid, r);
            super::super::device_lighting_routes([(pid, unit)].into());
            assert!(
                rules
                    .advance(&mut bank, signal(0, false, 0), now, Update::Desktop)
                    .is_err()
            );
            assert!(!rules.has_session(pid));
            Ok(())
        })
    }
    #[test]
    fn monitor_stand_uses_the_customize_switch_and_verified_live_levels() -> Result<()> {
        use crate::product::{Preference, Preferences, preference_key};
        let pid = 0x0f59;
        let mut prefs = Preferences::new();
        prefs.insert(
            preference_key("Lighting", "Switch Off Lighting", "Display Off"),
            Preference::Toggle(true),
        );
        assert!(!options(pid, &prefs, false).display);
        prefs.insert(
            preference_key("Customize", "Switch Off Lighting", "Display Off"),
            Preference::Toggle(true),
        );
        let options = options(pid, &prefs, false);
        assert!(options.display && power_rule(pid));
        assert_eq!(idle_range(pid), None);
        let mut scenes = Bank::default();
        let settings = Settings {
            profile: "Default".into(),
            slot: None,
            options,
        };
        assert!(
            Rule::start(
                crate::catalog::tests::without_region_list(pid),
                settings.clone(),
                signal(0, false, 0)
            )
            .is_err()
        );
        let mut r = Rule::start(fake(pid), settings, signal(0, false, 0))?;
        let before = levels(&mut r)?;
        assert!(!before.is_empty() && before.iter().all(|&n| n > 0));
        r.apply(&mut scenes, 0)?;
        assert_eq!(levels(&mut r)?, vec![0; before.len()]);
        r.apply(&mut scenes, 100)?;
        assert_eq!(levels(&mut r)?, before);
        r.apply(&mut scenes, 0)?;
        r.controls[0].write_at(&mut r.link, 0, Value::Brightness(0), Value::Brightness(224))?;
        assert!(r.restore(&mut scenes).is_err());
        assert_eq!(levels(&mut r)?[0], 224);
        Ok(())
    }
    #[test]
    fn scene_frames_and_unassigned_zones_follow_one_rule() -> Result<()> {
        let mut r = rule()?;
        let mut scenes = Bank::default();
        let (_, _, mut p) = super::super::tests::fixture()?;
        p.frame()?;
        let target = Output::Product(0xf2c);
        scenes.players.insert(target, p);
        r.apply(&mut scenes, 25)?;
        scenes.tick()?;
        assert_eq!(
            scenes.players[&target].zones[&26].last.level,
            Value::Brightness(7)
        );
        assert_eq!(levels(&mut r)?, [127, 32]);
        r.restore(&mut scenes)?;
        scenes.tick()?;
        assert_eq!(
            scenes.players[&target].zones[&26].last.level,
            Value::Brightness(26)
        );
        assert_eq!(levels(&mut r)?, [127, 127]);
        Ok(())
    }
    #[test]
    fn invalid_profile_or_missing_activity_never_arms_a_rule() {
        let mut settings = rule().unwrap().settings;
        assert!(Rule::start(fake(0xf2c), settings.clone(), Activity::default()).is_err());
        settings.slot = Some(Slot::named(1, "Other"));
        assert!(Rule::start(fake(0xf2c), settings, signal(0, false, 0)).is_err());
        assert!(wireless(176, &Default::default()));
        assert!(!wireless(175, &Default::default()));
        assert!(wireless(175, &BTreeMap::from([(175, 0xa4)])));
    }
}
