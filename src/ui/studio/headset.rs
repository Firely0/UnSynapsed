//! Manual testing of a paired, already inspected headset. Studio drawings
//! stay offline and no scene or profile can create these transient approvals.
use super::*;
use crate::{
    catalog::{
        Control, Value,
        ble::headset_lighting::{self, Review, Sample},
    },
    studio::Timeline,
    ui::style::FeatureDisclosure,
};

pub(in crate::ui) const TITLE: &str = "Headset playback from Studio";
const CHOOSE: &str = "Save a Studio timeline with one or both headset lights selected. Other devices and live inputs are excluded.";
const CHECK: &str = "Close other lighting apps. Use Spectrum Cycling with brightness above zero. The check only reads settings.";
const TEST: &str = "Show dim red and blue once for about two seconds, then return to Spectrum Cycling. If disconnected, reselect Spectrum Cycling manually.";
const WAIT: &str = "Watch the headset until Spectrum Cycling returns.";
const CONFIRM: &str = "I saw red and blue on this headset, then Spectrum Cycling.";
const PLAY: &str = "Play sends up to two updates per second until Stop. The headset confirms the mode but cannot report the displayed colors.";
const AGAIN: &str = "Check headset lighting again.";

enum Action {
    Check(u64),
    Test(Review),
    Play(Sample, Box<Timeline>),
}

#[derive(Default)]
enum Step {
    #[default]
    New,
    Checking(u64),
    Checked(Review),
    Testing(u64),
    Tested(Sample, bool),
    Expired,
}
#[derive(Default)]
pub(super) struct Chooser {
    unit: Option<Unit>,
    selected: Option<String>,
    step: Step,
}

impl Chooser {
    pub(super) fn forget(&mut self, removed: impl FnOnce(Unit) -> bool) {
        if self.unit.is_some_and(removed) {
            *self = Self::default();
        }
    }
    fn update(&mut self, unit: Unit, generation: u64, timelines: &BTreeMap<String, Timeline>) {
        if self.unit != Some(unit)
            || self.selected.as_ref().is_some_and(|name| {
                !timelines
                    .get(name)
                    .is_some_and(|scene| headset_lighting::compatible(unit.pid, scene))
            })
        {
            *self = Self {
                unit: Some(unit),
                ..Default::default()
            };
            return;
        }
        let expired = match &self.step {
            Step::Checking(g) | Step::Testing(g) => *g != generation,
            Step::Checked(review) => {
                review.unit() != unit || review.generation() != generation || !review.valid()
            }
            Step::Tested(sample, _) => {
                sample.unit() != unit
                    || sample.generation() != generation
                    || (!sample.showing() && !sample.ready())
            }
            _ => false,
        };
        if expired {
            self.step = Step::Expired;
        }
    }

