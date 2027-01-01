//! A local game can supply colors, never routes, profile numbers or device
//! commands. Claims last for one client session. If the user edits lighting,
//! another controller takes over or validation fails, don't keep retrying.
use super::*;
use crate::catalog::{PRODUCTS, kraken, nxp, onboard::Request as Memory};
use crate::catalog::{scenes::classic, units::Unit};
use crate::chroma::{Feed, Kind, Paint};
use std::borrow::Cow;
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(test)]
mod classic_tests;
mod dock;
#[cfg(test)]
mod reactive;

fn target_owner(
    live: &crate::live_effects::LiveEffects,
    base: Option<&crate::device::DockGame>,
    target: Target,
) -> Option<u64> {
    if target == Target::Dock
        && let Some(base) = base
    {
        return Some(base.owner());
    }
    live.game_owner(target)
}

struct Claim {
    pid: u16,
    owner: u64,
    underlay: Vec<u64>,
    paused: bool,
}
type Requests<'a> = BTreeMap<Output, (u16, Cow<'a, Paint>)>;

impl Claim {
    fn dismiss(&self, out: Output, yielded: &mut BTreeSet<(Output, u16, u64)>) {
        yielded.insert((out, self.pid, self.owner));
        yielded.extend(self.underlay.iter().map(|&owner| (out, self.pid, owner)));
    }
}

#[derive(Default)]
pub(super) struct Games {
    generation: Option<u64>,
    checked: BTreeSet<Unit>,
    pub(super) classic: BTreeMap<Unit, classic::Ready>,
    current: BTreeMap<Output, Claim>,
    yielded: BTreeSet<(Output, u16, u64)>,
    base: Option<crate::device::DockGame>,
    pub(super) reactive: Option<crate::chroma::reactive::Player>,
}

impl Games {
    pub fn active(&self) -> bool {
        !self.current.is_empty() || !self.yielded.is_empty()
    }
    pub(super) fn owns(&self, out: Output) -> bool {
        self.current.contains_key(&out)
    }

    pub(super) fn owns_pid(&self, pid: u16) -> bool {
        self.current.values().any(|claim| claim.pid == pid)
    }

    pub(super) fn owns_target(&self, target: Target) -> bool {
        if target == Target::Dock && self.base.is_some() {
            return false;
        }
        self.current
            .keys()
            .any(|out| out.dedicated() == Some(target))
    }

    fn allows(&self, out: Output, pid: u16, paint: &Paint) -> bool {
        paint
            .owners()
            .all(|owner| !self.yielded.contains(&(out, pid, owner)))
    }
    fn begin_frame(&mut self, out: Output, pid: u16, paint: &Paint) -> bool {
        self.claim(out, pid, paint.owner, paint.owners().skip(1))
    }
    #[cfg(test)]
    pub(super) fn begin(&mut self, out: Output, pid: u16, owner: u64) -> bool {
        self.claim(out, pid, owner, std::iter::empty())
    }
    fn claim(
        &mut self,
        out: Output,
        pid: u16,
        owner: u64,
        underlay: impl Iterator<Item = u64>,
    ) -> bool {
        let claim = self.current.entry(out).or_insert_with(|| Claim {
            pid,
            owner,
            paused: true,
            underlay: Vec::new(),
        });
        let begin = claim.paused || claim.pid != pid || claim.owner != owner;
        claim.pid = pid;
        claim.owner = owner;
        claim.paused = false;
        claim.underlay.clear();
        claim.underlay.extend(underlay);
        begin
    }
    pub fn stop(&mut self, out: Output) {
        if let Some(claim) = self.current.remove(&out) {
            claim.dismiss(out, &mut self.yielded);
        }
    }
    pub fn stop_target(&mut self, t: Target) {
        if t == Target::Dock && self.base.is_some() {
            return;
        }
        match t {
            Target::Mouse => self.stop(Output::Mouse),
            Target::Dock => self.stop(Output::Dock),
            Target::V2 => {}
        }
    }
    pub(super) fn pause(&mut self, target: Target) {
        if target == Target::Dock && self.base.is_some() {
            return;
        }
        // Dimming already restored the temporary colors. Keep the owner so
        // a manual edit while dimmed can still dismiss this game session.
        for (out, claim) in &mut self.current {
            if out.dedicated() == Some(target) {
                claim.paused = true;
            }
        }
    }

    // A failed tick removes just the affected players. Remember which
    // clients lost control before a wake or a second game can restart them.
    pub(super) fn interrupted(
        &mut self,
        live: &crate::live_effects::LiveEffects,
        panels: &scenes::Bank,
    ) {
        self.current.retain(|&out, claim| {
            if claim.paused || nxp::known(claim.pid) || kraken::game_candidate(claim.pid) {
                return true;
            }
            let owner = match out.dedicated() {
                Some(target) => target_owner(live, self.base.as_ref(), target),
                None => panels.game_owner(out),
            };
            if owner == Some(claim.owner) {
                return true;
            }
            self.classic.retain(|u, _| u.pid != claim.pid);
            claim.dismiss(out, &mut self.yielded);
            false
        });
    }

