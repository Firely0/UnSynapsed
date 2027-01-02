//! Live scene ownership for the room, device pages and linked games.
use super::*;
mod ambient;
pub(super) use ambient::{AmbientEntry, requested_regions};
mod battery;
pub(super) mod buttons;
mod devices;
mod headset;
#[cfg(test)]
pub(super) use ambient::ambient_notice;
pub(in crate::ui) use headset::TITLE as HEADSET_TITLE;
#[cfg(test)]
pub(in crate::ui) fn ambient_panel_for_test(ui: &mut Ui) {
    ambient::panel_for_test(ui);
}
pub(super) use ambient::{RoomDisplay, ambient_rate, region_summary, screen_region};
mod selection;
mod startup;
use crate::catalog::{
    PRODUCTS,
    scenes::{self, Panel},
    units::Unit,
};
use crate::studio::{Blend, Group, Output, Program};
pub(super) use selection::Choose;
#[cfg(test)]
pub(super) use startup::Scope as StartupScope;
pub(super) use startup::Startup;
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Instant,
};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct RoomEffects {
    pub available: [bool; FX.len()],
    pub adjustable_spectrum: bool,
}

impl RoomEffects {
    pub const OFFLINE: Self = Self {
        available: [true; FX.len()],
        adjustable_spectrum: true,
    };
}

pub(super) struct StudioMap {
    pub id: Option<u8>,
    pub frames: Result<(), scenes::FrameIssue>,
    pub ports: Option<crate::studio::layout::Layout>,
}

pub(in crate::ui) fn frame_issue(issue: scenes::FrameIssue) -> String {
    match issue {
        scenes::FrameIssue::UnknownLayout => format!("00/86 · {}", tr("Unknown keyboard layout")),
        scenes::FrameIssue::ZonesOnly => tr("Zones").to_owned(),
        scenes::FrameIssue::NoCustomFrame => {
            format!("0F/81 · {} · {}", tr("Custom frame"), tr("Unavailable"))
        }
        scenes::FrameIssue::OtherRegions => {
            format!("0F/80 · {}", tr("Other lighting regions are present"))
        }
        scenes::FrameIssue::NotRgb => format!("0F/80 · {}", tr("RGB region inventory changed")),
        scenes::FrameIssue::Dimensions([x, y]) => format!(
            "0F/80 · {} · {x} × {y}",
            tr("Unexpected lighting dimensions")
        ),
        scenes::FrameIssue::Unverified => {
            tr("Check the lighting layout and live frame support").to_owned()
        }
    }
}

pub(super) fn blend_label(mode: Blend) -> &'static str {
    match mode {
        Blend::Normal => tr("Normal"),
        Blend::Add => tr("Additive"),
        Blend::Multiply => tr("Multiply"),
        Blend::Screen => tr("Screen blend"),
        Blend::Lighten => tr("Lighten"),
        Blend::Darken => tr("Darken"),
    }
}

pub(super) fn output_name(output: Output) -> &'static str {
    match output {
        Output::Mouse | Output::Dock => tr(output.name()),
        Output::Product(model) => PRODUCTS
            .get(&model)
            .filter(|p| p.model == model)
            .map_or(tr("Disconnected device"), |p| p.name),
    }
}