    fn draw(
        &mut self,
        ui: &mut Ui,
        unit: Unit,
        generation: u64,
        timelines: &BTreeMap<String, Timeline>,
        ready: bool,
    ) -> Option<Action> {
        self.update(unit, generation, timelines);
        if ready && matches!(self.step, Step::Checking(_) | Step::Testing(_)) {
            self.step = Step::Expired;
        }
        if !timelines
            .values()
            .any(|scene| headset_lighting::compatible(unit.pid, scene))
        {
            return None;
        }
        ui.label(tr("Timeline"));
        let busy = matches!(self.step, Step::Checking(_) | Step::Testing(_))
            || matches!(&self.step, Step::Tested(sample,_) if sample.showing());
        ui.add_enabled_ui(!busy, |ui| {
            ComboBox::from_id_salt(("headset-timeline", unit))
                .selected_text(self.selected.as_deref().unwrap_or(tr("Select")))
                .width(ui.available_width().min(320.))
                .truncate()
                .show_ui(ui, |ui| {
                    for (name, _) in timelines
                        .iter()
                        .filter(|(_, scene)| headset_lighting::compatible(unit.pid, scene))
                    {
                        if ui
                            .selectable_label(self.selected.as_ref() == Some(name), name)
                            .clicked()
                            && self.selected.as_ref() != Some(name)
                        {
                            self.selected = Some(name.clone());
                            self.step = Step::New;
                        }
                    }
                });
        });
        let name = self.selected.as_ref()?;
        let output = Output::Product(unit.pid);
        let stage = std::mem::discriminant(&self.step);
        ui.push_id(("headset-approval", unit, generation, name, stage), |ui| {
            match &mut self.step {
                Step::New | Step::Expired => {
                    if matches!(self.step, Step::Expired) {
                        caption(ui, tr(AGAIN));
                    }
                    caption(ui, tr(CHECK));
                    if primary(ui, tr("Check lighting"), ready) {
                        self.step = Step::Checking(generation);
                        return Some(Action::Check(generation));
                    }
                }
                Step::Checking(_) => {
                    ui.spinner();
                }
                Step::Checked(_) => {
                    caption(ui, tr(TEST));
                    if primary(ui, tr("Test colors once"), ready)
                        && let Step::Checked(review) =
                            std::mem::replace(&mut self.step, Step::Testing(generation))
                    {
                        return Some(Action::Test(review));
                    }
                }
                Step::Testing(_) => {
                    caption(ui, tr(WAIT));
                }
                Step::Tested(sample, confirmed) => {
                    if sample.showing() {
                        caption(ui, tr(WAIT));
                        return None;
                    }
                    caption(ui, tr(PLAY));
                    ui.checkbox(confirmed, tr(CONFIRM));
                    if primary(ui, tr("Play"), ready && *confirmed && sample.ready()) {
                        let timeline = timelines.get(name)?.selected(output).into_owned();
                        if let Step::Tested(sample, true) = std::mem::take(&mut self.step) {
                            return Some(Action::Play(sample, Box::new(timeline)));
                        }
                    }
                }
            }
            None
        })
        .inner
    }
}

impl App {
    pub(in crate::ui) fn headset_unit(&self, pid: u16) -> Option<Unit> {
        let unit = self.hardware.arrival(pid)?;
        (headset_lighting::supported(pid)
            && unit.pid == pid
            && unit.bluetooth
            && self.inventory_available()
            && self.hardware.inventory_current
            && self.hardware.allows_lighting(pid)
            && !self.hardware.lighting_excluded.contains(&unit.folder())
            && !self.catalog_preview(pid)
            && !self.hardware.radios.contains_key(&pid)
            && self
                .hardware
                .connected
                .iter()
                .filter(|&&id| id == pid)
                .count()
                == 1
            && self
                .devices
                .current
                .is_none_or(|(active, _)| active == unit))
        .then_some(unit)
    }