    fn clear_mouse_link(&mut self) {
        self.current.retain(|out, _| {
            out.dedicated().is_none() || *out == Output::Dock && self.base.is_some()
        });
    }
    pub fn forget_dedicated(&mut self) {
        self.clear_mouse_link();
        // A base edit belongs to the physical dock. Switching mouse slots
        // or opening the cable cannot give this game a second chance.
        self.yielded.retain(|(out, _, _)| *out != Output::Mouse);
    }
    pub fn retain(&mut self, pids: &[u16]) {
        self.checked.retain(|u| pids.contains(&u.pid));
        self.classic.retain(|u, _| pids.contains(&u.pid));
        if self
            .reactive
            .as_ref()
            .is_some_and(|reader| !reader.valid(|u| pids.contains(&u.pid)))
        {
            self.reactive = None;
        }
        if !pids.contains(&DOCK) {
            self.base = None;
        }
        self.current.retain(|_, claim| pids.contains(&claim.pid));
        self.yielded.retain(|(_, pid, _)| pids.contains(pid));
    }
}

impl Session {
    // A refresh should not grant the game another turn over a manual edit.
    // Only carry the veto through a fresh snapshot on the existing handle.
    // A failed read falls back to an ordinary open with no inherited claim.
    pub(super) fn refresh_game_link(&mut self, prefer: u16) -> Option<Reply> {
        let link = self.link.as_mut()?;
        let first = ROUTES.iter().find(|r| prefer == 0 || r.id == prefer)?;
        if first.id != link.pid
            || !self
                .games
                .yielded
                .iter()
                .any(|(out, pid, _)| out.dedicated().is_some() && *pid == first.pid)
            || link.io.paired_receiver().map(|r| r.0) != self.radios.get(&link.pid).copied()
        {
            return None;
        }
        let snapshot = link.snapshot(false).ok()?;
        let route = link.polling_route();
        if self.observed_slot == Some(snapshot.slot) {
            // restore() stopped the other layers, including the paired dock.
            self.games.clear_mouse_link();
        } else {
            self.games.forget_dedicated();
        }
        self.remember_snapshot(route, &snapshot);
        Some(Reply::Connected(route.id, Box::new(snapshot)))
    }

    pub(super) fn pause_games(&mut self) -> Result<()> {
        // A failed check of the shared receiver can drop both players before
        // the worker dismisses their claims. Stopping in that interval must
        // still report the lost connection. The dimmer already restored any
        // deliberately paused players.
        let lost = self.games.current.iter().any(|(&out, claim)| {
            !claim.paused
                && out.dedicated().is_some_and(|t| {
                    target_owner(&self.live, self.games.base.as_ref(), t) != Some(claim.owner)
                })
        });
        let ended = self.end_game_lights(&BTreeSet::new());
        self.games = Games::default();
        ended?;
        anyhow::ensure!(!lost, "Lighting connection changed");
        Ok(())
    }

    // Drop the temporary layer only on the affected devices. Keep the claim
    // so the same game won't take them straight back on its next frame.
    pub(super) fn yield_game_lights(&mut self, job: &Job) -> Result<()> {
        if self.games.current.is_empty() {
            return Ok(());
        }
        let tokens = matches!(job, Job::StopScene(..)).then(|| self.scene_tokens());
        let keep = self
            .games
            .current
            .iter()
            .filter_map(|(&out, claim)| {
                let pid = claim.pid;
                let affected = match job {
                    Job::Open(0 | DOCK) => out == Output::Dock && self.games.base.is_some(),
                    Job::Scene(g, _) => g.targets.contains_key(&out),
                    Job::StopScene(token, single) => {
                        single.is_none_or(|v| v == out)
                            && tokens.as_ref().and_then(|v| v.get(&out)) == Some(token)
                    }
                    Job::PowerLight(r) => r.pid == pid,
                    Job::Backlight(r, _) => r.pid == pid,
                    Job::LightingRule(r) => r.pid == pid,
                    Job::PlayFire(review, _) => review.unit().pid == pid,
                    Job::QuickLighting(p) => p.pid == pid,
                    Job::Change(c) => c.pid == pid && c.control.device_lighting(),
                    Job::Switch(t) => !t.resume_only && !t.mouse && t.pid == pid,
                    Job::Memory(r) if matches!(r, Memory::Store(_) | Memory::Activate(..)) => {
                        r.pid() == pid
                    }
                    _ => false,
                };
                (!affected).then_some(out)
            })
            .collect::<BTreeSet<_>>();
        if keep.len() == self.games.current.len() {
            return Ok(());
        }
        self.games.current.retain(|&out, claim| {
            if keep.contains(&out) {
                return true;
            }
            claim.dismiss(out, &mut self.games.yielded);
            false
        });
        self.end_game_lights(&keep)
    }

    pub(super) fn yield_game_pid(&mut self, pid: u16) -> Result<()> {
        if !self.games.current.values().any(|claim| claim.pid == pid) {
            return Ok(());
        }
        self.games.current.retain(|&out, claim| {
            if claim.pid != pid {
                return true;
            }
            claim.dismiss(out, &mut self.games.yielded);
            false
        });
        self.end_game_lights(&self.games.current.keys().copied().collect())
    }

