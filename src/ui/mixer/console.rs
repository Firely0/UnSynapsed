//! Razer Audio Mixer, with explicit desktop devices for all four mixes.
//! Loading a profile restores the grid but never opens a recording device.
use super::*;
use crate::catalog::units::Unit;
use crate::{
    catalog::levels::surround::broadcast::{
        Level,
        console::{BUSES, Console, INPUTS, KEY, PID},
    },
    product::{Preference, Preferences, preference_key},
};

mod effects;
mod surface;
use crate::catalog::levels::surround::broadcast::console::allowed;
pub(in crate::ui) use surface::{MAPPING, default_action};
#[derive(Default)]
pub(super) struct Desk {
    surface: Option<surface::Surface>,
    status: Option<surface::Status>,
    editing: Option<(String, Console)>,
    active: Option<(String, Console)>,
    review: Option<(String, Console, Option<Unit>)>,
    db: bool,
    applied: Option<Console>,
}
impl Desk {
    pub(super) fn cancel_review(&mut self) {
        self.review = None;
    }
}
fn from_profile(settings: Option<&Preferences>) -> Console {
    let mut c = Console::default();
    let Some(fields) = settings else { return c };
    if let Some(Preference::AudioMixer(p)) = fields.get(KEY)
        && p.valid(PID)
    {
        return **p;
    }
    effects::inherit(&mut c, fields);
    let get = |group: &str, field: &str| fields.get(&preference_key("Mixer", group, field));
    let volume = |g: &str, f: &str| match get(g, f) {
        Some(Preference::Number(n)) if (0..=100).contains(n) => *n as u8,
        _ => 50,
    };
    for (i, label) in INPUTS.iter().enumerate() {
        c.inputs[i].value = volume("Output Mixer", if i == 0 { "XLR In" } else { label });
        for (bus, title) in BUSES.iter().enumerate() {
            c.routing[bus][i] = allowed(bus, i)
                && matches!(
                    get(title, &format!("Route {label}")),
                    Some(Preference::Toggle(true))
                );
        }
    }
    for (bus, title) in BUSES.iter().enumerate() {
        c.outputs[bus].value = volume(title, "Volume");
    }
    c
}
fn selected(lib: &Library) -> (String, Console) {
    let Some(set) = lib.products.get(&PID) else {
        return ("Default".into(), Console::default());
    };
    (
        set.selected.clone(),
        from_profile(set.preferences.get(&set.selected)),
    )
}
impl App {
    fn save_console(&mut self, name: &str, c: Console) -> bool {
        if !c.valid(PID) {
            return false;
        }
        let mut next = self.library.clone();
        let set = next.products.entry(PID).or_default();
        if set.selected != name {
            return false;
        }
        set.preferences
            .entry(name.to_owned())
            .or_default()
            .insert(KEY.into(), Preference::AudioMixer(Box::new(c)));
        self.update_library(next)
    }
    pub(in crate::ui) fn audio_console(&mut self, ui: &mut Ui) {
        let mut state = std::mem::take(&mut self.mixer);
        state.visit(PID, self.product.scroll_key());
        let (name, saved) = state.current_desk(&self.library);
        let original = state.desk.working(saved);
        let mut c = state
            .desk
            .editing
            .take()
            .filter(|(prev, _)| *prev == name)
            .map_or(original, |(_, c)| c);
        let mut dragging = false;
        let mut rebind = None;
        let connected = self.hardware.connected.contains(&PID);
        let unit = self
            .hardware
            .arrival(PID)
            .filter(|u| !u.bluetooth && u.pid == PID);
        let active = state.session.is_some() || state.desk.waiting();
        let same = state.session.as_ref().is_none_or(|s| s.pid == PID);
        let ready = connected
            && !active
            && !self.routing_audio()
            && state.scan.is_none()
            && (!saved.surface || unit.is_some());

        ui.add_space(14.);
        card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                heading(ui, tr("Audio Mixer"));
                crate::ui::style::FeatureDisclosure::software_with_origin(true, false).show(ui);
                if state.desk.waiting() {
                    ui.label(tr("Connecting controls…"));
                    if command(ui, tr("Cancel")).clicked() {
                        state.close_desk();
                    }
                } else if let Some(s) = &state.session {
                    if same {
                        ui.label(if s.started() {
                            tr("Live")
                        } else {
                            tr("Opening…")
                        });
                    }
                    if command(ui, tr("Stop mixer")).clicked() {
                        s.stop();
                    }
                } else if primary(
                    ui,
                    tr("Start mixer"),
                    ready && state.devices.as_ref().is_some_and(Result::is_ok),
                ) {
                    let devices = state.devices.as_ref().unwrap().as_ref().unwrap();
                    match saved.check(devices) {
                        Ok(()) => state.desk.review = Some((name.clone(), saved, unit)),
                        Err(e) => self.info(e.to_string()),
                    }
                }
                let pane = crate::launcher::properties::Pane::Mixer;
                if ui.link(tr(pane.label())).clicked()
                    && let Err(e) = pane.open()
                {
                    self.info(format!("Could not open audio settings. {e}"));
                }
                ui.selectable_value(&mut state.desk.db, false, "%");
                ui.selectable_value(&mut state.desk.db, true, "dB");
            });
            ui.add_enabled_ui(!active && state.desk.review.is_none(), |ui| {
                ui.checkbox(&mut c.surface, tr("Follow physical faders and buttons"));
            });
            if !same {
                caption(ui, tr("Another device has an active mixer."));
            } else if !connected || (saved.surface && unit.is_none()) {
                caption(ui, tr("Connect the Audio Mixer to start mixing."));
            } else if self.routing_audio() {
                caption(ui, tr("Stop the other audio session first."));
            } else {
                caption(
                    ui,
                    tr(
                        "Local mixing runs while UnSynapsed is open. Choose the devices your apps play to as inputs and a separate destination for each mix.",
                    ),
                );
            }
            if let Some(current) = state.desk.surface.as_ref().and_then(|s| s.previous) {
                ui.horizontal_wrapped(|ui| {
                    for (i, pos) in current.faders.into_iter().enumerate() {
                        ui.label(trf!("Fader {0}   {1}%", i + 1, pos));
                    }
                    for (attached, text) in [
                        (current.mic_jack, tr("Mic connected")),
                        (current.line_in, tr("Line In connected")),
                        (current.phantom, tr("48 V on")),
                    ] {
                        if attached {
                            ui.label(text);
                        }
                    }
                });
            }
            if let Some(Err(e)) = &state.devices {
                caption(ui, e);
            }
            if state.scan.is_some() {
                caption(ui, tr("Reading local audio devices…"));
            }
            if ui
                .add_enabled(
                    same && !state.desk.waiting() && state.scan.is_none(),
                    Button::new(tr("Refresh devices")),
                )
                .clicked()
            {
                state.refresh();
            }
            if let Some(Ok(devices)) = &state.devices
                && state.scan.is_none()
                && same
                && !state.desk.waiting()
                && state.desk.review.is_none()
            {
                let live = state
                    .session
                    .as_ref()
                    .filter(|_| connected && !self.routing_audio());
                rebind = state.routes.console(ui, live, devices, &c);
            }
            if let Some(Ok(devices)) = &state.devices
                && let Some((profile, p, arrival)) = &state.desk.review
            {
                if *profile != name || *p != saved || *arrival != unit || !ready {
                    state.desk.review = None;
                } else if let Some(accept) = review_routes(
                    ui,
                    devices,
                    saved.feeds().map(|(i, f)| (INPUTS[i], f)),
                    BUSES.into_iter().zip(saved.destinations),
                    true,
                ) {
                    state.desk.review = None;
                    if accept {
                        match saved.check(devices).and_then(|()| {
                            if saved.surface {
                                let unit = unit.ok_or_else(|| {
                                    anyhow::anyhow!("Select the connected Audio Mixer.")
                                })?;
                                state.desk.surface = Some(surface::Surface::open(saved, unit)?);
                                Ok(None)
                            } else {
                                Session::start_console(&saved).map(Some)
                            }
                        }) {
                            Ok(s) => {
                                state.session = s;
                                state.desk.active = Some((name.clone(), saved));
                            }
                            Err(e) => self.info(e.to_string()),
                        }
                    }
                }
            }
        });
        if let Some(s) = &state.session
            && same
        {
            state.meters(s.peaks());
            ui.ctx().request_repaint_after(Duration::from_millis(28));
        }
        let active = state.session.is_some() || state.desk.waiting();
        if let Some(Ok(devices)) = &state.devices {
            let mut view = View {
                devices,
                peaks: &state.peaks,
                db: state.desk.db,
                active,
                dragging: false,
            };
            ui.add_enabled_ui(
                same && !state.desk.waiting() && state.desk.review.is_none() && rebind.is_none(),
                |ui| {
                    if ui.available_width() >= 995. {
                        ui.columns(2, |cols| {
                            view.inputs(&mut cols[0], &mut c);
                            view.outputs(&mut cols[1], &mut c);
                        });
                    } else {
                        view.inputs(ui, &mut c);
                        view.outputs(ui, &mut c);
                    }
                },
            );
            dragging = view.dragging;
        }
        if let Some(next) = rebind {
            if let (Some(session), Some(Ok(devices))) = (&mut state.session, &state.devices)
                && session.started()
                && self.save_console(&name, next)
            {
                match session.rebind_console(&next, devices) {
                    Ok(()) => {
                        state.desk.active = Some((name, next));
                        state.desk.applied = Some(next);
                        state.desk.editing = None;
                        if let Some(surface) = &mut state.desk.surface {
                            surface.saved(next);
                        }
                        state.peaks.fill(0);
                    }
                    Err(e) => {
                        state.close_desk();
                        self.info(format!("Mixer stopped. {e:#}"));
                    }
                }
            }
        } else {
            state.finish(self, name, original, c, dragging);
        }
        self.mixer = state;
    }
}
impl State {
    // A profile can change between polling the device and rendering a tab.
    // Never seed this frame's controls with another profile's live values.
    fn current_desk(&mut self, lib: &Library) -> (String, Console) {
        let current = selected(lib);
        if self.desk.active.as_ref().is_some_and(|old| old != &current) {
            self.close_desk();
        }
        current
    }
    fn sync_levels(&mut self, c: Console) -> anyhow::Result<()> {
        if self.desk.active.is_some()
            && self.desk.applied != Some(c)
            && let Some(s) = self.session.as_ref().filter(|s| s.pid == PID)
        {
            s.adjust_console(&c)?;
            self.desk.applied = Some(c);
        }
        Ok(())
    }
    fn finish(
        &mut self,
        app: &mut App,
        name: String,
        original: Console,
        mut c: Console,
        dragging: bool,
    ) {
        if dragging {
            self.desk.editing = Some((name, c));
        } else if c != original {
            if !app.save_console(&name, c) {
                c = original;
            } else if self.desk.active.is_some() {
                self.desk.active = Some((name, c));
                if let Some(row) = &mut self.desk.surface {
                    row.saved(c);
                }
            }
        }
        if let Err(e) = self.sync_levels(c) {
            self.close_desk();
            app.info(format!("Mixer stopped. {e:#}"));
        }
    }
}