// Same model-keyed product photos as the dashboard. The artwork key
// is never substituted for the verified transport identity used by playback.
fn output_thumbnail(
    ui: &mut Ui,
    photos: &mut photos::Photos,
    artwork: &art::Artwork,
    output: Output,
    size: f32,
) {
    let (bounds, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    output_photo_at(ui, photos, artwork, output, bounds);
}

fn output_photo_at(
    ui: &Ui,
    photos: &mut photos::Photos,
    artwork: &art::Artwork,
    output: Output,
    bounds: Rect,
) {
    let model = match output {
        Output::Mouse => crate::model::WIRED,
        Output::Dock => crate::model::DOCK,
        Output::Product(model) => model,
    };
    if let Some(p) = PRODUCTS.get(&model)
        && !photos.draw(ui, p.model, bounds)
    {
        artwork.device_symbol(ui, p.family, bounds.center(), bounds.width().min(30.));
    }
}

#[derive(Clone, PartialEq, Eq)]
struct Link {
    game: String,
    name: String,
    program: Program,
}
// The next manual Ambient setup cannot restart a stopped game scene or
// invalidate a macro's saved revision. Centers still shape ordinary waves.
fn same_playback(t: &crate::studio::Timeline, program: &Program) -> bool {
    matches!(program, Program::Layers(p)
        if p.ambient.is_none() && p.orientations == t.orientations
        && (if t.has_canvas_center() { p.extents == t.extents } else { p.extents.is_empty() })
        && (p.length, p.level, &p.layers, &p.positions) == (t.length, t.level, &t.layers, &t.positions))
}

pub(super) fn saved_playback(t: &crate::studio::Timeline) -> Program {
    let mut playback = t.clone();
    if !playback.has_canvas_center() {
        playback.extents.clear();
    }
    playback.ambient = None;
    Program::Layers(playback)
}

pub(super) fn offline_layer(layer: &crate::studio::Layer) -> bool {
    use crate::studio::layout::design;
    let Some(Output::Product(model)) = layer.target else {
        return false;
    };
    match &layer.pixels {
        Some(p) => design::find(model, p.layout).is_some_and(|m| m.preview_only()),
        None => design::preview_only(model),
    }
}

pub(super) fn offline_only(t: &crate::studio::Timeline) -> bool {
    t.layers.iter().filter(|l| l.enabled()).all(offline_layer)
}

#[derive(Clone)]
struct Run {
    startup: Option<Box<Startup>>,
    title: String,
    targets: BTreeMap<Output, Program>,
    // A model may be visible through multiple connections. A suspended
    // preview belongs to the exact connection on which it was started.
    routes: BTreeMap<Output, (u16, Unit)>,
    game: bool,
    start: Instant,
}
impl Run {
    /// A multi-device run can lose an output without changing token.
    fn scope(&self, token: u64) -> Id {
        self.targets.keys().fold(Id::new(token), |id, t| id.with(t))
    }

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
    Stop(u64, Option<Output>, Option<Box<Run>>),
    Restart(u64, Output, Id, Box<Run>),
}
#[derive(Default)]
pub(super) struct State {
    ambient: ambient::Controls,
    battery: battery::Resume,
    buttons: buttons::Buttons,
    headset: headset::Chooser,
    panels: BTreeMap<u16, (Unit, Result<Panel, String>)>,
    probing: Option<(u16, Unit)>,
    token: u64,
    current: BTreeMap<u64, Run>,
    timings: BTreeMap<Output, scenes::FrameTiming>,
    paused: BTreeMap<Output, Run>,
    /// Devices the user stopped. Only a press lights them again.
    ended: BTreeSet<Output>,
    pending: Option<Pending>,
    /// When the last lighting job came back.
    finished: Option<Instant>,
    requested: BTreeMap<Output, Link>,
    // Only loading desktop preferences at launch can arm these outputs.
    // A cold start can wait for the saved endpoint. A resume after a game
    // must still see the exact device arrival paused by that game.
    pub(super) startup: BTreeMap<Output, Option<(u16, Unit)>>,
    // A device page asked for this connection's lighting capabilities.
    pub(super) wanted: Option<(u16, Unit)>,
    picker: Option<devices::Picker>,
    revision: u64,
}
impl State {
    pub(super) fn timelines_changed(&mut self) {
        self.headset = Default::default();
        self.picker = None;
        self.revision = self.revision.wrapping_add(1);
    }
    #[cfg(test)]
    pub(in crate::ui) fn test_panel(&mut self, pid: u16, unit: Unit, panel: Panel) {
        self.panels.insert(pid, (unit, Ok(panel)));
    }
    #[cfg(test)]
    pub(in crate::ui) fn test_pending(&self) -> bool {
        self.pending.is_some()
    }
    /// Put this on a device that already plays.
    #[cfg(test)]
    pub(in crate::ui) fn test_play(&mut self, t: Output, program: Program) {
        let run = self
            .current
            .values_mut()
            .find_map(|r| r.targets.get_mut(&t));
        *run.expect("a running device") = program;
    }
    #[cfg(test)]
    pub(in crate::ui) fn test_rest(&mut self) {
        self.finished = None;
    }
    #[cfg(test)]
    pub(in crate::ui) fn test_program(&self, t: Output) -> Option<&Program> {
        self.running(t).map(|(_, run)| &run.targets[&t])
    }

    pub(in crate::ui) fn ambient_preview_open(&self) -> bool {
        self.ambient.preview_open()
    }

    /// A click may replace or stop only the playback that was visible
    /// when the pointer went down. Keep sliders on their stable IDs.
    pub(in crate::ui) fn playback_scope(&self) -> Id {
        self.current
            .iter()
            .fold(Id::new(self.token), |scope, (&token, run)| {
                scope.with(run.scope(token))
            })
    }
    /// A handoff gives up the old receipt without sending Stop or restoring
    /// colors. A synchronized scene may still own its other outputs.
    pub(super) fn relinquish(&mut self, excluded: &BTreeSet<String>) {
        self.relinquish_routes(|&(_, u)| !excluded.contains(&u.folder()));
    }
    pub(super) fn relinquish_endpoint(&mut self, pid: u16, unit: Unit) {
        self.relinquish_routes(|&route| route != (pid, unit));
    }
    fn relinquish_routes(&mut self, allowed: impl Fn(&(u16, Unit)) -> bool) {
        self.headset.forget(|unit| !allowed(&(unit.pid, unit)));
        let prune = |run: &mut Run| {
            run.routes.retain(|_, route| allowed(route));
            run.targets.retain(|out, _| run.routes.contains_key(out));
            !run.targets.is_empty()
        };
        self.current.retain(|_, run| prune(run));
        self.timings.retain(|_, s| allowed(&(s.pid, s.arrival)));
        self.paused.retain(|_, run| prune(run));
        match &mut self.pending {
            Some(Pending::Start(_, run)) => {
                prune(run);
            }
            Some(Pending::Stop(_, _, resume)) => {
                resume.take_if(|run| !prune(run));
            }
            Some(Pending::Restart(_, _, _, run)) => {
                prune(run);
            }
            None => {}
        }
        // A delayed panel probe or a stale picker cannot authorize playback.
        self.panels.retain(|&pid, (u, _)| allowed(&(pid, *u)));
        self.wanted.take_if(|r| !allowed(r));
        self.picker = None;
    }

    fn running(&self, t: Output) -> Option<(u64, &Run)> {
        self.current
            .iter()
            .find(|(_, run)| run.targets.contains_key(&t))
            .map(|(&id, run)| (id, run))
    }
    pub(super) fn tokens(&mut self, tokens: &BTreeMap<Output, u64>) {
        self.timings.retain(|t, s| tokens.get(t) == Some(&s.token));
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
            self.timings.remove(&t);
            if run.game {
                if let Some((_, old)) = self.running(t)
                    && !old.game
                    // Capture always requires an explicit Start Ambient.
                    && !matches!(&old.targets[&t], Program::Layers(timeline)
                        if timeline.layers.iter().any(|l| l.quick.is_some_and(|q| q.screen.is_some())))
                {
                    self.paused.insert(t, old.single(t));
                }
            } else {
                self.paused.remove(&t);
                self.ended.remove(&t);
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
                    self.timings.remove(t);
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
        self.headset.forget(|unit| unit.pid == pid);
        self.battery.disconnected(pid);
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
    pub(super) fn refresh_panel(&mut self, pid: u16) {
        self.panels.remove(&pid);
    }
    pub(super) fn check_panel_slot(&mut self, pid: u16, slot: Option<&Slot>) {
        // The first explicit controls read can confirm an earlier Studio
        // probe. Keep it while the slot and its identity are unchanged.
        if let Some((_, Ok(panel))) = self.panels.get(&pid)
            && panel.slot().is_some()
            && panel.slot() != slot
        {
            self.refresh_panel(pid);
        }
    }
    pub(super) fn retry(&mut self) {
        self.panels.retain(|_, (_, p)| p.is_ok());
    }
    // A manual preview or a keyboard's onboard shortcut can replace an
    // unreadable startup effect. Clear only this device's failed probe.
    // A fresh Studio read still has to verify every zone.
    pub(super) fn retry_failed_panel(&mut self, pid: u16) {
        if let Some((unit, Err(_))) = self.panels.get(&pid) {
            // The startup loop may still be waiting for a free worker.
            // Clearing a failed probe must not revive that attempt.
            if let Some(p) = PRODUCTS.get(&pid) {
                let output = Output::Product(p.model);
                if self
                    .startup
                    .get(&output)
                    .is_some_and(|route| route.is_none_or(|owner| owner == (pid, *unit)))
                {
                    self.startup.remove(&output);
                }
            }
            self.panels.remove(&pid);
        }
    }
    pub(super) fn check_panel_effects(&mut self, pid: u16, rows: &crate::catalog::Readings) {
        use crate::catalog::{Control, presets, quick_lighting::Zone};
        if !matches!(self.panels.get(&pid), Some((_, Err(_)))) {
            return;
        }
        let Some(actual) = rows
            .iter()
            .filter(|(c, _)| {
                matches!(
                    c,
                    Control::Chroma(_) | Control::Zone { .. } | Control::Effect { .. }
                )
            })
            .map(|(c, r)| r.as_ref().ok().map(|&v| (*c, v)))
            .collect::<Option<Vec<_>>>()
        else {
            return;
        };
        // Require a complete set of native effects, including the same
        // advertised addresses and masks as the quick editor. A Custom
        // Frame owned by another app cannot pass this check.
        if let Ok(zones) = Zone::read(pid, &actual)
            && zones.len() * 2 == actual.len()
            && zones.iter().all(|zone| matches!(zone.effect, Some((Control::Effect {mask, ..}, v)) if presets::supported(mask, v)))
        {
            self.retry_failed_panel(pid);
        }
    }
    // Inside the game editor, offer a retry but never open a second modal.
    pub(super) fn panel_status(&mut self, ui: &mut Ui) {
        self.panel_diagnostics(ui, None, None);
    }
    fn panel_diagnostics(
        &mut self,
        ui: &mut Ui,
        only: Option<u16>,
        mut recovery: Option<PanelRecovery<'_>>,
    ) -> bool {
        let mut shown = false;
        self.panels.retain(|&pid, (unit, panel)| {
            let Err(reason) = panel else { return true };
            if only.is_some_and(|id| id != pid) {
                return true;
            }
            let Some(product) = PRODUCTS.get(&pid) else { return true };
            shown = true;
            let reset = recovery.as_mut().filter(|r| {
                reason == scenes::UNOWNED_CUSTOM
                    && scenes::reset_candidate(pid)
                    && !unit.bluetooth
                    && r.hardware.arrival(pid) == Some(*unit)
                    && r.hardware.allows_lighting(pid)
            });
            let message = if reset.is_some() {
                trf!(
                    "Custom Frame is active. Close other RGB apps first. If playback was interrupted, choose {0} and start the scene again.",
                    tr("Reset Lighting")
                )
            } else {
                notice(&*reason)
            };
            ui.push_id(("lighting-probe", pid, *unit), |ui| {
                // Leave room for tall marks at the top of a scroll area.
                ui.add_space(3.);
                if only.is_some() {
                    caption(ui, message);
                } else {
                    caption(ui, format!("{} · {message}", product.name));
                }
                ui.horizontal_wrapped(|ui| {
                    let retry = command(ui, tr("Check lighting again")).clicked();
                    if let Some(recovery) = reset
                        && ui.add_enabled(recovery.ready, Button::new(tr("Reset Lighting"))).clicked()
                    {
                        // Open the normal confirmation dialog. It rechecks
                        // this exact connection and profile after consent.
                        recovery.devices.device_lighting_request =
                            Some(units::DeviceLightingRequest::Reset(pid, *unit));
                    }
                    !retry
                }).inner
            }).inner
        });
        shown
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
            self.refresh_panel(pid);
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
struct PanelRecovery<'a> {
    hardware: &'a hardware::Browser,
    devices: &'a mut units::Navigation,
    ready: bool,
}

impl App {
    fn lighting_diagnostics(&mut self, ui: &mut Ui, pid: Option<u16>) -> bool {
        let recovery = PanelRecovery {
            ready: self.scene_ready() && self.inventory_available(),
            hardware: &self.hardware,
            devices: &mut self.devices,
        };
        self.studio.panel_diagnostics(ui, pid, Some(recovery))
    }

    pub(super) fn show_panel_error(&mut self, ui: &mut Ui, pid: u16) -> bool {
        self.lighting_diagnostics(ui, Some(pid))
    }

    pub(super) fn panel_status(&mut self, ui: &mut Ui) {
        self.lighting_diagnostics(ui, None);
    }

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
            Screen::GamerRoom
                | Screen::LightingScenes
                | Screen::LightingSettings
                | Screen::Shortcuts
                | Screen::Games
                | Screen::LinkedDevices
        ) || self.desk.games_open;
        let wanted = self.studio.wanted.take();
        for &pid in &self.hardware.connected {
            let Some(product) = PRODUCTS.get(&pid) else {
                continue;
            };
            // Leave a deliberately selected receiver accessible.
            if self.hardware.receiver_beside_cable(pid)
                && self.hardware.profile_connection(product.model) != Some(pid)
            {
                self.studio.panels.remove(&pid);
                continue;
            }
            let Some(unit) = self.hardware.arrival(pid) else {
                continue;
            };
            if self
                .studio
                .panels
                .get(&pid)
                .is_some_and(|(old, _)| *old != unit)
            {
                self.studio.refresh_panel(pid);
            }
            let resume = self.battery_due(pid);
            if self.studio.panels.contains_key(&pid) {
                if let Some((unit, name)) = resume {
                    self.resume_battery(unit, name);
                    return;
                }
                continue;
            }
            if !scenes::candidate(pid) || !self.hardware.allows_lighting(pid) {
                continue;
            }
            let output = Output::Product(product.model);
            let accessory = self.page == Screen::Product
                && self.product.opened(pid)
                && (wanted == Some((pid, unit))
                    || crate::studio::quick::handles(pid)
                    || scenes::dock::supported(pid));
            if !editing
                && !accessory
                && resume.is_none()
                && !self.game_links().values().any(|r| {
                    !r.removed
                        && (r.scenes.contains_key(&output)
                            || r.profile_lighting.contains_key(&output))
                })
                && !self.global_links().iter().any(|l| l.uses_output(output))
                && !self.startup_panel_due(ctx, output, pid, unit)
            {
                continue;
            }
            if self.playback.get(&pid).is_some_and(|s| s.blocks_inspect()) {
                continue;
            }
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
            self.studio.panels.insert(pid, (unit, r));
        }
    }
    pub(super) fn prepared_panel(&self, model: u16) -> Option<Panel> {
        let prefs = self
            .library
            .products
            .get(&model)
            .and_then(|s| s.preferences.get(&s.selected));
        Some(self.panel(model)?.clone().with_cables(prefs))
    }
    pub(super) fn studio_map(&self, t: Output) -> Option<StudioMap> {
        match t {
            Output::Product(model) => {
                let panel = self.prepared_panel(model)?;
                Some(StudioMap {
                    id: panel.lighting_map().map(|(id, _)| id),
                    frames: panel.frame_check(),
                    ports: panel.port_map(),
                })
            }
            Output::Mouse | Output::Dock => Some(StudioMap {
                id: Some(0),
                frames: Err(scenes::FrameIssue::ZonesOnly),
                ports: None,
            }),
        }
    }
    fn panel(&self, model: u16) -> Option<&Panel> {
        let pid = self.hardware.profile_connection(model)?;
        let (unit, result) = self.studio.panels.get(&pid)?;
        result.as_ref().ok().filter(|panel| {
            panel.pid == pid
                && self.hardware.allows_lighting(pid)
                && self.hardware.allows_lighting(unit.pid)
                && self.hardware.arrival(pid).as_ref() == Some(unit)
        })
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
            // Room shortcuts and stand actions store a name even with no
            // device attached. Only offer timelines with a live destination.
            // Button grants are never replayed by an automatic profile,
            // shortcut, game, Pod or stand action.
            if !t.button_triggered()
                && t.layers
                    .iter()
                    .any(|layer| layer.enabled() && !layer.preview_only())
            {
                v.insert(name.clone(), saved_playback(t));
            }
        }
        v
    }
    pub(super) fn lighting_profile(&self, target: Output, name: &str) -> Option<Program> {
        if self.output_paused(target) {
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
        !self.closing
            && !self.stopped
            && self.pending.is_none()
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
        self.start_scene_at(title, targets, game, Instant::now());
    }
    pub(in crate::ui) fn start_scene_at(
        &mut self,
        title: String,
        targets: BTreeMap<Output, Program>,
        game: bool,
        start: Instant,
    ) {
        self.play_scene(Run {
            startup: None,
            title,
            targets,
            routes: BTreeMap::new(),
            game,
            start,
        });
    }
    fn scene_route(&self, target: Output) -> Option<(u16, Unit)> {
        let pid = match target {
            Output::Product(model) => self.panel(model)?.pid,
            Output::Mouse | Output::Dock => route(self.pid).pid,
        };
        Some((pid, self.hardware.arrival(pid)?))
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
            if let Output::Product(model) = target {
                let Some(panel) = self.prepared_panel(model) else {
                    return;
                };
                panels.insert(model, panel);
            }
            let Some(route) = self.scene_route(target) else {
                self.info("Refresh the device before starting a scene.");
                return;
            };
            if *run.routes.entry(target).or_insert(route) != route {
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
        let arrivals = run.routes.values().copied().collect();
        let job = if let Some(approval) = run.startup.as_deref() {
            if !group.replacing.is_empty() || group.targets.len() != 1 {
                return;
            }
            let slot = if group.panels.is_empty() {
                approval.scope.slot.clone()
            } else {
                None
            };
            Job::StartupScene(group, arrivals, slot)
        } else {
            Job::Scene(group, arrivals)
        };
        self.send(job);
        if self.pending.is_some() {
            self.studio.pending = Some(Pending::Start(token, run));
        }
    }
    pub(in crate::ui) fn review_fire(
        &mut self,
        review: crate::catalog::quick_lighting::matrix::still::fire::Review,
    ) {
        let token = self.studio.token.wrapping_add(1).max(1);
        self.confirmation = Some(Job::PlayFire(review, token));
    }

    pub(super) fn confirm_fire(
        &mut self,
        mut review: crate::catalog::quick_lighting::matrix::still::fire::Review,
        token: u64,
    ) {
        if !self.scene_ready()
            || !self.fire_current(&review)
            || token != self.studio.token.wrapping_add(1).max(1)
        {
            self.info("Live lighting changed. Refresh and review again.");
            return;
        }
        let unit = review.unit();
        let output = Output::Product(unit.pid);
        let run = Run {
            startup: None,
            title: tr("Fire").to_owned(),
            targets: BTreeMap::from([(output, Program::Preset(review.preset()))]),
            routes: BTreeMap::from([(output, (unit.pid, unit))]),
            game: false,
            start: Instant::now(),
        };
        self.studio.token = token;
        review.approve();
        self.send(Job::PlayFire(review, token));
        if self.pending.is_some() {
            self.studio.pending = Some(Pending::Start(token, run));
        }
    }

    fn stop_scene(&mut self, id: u64, only: Option<Output>) {
        if self.pending.is_some() || self.studio.pending.is_some() {
            return;
        }
        self.stop_battery_resume(id, only);
        self.send(Job::StopScene(id, only));
        if self.pending.is_some() {
            self.studio.pending = Some(Pending::Stop(id, only, None));
        }
    }
    pub(super) fn scene_result(&mut self, result: Result<(), String>) {
        let Some(op) = self.studio.pending.take() else {
            return;
        };
        self.studio.finished = Some(Instant::now());
        self.battery_result(matches!(&op, Pending::Start(..)) && result.is_ok());
        match op {
            Pending::Start(token, mut run) if result.is_ok() => {
                // Never give a replacement device an earlier arrival's Stop
                // button or suspended scene after a late worker completion.
                if !self.hardware.inventory_failed() {
                    run.targets.retain(|target, _| {
                        run.routes
                            .get(target)
                            .is_some_and(|&(pid, unit)| self.hardware.arrival(pid) == Some(unit))
                    });
                }
                if !run.targets.is_empty() {
                    self.notify_scene(&run.title);
                    self.msg = format!("Playing “{}”", run.title);
                    if run.startup.is_none() && !run.game && run.title == "Quick Effects" {
                        for (&target, program) in &run.targets {
                            self.remember_frame_quick_startup(target, program);
                        }
                    }
                    if !run.game && run.startup.is_none() {
                        for route in run.routes.values() {
                            self.devices.reset_lighting.remove(route);
                        }
                    }
                    self.studio.started(token, run);
                }
            }
            Pending::Start(_, run) if !run.game => {
                for (target, (pid, unit)) in run.routes {
                    if matches!(target, Output::Product(_))
                        && self.hardware.arrival(pid) == Some(unit)
                        // A rejected update can leave the verified owner
                        // running. Keep its panel and Stop until the worker
                        // reports a changed token or the device is replaced.
                        && (crate::studio::quick::handles(pid) || !self.quick_port_playing(target, pid))
                    {
                        self.studio.refresh_panel(pid);
                    }
                }
            }
            // A failed preflight can leave the player running. Keep Stop
            // available until success or a confirmed change of worker tokens.
            Pending::Restart(token, target, scope, mut run) if result.is_ok() => {
                self.studio.stopped(token, Some(target));
                if run.targets.contains_key(&target)
                    && self.scene_scope(target) == scope
                    && run.routes.get(&target).copied() == self.scene_route(target)
                    && !self.playing_on(target)
                {
                    run.start = Instant::now();
                    self.play_scene(*run);
                }
            }
            Pending::Stop(token, only, resume) if result.is_ok() => {
                if let Some(run) = self.studio.current.get(&token).filter(|run| !run.game) {
                    let stopped = run.targets.keys().copied();
                    self.studio
                        .ended
                        .extend(stopped.filter(|t| only.is_none_or(|one| one == *t)));
                }
                self.studio.stopped(token, only);
                if let (Some(target), Some(previous)) = (only, resume)
                    && let Some(&route) = previous.routes.get(&target)
                    && self.scene_route(target) == Some(route)
                    && let Some(approval) = previous.startup.as_deref()
                    && self.startup_lighting().get(&target) == Some(approval)
                {
                    self.studio.startup.insert(target, Some(route));
                }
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
                // A target still waiting for its connection must not block
                // the other links or be marked requested before it can play.
                if !self.can_play_target(target)
                    || self
                        .scene_route(target)
                        .is_none_or(|route| self.devices.reset_lighting.contains(&route))
                {
                    continue;
                }
                let program = if rule.profile_lighting.contains_key(&target) {
                    self.lighting_profile(target, name)
                } else {
                    self.timelines()
                        .get(name)
                        .map(saved_playback)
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
            || self.studio_modal_open()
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
                // A startup grant never authorizes replacing another session. Stop
                // the game first, then run all the startup checks again.
                if previous.startup.is_some() {
                    self.stop_scene(id, Some(target));
                    if !wanted.contains_key(&target)
                        && let Some(Pending::Stop(_, _, resume)) = &mut self.studio.pending
                    {
                        *resume = Some(Box::new(previous));
                    }
                    return;
                }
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
    pub(super) fn output_paused(&self, target: Output) -> bool {
        self.hardware.lighting_disabled
            || match target {
                Output::Mouse | Output::Dock => {
                    self.hardware.lighting_opted_out(route(self.pid).pid)
                }
                Output::Product(model) => self
                    .hardware
                    .profile_connection(model)
                    .is_some_and(|pid| self.hardware.lighting_opted_out(pid)),
            }
    }

    pub(super) fn can_play_target(&self, t: Output) -> bool {
        if self.hardware.lighting_disabled {
            return false;
        }
        match t {
            Output::Mouse => {
                self.online
                    && self.snap.slot > 0
                    && !self.hardware.lighting_opted_out(route(self.pid).pid)
            }
            Output::Dock => {
                self.online
                    && self.snap.slot > 0
                    && route(self.pid).paired().is_some()
                    && !self.hardware.lighting_opted_out(route(self.pid).pid)
            }
            Output::Product(model) => self.panel(model).is_some(),
        }
    }
    // Check each live connection, including its verified layout and cable
    // map. Keep offline scene authoring available. The worker always checks
    // the actual program again before replacing any live effect.
    pub(super) fn room_effects(&self, ctx: &Context) -> RoomEffects {
        let mut available = RoomEffects {
            available: [false; FX.len()],
            adjustable_spectrum: false,
        };
        let mut online = false;
        for out in self.scene_outputs() {
            if !self.can_play_target(out) || self.scene_route(out).is_none() {
                continue;
            }
            online = true;
            let effects = match out {
                Output::Product(model) => {
                    let Some(panel) = self.prepared_panel(model) else {
                        continue;
                    };
                    // Constructing a frame selection visits every mapped LED.
                    // Cache by the full checked panel, not only by product ID.
                    ctx.data_mut(|data| {
                        let id = Id::new(("room-effects", model));
                        let last = data.get_temp_mut_or_default::<Option<(Panel, RoomEffects)>>(id);
                        if let Some((previous, effects)) = last
                            && *previous == panel
                        {
                            return *effects;
                        }
                        let effects = RoomEffects {
                            available: std::array::from_fn(|i| {
                                panel.supports(&Program::Preset(Light {
                                    effect: i as u8,
                                    ..Light::default()
                                }))
                            }),
                            // A native Spectrum command alone cannot change its speed.
                            adjustable_spectrum: panel.supports(&Program::Preset(Light {
                                effect: 3,
                                playback: crate::studio::Playback {
                                    speed: 1,
                                    ..Default::default()
                                },
                                ..Light::default()
                            })),
                        };
                        *last = Some((panel, effects));
                        effects
                    })
                }
                Output::Mouse | Output::Dock => RoomEffects {
                    available: std::array::from_fn(|i| {
                        Light::available(i as u8, out == Output::Dock)
                    }),
                    adjustable_spectrum: true,
                },
            };
            available.adjustable_spectrum |= effects.adjustable_spectrum;
            for (enabled, supported) in available.available.iter_mut().zip(effects.available) {
                *enabled |= supported;
            }
        }
        if online {
            available
        } else {
            RoomEffects::OFFLINE
        }
    }

    pub(super) fn scene_supported(&self, p: &Program, t: Output) -> bool {
        let selected = p.for_output(t);
        let p = selected.as_ref();
        if let Output::Product(model) = t {
            // Use the same profile-specific cable map as the worker request.
            // This does not grant an endpoint or bypass live zone validation.
            return self
                .prepared_panel(model)
                .is_some_and(|panel| panel.supports(p));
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
    // Profiles and the Studio canvas use model IDs. An edit on one
    // connection must not implicitly stop a preview on another unit.
    pub(super) fn scene_on_connection(&self, target: Output, pid: u16) -> bool {
        self.hardware.arrival(pid).is_some_and(|unit| {
            self.studio
                .running(target)
                .is_some_and(|(_, run)| run.routes.get(&target) == Some(&(pid, unit)))
        })
    }
    pub(super) fn lighting_rule_scene(&self, pid: u16) -> Option<u64> {
        let target = Output::Product(PRODUCTS.get(&pid)?.model);
        let (token, run) = self.studio.running(target)?;
        (!run.game && self.scene_on_connection(target, pid)).then_some(token)
    }
    fn timing_target(&self, s: &scenes::FrameTiming) -> Option<Output> {
        let target = Output::Product(PRODUCTS.get(&s.pid)?.model);
        let (token, run) = self.studio.running(target)?;
        (!run.game
            && s.token == token
            && run.routes.get(&target) == Some(&(s.pid, s.arrival))
            && self.hardware.lighting_arrival(s.pid) == Some(s.arrival)
            && self.hardware.allows_lighting(s.pid)
            && s.sampled >= run.start
            && s.sampled.elapsed() < Duration::from_secs(5))
        .then_some(target)
    }
    pub(super) fn remember_frame_timing(&mut self, sample: scenes::FrameTiming) {
        if let Some(target) = self.timing_target(&sample)
            && self
                .studio
                .timings
                .get(&target)
                .is_none_or(|s| s.sampled < sample.sampled)
        {
            self.studio.timings.insert(target, sample);
        }
    }
    pub(super) fn live_frame_counts(&self, pid: u16) -> Option<scenes::FrameCounts> {
        let target = Output::Product(PRODUCTS.get(&pid)?.model);
        let sample = self.studio.timings.get(&target)?;
        (sample.pid == pid && self.timing_target(sample) == Some(target)).then_some(sample.counts)
    }
    pub(super) fn frame_rate_label(&self, ui: &mut Ui, pid: u16, include_name: bool) {
        let Some(c) = self.live_frame_counts(pid) else {
            return;
        };
        let mut label = trf!(
            "{0} fps · {1} submitted · {2} skipped",
            format!("{:.1}", c.fps()),
            c.submitted,
            c.skipped
        );
        if include_name {
            label = format!(
                "{} · {label}",
                output_name(Output::Product(PRODUCTS[&pid].model))
            );
        }
        ui.label(RichText::new(label).size(13.).color(SOFT))
            .on_hover_text(tr(
                "Recent frames sent to this device. Unchanged frames needed no new rows.",
            ));
    }
    // A port preference edit may update its own quick preview, but must
    // not implicitly replace a Studio scene or game lighting session.
    pub(super) fn quick_port_playing(&self, target: Output, pid: u16) -> bool {
        self.scene_on_connection(target, pid)
            && self.studio.running(target).is_some_and(|(_, run)| {
                !run.game
                    && run.title == "Quick Effects"
                    && matches!(&run.targets[&target], Program::Layers(t)
                        if !t.layers.is_empty() && t.layers.iter().all(|l| l.quick.is_some()))
            })
    }
    pub(super) fn stop_playing_on(&mut self, target: Output) {
        if let Some((id, _)) = self.studio.running(target) {
            self.stop_scene(id, Some(target))
        }
    }
    // Restart is deliberately different from a live parameter edit. Stop
    // and verify restoration first; never start after a failed stop.
    pub(super) fn restart_quick_lighting(&mut self, target: Output, pid: u16, program: Program) {
        if !self.scene_ready() || !self.quick_port_playing(target, pid) {
            return;
        }
        let Some((token, current)) = self.studio.running(target) else {
            return;
        };
        let mut run = current.single(target);
        run.startup = None;
        run.targets.insert(target, program);
        let scope = self.scene_scope(target);
        self.stop_scene(token, Some(target));
        if matches!(self.studio.pending, Some(Pending::Stop(..))) {
            self.studio.pending = Some(Pending::Restart(token, target, scope, Box::new(run)));
        }
    }

    pub(super) fn run_port_lighting(&mut self, target: Output, program: Program) {
        self.start_scene("Quick Effects".into(), [(target, program)].into(), false)
    }
    pub(super) fn play_profile_scene(&mut self, target: Output, name: String) {
        if self.output_paused(target) {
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
        if self.output_paused(target) {
            return;
        }
        let Some(program) = self.room_scenes().remove(&name) else {
            return;
        };
        if let Some((id, run)) = self.studio.running(target)
            && run.title == name
            && run.targets.get(&target) == Some(&program)
            && run
                .routes
                .get(&target)
                .copied()
                .is_some_and(|route| self.scene_route(target) == Some(route))
        {
            self.stop_scene(id, Some(target));
        } else if self.can_play_target(target) && self.scene_supported(&program, target) {
            self.start_scene(name, BTreeMap::from([(target, program)]), false);
        }
    }
    pub(super) fn scene_stop_controls(&mut self, ui: &mut Ui) {
        if self.studio.current.is_empty() {
            return;
        }
        let mut stop = None;
        compact_card(ui, |ui| stop = self.requested_stop(ui));
        if let Some(id) = stop {
            self.stop_scene(id, None);
        }
    }
    fn requested_stop(&self, ui: &mut Ui) -> Option<u64> {
        let mut stop = None;
        for (&id, run) in &self.studio.current {
            ui.horizontal_wrapped(|ui| {
                let destination = run
                    .targets
                    .keys()
                    .map(|&t| output_name(t))
                    .collect::<Vec<_>>()
                    .join(" + ");
                ui.colored_label(GREEN, format!("{destination} · {}", run.title));
                let clicked = ui.push_id(("stop-scene", run.scope(id)), |ui| {
                    ui.add_enabled(
                        self.pending.is_none() && self.studio.pending.is_none(),
                        Button::new(tr("Stop")),
                    )
                    .clicked()
                });
                if clicked.inner {
                    stop = Some(id);
                }
            });
            requested_regions(ui, run.targets.values(), true);
            for target in run.targets.keys() {
                if let Some(&(pid, _)) = run.routes.get(target) {
                    self.frame_rate_label(ui, pid, run.targets.len() > 1);
                }
            }
        }
        stop
    }

    /// Connected devices that can play this now.
    fn playable_outputs(&self, program: &Program) -> Vec<Output> {
        self.scene_outputs()
            .into_iter()
            .filter(|&t| {
                self.can_play_target(t)
                    && self.scene_route(t).is_some()
                    && self.scene_supported(program, t)
            })
            .collect()
    }

    /// Auto apply lights what Apply would, except for devices that a game, a
    /// rule, Ambient or the user's own Stop took, or whose layers need a
    /// confirmation.
    pub(super) fn auto_apply_targets(&self, program: &Program) -> AutoTargets {
        let mut targets = self.playable_outputs(program);
        let buttons = buttons::Plan::resolve(self, program, &targets);
        targets.retain(|&t| {
            let Some((pid, unit)) = self.scene_route(t) else {
                return false;
            };
            buttons.enabled(t, false)
                && !self.studio.ended.contains(&t)
                && self
                    .studio
                    .running(t)
                    .is_none_or(|(_, run)| !run.game && !run.targets[&t].screen())
                && !self.devices.reset_lighting.contains(&(pid, unit))
                && !self.lighting_taken(t, pid, unit)
                // A scene that already plays shares the device with a
                // brightness rule. Never start one over it.
                && (self.playing_on(t) || !self.brightness_rule(t, pid))
        });
        AutoTargets(
            targets
                .into_iter()
                .filter_map(|t| Some((t, (self.scene_route(t)?, self.scene_scope(t)))))
                .collect(),
        )
    }
    /// Recheck the exact endpoints and permissions immediately before dispatch.
    pub(super) fn auto_apply(
        &mut self,
        ctx: &Context,
        name: &str,
        program: &Program,
        mut intended: AutoTargets,
    ) {
        intended.restrict_to(&self.auto_apply_targets(program));
        if !intended.0.is_empty() {
            let targets: Vec<_> = intended.0.into_keys().collect();
            let buttons = buttons::Plan::resolve(self, program, &targets);
            buttons.start(self, ctx, name, program, targets, false);
        }
    }
    /// The devices had a moment since the last lighting job.
    pub(super) fn scene_rested(&self, gap: Duration) -> bool {
        let last = self.studio.finished;
        last.is_none_or(|at| at.elapsed() >= gap)
    }
    /// A scene that no game started is playing.
    pub(super) fn scene_lit(&self) -> bool {
        self.studio.current.values().any(|run| !run.game)
    }

    /// Eligible devices and anything still playing, which stays stoppable
    /// even if the new draft is incompatible.
    fn displayed_outputs(&self, targets: &[Output]) -> BTreeSet<Output> {
        let running = self.studio.current.values();
        targets
            .iter()
            .copied()
            .chain(running.flat_map(|run| run.targets.keys().copied()))
            .collect()
    }
    /// The displayed list can include devices we can only stop. Bind a
    /// press to the eligible set as well as the visible connections.
    fn play_scope(
        &self,
        name: &str,
        targets: &[Output],
        displayed: &BTreeSet<Output>,
        buttons: &buttons::Plan,
    ) -> Id {
        self.scene_command_scope(displayed.iter().copied())
            .with((name, targets, buttons))
    }

    /// The Studio's Apply button. A press is bound to the devices that were
    /// shown, so a device replaced in between never gets the lighting.
    pub(super) fn studio_apply(
        &self,
        ctx: &Context,
        name: &str,
        program: Option<&Program>,
    ) -> ApplyButton {
        let targets = program.map_or_else(Vec::new, |p| self.playable_outputs(p));
        let buttons = program.map_or_else(Default::default, |p| {
            buttons::Plan::resolve(self, p, &targets)
        });
        let displayed = self.displayed_outputs(&targets);
        let scope = self.play_scope(name, &targets, &displayed, &buttons);
        // Linked keys and mouse buttons keep their confirmation under Devices.
        let approved = program.is_some_and(|p| self.buttons_approved(ctx, scope, p));
        let confirmed = targets.iter().all(|&t| buttons.enabled(t, approved));
        let blocked = if self.hardware.lighting_disabled {
            Some(
                "Scenes are saved locally. Enable Manage device lighting in Settings to play them on devices.",
            )
        } else if program.is_some() && targets.is_empty() {
            Some("No compatible lighting zones")
        } else if !confirmed {
            Some(crate::studio::trigger::INPUT_REVIEW)
        } else {
            None
        };
        ApplyButton {
            scope: scope.with("studio-apply"),
            ready: self.scene_ready() && !targets.is_empty() && confirmed,
            blocked,
            targets,
            buttons,
            approved,
        }
    }
    pub(super) fn apply_studio(
        &mut self,
        ctx: &Context,
        name: &str,
        program: &Program,
        apply: ApplyButton,
    ) {
        let ApplyButton {
            targets,
            buttons,
            approved,
            ..
        } = apply;
        buttons.start(self, ctx, name, program, targets, approved);
    }

    pub(super) fn scene_play_controls(
        &mut self,
        ui: &mut Ui,
        name: &str,
        program: &Program,
        save: Option<fn(&mut Self) -> bool>,
    ) {
        if self.hardware.lighting_disabled {
            caption(
                ui,
                tr(
                    "Scenes are saved locally. Enable Manage device lighting in Settings to play them on devices.",
                ),
            );
            return;
        }
        let targets = self.playable_outputs(program);
        let displayed = self.displayed_outputs(&targets);
        let mut launch = None;
        let mut stop = None;
        let ready = self.scene_ready();
        let buttons = buttons::Plan::resolve(self, program, &targets);
        let mut approved = false;
        let mut save_first = None;
        let scope = self.play_scope(name, &targets, &displayed, &buttons);
        compact_card(ui, |ui| {
            approved = buttons.confirm(self, ui, scope, program);
            let all_ready = ready && targets.iter().all(|&t| buttons.enabled(t, approved));
            ui.horizontal_wrapped(|ui| {
                heading(ui, tr("Devices"));
                if targets.len() > 1
                    && ui
                        .push_id(scope, |ui| primary(ui, tr("Play in sync"), all_ready))
                        .inner
                {
                    launch = Some(targets.clone());
                }
                if save.is_some()
                    && !targets.is_empty()
                    && ui
                        .push_id(scope.with("save-and-play"), |ui| {
                            primary(ui, tr("Save and play on all"), all_ready)
                        })
                        .inner
                {
                    save_first = save;
                    launch = Some(targets.clone());
                }
                if self.page.in_studio() && command(ui, tr("Device lighting")).clicked() {
                    self.go(Screen::LightingSettings);
                }
            });
            if displayed.is_empty() {
                caption(ui, tr("No compatible lighting zones"));
                return;
            }
            caption(
                ui,
                tr(
                    "Play live until stopped or the active slot changes. Stored lighting stays intact.",
                ),
            );
            let width = ui.available_width().max(1.);
            let gap = 8.;
            let (columns, tile_width) = room_tile_grid(width, gap);
            let displayed: Vec<_> = displayed.into_iter().collect();
            let action_height = room_action_height(ui.spacing().interact_size.y);
            for row in displayed.chunks(columns) {
                let (bounds, _) =
                    ui.allocate_exact_size(vec2(width, 68. + action_height + 10.), Sense::hover());
                for (column, &target) in row.iter().enumerate() {
                    let tile = Rect::from_min_size(
                        bounds.min + vec2(column as f32 * (tile_width + gap), 0.),
                        vec2(tile_width, bounds.height()),
                    );
                    ui.painter().rect_filled(tile, 5, TILE);
                    let mut tile_ui = child(ui, tile, ("room-device", scope, target));
                    let running = self.studio.running(target).map(|(id, _)| id);
                    let photo_size = (tile.width() * 0.24).clamp(1., 48.);
                    let photo =
                        Rect::from_min_size(tile.min + vec2(8., 10.), Vec2::splat(photo_size));
                    output_photo_at(&tile_ui, &mut self.photos, &self.artwork, target, photo);
                    let left = (photo.right() + 8.).min(tile.right());
                    let right = (tile.right() - 8.).max(left);
                    let title = Rect::from_min_max(
                        pos2(left, tile.top() + 5.),
                        pos2(right, tile.top() + 39.),
                    );
                    if title.width() > 2. {
                        fit_label(&tile_ui, title, Align::Min, output_name(target), 14., INK);
                        tile_ui
                            .interact(title, tile_ui.id().with("name"), Sense::hover())
                            .on_hover_text(output_name(target));
                    }
                    if running.is_some() {
                        let status = Rect::from_min_max(
                            pos2(left, tile.top() + 39.),
                            pos2(right, tile.top() + 60.),
                        );
                        if status.width() > 2. {
                            let label = if let Some(Program::Preset(l)) = self
                                .studio
                                .running(target)
                                .and_then(|(_, r)| r.targets.get(&target))
                                && let Some(name) = FX.get(l.effect as usize)
                            {
                                trf!("Running · {0}", tr(name))
                            } else {
                                tr("Running").to_owned()
                            };
                            fit_label(&tile_ui, status, Align::Min, &label, 12., GREEN);
                        }
                    }
                    let action = Rect::from_min_max(
                        pos2(
                            (tile.left() + 8.).min(tile.right()),
                            tile.bottom() - 10. - action_height,
                        ),
                        pos2(
                            (tile.right() - 8.).max((tile.left() + 8.).min(tile.right())),
                            tile.bottom() - 10.,
                        ),
                    );
                    let compatible = targets.contains(&target);
                    let stop_ready = self.pending.is_none() && self.studio.pending.is_none();
                    // Replacing a live effect already has a token-checked
                    // worker path. Do not force a stop/restore cycle first.
                    let split = running.is_some() && compatible && action.width() >= 112.;
                    let (play_bounds, stop_bounds) = if split {
                        (
                            Rect::from_min_max(
                                action.min,
                                pos2(action.center().x - 3., action.bottom()),
                            ),
                            Rect::from_min_max(
                                pos2(action.center().x + 3., action.top()),
                                action.max,
                            ),
                        )
                    } else {
                        (action, action)
                    };
                    if compatible && (running.is_none() || split) {
                        let mut play = child(&mut tile_ui, play_bounds, "play");
                        if !ready || !buttons.enabled(target, approved) {
                            play.disable();
                        }
                        if play
                            .put(
                                play_bounds,
                                Button::new(tr("Play")).min_size(play_bounds.size()),
                            )
                            .clicked()
                        {
                            launch = Some(vec![target]);
                        }
                    }
                    if let Some(id) = running {
                        let mut stop_ui = child(&mut tile_ui, stop_bounds, "stop");
                        if !stop_ready {
                            stop_ui.disable();
                        }
                        if stop_ui
                            .put(
                                stop_bounds,
                                Button::new(tr("Stop")).min_size(stop_bounds.size()),
                            )
                            .clicked()
                        {
                            stop = Some((id, target));
                        }
                    }
                }
            }
        });
        if let Some((id, target)) = stop {
            self.stop_scene(id, Some(target));
        } else if let Some(targets) = launch
            && save_first.is_none_or(|store| store(self))
        {
            buttons.start(self, ui.ctx(), name, program, targets, approved);
        }
    }
}

/// A pending edit can lose destinations but never pick up a new device,
/// arrival, receiver route, profile or layout while it waits.
pub(super) struct AutoTargets(BTreeMap<Output, ((u16, Unit), Id)>);
impl AutoTargets {
    pub(super) fn restrict_to(&mut self, current: &Self) {
        self.0
            .retain(|target, route| current.0.get(target) == Some(route));
    }
}

/// What one press of Apply would play, resolved before it's drawn.
pub(super) struct ApplyButton {
    scope: Id,
    ready: bool,
    blocked: Option<&'static str>,
    targets: Vec<Output>,
    buttons: buttons::Plan,
    approved: bool,
}
impl ApplyButton {
    pub(super) fn show(&self, ui: &mut Ui) -> bool {
        ui.push_id(self.scope, |ui| {
            let button = ui.scope(|ui| primary(ui, tr("Apply"), self.ready));
            if let Some(reason) = self.blocked {
                button.response.on_hover_text(tr(reason));
            }
            button.inner
        })
        .inner
    }
}

// Leave room for the active UI theme's minimum button height, rather than
// clipping a full-size widget inside a 24-point action row.
fn room_action_height(interact: f32) -> f32 {
    interact.max(32.) + 4.
}

// Row geometry is independent of label lengths and device count.
fn room_tile_grid(width: f32, gap: f32) -> (usize, f32) {
    let columns = (((width + gap) / (250. + gap)).floor() as usize).clamp(1, 4);
    let tile_width = ((width - (columns - 1) as f32 * gap) / columns as f32).max(1.);
    (columns, tile_width)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn auto_apply_keeps_only_original_outputs_on_the_same_route_and_profile() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        for pid in [0x28d, 0xa7] {
            let unit = Unit::new(pid, b"first", 1);
            app.hardware.connected.push(pid);
            app.hardware.arrivals.insert(pid, unit);
            app.studio
                .test_panel(pid, unit, Panel::static_sample(pid, 5));
        }
        let keys = Output::Product(PRODUCTS[&0x28d].model);
        let mouse = Output::Product(PRODUCTS[&0xa7].model);
        let program = saved_playback(&Default::default());
        let original = app.auto_apply_targets(&program);
        assert!(original.0.contains_key(&keys) && original.0.contains_key(&mouse));
        let replaced = Unit::new(0x28d, b"other", 1);
        app.hardware.arrivals.insert(0x28d, replaced);
        app.studio
            .test_panel(0x28d, replaced, Panel::static_sample(0x28d, 5));
        app.auto_apply(&ctx, "Edit", &program, original);
        assert!(app.studio.test_pending());
        app.pending = None;
        app.scene_result(Ok(()));
        assert!(!app.playing_on(keys) && app.playing_on(mouse));
        let mut before = app.auto_apply_targets(&program);
        assert!(before.0.contains_key(&keys));
        app.library.products.entry(0x28d).or_default().selected = "Other".into();
        before.restrict_to(&app.auto_apply_targets(&program));
        assert!(!before.0.contains_key(&keys) && before.0.contains_key(&mouse));
    }

    #[test]
    fn argb_quick_edits_only_replace_the_matching_quick_session() {
        use crate::catalog::{presets::port_key, strips};
        use crate::product::{Preference, Preferences};
        let mut app = App::workspace(&Context::default());
        let pid = strips::USB;
        let target = Output::Product(pid);
        let unit = Unit::new(pid, b"argb", 1);
        app.hardware.arrivals.insert(pid, unit);
        let prefs = Preferences::from([
            (
                port_key(None, "Quick Effect"),
                Preference::Choice("Static".into()),
            ),
            (port_key(None, "Color"), Preference::Color([255, 0, 0])),
        ]);
        let program = crate::studio::quick::make(pid, &[26], None, |k| prefs.get(k)).unwrap();
        for (title, game, is_quick, expected) in [
            ("Studio scene", false, true, false),
            ("Quick Effects", true, true, false),
            ("Quick Effects", false, false, false),
            ("Quick Effects", false, true, true),
        ] {
            app.studio.current.clear();
            let mut run = run(title, &[target], game);
            run.routes.insert(target, (pid, unit));
            if is_quick {
                run.targets.insert(target, program.clone());
            }
            app.studio.started(17, run);
            assert_eq!(app.quick_port_playing(target, pid), expected);
        }
        app.hardware
            .arrivals
            .insert(pid, Unit::new(pid, b"argb", 2));
        assert!(!app.quick_port_playing(target, pid));
        assert!(app.pending.is_none());
    }

    #[test]
    fn gamer_room_action_row_respects_theme_height() {
        for minimum in [18., 24., 32., 44., 56.] {
            let height = room_action_height(minimum);
            assert!(height >= minimum + 4.);
            let tile_height = 68. + height + 10.;
            assert_eq!(tile_height - 10. - height, 68.);
        }
    }

    #[test]
    fn gamer_room_tiles_fit_every_row() {
        for width in [120., 250., 510., 800., 1160., 1880.] {
            let (columns, tile) = room_tile_grid(width, 8.);
            assert!((1..=4).contains(&columns));
            assert!(tile * columns as f32 + 8. * (columns - 1) as f32 <= width + 0.01);
        }
    }

    #[test]
    fn quick_effects_follow_the_live_map_and_keep_the_disconnected_editor_open() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let pid = 0x28d;
        assert_eq!(app.room_effects(&ctx), RoomEffects::OFFLINE);
        app.hardware.connected.push(pid);
        let unit = Unit::new(pid, b"check", 1);
        app.hardware.arrivals.insert(pid, unit);
        for frames in [true, false, true] {
            app.studio
                .panels
                .insert(pid, (unit, Ok(Panel::ambient_sample(pid, 5, 1, frames))));
            let caps = app.room_effects(&ctx);
            assert_eq!(caps.adjustable_spectrum, frames);
            let effects = caps.available;
            assert!(effects[1]);
            assert!(!effects[7]);
            for i in [4, 5, 6, 8, 9] {
                assert_eq!(effects[i], frames, "effect {i}");
            }
            assert_eq!(effects[10], frames && crate::meter::AVAILABLE);
            assert_eq!(caps, app.room_effects(&ctx));
            assert!(app.studio.current.is_empty());
        }
    }

    #[test]
    fn gamer_room_running_device_can_replace_or_stop_without_a_write() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let pid = 0x28d;
        let target = Output::Product(pid);
        app.hardware.connected.push(pid);
        app.hardware
            .arrivals
            .insert(pid, Unit::new(pid, b"test", 1));
        app.studio.panels.insert(
            pid,
            (
                app.hardware.arrivals[&pid],
                Ok(Panel::static_sample(pid, 5)),
            ),
        );
        let program = Program::Preset(Light {
            effect: 1,
            ..Default::default()
        });
        app.studio.started(
            17,
            Run {
                startup: None,
                title: "Existing".into(),
                targets: BTreeMap::from([(target, program.clone())]),
                routes: BTreeMap::from([(target, (pid, app.hardware.arrivals[&pid]))]),
                game: false,
                start: Instant::now(),
            },
        );
        let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            ui.set_width(700.);
            app.scene_play_controls(ui, "New", &program, None);
        });
        for label in ["Play", "Stop"] {
            assert!(frame.shapes.iter().any(|s| matches!(&s.shape,
                Shape::Text(t) if t.galley.text() == tr(label)
                    && s.clip_rect.expand(0.5).contains_rect(t.visual_bounding_rect()))));
        }
        assert!(app.pending.is_none());
        assert_eq!(app.studio.running(target).unwrap().0, 17);
    }

    #[test]
    fn lighting_settings_stop_is_only_shown_on_the_original_arrival() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let pid = 0x28d;
        let target = Output::Product(pid);
        let unit = Unit::new(pid, b"original", 1);
        app.hardware.connected.push(pid);
        app.hardware.arrivals.insert(pid, unit);
        app.studio.started(
            17,
            Run {
                startup: None,
                title: "Existing".into(),
                targets: BTreeMap::from([(target, Program::Preset(Light::default()))]),
                routes: BTreeMap::from([(target, (pid, unit))]),
                game: false,
                start: Instant::now(),
            },
        );
        for (fresh, disabled) in [(true, false), (true, true), (false, false)] {
            app.hardware.lighting_disabled = disabled;
            if !fresh {
                app.hardware
                    .arrivals
                    .insert(pid, Unit::new(pid, b"original", 2));
            }
            let frame = crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1200., 800.))),
                    ..Default::default()
                },
                |ui| app.lighting_preferences(ui),
            );
            let stop = frame.shapes.iter().any(|shape| {
                matches!(&shape.shape,
                Shape::Text(text) if text.galley.text() == tr("Stop"))
            });
            assert_eq!(stop, fresh && !disabled);
            assert!(app.pending.is_none());
            assert_eq!(app.studio.running(target).unwrap().0, 17);
        }
    }

    #[test]
    fn kraken_lighting_retry_is_scoped_to_the_hub() {
        let ctx = Context::default();
        let mut state = State::default();
        let hub = crate::catalog::oled::RECEIVER;
        state.panels.insert(
            hub,
            (
                Unit::new(hub, b"hub", 1),
                Err("Headset not connected".into()),
            ),
        );
        state.panels.insert(
            0x55a,
            (
                Unit::new(0x55a, b"headset", 1),
                Err("The lighting target changed".into()),
            ),
        );
        let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            ui.set_width(300.);
            assert!(!state.panel_diagnostics(ui, Some(0x567), None));
            assert!(state.panel_diagnostics(ui, Some(hub), None));
        });
        for label in ["Headset not connected", "Check lighting again"] {
            assert!(
                frame
                    .shapes
                    .iter()
                    .any(|s| matches!(&s.shape, Shape::Text(t)
                if t.galley.text() == tr(label)))
            );
        }
        state.refresh_panel(hub);
        assert!(!state.panels.contains_key(&hub));
        assert!(state.panels.contains_key(&0x55a));
    }

    #[test]
    fn editor_only_changes_do_not_rearm_stopped_game_lighting() {
        use crate::studio::{Timeline, ambient};
        let mut t = Timeline::default();
        t.positions.insert(Output::Dock, [30, 60]);
        let original = saved_playback(&t);
        t.extents.insert(Output::Dock, [300, 240]);
        t.ambient = Some(ambient::Preset {
            region: [25, 0, 75, 100],
            spatial: true,
            rate: ambient::Rate::TEN,
            tuning: Default::default(),
            overlay: None,
        });
        use crate::bindings::switch::scene_revision;
        assert_eq!(original, saved_playback(&t));
        assert_eq!(
            scene_revision(&original).unwrap(),
            scene_revision(&saved_playback(&t)).unwrap()
        );
        assert!(!saved_playback(&t).screen());
        t.positions.insert(Output::Dock, [220, 300]);
        assert_ne!(original, saved_playback(&t));
    }

    #[test]
    fn linked_keyboard_recovers_after_a_manual_preview_without_disturbing_mouse_or_dock() {
        use crate::games::{Game, Games, effective};
        use crate::product::{Preference, preference_key};
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let keyboard = 0x28d;
        let targets = [(keyboard, 5), (0xa7, 5), (0xa4, 10)];
        let mut links = Games::new();
        for (pid, zone) in targets {
            app.hardware.connected.push(pid);
            app.hardware
                .arrivals
                .insert(pid, Unit::new(pid, b"test", 1));
            app.studio.panels.insert(
                pid,
                (
                    app.hardware.arrivals[&pid],
                    Ok(Panel::static_sample(pid, zone)),
                ),
            );
        }
        for (id, name, rgb) in [
            ("a.exe", "Files", [10, 20, 30]),
            ("b.exe", "Video", [70, 80, 90]),
        ] {
            let mut game = Game {
                program: Some(std::env::temp_dir().join(id)),
                ..Game::new_link()
            };
            for (pid, _) in targets {
                let model = PRODUCTS[&pid].model;
                let set = app.library.products.entry(model).or_default();
                set.entries.insert(name.into(), Default::default());
                set.preferences.insert(
                    name.into(),
                    [
                        (
                            preference_key("Lighting", "Effects", "Quick Effect"),
                            Preference::Choice("Static".into()),
                        ),
                        (
                            preference_key("Lighting", "Effects", "Color"),
                            Preference::Color(rgb),
                        ),
                    ]
                    .into(),
                );
                game.profile_lighting
                    .insert(Output::Product(model), name.into());
            }
            links.insert(id.into(), game);
        }
        let resolve = |app: &App, id: &str| {
            let path = std::env::temp_dir().join(id);
            app.game_lighting(&links, &effective(&links, &[], Some(&path)))
        };
        let key = Output::Product(keyboard);
        app.studio.panels.insert(
            keyboard,
            (app.hardware.arrivals[&keyboard], Err("Unavailable".into())),
        );
        let active = resolve(&app, "a.exe");
        assert_eq!(active.len(), 2);
        assert!(!active.contains_key(&key));
        let frame =
            crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| app.studio.panel_status(ui));
        assert!(frame.shapes.iter().any(
            |s| matches!(&s.shape, Shape::Text(t) if t.galley.text() == tr("Check lighting again"))
        ));
        app.studio.retry_failed_panel(0xa7);
        assert_eq!(app.studio.panels.len(), 3);
        app.studio.retry_failed_panel(keyboard);
        assert!(!app.studio.panels.contains_key(&keyboard));
        assert!(resolve(&app, "a.exe") == active);
        let unit = app.hardware.arrivals[&keyboard];
        app.studio.probing = Some((keyboard, unit));
        app.panel_result(keyboard, Ok(Panel::static_sample(keyboard, 5)));
        let first = resolve(&app, "a.exe");
        let second = resolve(&app, "b.exe");
        assert_eq!(first.len(), 3);
        assert_eq!(second.len(), 3);
        assert!(resolve(&app, "a.exe") == first);
        for (target, link) in &first {
            assert_eq!(link.name, "Files");
            assert_eq!(second[target].name, "Video");
            assert!(link.program != second[target].program);
        }
        app.hardware.arrivals.remove(&keyboard);
        assert!(resolve(&app, "a.exe") == active);
        app.hardware.arrivals.insert(keyboard, unit);
        assert!(resolve(&app, "a.exe") == first);
        #[cfg(windows)]
        {
            app.hardware
                .owners
                .insert(keyboard, crate::catalog::dynamic_lighting::Owner::Windows);
            assert!(resolve(&app, "a.exe") == active);
        }
        assert!(resolve(&app, "other.exe").is_empty());
        assert!(app.pending.is_none());
    }

    #[test]
    fn scene_and_startup_pages_discover_panels_without_visiting_studio_first() {
        let ctx = Context::default();
        for page in [
            Screen::GamerRoom,
            Screen::LightingScenes,
            Screen::LightingSettings,
            Screen::StartupLighting,
            Screen::Shortcuts,
            Screen::Games,
            Screen::WifiLights,
            Screen::Dashboard,
        ] {
            let mut app = App::workspace(&ctx);
            let pid = 0x28d;
            let unit = Unit::new(pid, b"keyboard", 1);
            app.go(page);
            app.hardware.connected = vec![pid];
            app.hardware.arrivals.insert(pid, unit);
            app.poll_panels(&ctx);
            assert_eq!(
                app.studio.probing,
                (!matches!(page, Screen::WifiLights | Screen::Dashboard)).then_some((pid, unit)),
                "{page:?}"
            );
        }
    }

    #[test]
    fn panels_are_not_probed_through_an_idle_dongle() {
        use crate::catalog::units::Unit;
        let mut app = App::workspace(&Context::default());
        app.page = Screen::GamerRoom;
        app.hardware.connected = vec![0x296, 0x298];
        for pid in [0x296, 0x298] {
            let unit = Unit::new(pid, b"keyboard", 1);
            app.hardware.arrivals.insert(pid, unit);
        }
        app.poll_panels(&Context::default());
        assert_eq!(app.studio.probing.map(|(pid, _)| pid), Some(0x298));
        app.pending = None;
        app.panel_result(0x298, Ok(Panel::static_sample(0x298, 5)));
        app.hardware.select(0x296);
        app.poll_panels(&Context::default());
        assert_eq!(app.studio.probing.map(|(pid, _)| pid), Some(0x296));
        app.pending = None;
        app.panel_result(0x296, Ok(Panel::static_sample(0x296, 5)));
        app.poll_panels(&Context::default());
        assert_eq!(app.panel(0x298).map(|p| p.pid), Some(0x296));
        app.hardware.select(0x298);
        app.poll_panels(&Context::default());
        assert_eq!(app.panel(0x298).map(|p| p.pid), Some(0x298));
        assert!(!app.studio.panels.contains_key(&0x296));
    }
    #[test]
    fn a_lighting_page_asks_for_capabilities_only_when_timelines_exist() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let dir = tempfile::tempdir().unwrap();
        app.test_desktop(&dir);
        let unit = Unit::new(0x22b, b"keypad", 1);
        app.hardware.connected = vec![0x22b];
        app.hardware.arrivals.insert(0x22b, unit);
        app.open_product(0x22b);
        let frame = |app: &mut App| {
            crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                app.device_scene_controls(ui, Output::Product(0x22b), 0x22b)
            });
        };
        frame(&mut app);
        assert_eq!(app.studio.wanted, None);
        app.save_test_timeline("Stars", Default::default());
        frame(&mut app);
        assert_eq!(app.studio.wanted, Some((0x22b, unit)));
        assert!(app.studio.pending.is_none(), "Opening a page plays nothing");
        app.poll_panels(&ctx);
        assert_eq!(app.studio.probing, Some((0x22b, unit)));
    }
    #[test]
    fn a_startup_scene_starts_once_when_its_device_is_ready() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        app.test_desktop(&dir);
        app.save_test_timeline("Stars", Default::default());
        let unit = Unit::new(WIRED, b"mouse", 1);
        assert!(
            app.save_startup_lighting(
                Output::Mouse,
                Some(Startup {
                    name: "Stars".into(),
                    scope: StartupScope {
                        endpoint: unit.folder(),
                        profile: None,
                        local: false,
                        slot: Some(Slot::named(1, "Default")),
                    },
                    content: Startup::fingerprint(
                        Output::Mouse,
                        &Program::Layers(Default::default())
                    )
                    .unwrap(),
                })
            )
        );
        assert!(app.studio.startup.is_empty());
        let mut app = App::workspace(&ctx);
        app.test_desktop(&dir);
        app.pid = WIRED;
        app.hardware.connected.push(WIRED);
        app.hardware
            .arrivals
            .insert(WIRED, Unit::new(WIRED, b"mouse", 2));
        // Not ready: nothing is attempted, so it can still start later.
        app.poll_startup_lighting(&ctx);
        assert!(app.studio.startup.contains_key(&Output::Mouse));
        assert!(app.studio.pending.is_none());
        app.online = true;
        app.snap.slot = 1;
        app.pending = None;
        app.poll_startup_lighting(&ctx);
        assert!(matches!(app.studio.pending, Some(Pending::Start(..))));
        app.studio.pending = None;
        app.pending = None;
        app.poll_startup_lighting(&ctx);
        assert!(app.studio.pending.is_none());
    }
    #[test]
    fn focus_changes_use_saved_dock_light_independently_of_unsupported_mouse_effects() {
        use crate::games::{Game, Games, effective};
        let mut app = App::workspace(&Context::default());
        app.online = true;
        app.pid = DOCK;
        let pid = route(DOCK).pid;
        app.hardware
            .arrivals
            .insert(pid, Unit::new(pid, b"dock", 1));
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
            startup: None,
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
    fn handing_off_a_receiver_prunes_live_pending_and_suspended_targets_only_on_that_route() {
        let mut state = State::default();
        let dock = Unit::new(DOCK, b"dock", 7);
        let keyboard = Unit::new(0x28d, b"other", 1);
        let keys = Output::Product(keyboard.pid);
        let scene = |game| {
            let mut r = run("Desk", &[Output::Mouse, Output::Dock, keys], game);
            r.routes = [
                (Output::Mouse, (DOCK, dock)),
                (Output::Dock, (DOCK, dock)),
                (keys, (keyboard.pid, keyboard)),
            ]
            .into();
            r
        };
        state.started(1, scene(false));
        state.started(2, scene(true));
        assert_eq!(state.paused.len(), 3);
        state.pending = Some(Pending::Start(3, scene(false)));
        state.relinquish(&[dock.folder()].into());
        let Some(Pending::Start(3, pending)) = &state.pending else {
            panic!()
        };
        for r in [pending, &state.current[&2], &state.paused[&keys]] {
            assert_eq!(r.targets.keys().copied().collect::<Vec<_>>(), [keys]);
            assert_eq!(r.routes[&keys], (keyboard.pid, keyboard));
            assert_eq!(r.routes.len(), 1);
        }
        assert_eq!(state.paused.len(), 1);
        state.pending = Some(Pending::Stop(
            2,
            Some(keys),
            Some(Box::new(scene(false).single(keys))),
        ));
        state.relinquish(&[keyboard.folder()].into());
        assert!(matches!(state.pending, Some(Pending::Stop(_, _, None))));
        assert!(state.current.is_empty() && state.paused.is_empty());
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
    fn only_current_matrix_samples_appear_in_lighting_and_the_frozen_report() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let pid = 0x028d;
        let target = Output::Product(pid);
        let unit = Unit::new(pid, b"private-port", 1);
        let replacement = Unit::new(pid, b"private-port", 2);
        app.hardware.refresh(
            Ok(crate::worker::Inventory {
                usb: vec![pid],
                arrivals: [(pid, unit)].into(),
                ..Default::default()
            }),
            false,
        );
        app.hardware.select(pid);
        let mut preview = run("private-title", &[target, Output::Dock], false);
        preview.routes.insert(target, (pid, unit));
        preview.start -= Duration::from_secs(20);
        let token = 782693;
        app.studio.started(token, preview.clone());
        let counts = scenes::FrameCounts {
            submitted: 54,
            skipped: 4,
            rows: 387,
            interval: Duration::from_nanos(33_333_333),
            elapsed: Duration::from_secs(2),
            ..Default::default()
        };
        let sample = scenes::FrameTiming {
            pid,
            token,
            arrival: unit,
            sampled: Instant::now(),
            counts,
        };
        for invalid in [
            scenes::FrameTiming {
                token: token - 1,
                ..sample
            },
            scenes::FrameTiming {
                arrival: replacement,
                ..sample
            },
            scenes::FrameTiming {
                sampled: Instant::now() - Duration::from_secs(6),
                ..sample
            },
        ] {
            app.remember_frame_timing(invalid);
            assert!(app.live_frame_counts(pid).is_none());
        }
        app.remember_frame_timing(sample);
        assert_eq!(app.live_frame_counts(pid), Some(counts));
        let text = app.catalog_report_text(pid);
        assert!(text.contains(&counts.diagnostic()), "{text}");
        for private in ["private", &token.to_string(), &unit.folder()] {
            assert!(!text.contains(private));
        }
        app.hardware.connected.push(pid);
        assert!(!app.catalog_report_text(pid).contains("Matrix frames"));
        app.hardware.connected.pop();
        for &language in Language::ALL {
            language.activate();
            configure_fonts(&ctx);
            app.remember_frame_timing(scenes::FrameTiming {
                sampled: Instant::now(),
                ..sample
            });
            let frame = crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(340., 500.))),
                    ..Default::default()
                },
                |ui| app.scene_stop_controls(ui),
            );
            assert!(
                frame.shapes.iter().any(|s| matches!(&s.shape,
                Shape::Text(t) if t.galley.text().contains("27.0")
                    && t.galley.text().contains("54")
                    && s.clip_rect.expand(1.).contains_rect(t.visual_bounding_rect()))),
                "{language:?}"
            );
        }
        Language::English.activate();
        app.hardware.arrivals.insert(pid, replacement);
        assert!(app.live_frame_counts(pid).is_none());
        assert!(!app.catalog_report_text(pid).contains("Matrix frames"));
        app.hardware.arrivals.insert(pid, unit);
        app.studio.tokens(&BTreeMap::from([(Output::Dock, token)]));
        assert!(app.studio.timings.is_empty());
        preview.game = true;
        app.studio.started(token, preview);
        app.remember_frame_timing(scenes::FrameTiming {
            sampled: Instant::now(),
            ..sample
        });
        assert!(app.studio.timings.is_empty());
    }

    #[test]
    fn implicit_stop_matches_the_original_connection_and_arrival() {
        let mut app = App::workspace(&Context::default());
        let (a, b) = (0x00a7, 0x00a8);
        let target = Output::Product(PRODUCTS[&a].model);
        assert_eq!(PRODUCTS[&a].model, PRODUCTS[&b].model);
        let unit = Unit::new(a, b"mouse", 1);
        app.hardware.connected = vec![a, b];
        app.hardware.arrivals.insert(a, unit);
        app.hardware.arrivals.insert(b, Unit::new(b, b"other", 1));
        let mut preview = run("Manual", &[target], false);
        preview.routes.insert(target, (a, unit));
        app.studio.started(1, preview);
        assert!(app.scene_on_connection(target, a));
        assert!(!app.scene_on_connection(target, b));
        app.hardware.arrivals.insert(a, Unit::new(a, b"mouse", 2));
        assert!(!app.scene_on_connection(target, a));
        assert!(app.playing_on(target));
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
