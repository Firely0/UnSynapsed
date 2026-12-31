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
        let available = (ui.available_width() - 32.).max(1.);
        let split = available >= CARD_GRID_BREAKPOINT;
        let width = available.min(if split {
            2. * 520. + CARD_COLUMN_GAP
        } else {
            520.
        });
        centered_card_grid(ui, width, |ui| {
            card(ui, |ui| {
                let wide = ui.available_width() >= 700.;
                ui.horizontal_wrapped(|ui| {
                    heading(ui, tr("Audio Mixer"));
                    crate::ui::style::FeatureDisclosure::software_with_origin(true, false).show(ui);
                    if state.desk.waiting() {
                        header_status(ui, tr("Connecting controls…"), false);
                    } else if let Some(s) = &state.session
                        && same
                    {
                        header_status(
                            ui,
                            if s.started() {
                                tr("Live")
                            } else {
                                tr("Opening…")
                            },
                            s.started(),
                        );
                    }
                    let actions = |ui: &mut Ui| {
                        if ui
                            .add_enabled(
                                same && !state.desk.waiting() && state.scan.is_none(),
                                Button::new(tr("Refresh devices")).corner_radius(4),
                            )
                            .clicked()
                        {
                            state.refresh();
                        }
                        if state.desk.waiting() {
                            if command(ui, tr("Cancel")).clicked() {
                                state.close_desk();
                            }
                        } else if let Some(s) = &state.session {
                            if command(ui, tr("Stop mixer")).clicked() {
                                s.stop();
                            }
                        } else if primary(
                            ui,
                            tr("Start mixer"),
                            ready
                                && state.scan.is_none()
                                && state.devices.as_ref().is_some_and(Result::is_ok),
                        ) {
                            let devices = state.devices.as_ref().unwrap().as_ref().unwrap();
                            match saved.check(devices) {
                                Ok(()) => state.desk.review = Some((name.clone(), saved, unit)),
                                Err(e) => self.info(e.to_string()),
                            }
                        }
                    };
                    if wide {
                        trailing_card_actions(ui, actions);
                    } else {
                        ui.horizontal_wrapped(actions);
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    ui.add_enabled_ui(!active && state.desk.review.is_none(), |ui| {
                        field_switch(ui, &mut c.surface, tr("Follow physical faders and buttons"));
                    });
                    let mut display = |ui: &mut Ui| {
                        let mut index = usize::from(state.desk.db);
                        let (r, _) = ui.allocate_exact_size(vec2(142., 36.), Sense::hover());
                        if let Some(i) =
                            segment_click(ui, r, "level-unit", &["%", "dB"], &mut index, |_| true)
                        {
                            state.desk.db = i == 1;
                        }
                    };
                    if wide {
                        trailing_card_actions(ui, display);
                    } else {
                        display(ui);
                    }
                });
                let pane = crate::launcher::properties::Pane::Mixer;
                if ui
                    .link(RichText::new(tr(pane.label())).color(INK).underline())
                    .clicked()
                    && let Err(e) = pane.open()
                {
                    self.info(format!("Could not open audio settings. {e}"));
                }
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
                    same && !state.desk.waiting()
                        && state.desk.review.is_none()
                        && rebind.is_none(),
                    |ui| {
                        shared_card_columns(ui, 2, split, |ui, column| {
                            if column == 0 {
                                view.inputs(ui, &mut c);
                                if split {
                                    view.outputs(ui, &mut c, 3..BUSES.len());
                                }
                            } else {
                                let end = if split { 3 } else { BUSES.len() };
                                view.outputs(ui, &mut c, 0..end);
                            }
                        });
                    },
                );
                dragging = view.dragging;
            }
        });
        let dragging = dragging || c != original && ui.input(|i| i.pointer.primary_down());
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
                    ui.add_space(3.);
                    let inline = ui.available_width() >= 340.;
                    let title = tr(label);
                    let mut source = |ui: &mut Ui| {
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
                    };
                    if inline {
                        ui.horizontal(|ui| {
                            ui.add_sized([108., 30.], Label::new(title).wrap());
                            source(ui);
                        });
                    } else {
                        ui.label(title);
                        source(ui);
                    }
                    self.level(ui, &mut c.inputs[i], i);
                    if i + 1 < INPUTS.len() {
                        ui.separator();
                    }
                });
            }
        });
    }
    fn outputs(&mut self, ui: &mut Ui, c: &mut Console, buses: std::ops::Range<usize>) {
        let start = buses.start;
        for (offset, &title) in BUSES[buses].iter().enumerate() {
            let bus = start + offset;
            ui.push_id(("output", bus), |ui| {
                card(ui, |ui| {
                    heading(ui, tr(title));
                    let dest = &mut c.destinations[bus];
                    let list = &self.devices.outputs;
                    let label =
                        dest.map_or(tr("Choose output"), |k| list.label_or(k, tr("Unavailable")));
                    ui.add_enabled_ui(!self.active, |ui| {
                        card_combo(ui, "destination", label)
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
                    Self::routes(ui, c, bus);
                });
            });
        }
    }
    fn routes(ui: &mut Ui, c: &mut Console, bus: usize) {
        let inputs = (0..INPUTS.len())
            .filter(|&i| allowed(bus, i))
            .collect::<Vec<_>>();
        let count = if ui.available_width() >= 440. {
            4
        } else if ui.available_width() >= 330. {
            3
        } else if ui.available_width() >= 220. {
            2
        } else {
            1
        };
        for row in inputs.chunks(count) {
            ui.columns(count, |cols| {
                for (&i, col) in row.iter().zip(cols) {
                    col.push_id(i, |ui| {
                        if check_option(ui, &mut c.routing[bus][i], tr(INPUTS[i])).changed() {
                            c.muted[bus][i] = false;
                        }
                        if c.routing[bus][i] && c.muted[bus][i] {
                            let label = trf!("Unmute {0}", tr(INPUTS[i]));
                            if ui
                                .add_sized(
                                    [ui.available_width(), 28.],
                                    Button::new(label.as_str()).truncate().corner_radius(4),
                                )
                                .on_hover_text(label)
                                .clicked()
                            {
                                c.muted[bus][i] = false;
                            }
                        }
                    });
                }
            });
        }
    }

    fn level(&mut self, ui: &mut Ui, l: &mut Level, index: usize) {
        let width = ui.available_width();
        let gap = ui.spacing().item_spacing.x;
        let readout_width = 88.;
        // Reserve the longer translation in both states. Moving the fader after
        // every mute makes fine adjustments difficult, especially in a narrow card.
        let mute_width = (text_width(ui, tr("Mute"), 14.)
            .max(text_width(ui, tr("Muted"), 14.))
            .ceil()
            + 2. * ui.spacing().button_padding.x
            + 4.)
            .max(88.)
            .min(width);
        let inline = width >= readout_width + mute_width + 2. * gap + 80.;
        let db = self.db;
        let mut fader = |ui: &mut Ui, width: f32, l: &mut Level| {
            let (r, _) = ui.allocate_exact_size(vec2(width, 30.), Sense::hover());
            let mut fraction = f32::from(l.value) / 100.;
            let enabled = ui.is_enabled();
            if rail(ui, r, "level", &mut fraction, 100., enabled) {
                l.value = (fraction * 100.).round() as u8;
                self.dragging |= ui.input(|i| i.pointer.primary_down());
            }
        };
        let buttons = |ui: &mut Ui, l: &mut Level| {
            let text = if !db {
                format!("{}%", l.value)
            } else if l.value == 0 {
                "−∞ dB".into()
            } else {
                format!("{:.1} dB", 20. * (f32::from(l.value) / 100.).log10())
            };
            ui.add_sized(
                [readout_width, 30.],
                Label::new(RichText::new(text).color(GREEN).strong()),
            );
            let text = if l.enabled { tr("Mute") } else { tr("Muted") };
            if ui
                .add_sized(
                    [mute_width, 30.],
                    Button::selectable(!l.enabled, text).wrap().corner_radius(4),
                )
                .on_hover_text(text)
                .clicked()
            {
                l.enabled = !l.enabled;
            }
        };
        if inline {
            ui.horizontal(|ui| {
                fader(ui, width - readout_width - mute_width - 2. * gap, l);
                buttons(ui, l);
            });
        } else {
            fader(ui, width, l);
            ui.horizontal_wrapped(|ui| buttons(ui, l));
        }
        strips::meter(ui, self.peaks[index]);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn translated_mute_buttons_fit_without_moving_the_fader() {
        let empty = || crate::catalog::levels::outputs::List {
            active: [0; 32],
            available: Vec::new(),
        };
        let devices = Devices::simulated(empty(), empty());
        let previous = Language::current();
        let ctx = Context::default();
        let mut view = View {
            devices: &devices,
            peaks: &[0; N + 4],
            db: false,
            active: false,
            dragging: false,
        };
        for &lang in Language::ALL {
            lang.activate();
            configure_fonts(&ctx);
            for width in [240., 385.] {
                let mut x = None;
                for enabled in [true, false] {
                    let mut l = Level { enabled, value: 38 };
                    let label = if enabled { tr("Mute") } else { tr("Muted") };
                    let output = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                        ui.set_width(width);
                        view.level(ui, &mut l, 0);
                    });
                    let text = |s: &str| {
                        output
                            .shapes
                            .iter()
                            .find_map(|c| match &c.shape {
                                Shape::Text(t) if t.galley.text() == s => {
                                    assert!(!t.galley.elided, "{lang:?} {width} {s}");
                                    assert!(c.clip_rect.contains_rect(t.visual_bounding_rect()));
                                    Some(t.pos.x)
                                }
                                _ => None,
                            })
                            .expect("missing mixer label")
                    };
                    text(label);
                    let current = text("38%");
                    assert_eq!(*x.get_or_insert(current), current);
                    assert_eq!((l.enabled, l.value), (enabled, 38));
                }
            }
        }
        previous.activate();
    }
    #[test]
    fn routing_view_keeps_saved_routes_and_levels_when_opened() {
        let empty = || crate::catalog::levels::outputs::List {
            active: [0; 32],
            available: Vec::new(),
        };
        let devices = Devices::simulated(empty(), empty());
        for width in [340., 520.] {
            for db in [false, true] {
                let ctx = Context::default();
                let mut c = Console::default();
                c.routing[0][0] = true;
                c.muted[0][0] = true;
                c.inputs[0].value = 37;
                let before = c;
                let peaks = [0; N + 4];
                crate::ui::offscreen_frame(
                    &ctx,
                    RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 1200.))),
                        ..Default::default()
                    },
                    |ui| {
                        let mut view = View {
                            devices: &devices,
                            peaks: &peaks,
                            db,
                            active: false,
                            dragging: false,
                        };
                        view.inputs(ui, &mut c);
                        view.outputs(ui, &mut c, 0..BUSES.len());
                        assert!(!view.dragging);
                    },
                );
                assert_eq!(c, before);
            }
        }
    }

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