struct View<'a> {
    devices: &'a Devices,
    peaks: &'a [u8; N + 4],
    db: bool,
    active: bool,
    dragging: bool,
}
impl View<'_> {
    fn inputs(&mut self, ui: &mut Ui, c: &mut Console) {
        card(ui, |ui| {
            heading(ui, tr("Output Mixer"));
            for (i, label) in INPUTS.into_iter().enumerate() {
                ui.push_id(("input", i), |ui| {
                    ui.add_space(6.);
                    ui.label(tr(label));
                    ui.add_enabled_ui(!self.active, |ui| {
                        strips::source(
                            ui,
                            self.devices,
                            PID,
                            i,
                            &mut c.sources[i],
                            ui.available_width(),
                        );
                    });
                    self.level(ui, &mut c.inputs[i], i);
                    if i + 1 < INPUTS.len() {
                        ui.separator();
                    }
                });
            }
        });
    }
    fn outputs(&mut self, ui: &mut Ui, c: &mut Console) {
        for (bus, title) in BUSES.into_iter().enumerate() {
            ui.push_id(("output", bus), |ui| {
                card(ui, |ui| {
                    heading(ui, tr(title));
                    let dest = &mut c.destinations[bus];
                    let list = &self.devices.outputs;
                    let label =
                        dest.map_or(tr("Choose output"), |k| list.label_or(k, tr("Unavailable")));
                    ui.add_enabled_ui(!self.active, |ui| {
                        ComboBox::from_id_salt("destination")
                            .selected_text(label)
                            .truncate()
                            .width(ui.available_width())
                            .show_ui(ui, |ui| {
                                ui.selectable_value(dest, None, tr("No output"));
                                for device in &list.available {
                                    ui.selectable_value(dest, Some(device.key), &device.label);
                                }
                            })
                            .response
                            .on_hover_text(label);
                    });
                    self.level(ui, &mut c.outputs[bus], N + bus);
                    ui.add_space(6.);
                    overline(ui, tr("ROUTING"));
                    ui.horizontal_wrapped(|ui| {
                        for (i, name) in INPUTS.into_iter().enumerate() {
                            if allowed(bus, i) {
                                if ui.checkbox(&mut c.routing[bus][i], tr(name)).changed() {
                                    c.muted[bus][i] = false;
                                }
                                if c.routing[bus][i]
                                    && c.muted[bus][i]
                                    && command(ui, trf!("Unmute {0}", tr(name))).clicked()
                                {
                                    c.muted[bus][i] = false;
                                }
                            }
                        }
                    });
                });
            });
        }
    }
    fn level(&mut self, ui: &mut Ui, l: &mut Level, index: usize) {
        let width = ui.available_width();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().slider_width = (width - 165.).max(80.);
            self.dragging |= ui
                .add(Slider::new(&mut l.value, 0..=100).show_value(false))
                .dragged();
            let text = if !self.db {
                format!("{}%", l.value)
            } else if l.value == 0 {
                "−∞ dB".into()
            } else {
                format!("{:.1} dB", 20. * (f32::from(l.value) / 100.).log10())
            };
            ui.add_sized([76., 24.], Label::new(text));
            if ui
                .selectable_label(!l.enabled, if l.enabled { tr("Mute") } else { tr("Muted") })
                .clicked()
            {
                l.enabled = !l.enabled;
            }
        });
        strips::meter(ui, self.peaks[index]);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn late_profile_switch_drops_the_previous_draft_and_approval() {
        let mut lib = Library::default();
        let mut state = State::default();
        let current = state.current_desk(&lib);
        state.desk.active = Some(current.clone());
        state.desk.applied = Some(current.1);
        state.desk.editing = Some(current.clone());
        state.desk.review = Some((current.0.clone(), current.1, None));
        assert_eq!(state.current_desk(&lib), current);
        assert_eq!(state.desk.applied, Some(current.1));
        lib.products.entry(PID).or_default().selected = "Another profile".into();
        assert_eq!(state.current_desk(&lib).0, "Another profile");
        assert!(state.desk.active.is_none());
        assert!(state.desk.applied.is_none());
        assert!(state.desk.editing.is_none());
        assert!(state.desk.review.is_none());
    }
    #[test]
    fn saved_console_uses_the_selected_profile_and_falls_back_to_legacy_preferences() {
        let mut lib = Library::default();
        let set = lib.products.entry(PID).or_default();
        let name = set.selected.clone();
        let fields = set.preferences.entry(name.clone()).or_default();
        fields.insert(
            preference_key("Mixer", "Playback Mix", "Route Mic"),
            Preference::Toggle(true),
        );
        fields.insert(
            preference_key("Mixer", "Output Mixer", "XLR In"),
            Preference::Number(80),
        );
        fields.insert(
            preference_key("Mixer", "Playback Mix", "Volume"),
            Preference::Number(55),
        );
        let mut c = from_profile(Some(fields));
        assert!(c.routing[0][0]);
        assert_eq!(c.inputs[0].value, 80);
        assert_eq!(c.outputs[0].value, 55);
        c.inputs[0].enabled = false;
        fields.insert(KEY.into(), Preference::AudioMixer(Box::new(c)));
        assert_eq!(selected(&lib), (name, c));
        lib.products.get_mut(&PID).unwrap().selected = "Next".into();
        assert_eq!(selected(&lib).1, Console::default());
    }
}