    fn end_game_lights(&mut self, keep: &BTreeSet<Output>) -> Result<()> {
        let base = self.finish_base(keep);
        let legacy = self.legacy_headsets.end_games(keep);
        let panels = self.panels.finish_games(keep, |pid| {
            self.games.classic.retain(|unit, _| unit.pid != pid);
        });
        let headset = self.headset_lights.end_games(keep);
        if let Some(link) = self.link.as_mut() {
            self.live.end_games(link, keep)?;
        }
        panels.and(headset).and(legacy).and(base)
    }

    /// A service frame contains no button state. After normal arbitration
    /// only the worker that owns both arrivals may render this response.
    fn apply_reactive(&mut self, requested: &mut Requests<'_>) {
        let mut player = self.games.reactive.take();
        let mut encountered = false;
        let mut displayed = false;
        let allow =
            |unit| self.button_source(unit) && !self.reset_lighting.contains(&(unit.pid, unit));
        requested.retain(|_, (pid, paint)| {
            if !paint.reactive() {
                return true;
            }
            encountered = true;
            let Some(player) = &mut player else {
                return false;
            };
            displayed = player.render(*pid, paint.to_mut(), allow).is_ok();
            displayed
        });
        if let Some(player) = player
            && (displayed || !encountered && !player.started())
            && player.valid(allow)
        {
            self.games.reactive = Some(player);
        }
    }

    // Presence alone cannot establish that an older LED has a recoverable
    // color. Probe once per direct arrival when game lighting is enabled.
    fn check_classic(&mut self, feed: &Feed, blocked: &AtomicBool) {
        let generation = feed.generation();
        if self.games.generation != generation {
            self.games.generation = generation;
            self.games.checked.clear();
            self.games.classic.clear();
        }
        if generation.is_none() {
            return;
        }
        let mut candidates = BTreeSet::new();
        for &pid in &self.usb {
            if !classic::candidate(pid) || self.radios.contains_key(&pid) {
                continue;
            }
            let Some(unit) = self.arrival(pid) else {
                continue;
            };
            if self.reset_lighting.contains(&(pid, unit)) {
                continue;
            }
            let Ok(scope) = self.catalog_lighting_scope(pid, Some(unit)) else {
                continue;
            };
            candidates.insert(unit);
            if !blocked.load(Ordering::Acquire)
                && self.games.checked.insert(unit)
                && let Ok(ready) = scope.run(|| classic::probe(pid, &self.radios))
                && !blocked.load(Ordering::Acquire)
                && generation == feed.generation()
            {
                self.games.classic.insert(unit, ready);
            }
        }
        self.games.checked.retain(|unit| candidates.contains(unit));
        self.games
            .classic
            .retain(|unit, _| candidates.contains(unit));
    }

