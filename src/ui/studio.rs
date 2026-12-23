//! Live scene ownership for the room, device pages and linked games.
use super::*;
mod selection;
use crate::catalog::{
    PRODUCTS,
    scenes::{self, Panel},
    units::Unit,
};
use crate::studio::{Group, Output, Program};
pub(super) use selection::Choose;
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Instant,
};
pub(super) fn output_name(output: Output) -> &'static str {
    match output {
        Output::Mouse | Output::Dock => tr(output.name()),
        Output::Product(model) => PRODUCTS
            .get(&model)
            .filter(|p| p.model == model)
            .map_or(tr("Disconnected device"), |p| p.name),
    }
}

#[derive(Clone, PartialEq, Eq)]
struct Link {
    game: String,
    name: String,
    program: Program,
}
#[derive(Clone)]
struct Run {
    title: String,
    targets: BTreeMap<Output, Program>,
    // A model may be visible through multiple connections. A suspended
    // preview belongs to the exact connection on which it was started.
    routes: BTreeMap<Output, (u16, Unit)>,
    game: bool,
    start: Instant,
}
impl Run {
    fn single(&self, t: Output) -> Self {
        Self {
            targets: BTreeMap::from([(t, self.targets[&t].clone())]),
            routes: self
                .routes
                .get(&t)
                .map(|&route| (t, route))
                .into_iter()
                .collect(),
            ..self.clone()
        }
    }
}
enum Pending {
    Start(u64, Run),
    Stop(u64, Option<Output>),
}
#[derive(Default)]
pub(super) struct State {
    panels: BTreeMap<u16, Result<Panel, String>>,
    probing: Option<(u16, Unit)>,
    token: u64,
    current: BTreeMap<u64, Run>,
    paused: BTreeMap<Output, Run>,
    pending: Option<Pending>,
    requested: BTreeMap<Output, Link>,
}
impl State {
    fn running(&self, t: Output) -> Option<(u64, &Run)> {
        self.current
            .iter()
            .find(|(_, run)| run.targets.contains_key(&t))
            .map(|(&id, run)| (id, run))
    }
    pub(super) fn tokens(&mut self, tokens: &BTreeMap<Output, u64>) {
        self.current.retain(|&id, r| {
            r.targets.retain(|t, _| tokens.get(t) == Some(&id));
            !r.targets.is_empty()
        });
        let current = &self.current;
        self.paused.retain(|t, _| {
            current
                .values()
                .any(|r| r.game && r.targets.contains_key(t))
        });
    }
    fn started(&mut self, id: u64, run: Run) {
        for &t in run.targets.keys() {
            if run.game {
                if let Some((_, old)) = self.running(t)
                    && !old.game
                {
                    self.paused.insert(t, old.single(t));
                }
            } else {
                self.paused.remove(&t);
            }
            self.current.retain(|_, r| {
                r.targets.remove(&t);
                !r.targets.is_empty()
            });
        }
        self.current.insert(id, run);
    }
    fn stopped(&mut self, id: u64, only: Option<Output>) {
        if let Some(run) = self.current.get_mut(&id) {
            run.targets.retain(|t, _| {
                if only.is_none_or(|one| one == *t) {
                    self.paused.remove(t);
                    false
                } else {
                    true
                }
            });
            if run.targets.is_empty() {
                self.current.remove(&id);
            }
        }
    }
    pub(super) fn disconnected(&mut self, pid: u16) {
        self.panels.remove(&pid);
        if let Some(p) = PRODUCTS.get(&pid) {
            self.forget(Output::Product(p.model), pid);
        }
    }
    fn forget(&mut self, target: Output, pid: u16) {
        if let Some((id, run)) = self.running(target) {
            if run
                .routes
                .get(&target)
                .is_some_and(|&(owner, _)| owner != pid)
            {
                return;
            }
            self.stopped(id, Some(target));
        }
        self.requested.remove(&target);
        self.paused.remove(&target);
    }
    pub(super) fn refresh_ports(&mut self, pid: u16) {
        self.panels.remove(&pid);
    }
    pub(super) fn retry(&mut self) {
        self.panels.retain(|_, p| p.is_ok());
    }
    pub(super) fn has_game_links(&self) -> bool {
        !self.requested.is_empty() || self.current.values().any(|s| s.game)
    }
    pub(super) fn switching(&mut self, model: u16, pid: u16) {
        // select_existing stops both dedicated previews. The catalog
        // worker only releases the panel on the switching connection.
        if model == WIRED {
            self.forget(Output::Mouse, pid);
            self.forget(Output::Dock, pid);
        } else {
            self.forget(Output::Product(model), pid);
        }
    }
    fn retiring(&self, wanted: &BTreeMap<Output, Link>) -> Option<(Output, u64)> {
        // A failed replacement can leave the old token running. Only
        // release it after attempting the new link, never a manual scene.
        for (&id, run) in &self.current {
            if run.game {
                for (&target, program) in &run.targets {
                    if wanted.get(&target).is_none_or(|link| {
                        self.requested.get(&target) == Some(link) && &link.program != program
                    }) {
                        return Some((target, id));
                    }
                }
            }
        }
        None
    }
}
impl App {
    pub(super) fn poll_panels(&mut self, ctx: &Context) {
        if self.closing
            || self.stopped
            || self.welcome.is_some()
            || self.recorder.is_some()
            || !self.scene_ready()
            || self.scan.is_some()
            || self.product.memory_busy()
            || ctx.input(|i| i.pointer.primary_down())
        {
            return;
        }
        let editing = matches!(
            self.page,
            Screen::GamerRoom | Screen::Shortcuts | Screen::Games | Screen::LinkedDevices
        ) || self.desk.games_open;
        for &pid in &self.hardware.connected {
            if self.studio.panels.contains_key(&pid)
                || !scenes::candidate(pid)
                || !self.hardware.allows_lighting(pid)
            {
                continue;
            }
            let output = Output::Product(PRODUCTS[&pid].model);
            let accessory = self.page == Screen::Product
                && self.product.opened(pid)
                && (crate::studio::quick::handles(pid) || scenes::dock::supported(pid));
            if !editing
                && !accessory
                && !self.game_links().values().any(|r| {
                    !r.removed
                        && (r.scenes.contains_key(&output)
                            || r.profile_lighting.contains_key(&output))
                })
                && !self.global_links().iter().any(|l| l.uses_output(output))
            {
                continue;
            }
            if self
                .playback
                .get(&pid)
                .is_some_and(|s| s.replacing() != 0 && s.needs_mode())
            {
                continue;
            }
            let Some(unit) = self.hardware.arrival(pid) else {
                continue;
            };
            self.send(Job::Panel(pid));
            if self.pending.is_some() {
                self.studio.probing = Some((pid, unit));
            }
            return;
        }
    }
    pub(super) fn panel_result(&mut self, pid: u16, r: Result<Panel, String>) {
        // An aborted probe can arrive after the inventory for a replacement.
        // Do not cache that failure against the new connection.
        if let Some((device, unit)) = self.studio.probing.take()
            && device == pid
            && self.hardware.arrival(pid) == Some(unit)
            && self.hardware.connected.contains(&pid)
        {
            self.studio.panels.insert(pid, r);
        }
    }
    fn prepared_panel(&self, model: u16) -> Option<Panel> {
        let prefs = self
            .library
            .products
            .get(&model)
            .and_then(|s| s.preferences.get(&s.selected));
        Some(self.panel(model)?.clone().with_cables(prefs))
    }
    pub(super) fn studio_map(
        &self,
        t: Output,
    ) -> Option<(u8, bool, Option<crate::studio::layout::Layout>)> {
        match t {
            Output::Product(model) => {
                let panel = self.prepared_panel(model)?;
                let (id, live) = panel.lighting_map()?;
                Some((id, live, panel.port_map()))
            }
            Output::Mouse | Output::Dock => Some((0, false, None)),
        }
    }
    fn panel(&self, model: u16) -> Option<&Panel> {
        let pid = self.hardware.profile_connection(model)?;
        self.studio
            .panels
            .get(&pid)?
            .as_ref()
            .ok()
            .filter(|_| self.hardware.allows_lighting(pid))
    }
    pub(super) fn studio_zones(&self) -> BTreeMap<Output, Vec<(u8, &'static str)>> {
        let mut zones = BTreeMap::new();
        if self.has_profile_target(Target::Mouse) {
            zones.insert(Output::Mouse, route(self.pid).model.zones.to_vec());
        }
        if self.has_profile_target(Target::Dock) {
            zones.insert(Output::Dock, vec![(DOCK_ZONE, "Dock")]);
        }
        for t in self.scene_outputs() {
            if let Output::Product(model) = t
                && let Some(panel) = self.panel(model)
            {
                zones.insert(t, panel.labels().collect());
            }
        }
        zones
    }
    pub(super) fn panel_status(&mut self, ui: &mut Ui) {
        let mut retry = false;
        for (&pid, r) in &self.studio.panels {
            if let Err(reason) = r
                && let Some(p) = PRODUCTS.get(&pid)
            {
                ui.horizontal_wrapped(|ui| {
                    caption(ui, format!("{} · {}", p.name, notice(reason)));
                    retry |= command(ui, tr("Check lighting again")).clicked();
                });
            }
        }
        if retry {
            self.studio.retry();
        }
    }
    pub(super) fn scene_outputs(&self) -> BTreeSet<Output> {
        let mut list = BTreeSet::from([Output::Mouse, Output::Dock]);
        for &pid in self.studio.panels.keys() {
            if let Some(p) = PRODUCTS.get(&pid)
                && self.panel(p.model).is_some()
            {
                list.insert(Output::Product(p.model));
            }
        }
        list
    }
    pub(super) fn room_scenes(&self) -> BTreeMap<String, Program> {
        let mut v = BTreeMap::new();
        for (name, light) in self.saved_scenes() {
            v.insert(name.clone(), Program::Preset(*light));
        }
        for (name, t) in self.timelines() {
            v.insert(name.clone(), Program::Layers(t.clone()));
        }
        v
    }
    pub(super) fn lighting_profile(&self, target: Output, name: &str) -> Option<Program> {
        if self.hardware.lighting_disabled {
            return None;
        }
        let program = if let Output::Product(model) = target {
            // A linked profile names a model, not the editor's last tab.
            // Don't move its lighting between two simultaneous connections.
            let mut routes = self.hardware.connected.iter().filter(|&pid| {
                PRODUCTS
                    .get(pid)
                    .is_some_and(|p| p.model == model && !p.dedicated() && p.variant != "Shared")
            });
            let panel = self.panel(model)?;
            let pid = routes.next()?;
            if routes.next().is_some() || panel.pid != *pid {
                return None;
            }
            panel.profile(self.library.products.get(&model)?, name)?
        } else {
            let device = target.dedicated()?;
            let profile = self.linked_profile(device, name)?;
            let zones = profile
                .lights
                .iter()
                .filter(|&(&id, _)| (id == DOCK_ZONE) == (target == Output::Dock))
                .map(|(&id, &light)| (id, light))
                .collect();
            Program::Zones(zones)
        };
        self.scene_supported(&program, target).then_some(program)
    }
    pub(super) fn scene_ready(&self) -> bool {
        self.pending.is_none()
            && !self.switching_busy()
            && self.studio.pending.is_none()
            && !self.writes.in_progress()
            && !self.pair.busy()
            && self.onboard.is_none()
            && self.confirmation.is_none()
    }
    pub(super) fn start_scene(
        &mut self,
        title: String,
        targets: BTreeMap<Output, Program>,
        game: bool,
    ) {
        self.play_scene(Run {
            title,
            targets,
            routes: BTreeMap::new(),
            game,
            start: Instant::now(),
        });
    }
    fn play_scene(&mut self, mut run: Run) {
        if !self.scene_ready() || run.targets.is_empty() {
            return;
        }
        let mut panels = BTreeMap::new();
        for (&target, p) in &run.targets {
            if !self.can_play_target(target) || !self.scene_supported(p, target) {
                return;
            }
            let pid = if let Output::Product(model) = target {
                let Some(panel) = self.prepared_panel(model) else {
                    return;
                };
                let pid = panel.pid;
                panels.insert(model, panel);
                pid
            } else {
                route(self.pid).pid
            };
            let Some(unit) = self.hardware.arrival(pid) else {
                self.info("Refresh the device before starting a scene.");
                return;
            };
            if *run.routes.entry(target).or_insert((pid, unit)) != (pid, unit) {
                return;
            }
        }
        self.studio.token = self.studio.token.wrapping_add(1).max(1);
        let token = self.studio.token;
        let replacing = run
            .targets
            .keys()
            .filter_map(|&t| Some((t, self.studio.running(t)?.0)))
            .collect();
        let group = Group {
            pid: self.pid,
            panels,
            slot: self.snap.slot,
            token,
            targets: run.targets.clone(),
            replacing,
            start: run.start,
        };
        self.send(Job::Scene(group, run.routes.values().copied().collect()));
        if self.pending.is_some() {
            self.studio.pending = Some(Pending::Start(token, run));
        }
    }
    fn stop_scene(&mut self, id: u64, only: Option<Output>) {
        if self.pending.is_some() || self.studio.pending.is_some() {
            return;
        }
        self.send(Job::StopScene(id, only));
        if self.pending.is_some() {
            self.studio.pending = Some(Pending::Stop(id, only));
        }
    }
    pub(super) fn scene_result(&mut self, result: Result<(), String>) {
        let Some(op) = self.studio.pending.take() else {
            return;
        };
        match op {
            Pending::Start(token, run) if result.is_ok() => {
                self.notify_scene(&run.title);
                self.msg = format!("Playing “{}”", run.title);
                self.studio.started(token, run);
            }
            Pending::Stop(token, only) => {
                self.studio.stopped(token, only);
                self.msg = "Stopped live lighting.".into();
            }
            _ => {}
        }
        if let Err(e) = result {
            self.info(e);
        }
    }
    fn game_lighting(
        &self,
        links: &crate::games::Games,
        active: &[String],
    ) -> BTreeMap<Output, Link> {
        let mut wanted = BTreeMap::new();
        for game in active {
            let Some(rule) = links.get(game).filter(|g| !g.removed) else {
                continue;
            };
            for (&target, name) in rule.profile_lighting.iter().chain(&rule.scenes) {
                if !self.can_play_target(target) {
                    continue;
                }
                let program = if rule.profile_lighting.contains_key(&target) {
                    self.lighting_profile(target, name)
                } else {
                    self.timelines()
                        .get(name)
                        .cloned()
                        .map(Program::Layers)
                        .or_else(|| self.saved_scenes().get(name).copied().map(Program::Preset))
                        .filter(|p| self.scene_supported(p, target))
                };
                if let Some(program) = program {
                    wanted.insert(
                        target,
                        Link {
                            game: game.clone(),
                            name: name.clone(),
                            program,
                        },
                    );
                }
            }
        }
        wanted
    }
    pub(super) fn linked_lighting(&mut self, running: &[String]) {
        if self.hardware.lighting_disabled {
            return;
        }
        if !self.scene_ready()
            || self.import_modal()
            || self.desk.games_open
            || self.welcome.is_some()
        {
            return;
        }
        let wanted = self.game_lighting(self.game_links(), running);
        // Only a scene still owned by that game can resume a previous
        // manual scene. A manual stop or an external write wins on exit.
        self.studio.requested.retain(|t, _| wanted.contains_key(t));
        if let Some((target, id)) = self.studio.retiring(&wanted) {
            if let Some(previous) = self.studio.paused.remove(&target) {
                self.play_scene(previous);
            }
            // If resuming isn't possible, or a queued resume failed on
            // the previous tick, release just this game's original token.
            if self.studio.pending.is_none() {
                self.stop_scene(id, Some(target));
            }
            return;
        }
        let mut start = BTreeMap::new();
        let mut names = BTreeSet::new();
        for (&target, link) in &wanted {
            if self.studio.requested.get(&target) != Some(link) {
                start.insert(target, link.program.clone());
                names.insert(link.name.clone());
            }
        }
        self.studio.requested = wanted;
        if !start.is_empty() {
            self.start_scene(
                names.into_iter().collect::<Vec<_>>().join(" + "),
                start,
                true,
            );
        }
    }
    pub(super) fn can_play_target(&self, t: Output) -> bool {
        if self.hardware.lighting_disabled {
            return false;
        }
        match t {
            Output::Mouse => self.online && self.snap.slot > 0,
            Output::Dock => self.online && self.snap.slot > 0 && route(self.pid).paired().is_some(),
            Output::Product(model) => self.panel(model).is_some(),
        }
    }
    pub(super) fn scene_supported(&self, p: &Program, t: Output) -> bool {
        let selected = p.for_output(t);
        let p = selected.as_ref();
        if let Output::Product(model) = t {
            return self.panel(model).is_some_and(|panel| panel.supports(p));
        }
        p.supports(t == Output::Dock)
            && match p {
                Program::Preset(_) => true,
                Program::Catalog(_) => false,
                Program::Zones(zones) => {
                    t == Output::Dock
                        || zones
                            .keys()
                            .all(|id| route(self.pid).model.zones.iter().any(|z| z.0 == *id))
                }
                Program::Layers(timeline) => match t {
                    Output::Dock => timeline.uses(DOCK_ZONE),
                    Output::Mouse => route(self.pid)
                        .model
                        .zones
                        .iter()
                        .any(|z| timeline.uses(z.0)),
                    Output::Product(_) => false,
                },
            }
    }
    pub(super) fn playing_dock_battery(&self, pid: u16) -> bool {
        let target = Output::Product(pid);
        self.studio.running(target).is_some_and(|(_, run)| {
            matches!(&run.targets[&target], Program::Catalog(profile) if profile.follows_battery())
        })
    }
    pub(super) fn dock_battery_program(&self, pid: u16, level: Option<u8>) -> Option<Program> {
        self.panel(pid)?.battery_level(level)
    }
    pub(super) fn playing_on(&self, target: Output) -> bool {
        self.studio.running(target).is_some()
    }
    pub(super) fn stop_playing_on(&mut self, target: Output) {
        if let Some((id, _)) = self.studio.running(target) {
            self.stop_scene(id, Some(target))
        }
    }
    pub(super) fn run_port_lighting(&mut self, target: Output, program: Program) {
        self.start_scene("Quick Effects".into(), [(target, program)].into(), false)
    }
    pub(super) fn play_profile_scene(&mut self, target: Output, name: String) {
        if self.hardware.lighting_disabled {
            return;
        }
        if self.can_play_target(target)
            && let Some(p) = self
                .room_scenes()
                .remove(&name)
                .filter(|p| self.scene_supported(p, target))
        {
            self.start_scene(name, BTreeMap::from([(target, p)]), false);
        } else {
            self.msg = format!("Profile switched. Lighting scene “{name}” is unavailable.");
        }
    }
    pub(super) fn toggle_shortcut_scene(&mut self, target: Output, name: String) {
        if let Some((id, run)) = self.studio.running(target)
            && run.title == name
        {
            self.stop_scene(id, Some(target));
        } else if self.can_play_target(target)
            && let Some(p) = self
                .room_scenes()
                .remove(&name)
                .filter(|p| self.scene_supported(p, target))
        {
            self.start_scene(name, BTreeMap::from([(target, p)]), false);
        }
    }
    pub(super) fn scene_stop_controls(&mut self, ui: &mut Ui) {
        let mut stop = None;
        for (&id, run) in &self.studio.current {
            ui.horizontal_wrapped(|ui| {
                let destination = run
                    .targets
                    .keys()
                    .map(|t| t.name())
                    .collect::<Vec<_>>()
                    .join(" + ");
                ui.colored_label(GREEN, format!("{destination} · {}", run.title));
                if ui
                    .add_enabled(self.pending.is_none(), Button::new(tr("Stop")))
                    .clicked()
                {
                    stop = Some(id);
                }
            });
        }
        if let Some(id) = stop {
            self.stop_scene(id, None);
        }
    }
    pub(super) fn scene_play_controls(&mut self, ui: &mut Ui, name: &str, program: Program) {
        let targets: Vec<_> = self
            .scene_outputs()
            .into_iter()
            .filter(|&t| self.can_play_target(t) && self.scene_supported(&program, t))
            .collect();
        if targets.is_empty() {
            return;
        }
        caption(
            ui,
            tr("Play live until stopped or the active slot changes. Stored lighting stays intact."),
        );
        ui.horizontal_wrapped(|ui| {
            for &target in &targets {
                let label = match target {
                    Output::Mouse => tr("Play on mouse").to_owned(),
                    Output::Dock => tr("Play on dock").to_owned(),
                    Output::Product(_) => trf!("Play on {0}", output_name(target)),
                };
                if ui
                    .add_enabled(self.scene_ready(), Button::new(label))
                    .clicked()
                {
                    self.start_scene(
                        name.into(),
                        BTreeMap::from([(target, program.clone())]),
                        false,
                    );
                }
            }
            if targets.len() > 1 && primary(ui, tr("Play in sync"), self.scene_ready()) {
                self.start_scene(
                    name.into(),
                    targets.iter().map(|t| (*t, program.clone())).collect(),
                    false,
                );
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn focus_changes_use_saved_dock_light_independently_of_unsupported_mouse_effects() {
        use crate::games::{Game, Games, effective};
        let mut app = App::workspace(&Context::default());
        app.online = true;
        app.pid = DOCK;
        app.snap.slot = 1;
        let mut links = Games::new();
        for (id, name, level) in [("a.exe", "Video", 10), ("b.exe", "Browser", 70)] {
            for (target, zone, effect) in [
                (Target::Dock, DOCK_ZONE, 1),
                (Target::Mouse, route(DOCK).model.zones[0].0, 10),
            ] {
                app.library.profiles.push(Profile {
                    name: name.into(),
                    target,
                    lights: [(
                        zone,
                        Light {
                            level,
                            effect,
                            ..Default::default()
                        },
                    )]
                    .into(),
                    ..Default::default()
                });
            }
            links.insert(
                id.into(),
                Game {
                    program: Some(std::env::temp_dir().join(id)),
                    profile_lighting: [(Output::Dock, name.into()), (Output::Mouse, name.into())]
                        .into(),
                    ..Game::new_link()
                },
            );
        }
        let resolve = |app: &App, id: &str| {
            let path = std::env::temp_dir().join(id);
            app.game_lighting(&links, &effective(&links, &[], Some(&path)))
        };
        for (id, level) in [("a.exe", 10), ("b.exe", 70), ("a.exe", 10)] {
            let active = resolve(&app, id);
            assert_eq!(active.len(), 1);
            let Program::Zones(zones) = &active[&Output::Dock].program else {
                panic!("expected saved dock lighting")
            };
            assert_eq!(zones[&DOCK_ZONE].level, level);
        }
        assert!(resolve(&app, "outside.exe").is_empty());
        app.hardware.lighting_disabled = true;
        assert!(resolve(&app, "a.exe").is_empty());
        app.hardware.lighting_disabled = false;
        app.online = false;
        assert!(resolve(&app, "a.exe").is_empty());
        app.online = true;
        app.library.profiles.push(app.library.profiles[0].clone());
        assert!(
            resolve(&app, "a.exe").is_empty(),
            "Ambiguous saved dock profile"
        );
        assert_eq!(resolve(&app, "b.exe").len(), 1);
    }
    fn run(name: &str, targets: &[Output], game: bool) -> Run {
        Run {
            title: name.into(),
            routes: BTreeMap::new(),
            targets: targets
                .iter()
                .copied()
                .map(|t| (t, Program::Preset(Light::default())))
                .collect(),
            game,
            start: Instant::now(),
        }
    }
    #[test]
    fn stale_panel_reply_does_not_disable_lighting_for_a_replacement() {
        let mut app = App::workspace(&Context::default());
        let pid = 0x28d;
        let old = Unit::new(pid, b"keyboard", 1);
        let new = Unit::new(pid, b"keyboard", 2);
        app.hardware.connected.push(pid);
        app.hardware.arrivals.insert(pid, new);
        app.studio.probing = Some((pid, old));
        app.panel_result(pid, Err("Reconnected".into()));
        assert!(!app.studio.panels.contains_key(&pid));
        app.studio.probing = Some((pid, new));
        app.panel_result(pid, Err("Unavailable".into()));
        assert!(app.studio.panels.contains_key(&pid));
    }
    #[test]
    fn a_paused_preview_cannot_resume_on_a_replugged_mouse() {
        let mut app = App::workspace(&Context::default());
        app.online = true;
        app.pid = WIRED;
        app.snap.slot = 1;
        let old = Unit::new(WIRED, b"mouse", 1);
        let mut manual = run("Manual", &[Output::Mouse], false);
        manual.routes.insert(Output::Mouse, (WIRED, old));
        app.studio.started(1, manual);
        app.studio.started(2, run("Game", &[Output::Mouse], true));
        let paused = app.studio.paused.remove(&Output::Mouse).unwrap();
        assert_eq!(paused.routes[&Output::Mouse], (WIRED, old));
        app.hardware
            .arrivals
            .insert(WIRED, Unit::new(WIRED, b"mouse", 2));
        assert!(app.scene_ready() && app.can_play_target(Output::Mouse));
        assert!(app.scene_supported(&paused.targets[&Output::Mouse], Output::Mouse));
        app.play_scene(paused);
        assert!(app.scene_ready());
        app.disconnect_mouse();
        assert!(app.studio.current.is_empty());
    }
    #[test]
    fn slot_switches_release_only_the_worker_outputs_they_stop() {
        let keyboard = Output::Product(0x28d);
        let targets = [Output::Mouse, Output::Dock, keyboard];
        for (model, pid, remaining) in [
            (WIRED, DOCK, vec![keyboard]),
            (0x28d, 0x28d, vec![Output::Mouse, Output::Dock]),
        ] {
            let mut state = State::default();
            state.started(1, run("Manual", &targets, false));
            let mut game = run("Game", &targets, true);
            game.routes
                .insert(keyboard, (0x28d, Unit::new(0x28d, b"keyboard", 1)));
            for (&target, program) in &game.targets {
                state.requested.insert(
                    target,
                    Link {
                        game: "game.exe".into(),
                        name: game.title.clone(),
                        program: program.clone(),
                    },
                );
            }
            state.started(2, game);
            state.switching(model, pid);
            assert_eq!(state.requested.len(), remaining.len());
            assert_eq!(state.paused.len(), remaining.len());
            assert!(state.retiring(&state.requested).is_none());
            for target in remaining {
                assert_eq!(state.paused[&target].title, "Manual");
                assert!(state.requested.contains_key(&target));
                let (next, id) = state.retiring(&BTreeMap::new()).unwrap();
                assert_eq!(id, 2);
                state.stopped(id, Some(next));
            }
            assert!(state.current.is_empty());
        }
    }

    #[test]
    fn losing_a_second_connection_preserves_the_first_connections_preview() {
        let model = PRODUCTS[&0xa7].model;
        let other = PRODUCTS
            .values()
            .find(|p| p.model == model && p.pid != 0xa7)
            .unwrap();
        let output = Output::Product(model);
        let mut state = State::default();
        let mut preview = run("Manual", &[output], false);
        preview
            .routes
            .insert(output, (0xa7, Unit::new(0xa7, b"mouse", 1)));
        state.started(1, preview);
        state.disconnected(other.pid);
        assert_eq!(state.running(output).unwrap().0, 1);
        state.disconnected(0xa7);
        assert!(state.running(output).is_none());
    }

    #[test]
    fn failed_link_changes_retire_the_previous_game_but_never_a_manual_override() {
        let t = Output::Mouse;
        let mut state = State::default();
        state.started(1, run("Old", &[t], true));
        let wanted = BTreeMap::from([(
            t,
            Link {
                game: "game.exe".into(),
                name: "Next".into(),
                program: Program::Preset(Light {
                    level: 37,
                    ..Default::default()
                }),
            },
        )]);
        assert!(state.retiring(&wanted).is_none());
        // The worker rejected the replacement and the old token survived.
        state.requested = wanted.clone();
        assert_eq!(state.retiring(&wanted), Some((t, 1)));
        // A failed resume must also release the game after the request is gone.
        state.requested.clear();
        assert_eq!(state.retiring(&BTreeMap::new()), Some((t, 1)));
        state.started(2, run("Manual", &[t], false));
        assert!(state.retiring(&BTreeMap::new()).is_none());
    }

    #[test]
    fn game_can_pause_one_target_but_a_manual_change_cancels_restore() {
        let mut s = State::default();
        s.started(1, run("Both", &[Output::Mouse, Output::Dock], false));
        s.started(2, run("Linked", &[Output::Mouse], true));
        assert_eq!(s.running(Output::Mouse).unwrap().0, 2);
        assert_eq!(s.running(Output::Dock).unwrap().0, 1);
        assert_eq!(s.paused[&Output::Mouse].title, "Both");
        s.started(3, run("Nested", &[Output::Mouse], true));
        assert_eq!(s.paused[&Output::Mouse].title, "Both");
        s.started(4, run("User", &[Output::Mouse], false));
        assert!(s.paused.is_empty());
        s.stopped(3, None);
        assert_eq!(s.running(Output::Mouse).unwrap().0, 4);
        s.started(5, run("Again", &[Output::Dock], true));
        s.tokens(&BTreeMap::from([(Output::Mouse, 4)]));
        assert!(s.paused.is_empty() && s.running(Output::Dock).is_none());
    }
}