    fn headset_level(&self, pid: u16) -> Result<(), &'static str> {
        let missing = "Read Bluetooth controls again";
        if self.hardware.selected != Some(pid) || self.hardware.pending_read(pid) {
            return Err(missing);
        }
        let (value, draft) = self
            .hardware
            .readings
            .iter()
            .find(|(c, _, _)| *c == Control::BluetoothLight)
            .and_then(|(_, v, draft)| v.as_ref().ok().map(|v| (*v, *draft)))
            .ok_or(missing)?;
        if draft.is_some_and(|d| d != value) {
            return Err("Apply or cancel the brightness change first.");
        }
        match value {
            Value::Brightness(1..) | Value::LimitedBrightness(1..=153) => Ok(()),
            Value::Brightness(0) | Value::LimitedBrightness(0) => Err("All lighting zones are off"),
            _ => Err(missing),
        }
    }

    pub(in crate::ui) fn headset_controls(&mut self, ui: &mut Ui, pid: u16) {
        let Some(unit) = self.headset_unit(pid) else {
            return;
        };
        let output = Output::Product(pid);
        if self.scene_on_connection(output, pid) {
            ui.push_id(self.studio.playback_scope(), |ui| {
                ui.label(tr(TITLE));
                if primary(
                    ui,
                    tr("Stop"),
                    self.pending.is_none() && self.studio.pending.is_none(),
                ) {
                    self.stop_playing_on(output);
                }
            });
            return;
        }
        CollapsingHeader::new(tr(TITLE))
            .id_salt(("headset", unit))
            .show(ui, |ui| {
                FeatureDisclosure::UNOFFICIAL_SOFTWARE_BETA.show_inline(ui);
                caption(ui, tr(CHOOSE));
                if command(ui, tr("Open Studio")).clicked() {
                    self.studio.headset = Default::default();
                    self.open_studio(output);
                    return;
                }
                if let Err(reason) = self.headset_level(pid) {
                    self.studio.headset = Default::default();
                    caption(ui, tr(reason));
                    return;
                }
                let Some(generation) = self.input_generation() else {
                    return;
                };
                let mut controls = std::mem::take(&mut self.studio.headset);
                let action = controls.draw(
                    ui,
                    unit,
                    generation,
                    self.timelines(),
                    self.scene_ready() && !self.playing_on(output),
                );
                if !matches!(controls.step, Step::New | Step::Expired) {
                    ui.ctx().request_repaint_after(Duration::from_millis(250));
                }
                self.studio.headset = controls;
                if let Some(action) = action {
                    self.headset_request(unit, action);
                }
            });
    }

    fn headset_request(&mut self, unit: Unit, action: Action) {
        let pid = unit.pid;
        let output = Output::Product(pid);
        if self.headset_unit(pid) != Some(unit)
            || self.headset_level(pid).is_err()
            || !self.scene_ready()
            || self.playing_on(output)
        {
            self.studio.headset.step = Step::Expired;
            return;
        }
        match action {
            Action::Play(sample, timeline) => {
                let Some(title) = self.studio.headset.selected.clone() else {
                    return;
                };
                if sample.unit() != unit
                    || !sample.ready()
                    || Some(sample.generation()) != self.input_generation()
                    || !headset_lighting::compatible(pid, &timeline)
                    || !self
                        .timelines()
                        .get(&title)
                        .is_some_and(|s| s.selected(output).as_ref() == timeline.as_ref())
                {
                    self.studio.headset.step = Step::Expired;
                    return;
                }
                self.studio.token = self.studio.token.wrapping_add(1).max(1);
                let token = self.studio.token;
                let run = Run {
                    startup: None,
                    title,
                    targets: BTreeMap::from([(output, saved_playback(&timeline))]),
                    routes: BTreeMap::from([(output, (pid, unit))]),
                    game: false,
                    start: Instant::now(),
                };
                self.send(Job::PlayHeadset {
                    sample,
                    token,
                    timeline,
                });
                if self.pending.is_some() {
                    self.studio.pending = Some(Pending::Start(token, run));
                }
            }
            Action::Check(generation) => self.send(Job::ReviewHeadsetLighting(unit, generation)),
            Action::Test(review) => self.send(Job::TestHeadsetColors(review)),
        }
        if self.pending.is_none() {
            self.studio.headset.step = Step::Expired;
        }
    }

    fn headset_response(&mut self, pid: u16, step: Result<Step, String>) {
        if self.studio.headset.unit.is_none_or(|u| u.pid != pid) {
            return;
        }
        let current =
            self.headset_unit(pid) == self.studio.headset.unit && self.headset_level(pid).is_ok();
        match step {
            Ok(step) if current => self.studio.headset.step = step,
            Ok(_) => self.studio.headset.step = Step::Expired,
            Err(e) => {
                self.studio.headset.step = Step::Expired;
                self.info(e);
            }
        }
    }
    pub(in crate::ui) fn reviewed_headset(&mut self, pid: u16, result: Result<Review, String>) {
        if matches!(self.studio.headset.step, Step::Checking(_)) {
            self.headset_response(pid, result.map(Step::Checked));
        }
    }
    pub(in crate::ui) fn tested_headset(&mut self, pid: u16, result: Result<Sample, String>) {
        if matches!(self.studio.headset.step, Step::Testing(_))
            && self.studio.headset.unit.is_some_and(|u| u.pid == pid)
        {
            self.headset_response(pid, result.map(|sample| Step::Tested(sample, false)));
        } else if let Err(error) = result {
            self.info(error);
        }
    }
}

#[cfg(test)]
mod tests;