    pub(super) fn game_lights(&mut self, feed: &Feed, blocked: &AtomicBool) -> Result<()> {
        if self.lighting_disabled {
            return Ok(());
        }
        self.check_classic(feed, blocked);
        let frames = feed.snapshot();
        if !frames.active() && !self.games.active() && self.games.reactive.is_none() {
            return Ok(());
        }
        self.games
            .yielded
            .retain(|&(_, _, owner)| frames.connected(owner));
        let independent = self.independent_dock();
        let lost_base = self
            .games
            .base
            .as_ref()
            .is_some_and(|d| independent.is_none_or(|(unit, slots)| !d.matches(unit, slots)));
        if lost_base {
            self.games.base = None;
            self.games.stop(Output::Dock);
        }
        let mut requested = Requests::new();
        if frames.active() {
            let power = self.extra.power_status();
            let adaptive = self.adaptive.status();
            let mut ambiguous = BTreeSet::new();
            for &pid in self.usb.iter().chain(self.radios.keys()) {
                if !scenes::game_candidate(pid)
                    || (classic::candidate(pid)
                        && self
                            .arrival(pid)
                            .is_none_or(|u| !self.games.classic.contains_key(&u)))
                    || !self.device_lighting_allowed(pid)
                    || self
                        .arrival(pid)
                        .is_some_and(|u| self.reset_lighting.contains(&(pid, u)))
                    || power.contains_key(&pid)
                    || adaptive.contains_key(&pid)
                {
                    continue;
                }
                #[cfg(windows)]
                if self.require_lighting_route(pid, None).is_err() {
                    continue;
                }
                let Some(p) = PRODUCTS.get(&pid) else {
                    continue;
                };
                let out = Output::model(p.model);
                if out.dedicated().is_some() {
                    continue;
                }
                let Some(paint) = frames.product(p) else {
                    continue;
                };
                if let Some((other, _)) = requested.insert(out, (pid, Cow::Borrowed(paint)))
                    && other != pid
                {
                    ambiguous.insert(out);
                }
            }
            for out in ambiguous {
                requested.remove(&out);
            }
            if independent.is_some()
                && let Some(paint) = frames.get(Kind::Link)
            {
                requested.insert(Output::Dock, (DOCK, Cow::Borrowed(paint)));
            }
            if let Some(link) = &self.link
                && self.observed_slot.is_some()
            {
                let r = route(link.pid);
                for (out, target, kind) in [
                    (Output::Mouse, Target::Mouse, Kind::Mouse),
                    (Output::Dock, Target::Dock, Kind::Link),
                ] {
                    if !self.device_lighting_allowed(r.pid)
                        || self
                            .arrival(r.pid)
                            .is_some_and(|u| self.reset_lighting.contains(&(r.pid, u)))
                    {
                        continue;
                    }
                    if target == Target::Dock && r.paired().is_none() {
                        continue;
                    }
                    #[cfg(windows)]
                    if self.require_lighting_route(r.pid, r.paired()).is_err() {
                        continue;
                    }
                    if let Some(paint) = frames.get(kind) {
                        requested.insert(out, (r.pid, Cow::Borrowed(paint)));
                    }
                }
            }
        }
        requested.retain(|out, (pid, paint)| self.games.allows(*out, *pid, paint));
        if blocked.load(Ordering::Acquire) {
            self.manage_lighting(false);
            return Ok(());
        }
        self.apply_reactive(&mut requested);
        let keep = requested.keys().copied().collect();
        self.games
            .current
            .retain(|out, _| requested.contains_key(out));
        if blocked.load(Ordering::Acquire) {
            self.manage_lighting(false);
            return Ok(());
        }
        let ended = self.end_game_lights(&keep).and_then(|()| {
            anyhow::ensure!(!lost_base, "Lighting connection changed");
            Ok(())
        });
        for (out, (pid, paint)) in requested {
            if blocked.load(Ordering::Acquire) {
                self.manage_lighting(false);
                return ended;
            }
            let paint = paint.as_ref();
            let begin = self.games.begin_frame(out, pid, paint);
            let result = if out == Output::Dock
                && let Some(base) = independent
            {
                self.paint_base(base, paint, begin)
            } else if let Some(target) = out.dedicated() {
                if self.lighting.overriding(target) {
                    self.games.pause(target);
                    continue;
                }
                let (Some(link), Some(slot)) = (&mut self.link, self.observed_slot) else {
                    continue;
                };
                let source = crate::live_effects::GameSource {
                    slot,
                    key: self.observed_key.as_ref(),
                    pairing: self.receiver_slots.get(&link.pid),
                };
                self.live.game_at(link, target, source, paint, begin)
            } else {
                self.catalog_lighting_scope(pid, None).and_then(|scope| {
                    scope.run(|| {
                        self.pause_stripe(pid)?;
                        if nxp::known(pid) {
                            self.headset_lights.game(pid, paint, begin)
                        } else if kraken::game_candidate(pid) {
                            self.legacy_headsets
                                .game(pid, paint, begin, self.extra.get(pid))
                        } else {
                            self.panels.game(pid, paint, begin, &self.radios)
                        }
                    })
                })
            };
            if let Err(e) = result {
                if paint.reactive() {
                    self.games.reactive = None;
                }
                self.games.stop(out);
                self.games.classic.retain(|u, _| u.pid != pid);
                feed.warn(paint.owner, format!("{} · {e:#}", out.name()));
            }
        }
        ended
    }
}

