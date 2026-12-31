//! Seiren gestures are host actions. The Stream Mixer can adjust a live
//! input on one mix or both, or the master for one output. Never send a
//! tap assignment, gain or mute command to the mic or the system mixer.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Change {
    Down,
    Up,
    Mute,
}
impl Change {
    fn apply(self, level: &mut Level) {
        match self {
            Self::Mute => level.enabled = false,
            Self::Down => level.value = level.value.saturating_sub(10),
            Self::Up if level.value != 0 => level.value = level.value.saturating_add(10).min(100),
            Self::Up => {}
        }
    }
    fn label(self) -> String {
        match self {
            Self::Mute => tr("Mute").to_owned(),
            Self::Down => format!("{} −10", tr("Volume down")),
            Self::Up => format!("{} +10", tr("Volume up")),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Fader {
    Master(usize),
    // No mix index means both faders on the input.
    Input(usize, Option<usize>),
}
impl Fader {
    pub(super) fn available(self, preset: &Preset, change: Change) -> bool {
        let [stream, playback] = preset.outputs.map(|o| o.is_some());
        let (i, mix) = match self {
            Self::Master(bus) => return preset.outputs[bus].is_some(),
            Self::Input(i, mix) => (i, mix),
        };
        let c = preset.channels[i];
        if !c.visible || !c.source.is_some_and(|s| s.allowed(i) && s.key() != [0; 32]) {
            return false;
        }
        // Monitor uses stream levels on both outputs. Never change the
        // hidden playback mute. Linked levels always move together, even
        // on a single output, but the two mute switches stay independent.
        let linked = c.linked && change != Change::Mute;
        match mix {
            None if linked => stream || playback,
            None => stream && playback && !preset.monitor,
            Some(0) => !linked && (stream || preset.monitor && playback),
            Some(1) => !linked && playback && !preset.monitor,
            _ => false,
        }
    }
    pub(super) fn apply(self, preset: &mut Preset, change: Change) {
        if !self.available(preset, change) {
            return;
        }
        match self {
            Self::Master(bus) => change.apply(&mut preset.master[bus]),
            Self::Input(i, Some(bus)) => change.apply(&mut preset.channels[i].mix[bus]),
            Self::Input(i, None) => {
                for level in &mut preset.channels[i].mix {
                    change.apply(level);
                }
            }
        }
    }
    fn label(self) -> String {
        match self {
            Self::Master(bus) => format!("{} · {}", tr("Master"), tr(OUTPUTS[bus])),
            Self::Input(i, mix) => format!(
                "{} · {}",
                tr(CHANNELS[i]),
                tr(mix.map_or("Both", |b| OUTPUTS[b]))
            ),
        }
    }
    fn choices() -> impl Iterator<Item = Self> {
        [Self::Master(0), Self::Master(1)].into_iter().chain(
            (MIC..N)
                .chain(0..MIC)
                .flat_map(|i| [None, Some(0), Some(1)].map(|mix| Self::Input(i, mix))),
        )
    }
}

// A routing change clears the bindings, including any menu currently
// open. A level change from a slider or shortcut leaves them in place.
pub(super) fn route(p: &Preset) -> Id {
    Id::new((
        p.monitor,
        p.outputs,
        p.channels.map(|c| {
            (
                c.visible,
                c.linked,
                c.source.map(|s| (matches!(s, Feed::Input(_)), s.key())),
            )
        }),
    ))
}

pub(super) type Binding = Option<(Fader, Change)>;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Assignment {
    pub(super) change: Option<Change>,
    pub(super) fader: Option<Fader>,
}
// Combo boxes use a nested horizontal layout. Start a fresh line before
// laying out a translated value when the rest of this row is too narrow.
fn selector(ui: &mut Ui, id: Id, width: f32, value: String) -> ComboBox {
    let width = width.min(ui.available_width());
    if ui.available_size_before_wrap().x < width {
        ui.end_row();
    }
    ComboBox::from_id_salt(id)
        .width(width)
        .wrap()
        .selected_text(value)
}

impl Assignment {
    pub(super) fn binding(self) -> Binding {
        self.fader.zip(self.change)
    }
    pub(super) fn select(&mut self, ui: &mut Ui, id: Id, preset: &Preset) -> bool {
        let before = *self;
        let action = self
            .change
            .map_or_else(|| tr("Unassigned").to_owned(), Change::label);
        let mut open = selector(ui, id.with("action"), 190., action)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut self.change, None, tr("Unassigned"));
                for action in [Change::Down, Change::Up, Change::Mute] {
                    ui.selectable_value(&mut self.change, Some(action), action.label());
                }
            })
            .inner
            .is_some();
        if self.change != before.change {
            self.fader = None;
        }
        if let Some(action) = self.change {
            let target = self
                .fader
                .map_or_else(|| tr("Choose a fader").to_owned(), Fader::label);
            let response = selector(ui, id.with("fader"), 245., target).show_ui(ui, |ui| {
                for fader in Fader::choices().filter(|f| f.available(preset, action)) {
                    ui.selectable_value(&mut self.fader, Some(fader), fader.label());
                }
            });
            open |= response.inner.is_some();
        }
        open || *self != before
    }
}
