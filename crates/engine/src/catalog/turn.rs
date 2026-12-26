//! Perfect 180 uses a mouse-generated turn. The app only gates its enable
//! byte on focus changes. No cursor warping or synthetic mouse motion.
use super::{
    PRODUCTS, Product, Session,
    buttons::{self, Target},
    onboard,
};
use crate::{
    bindings::{ActionKind, Binding},
    foreground,
    product::{Preference, Profiles, defaults, preference_key},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const PRESETS: &[(&str, &str, &[&str])] = &[
    ("cs2", "Counter-Strike 2", &["cs2.exe"]),
    (
        "apexLegends",
        "Apex Legends",
        &["apex.exe", "r5apex.exe", "r5apex_dx12.exe"],
    ),
    (
        "marvelRivals",
        "Marvel Rivals",
        &["Marvel-Win64-Shipping.exe", "MarvelRivals_Launcher.exe"],
    ),
    (
        "valorant",
        "Valorant",
        &["valorant.exe", "valorant-win64-shipping.exe"],
    ),
    (
        "callOfDuty",
        "Call of Duty",
        &[
            "cod.exe",
            "blackopscoldwar.exe",
            "blackops.exe",
            "iw3sp.exe",
        ],
    ),
    ("overwatch", "Overwatch", &["overwatch.exe"]),
    ("pubg", "PUBG", &["pubg.exe", "tslgame.exe"]),
];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Program {
    Preset(String),
    Name(String),
    File(PathBuf),
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Game {
    pub program: Program,
    // Explicit local consent only. Archive import clears it, even for an
    // archive produced by this computer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved_for: Option<u16>,
}
impl Default for Game {
    fn default() -> Self {
        Self {
            program: Program::Preset(PRESETS[0].0.into()),
            approved_for: None,
        }
    }
}
impl Game {
    pub fn field(id: &str, shift: bool) -> String {
        preference_key(
            "Customize",
            if shift {
                "Perfect 180 · Hypershift"
            } else {
                "Perfect 180"
            },
            id,
        )
    }
    pub fn saved<'a>(set: &'a Profiles, id: &str, shift: bool) -> Option<&'a Self> {
        match set
            .preferences
            .get(&set.selected)?
            .get(&Self::field(id, shift))?
        {
            Preference::Turn(value) => Some(value),
            _ => None,
        }
    }
    pub fn save(set: &mut Profiles, id: &str, shift: bool, game: Option<Self>) {
        let key = Self::field(id, shift);
        if let Some(g) = game {
            set.preferences
                .entry(set.selected.clone())
                .or_default()
                .insert(key, Preference::Turn(g));
        } else if let Some(prefs) = set.preferences.get_mut(&set.selected) {
            prefs.remove(&key);
        }
    }
    fn preset(&self) -> Option<(&'static str, &'static [&'static str])> {
        let Program::Preset(ref id) = self.program else {
            return None;
        };
        PRESETS
            .iter()
            .find(|(k, ..)| k.eq_ignore_ascii_case(id))
            .map(|(_, label, paths)| (*label, *paths))
    }
    pub fn label(&self) -> &str {
        match &self.program {
            Program::Name(n) => n,
            Program::File(path) => path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("Choose game…"),
            _ => self.preset().map_or("Choose game…", |p| p.0),
        }
    }
    pub fn valid(&self) -> bool {
        match &self.program {
            Program::Preset(_) => self.preset().is_some(),
            Program::Name(n) => n.len() <= 255 && !n.contains(['/', '\\', ':']) && permitted(n),
            Program::File(p) => {
                p.is_absolute()
                    && p.file_name()
                        .is_some_and(|s| s.to_str().is_some_and(permitted))
            }
        }
    }
    fn matches(&self, focus: Option<&foreground::Target>) -> bool {
        let Some(t) = focus.filter(|t| self.approved_for.is_some() && permitted(&t.app)) else {
            return false;
        };
        match &self.program {
            Program::Preset(_) => self
                .preset()
                .is_some_and(|(_, names)| names.iter().any(|n| n.eq_ignore_ascii_case(&t.app))),
            Program::File(p) => self.valid() && t.matches_program(p),
            Program::Name(n) => self.valid() && n.eq_ignore_ascii_case(&t.app),
        }
    }
}
fn permitted(name: &str) -> bool {
    !name.is_empty()
        && !name.chars().any(char::is_control)
        && ![
            "razerappengine.exe",
            "explorer.exe",
            "SystemSettings.exe",
            "UnSynapsed.exe",
            "UnSynapsed",
        ]
        .iter()
        .any(|s| name.eq_ignore_ascii_case(s))
}
pub fn capable(pid: u16) -> bool {
    onboard::spec(pid).is_some_and(|s| {
        s.protocol == "rz25" && s.tx == crate::model::MOUSE && s.feature("perfect180Group")
    })
}
pub fn eligible(p: &Product, id: &str, shift: bool) -> bool {
    p.family == "Mouse"
        && capable(p.pid)
        && defaults::menu(p.model, id).is_some_and(|m| m.has("PERFECT_180"))
        && p.layout().buttons.iter().any(|b| {
            b.id == id
                && b.layer_editable(p, shift)
                && buttons::physical(p, &b.input, &b.view).is_some_and(|v| v > 1)
        })
}

/// A local save alone never arms a foreground rule. Keep the request out
/// of the library until this exact button has acknowledged its inactive
/// report. The editor may have switched profiles while the request was in flight.
pub struct Pending {
    pub target: Target,
    key: String,
    profile: String,
    expected: [u8; 7],
    owner: Game,
}
impl Pending {
    pub fn stage(target: Target, key: &str, set: &Profiles) -> Option<Self> {
        let p = PRODUCTS.get(&target.pid)?;
        let input = p.layout().buttons.iter().find(|v| v.id == key)?;
        if !eligible(p, key, target.shift)
            || buttons::physical(p, &input.input, &input.view) != Some(target.id)
        {
            return None;
        }
        let owner = Game::saved(set, key, target.shift)?.clone();
        if owner.approved_for.is_some() || !owner.valid() {
            return None;
        }
        let binding = &set.entries.get(&set.selected)?[usize::from(target.shift)]
            .get(key)?
            .binding;
        (binding.kind == ActionKind::Perfect180).then_some(Self {
            target,
            key: key.into(),
            profile: set.selected.clone(),
            expected: binding.encode().ok()?,
            owner,
        })
    }
    pub fn confirm(self, target: Target, report: [u8; 7], set: &mut Profiles) -> bool {
        if target != self.target
            || self.profile != set.selected
            || report != self.expected
            || Game::saved(set, &self.key, target.shift) != Some(&self.owner)
            || set
                .entries
                .get(&self.profile)
                .and_then(|v| v[usize::from(target.shift)].get(&self.key))
                .and_then(|v| v.binding.encode().ok())
                != Some(self.expected)
        {
            return false;
        }
        Game::save(
            set,
            &self.key,
            target.shift,
            Some(Game {
                approved_for: Some(target.pid),
                ..self.owner
            }),
        );
        true
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rule {
    pub target: Target,
    game: Game,
    inactive: [u8; 7],
}

impl Rule {
    pub fn saved(pid: u16, set: &Profiles) -> Vec<Self> {
        let mut out = Vec::new();
        let Some(p) = PRODUCTS.get(&pid).filter(|_| capable(pid)) else {
            return out;
        };
        let Some(layers) = set.entries.get(&set.selected) else {
            return out;
        };
        for (layer, entries) in layers.iter().enumerate() {
            let shift = layer == 1;
            for (id, assignment) in entries {
                if assignment.binding.kind != ActionKind::Perfect180 || !eligible(p, id, shift) {
                    continue;
                }
                let Some(game) = Game::saved(set, id, shift)
                    .filter(|g| g.approved_for == Some(pid) && g.valid())
                else {
                    continue;
                };
                let Some(physical) = p
                    .layout()
                    .buttons
                    .iter()
                    .find(|b| b.id == *id)
                    .and_then(|b| buttons::physical(p, &b.input, &b.view))
                else {
                    continue;
                };
                let target = Target {
                    pid,
                    id: physical,
                    shift,
                };
                if let Ok(inactive) = assignment.binding.encode() {
                    out.push(Self {
                        target,
                        game: game.clone(),
                        inactive,
                    });
                }
            }
        }
        out
    }
    fn bytes(&self, enabled: bool) -> [u8; 7] {
        let mut action = self.inactive;
        action[5] = u8::from(enabled);
        action
    }
}
impl Session {
    pub fn has_turn_link(&self, pid: u16) -> bool {
        self.0
            .as_ref()
            .is_some_and(|(link, _)| link.pid == pid && capable(pid))
    }
}
pub struct Switch {
    pub rule: Rule,
    active: Option<bool>,
}
impl Switch {
    pub fn new(rule: Rule) -> Self {
        Self { rule, active: None }
    }
    pub fn step(&mut self, editor: &mut Session, focus: Option<&foreground::Target>) -> Result<()> {
        self.transition(editor, self.rule.game.matches(focus), || {
            focus.is_some_and(|f| f.focused())
        })
    }
    fn transition(
        &mut self,
        editor: &mut Session,
        enable: bool,
        still_focused: impl FnOnce() -> bool,
    ) -> Result<()> {
        if self.active == Some(enable) {
            return Ok(());
        }
        let target = self.rule.target;
        let Some((link, _)) = editor.0.as_mut().filter(|(l, _)| l.pid == target.pid) else {
            return Ok(());
        };
        if editor.2.is_some_and(|slot| slot != 1) {
            // An external slot change can race a focus transition. Only
            // reconcile the flag once the addressed slot is active again.
            self.active = None;
            return Ok(());
        }
        let Some(raw) = target.turn_read(link)? else {
            self.active = None;
            return Ok(());
        };
        ensure!(
            raw == self.rule.inactive || raw == self.rule.bytes(true),
            "The Perfect 180 assignment has changed. Review this button before enabling it again."
        );
        let next = self.rule.bytes(enable);
        if next != raw {
            // Only transition from the previously observed state. Re-check
            // focus after the identity/assignment reads and before activation.
            if target
                .turn_write_if(link, raw, next, || !enable || still_focused())?
                .is_none()
            {
                return Ok(());
            }
        }
        self.active = Some(enable);
        Ok(())
    }
    pub fn finish(&mut self, editor: &mut Session) -> Result<()> {
        if self.active == Some(true) {
            self.step(editor, None)?;
        }
        Ok(())
    }
}
impl Target {
    pub(super) fn turn_capable(self) -> bool {
        PRODUCTS.get(&self.pid).is_some_and(|p| {
            capable(p.pid)
                && p.layout().buttons.iter().any(|b| {
                    buttons::physical(p, &b.input, &b.view) == Some(self.id)
                        && eligible(p, &b.id, self.shift)
                })
        })
    }
    fn turn_read(self, link: &mut crate::link::Link) -> Result<Option<[u8; 7]>> {
        ensure!(
            link.pid == self.pid && self.turn_capable(),
            "Perfect 180 isn't available on this button"
        );
        if onboard::active(link)? != 1 {
            return Ok(None);
        }
        self.check_inventory(link)?;
        let data = self.stored_action(link)?;
        Ok((onboard::active(link)? == 1).then_some(data))
    }
    pub(super) fn turn_write(
        self,
        link: &mut crate::link::Link,
        old: [u8; 7],
        next: [u8; 7],
    ) -> Result<[u8; 7]> {
        self.turn_write_if(link, old, next, || true)?
            .context("Turn was canceled.")
    }
    fn turn_write_if(
        self,
        link: &mut crate::link::Link,
        old: [u8; 7],
        next: [u8; 7],
        ready: impl FnOnce() -> bool,
    ) -> Result<Option<[u8; 7]>> {
        ensure!(
            self.turn_read(link)? == Some(old),
            "Check the button in onboard slot 1 before saving Perfect 180."
        );
        if old == next {
            return Ok(Some(old));
        }
        ensure!(
            ActionKind::from_report(&next) == Some(ActionKind::Perfect180)
                || (ActionKind::from_report(&old) == Some(ActionKind::Perfect180)
                    && Binding::from_report(&next).is_some()),
            "Invalid Perfect 180 action"
        );
        let mut args = [0; 10];
        args[..3].copy_from_slice(&[1, self.id, u8::from(self.shift)]);
        args[3..].copy_from_slice(&next);
        if !ready() {
            return Ok(None);
        }
        link.request(crate::model::MOUSE, 2, 0x0c, 10, &args)
            .context("Turn assignment unconfirmed. Read this button again")?;
        ensure!(
            self.turn_read(link)? == Some(next),
            "Mouse did not confirm the turn assignment. Check onboard slot 1."
        );
        Ok(Some(next))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        link::{Link, Transport},
        model::MOUSE,
        product::Assignment,
    };
    use std::{cell::Cell, rc::Rc};
    fn game() -> Game {
        Game {
            approved_for: Some(235),
            ..Game::default()
        }
    }
    fn binding() -> Binding {
        Binding {
            mods: 1,
            ..Binding::new(ActionKind::Perfect180)
        }
    }
    fn rule() -> Rule {
        Rule {
            target: Target {
                pid: 235,
                id: 4,
                shift: false,
            },
            game: game(),
            inactive: binding().encode().unwrap(),
        }
    }
    #[test]
    fn only_the_selected_game_can_arm_the_matching_input_and_layer() {
        let focus = |app: &str| foreground::Target {
            app: app.into(),
            window: 7,
        };
        assert!(game().matches(Some(&focus("CS2.exe"))));
        assert!(!Game::default().matches(Some(&focus("cs2.exe"))));
        assert!(!game().matches(Some(&focus("not_cs2.exe"))));
        assert!(!game().matches(None));
        for &(id, _, executables) in PRESETS {
            let g = Game {
                program: Program::Preset(id.into()),
                approved_for: Some(235),
            };
            for exe in executables {
                assert!(g.matches(Some(&focus(exe))));
            }
        }
        assert_eq!(
            PRODUCTS
                .values()
                .filter(|p| p.pid == p.model)
                .map(|p| p
                    .layout()
                    .buttons
                    .iter()
                    .filter(|b| eligible(p, &b.id, false))
                    .count())
                .sum::<usize>(),
            17
        );
        for pid in [235, 234, 45061, 45063] {
            let p = &PRODUCTS[&pid];
            assert!(eligible(p, "Button4", false));
            assert!(!eligible(p, "LeftClick", false));
            let mut set = Profiles::default();
            set.entries.get_mut("Default").unwrap()[0].insert(
                "Button4".into(),
                Assignment {
                    binding: binding(),
                    name: None,
                },
            );
            Game::save(&mut set, "Button4", true, Some(game()));
            assert!(Rule::saved(pid, &set).is_empty());
            Game::save(&mut set, "Button4", false, Some(Game::default()));
            assert!(Rule::saved(pid, &set).is_empty());
            Game::save(
                &mut set,
                "Button4",
                false,
                Some(Game {
                    approved_for: Some(pid),
                    ..game()
                }),
            );
            assert_eq!(Rule::saved(pid, &set).len(), 1);
            assert!(Rule::saved(0xa7, &set).is_empty());
            buttons::validate_stored(pid, &set.entries["Default"]).unwrap();
        }
    }
    #[test]
    fn a_foreground_rule_requires_an_acknowledged_assignment_on_that_route() {
        let mut set = Profiles::default();
        let target = rule().target;
        set.entries.get_mut("Default").unwrap()[0].insert(
            "Button4".into(),
            Assignment {
                binding: binding(),
                name: None,
            },
        );
        Game::save(&mut set, "Button4", false, Some(Game::default()));
        let stage = |s: &Profiles| Pending::stage(target, "Button4", s).unwrap();
        let bytes = rule().inactive;
        assert!(Rule::saved(235, &set).is_empty());
        assert!(!stage(&set).confirm(target, rule().bytes(true), &mut set));
        assert!(!stage(&set).confirm(Target { pid: 234, ..target }, bytes, &mut set));
        let pending = stage(&set);
        set.selected = "Another".into();
        assert!(!pending.confirm(target, bytes, &mut set));
        set.selected = "Default".into();
        let pending = stage(&set);
        Game::save(
            &mut set,
            "Button4",
            false,
            Some(Game {
                program: Program::Preset(PRESETS[1].0.into()),
                ..Game::default()
            }),
        );
        assert!(!pending.confirm(target, bytes, &mut set));
        assert!(Rule::saved(235, &set).is_empty());
        assert!(stage(&set).confirm(target, bytes, &mut set));
        assert_eq!(Rule::saved(235, &set).len(), 1);
        assert!(Rule::saved(234, &set).is_empty());
        assert!(Rule::saved(45061, &set).is_empty());

        set.copy_active("Office".into(), true);
        assert_eq!(Rule::saved(235, &set).len(), 1);
        let mut draft = Game::saved(&set, "Button4", false).unwrap().clone();
        draft.approved_for = None;
        set.copy_active("Clone".into(), false);
        assert!(Rule::saved(235, &set).is_empty());
        assert_eq!(Game::saved(&set, "Button4", false), Some(&draft));
        assert!(stage(&set).confirm(target, bytes, &mut set));
        set.selected = "Office".into();
        assert_eq!(Rule::saved(235, &set).len(), 1);
    }
    #[test]
    fn reports_preserve_direction_and_reject_out_of_range_values() {
        let mut b = binding();
        assert_eq!(b.encode().unwrap(), [22, 4, 1, 7, 208, 0, 0]);
        for m in 0..=1 {
            b.mods = m;
            for n in [99, 100, 2000, 5000, 5001] {
                b.value = n;
                if (100..=5000).contains(&n) {
                    assert_eq!(
                        Binding::from_report(&b.encode().unwrap()).as_ref(),
                        Some(&b)
                    );
                } else {
                    assert!(b.encode().is_err());
                }
            }
        }
        b.value = 1500;
        b.mods = 2;
        assert!(b.encode().is_err());
        assert!(Binding::from_report(&[22, 4, 0, 7, 208, 1, 0]).is_none());
    }
    struct Snapshot {
        bytes: Cell<[u8; 7]>,
        slot: Cell<u8>,
        writes: Cell<usize>,
        wrong: Cell<bool>,
        ignore: Cell<bool>,
    }
    struct Sim(Rc<Snapshot>, [u8; 90]);
    impl Transport for Sim {
        fn send(&mut self, cmd: &[u8; 90]) -> Result<()> {
            assert_eq!(cmd[1], MOUSE);
            let s = &self.0;
            let body = match (cmd[6], cmd[7]) {
                (5, 0x84) => vec![s.slot.get()],
                (2, 0x84) => vec![2, 1, 4],
                (2, 0x8c) => {
                    assert_eq!(cmd[5], 10);
                    assert_eq!(&cmd[8..11], &[1, 4, 0]);
                    let mut v = vec![1, 4, u8::from(s.wrong.get())];
                    v.extend(s.bytes.get());
                    v
                }
                (2, 12) => {
                    assert_eq!(&cmd[8..11], &[1, 4, 0]);
                    assert_eq!(cmd[5], 10);
                    s.writes.set(s.writes.get() + 1);
                    if !s.ignore.get() {
                        s.bytes.set(cmd[11..18].try_into()?);
                    }
                    Vec::new()
                }
                _ => panic!("Unexpected command"),
            };
            let mut r = [0; 90];
            r[0] = 2;
            r[1] = MOUSE;
            r[5] = body.len() as u8;
            r[6..8].copy_from_slice(&cmd[6..8]);
            r[8..8 + body.len()].copy_from_slice(&body);
            r[88] = r[2..88].iter().fold(0, |x, b| x ^ b);
            self.1 = r;
            Ok(())
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            Ok(self.1)
        }
    }
    fn editor() -> (Rc<Snapshot>, Session, Switch) {
        let s = Rc::new(Snapshot {
            bytes: Cell::new(rule().inactive),
            slot: Cell::new(1),
            writes: Cell::new(0),
            wrong: Cell::new(false),
            ignore: Cell::new(false),
        });
        let link = Link {
            pid: 235,
            io: Box::new(Sim(s.clone(), [0; 90])),
        };
        (
            s,
            Session::from_controls(link, vec![], Some(1)),
            Switch::new(rule()),
        )
    }
    #[test]
    fn a_wheel_shortcut_cannot_replace_a_stored_turn_but_manual_remapping_can() -> Result<()> {
        use crate::catalog::{Control, Value};
        let (state, mut editor, _) = editor();
        let target = rule().target;
        let dpi = PRODUCTS[&target.pid]
            .controls
            .iter()
            .copied()
            .find(|c| matches!(c, Control::Dpi { tx: MOUSE, .. }))
            .unwrap();
        editor
            .0
            .as_mut()
            .unwrap()
            .1
            .push((dpi, Value::Dpi(800, 800)));
        let edit = || {
            Some(buttons::Edit {
                old: rule().inactive,
                binding: Binding {
                    value: 104,
                    ..Default::default()
                },
                sequence: None,
                upload: None,
                profile: "Default".into(),
                overlay: None,
            })
        };
        let wheel = buttons::WheelReview {
            key: Some(crate::model::Slot::named(1, "Default")),
            power_generation: 0,
        };
        assert_eq!(
            editor
                .checked_button(target, edit(), Some(&wheel))
                .unwrap_err()
                .to_string(),
            buttons::WHEEL_REPLACES_TURN
        );
        assert_eq!(state.writes.get(), 0);
        assert_eq!(state.bytes.get(), rule().inactive);
        assert_eq!(editor.button(target, edit())?, [2, 2, 0, 104, 0, 0, 0]);
        assert_eq!(state.writes.get(), 1);
        Ok(())
    }

    #[test]
    fn gates_only_on_transitions_and_restores_when_game_stops() {
        let (s, mut e, mut switch) = editor();
        switch.step(&mut e, None).unwrap();
        switch.transition(&mut e, true, || false).unwrap();
        assert_eq!(s.writes.get(), 0);
        for _ in 0..3 {
            switch.transition(&mut e, true, || true).unwrap();
        }
        assert_eq!(s.writes.get(), 1);
        assert_eq!(s.bytes.get(), rule().bytes(true));
        switch.finish(&mut e).unwrap();
        switch.step(&mut e, None).unwrap();
        assert_eq!(s.writes.get(), 2);
        assert_eq!(s.bytes.get(), rule().bytes(false));
    }
    #[test]
    fn external_changes_bad_echo_and_failed_confirmation_never_cause_blind_retries() {
        let (s, mut e, mut switch) = editor();
        s.slot.set(2);
        switch.transition(&mut e, true, || true).unwrap();
        s.slot.set(1);
        s.wrong.set(true);
        assert!(switch.transition(&mut e, true, || true).is_err());
        s.wrong.set(false);
        s.bytes.set([1, 1, 4, 0, 0, 0, 0]);
        assert!(switch.transition(&mut e, true, || true).is_err());
        assert_eq!(s.writes.get(), 0);
        s.bytes.set(rule().inactive);
        s.ignore.set(true);
        assert!(switch.transition(&mut e, true, || true).is_err());
        assert_eq!(s.writes.get(), 1);
    }
}