#[cfg(test)]
mod sleep;

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    use crate::catalog::dynamic_lighting::Owner;
    use crate::catalog::units::{self, Unit};
    use crate::chroma::testing::exercise_game;

    #[test]
    fn product_ambient_checks_ownership_before_yielding_a_game() -> Result<()> {
        // A game-only player has no user scene token. A queued replacement
        // must not evict it just because the USB arrival is still current.
        let pid = 0x026c;
        let out = Output::Product(pid);
        let panel = scenes::Panel::ambient_sample(pid, 5, 1, true);
        let group = Group {
            pid: 0,
            slot: 0,
            token: 17,
            targets: scenes::ambient_plan(
                &[(out, (panel.clone(), [0, 0]))].into(),
                crate::studio::quick::Area([0, 0, 100, 100]),
                Default::default(),
                true,
            )?,
            replacing: Default::default(),
            panels: [(pid, panel)].into(),
            start: Instant::now(),
        };
        let unit = Unit::new(pid, b"keyboard", 1);
        let mut s = Session::default();
        s.usb.push(pid);
        s.arrivals.insert(pid, unit);
        let arrivals = s.arrivals.clone();
        assert!(s.games.begin(out, pid, 7));
        let reject = |s: &mut Session, g| {
            assert!(
                s.before_lighting_change(&Job::Scene(g, arrivals.clone()))
                    .is_err()
            );
            assert_eq!(s.games.current.get(&out).map(|c| c.owner), Some(7));
            assert!(s.games.yielded.is_empty());
        };
        let mut stale = group.clone();
        stale.replacing.insert(out, 16);
        assert!(s.scene_arrivals_match(&stale, &arrivals));
        reject(&mut s, stale);
        reject(
            &mut s,
            Group {
                token: 0,
                ..group.clone()
            },
        );
        let mut orphan = group.clone();
        orphan.panels.insert(0x025a, group.panels[&pid].clone());
        reject(&mut s, orphan);
        s.arrivals.insert(pid, Unit::new(pid, b"keyboard", 2));
        reject(&mut s, group.clone());
        s.arrivals.insert(pid, unit);
        s.usb.clear();
        reject(&mut s, group.clone());
        s.usb.push(pid);
        #[cfg(windows)]
        for owner in [Owner::Windows, Owner::Unverified] {
            s.owners.insert(pid, owner);
            reject(&mut s, group.clone());
            s.owners.insert(pid, Owner::App);
        }

        // A fresh, explicit Start still takes priority over just this game.
        s.before_lighting_change(&Job::Scene(group, arrivals))?;
        assert!(s.games.current.is_empty());
        assert!(s.games.yielded.contains(&(out, pid, 7)));
        Ok(())
    }

    #[test]
    fn game_frames_open_only_the_authorized_usb_arrival() -> Result<()> {
        // Simulate the same scope filter used by HID and serial transports.
        let mut writes = Vec::new();
        let mut show = |s: &Session, pid, connected: &[Unit]| -> Result<()> {
            s.catalog_lighting_scope(pid, None)?.run(|| {
                let master = s.radios.get(&pid).copied().unwrap_or(pid);
                let mut matches = connected
                    .iter()
                    .filter(|&&unit| unit.pid == master && units::accepts(master, || Some(unit)));
                let selected = matches.next().context("No matching device")?;
                anyhow::ensure!(matches.next().is_none(), "Ambiguous device");
                writes.push((*selected, pid));
                Ok(())
            })
        };
        let mut s = Session::default();
        let pid = 0x025a;
        let first = Unit::new(pid, b"keyboard", 1);
        let replacement = Unit::new(pid, b"keyboard", 2);
        let twin = Unit::new(pid, b"second", 1);
        s.usb.push(pid);
        assert!(show(&s, pid, &[first]).is_err());
        s.arrivals.insert(pid, first);
        assert!(show(&s, pid, &[replacement]).is_err());
        assert!(show(&s, pid, &[twin]).is_err());
        #[cfg(windows)]
        {
            use crate::catalog::dynamic_lighting::Owner;
            for owner in [Owner::Windows, Owner::Unverified] {
                s.owners.insert(pid, owner);
                assert!(show(&s, pid, &[first]).is_err());
            }
            s.owners.insert(pid, Owner::App);
        }
        show(&s, pid, &[twin, first])?;
        s.arrivals.insert(pid, replacement);
        // A gesture queued before the rescan still belongs to the first unit.
        assert!(s.catalog_lighting_scope(pid, Some(first)).is_err());
        assert!(s.catalog_lighting_scope(pid, Some(replacement)).is_ok());
        show(&s, pid, &[replacement])?;
        s.manage_lighting(false);
        assert!(show(&s, pid, &[replacement]).is_err());
        assert_eq!(writes, [(first, pid), (replacement, pid)]);
        Ok(())
    }

    // One public address may cover several connections. In particular, the
    // Naga Epic Chroma cable can pass a read check, but its dock cannot
    // inherit that approval. Include a synthetic arrival for every PID, even
    // for a BLE-only product erroneously included by an inventory source.
    const UNVERIFIED_NAMED: [u16; 30] = [
        0x003f, 0x0044, 0x0045, 0x0046, 0x0048, 0x004c, 0x0050, 0x0053, 0x0056, 0x0203, 0x0204,
        0x0205, 0x0207, 0x0209, 0x020f, 0x0210, 0x0211, 0x0215, 0x0216, 0x021a, 0x0220, 0x0224,
        0x0225, 0x022d, 0x022f, 0x0232, 0x0a02, 0x0c00, 0x0f00, 0x0f01,
    ];

    #[test]
    fn named_legacy_frames_never_open_unverified_lighting_routes() {
        let paths: BTreeSet<_> = UNVERIFIED_NAMED
            .iter()
            .map(|pid| {
                let guid = crate::chroma::model_guid(PRODUCTS[pid].model).unwrap();
                format!("devid={guid}")
            })
            .collect();
        assert_eq!(paths.len(), 22);
        verify_unroutable(&UNVERIFIED_NAMED, paths.iter().map(String::as_str));
    }

    #[test]
    fn class_frames_cannot_claim_manual_preview_or_unverified_routes() {
        let mut pids = UNVERIFIED_NAMED.to_vec();
        pids.extend([
            0x0221, 0x0239, 0x02e0, 0x02e1, 0x0309, 0x030a, 0x051a, 0x051c, 0x0530, 0x0533, 0x0534,
            0x0537, 0x0549, 0x0554, 0x0562, 0x056b, 0x056c, 0x056d, 0x0574, 0x057e, 0x057f, 0x0587,
            0x0588, 0x0589, 0x05ab, 0x0f36, 0x1012,
        ]);
        verify_unroutable(
            &pids,
            [
                "keyboard",
                "mouse",
                "keypad",
                "headset",
                "mousepad",
                "chromalink",
            ],
        );
    }

    fn verify_unroutable<'a>(pids: &[u16], paths: impl IntoIterator<Item = &'a str>) {
        use crate::chroma::{
            Inventory,
            testing::{registration, send, with_server},
        };
        use serde_json::{Value, json};
        let mut s = Session::default();
        let mut inventory = Inventory::default();
        for &pid in pids {
            assert!(!scenes::game_candidate(pid), "{pid:04X}");
            s.usb.push(pid);
            s.arrivals.insert(pid, Unit::new(pid, b"unverified", 1));
            inventory.add(&PRODUCTS[&pid]);
            #[cfg(windows)]
            s.owners
                .insert(pid, crate::catalog::dynamic_lighting::Owner::App);
        }
        with_server(|feed, discovery| {
            feed.configure(inventory, &Default::default());
            let session = send(
                discovery,
                "POST",
                "/razer/chromasdk",
                &registration("Unverified devices", "game"),
            );
            let port = session["sessionid"].as_u64().unwrap() as u16;
            let status = send(port, "GET", "/chromasdk/status", &Value::Null);
            assert_eq!(status["connected_mask"], 0);
            assert_eq!(status["access"], false);
            let color = json!({"effect":"CHROMA_STATIC","param":0x010203});
            for suffix in paths {
                let path = format!("/chromasdk/{suffix}");
                if suffix.starts_with("devid=") {
                    assert_eq!(
                        send(port, "GET", &path, &Value::Null)["connected"],
                        0,
                        "{path}"
                    );
                }
                assert_eq!(send(port, "PUT", &path, &color)["result"], 0, "{path}");
            }
            let snapshot = feed.snapshot();
            for pid in pids {
                assert!(snapshot.product(&PRODUCTS[pid]).is_some(), "{pid:04X}");
            }
            crate::simulation::with_control_links(Vec::new(), || {
                let blocked = AtomicBool::new(false);
                for active in [true, false] {
                    if !active {
                        assert_eq!(
                            send(port, "DELETE", "/chromasdk", &Value::Null)["result"],
                            0
                        );
                    }
                    s.game_lights(feed, &blocked).unwrap();
                    s.panels.tick().unwrap();
                    assert!(!s.games.active() && s.games.checked.is_empty());
                    assert!(s.panels.tokens().next().is_none());
                }
            });
        });
    }

    #[test]
    fn shared_game_outputs_open_the_receiver_and_keep_separate_children() -> Result<()> {
        let mut s = Session::default();
        let receiver = Unit::new(DOCK, b"dock", 1);
        let replacement = Unit::new(DOCK, b"dock", 2);
        let children = [0x025c, 0x00a8];
        s.usb.push(DOCK);
        s.arrivals.insert(DOCK, receiver);
        for pid in children {
            s.radios.insert(pid, DOCK);
        }
        for pid in children {
            s.catalog_lighting_scope(pid, None)?.run(|| {
                assert_eq!(units::selected(), Some(receiver));
                assert!(units::accepts(DOCK, || Some(receiver)));
                assert!(!units::accepts(DOCK, || Some(replacement)));
                assert!(!units::accepts(pid, || Some(receiver.endpoint(pid))));
            });
            s.usb.push(pid);
            assert!(s.catalog_lighting_scope(pid, None).is_err());
            s.usb.pop();
        }
        s.arrivals.insert(DOCK, receiver.endpoint(children[0]));
        assert!(s.catalog_lighting_scope(children[0], None).is_err());
        s.arrivals.insert(DOCK, receiver);
        s.usb.clear();
        assert!(s.catalog_lighting_scope(children[1], None).is_err());
        Ok(())
    }

    #[test]
    fn chroma_external_edit_survives_failed_frame_or_stop_and_refresh() -> Result<()> {
        let color = serde_json::json!({"effect":"CHROMA_STATIC","param":{"color":0x123456}});
        for tick_first in [false, true] {
            let mut s = Session {
                link: Some(crate::live_effects::LiveEffects::lit_mock()?),
                observed_slot: Some(1),
                ..Default::default()
            };
            let link = s.link.as_mut().unwrap();
            for (out, target, kind) in [
                (Output::Mouse, Target::Mouse, Kind::Mouse),
                (Output::Dock, Target::Dock, Kind::Link),
            ] {
                let paint = crate::chroma::fixture(kind, color.clone());
                let begin = s.games.begin(out, DOCK, paint.owner);
                s.live.game(link, target, 1, &paint, begin)?;
            }
            s.live.tick(link, None, &s.lighting)?;
            let foreign = Light {
                effect: 1,
                rgb: [9, 8, 7],
                ..Light::for_zone(DOCK_ZONE)
            };
            let data = crate::device::effect_data(0, DOCK_ZONE, foreign);
            link.request(BASE, 15, 2, data.len() as u8, &data)?;
            if tick_first {
                s.live.invalidate();
                assert!(s.live.tick(link, None, &s.lighting).is_err());
                s.games.interrupted(&s.live, &s.panels);
                assert!(s.games.current.contains_key(&Output::Mouse));
                assert!(!s.games.current.contains_key(&Output::Dock));
                s.games.pause(Target::Dock);
            }
            s.restore()?;
            assert!(s.refresh_game_link(DOCK).is_some());
            assert_eq!(s.games.yielded, BTreeSet::from([(Output::Dock, DOCK, 1)]));
            let link = s.link.as_mut().unwrap();
            assert_eq!(link.read_light_raw(DOCK_ZONE, 0)?.0.rgb, foreign.rgb);
        }
        Ok(())
    }

    #[test]
    fn yielded_game_is_not_a_live_claim_and_other_devices_are_independent() {
        let mut games = Games::default();
        games.begin(Output::Mouse, DOCK, 1);
        games.begin(Output::Product(0x02b3), 0x02b4, 2);
        assert!(games.owns_pid(DOCK));
        assert!(games.owns_pid(0x02b4));
        assert!(!games.owns_pid(0x02b3));
        assert!(games.owns_target(Target::Mouse));
        games.stop(Output::Mouse);
        assert!(!games.owns_pid(DOCK));
        assert!(!games.owns_target(Target::Mouse));
        assert!(games.owns_pid(0x02b4));
        games.stop(Output::Product(0x02b3));
        assert!(games.active()); // Retain veto until client disconnects.
        assert!(!games.owns_pid(0x02b4));
    }

    #[test]
    fn chroma_dim_pause_resumes_only_on_the_same_connection_without_an_edit() {
        let mut games = Games::default();
        assert!(games.begin(Output::Mouse, DOCK, 1));
        assert!(games.begin(Output::Dock, DOCK, 1));
        games.pause(Target::Mouse);
        assert!(!games.begin(Output::Dock, DOCK, 1));
        assert!(games.begin(Output::Mouse, DOCK, 1));
        assert!(!games.begin(Output::Mouse, DOCK, 1));
        games.pause(Target::Mouse);
        games.stop_target(Target::Dock);
        games.retain(&[]);
        // A new unit at the same PID must not inherit either claim.
        games.stop_target(Target::Mouse);
        assert!(!games.active());
        assert!(games.begin(Output::Mouse, DOCK, 1));
        assert!(games.begin(Output::Dock, DOCK, 1));
    }

    #[test]
    fn chroma_manual_brightness_during_dim_survives_wake_and_same_link_refresh() {
        use crate::brightness::{Request, Targets, Turns};
        let mut link = crate::live_effects::LiveEffects::lit_mock().unwrap();
        let zone = route(link.pid).model.zones[0].0;
        let original = link.read_light_raw(zone, 0).unwrap();
        let saved = link.read_light_raw(zone, 1).unwrap();
        let unit = Unit::new(DOCK, b"dock", 1);
        let mut s = Session {
            usb: vec![DOCK],
            arrivals: [(DOCK, unit)].into(),
            link: Some(link),
            observed_slot: Some(1),
            ..Default::default()
        };
        let mut edited = None;
        let mut checked_wake = false;
        exercise_game(|feed, _| {
            s.game_lights(feed, &AtomicBool::new(false)).unwrap();
            let link = s.link.as_mut().unwrap();
            s.live.tick(link, None, &s.lighting).unwrap();
            let live = link.read_light_raw(zone, 0).unwrap();
            if let Some(expected) = edited {
                assert!(!s.live.animated());
                assert_eq!(live, expected);
                checked_wake |= feed.snapshot().get(Kind::Mouse).is_some();
            } else if feed.snapshot().get(Kind::Mouse).is_some() {
                assert_eq!(live.0.rgb, [0, 255, 0]);
                // Simulate the worker's before-dim callback, without polling
                // desktop input or changing the actual display state.
                s.live.stop_game(link, Target::Mouse).unwrap();
                s.games.pause(Target::Mouse);
                let mut turns = Turns::default();
                assert!(turns.push(backlight::Action::Up));
                let report = s.global_brightness(Request {
                    targets: Targets {
                        dedicated: Some((DOCK, 1, unit)),
                        ..Default::default()
                    },
                    turns,
                });
                assert!(report.errors.is_empty(), "{}", report.message());
                let changed = s.link.as_mut().unwrap().read_light_raw(zone, 0).unwrap();
                assert_eq!(changed.0.rgb, original.0.rgb);
                assert!(changed.1 > original.1);
                edited = Some(changed);
                s.restore().unwrap();
                assert!(s.refresh_game_link(WIRED).is_none());
                assert!(matches!(
                    s.refresh_game_link(DOCK),
                    Some(Reply::Connected(DOCK, _))
                ));
            }
        });
        assert!(checked_wake && !s.games.active());
        assert_eq!(
            s.link.as_mut().unwrap().read_light_raw(zone, 1).unwrap(),
            saved
        );
    }

    #[test]
    fn clearing_a_hotkey_cannot_restore_a_dismissed_background() {
        use crate::chroma::testing::{registration, send, with_server};
        use serde_json::json;

        with_server(|feed, port| {
            let open = |name, category| {
                send(
                    port,
                    "POST",
                    "/razer/chromasdk",
                    &registration(name, category),
                )["sessionid"]
                    .as_u64()
                    .unwrap() as u16
            };
            let fill = |client| {
                let color = json!({"effect":"CHROMA_STATIC","param":{"color":0x332211}});
                assert_eq!(
                    send(client, "PUT", "/chromasdk/keyboard", &color)["result"],
                    0
                );
            };
            fill(open("Background", "application"));
            let game = open("Highlights", "game");
            let event = |name: &str| {
                assert_eq!(
                    send(game, "POST", "/chromasdk/event", &json!({"name":name}))["result"],
                    0
                );
            };
            let keyboard = || feed.snapshot().get(Kind::Keyboard).unwrap().clone();
            let base = keyboard();
            event("@Idle_Red;hotkeys=W");
            let mixed = keyboard();
            assert_ne!(mixed.owner, base.owner);
            assert_eq!(
                mixed.owners().collect::<Vec<_>>(),
                [mixed.owner, base.owner]
            );
            assert_eq!(
                feed.applications()
                    .iter()
                    .filter(|app| app.sending & Kind::Keyboard.bit() != 0)
                    .count(),
                2
            );
            let mut games = Games::default();
            let pid = 0x026c;
            let out = Output::Product(pid);
            assert!(games.begin_frame(out, pid, &mixed));
            assert!(!games.begin_frame(out, pid, &mixed));
            games.stop(out);
            assert!(!games.allows(out, pid, &mixed));
            event("@ClearHotkeys");
            assert_eq!(keyboard().owner, base.owner);
            assert!(!games.allows(out, pid, &keyboard()));
            fill(open("A new game", "game"));
            assert!(games.allows(out, pid, &keyboard()));
        });
    }

    #[test]
    fn chroma_manual_override_survives_a_second_game_and_releases_on_disconnect() {
        use crate::chroma::testing::{registration, send, with_server};
        use serde_json::{Value, json};
        with_server(|feed, port| {
            let open = |title| {
                send(
                    port,
                    "POST",
                    "/razer/chromasdk",
                    &registration(title, "game"),
                )["sessionid"]
                    .as_u64()
                    .unwrap() as u16
            };
            let show = |port, color: u32| {
                assert_eq!(
                    send(
                        port,
                        "PUT",
                        "/chromasdk/mouse",
                        &json!({"effect":"CHROMA_STATIC","param":{"color":color}})
                    )["result"],
                    0
                );
            };
            let close = |port| {
                assert_eq!(
                    send(port, "DELETE", "/chromasdk", &Value::Null)["result"],
                    0
                )
            };
            let mut l = crate::live_effects::LiveEffects::lit_mock().unwrap();
            let id = route(l.pid).model.zones[0].0;
            let original = l.read_light_raw(id, 0).unwrap();
            let mut s = Session {
                link: Some(l),
                observed_slot: Some(1),
                ..Default::default()
            };
            let tick = |s: &mut Session| {
                s.game_lights(feed, &AtomicBool::new(false)).unwrap();
                let l = s.link.as_mut().unwrap();
                s.live.tick(l, None, &s.lighting).unwrap();
                l.read_light_raw(id, 0).unwrap().0.rgb
            };
            let a = open("A");
            show(a, 0x11);
            assert_eq!(tick(&mut s), [17, 0, 0]);
            s.yield_game_pid(DOCK).unwrap();
            let override_light = Light {
                effect: 1,
                rgb: [2, 3, 4],
                ..original.0
            };
            let data = crate::device::effect_data(0, id, override_light);
            s.link
                .as_mut()
                .unwrap()
                .request(MOUSE, 15, 2, data.len() as u8, &data)
                .unwrap();
            show(a, 0x22);
            assert_eq!(tick(&mut s), override_light.rgb);
            let b = open("B");
            show(b, 0x33);
            assert_eq!(tick(&mut s), [51, 0, 0]);
            close(b);
            assert_eq!(tick(&mut s), override_light.rgb);
            show(a, 0x44);
            assert_eq!(tick(&mut s), override_light.rgb);
            close(a);
            assert_eq!(tick(&mut s), override_light.rgb);
            assert!(!s.games.active());
            let a = open("A");
            show(a, 0x55);
            assert_eq!(tick(&mut s), [85, 0, 0]);
            close(a);
            assert_eq!(tick(&mut s), override_light.rgb);
        });
    }

    #[test]
    fn chroma_respects_manual_priority_and_master_opt_out_across_the_whole_session() {
        for opt_out in [false, true] {
            let mut link = crate::live_effects::LiveEffects::lit_mock().unwrap();
            let zone = route(link.pid).model.zones[0].0;
            let slot = link.slot().unwrap();
            let before = link.read_light_raw(zone, 0).unwrap();
            let saved = link.read_light_raw(zone, slot).unwrap();
            let mut s = Session {
                link: Some(link),
                observed_slot: Some(slot),
                ..Default::default()
            };
            let mut seen = false;
            exercise_game(|feed, _| {
                s.game_lights(feed, &AtomicBool::new(false)).unwrap();
                let link = s.link.as_mut().unwrap();
                s.live.tick(link, None, &s.lighting).unwrap();
                if !seen && feed.snapshot().get(Kind::Mouse).is_some() {
                    seen = true;
                    assert_eq!(link.read_light_raw(zone, 0).unwrap().0.rgb, [0, 255, 0]);
                    assert!(s.scene_tokens().is_empty());
                    s.before_lighting_change(&Job::Inspect(0x522)).unwrap();
                    s.before_lighting_change(&Job::StopScene(12, None)).unwrap();
                    assert!(s.live.animated());
                    if opt_out {
                        s.manage_lighting(false);
                    } else {
                        s.yield_game_pid(route(s.link.as_ref().unwrap().pid).pid)
                            .unwrap();
                    }
                }
                if seen {
                    let (current, level) =
                        s.link.as_mut().unwrap().read_light_raw(zone, 0).unwrap();
                    assert_eq!(level, before.1);
                    // The master opt-out relinquishes with no further writes.
                    if opt_out {
                        assert_eq!(current.rgb, [0, 255, 0]);
                    } else {
                        assert_eq!(current, before.0);
                    }
                    assert!(!s.live.animated());
                }
            });
            assert!(seen && !s.games.active());
            assert_eq!(
                s.link.as_mut().unwrap().read_light_raw(zone, slot).unwrap(),
                saved
            );
        }
    }
}
