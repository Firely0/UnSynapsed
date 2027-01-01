//! User-started screen effects only. The editor holds percentages and
//! physical output selections; an explicit preview keeps one small image in
//! memory only while it is open and never saves it.
use super::*;
mod displays;
mod room;
pub(in crate::ui) use room::{RoomDisplay, region_summary};
mod entry;
mod preview_pane;
use crate::studio::{
    ambient::{FPS_MAX, FPS_MIN, Preset, Rate, Tuning},
    quick::Area,
};
pub(in crate::ui) use entry::Entry as AmbientEntry;

mod region;
pub(in crate::ui) use region::screen_region;

pub(super) struct Controls {
    checked: BTreeMap<Output, Unit>,
    focus: Option<entry::Entry>,
    keep: bool,
    area: [i32; 4],
    spatial: bool,
    rate: Rate,
    displays: displays::Displays,
    tuning: Tuning,
    overlay: bool,
    opacity: u8,
    blend: Blend,
    preview: Option<preview_pane::Pane>,
    preview_notice: bool,
}
impl Default for Controls {
    fn default() -> Self {
        Self {
            checked: BTreeMap::new(),
            focus: None,
            keep: false,
            area: [0, 0, 100, 100],
            spatial: true,
            rate: Rate::default(),
            displays: displays::Displays::default(),
            tuning: Tuning::default(),
            overlay: false,
            opacity: 50,
            blend: Blend::Normal,
            preview: None,
            preview_notice: false,
        }
    }
}

/// The form is a draft and may be showing a different profile. The regions
/// here come from the explicit request, never from the newly selected port.
pub(in crate::ui) fn requested_regions<'a>(
    ui: &mut Ui,
    programs: impl Iterator<Item = &'a Program>,
    started: bool,
) -> bool {
    let mut regions = BTreeSet::new();
    for program in programs {
        if let Program::Layers(t) = program {
            for l in &t.layers {
                if let Some((Area(bounds), rate)) = l.screen() {
                    let source = match l.ambient_display() {
                        scenes::AmbientDisplay::Native(m) => displays::display_name(m),
                        scenes::AmbientDisplay::Wayland { .. } => "Wayland".into(),
                        scenes::AmbientDisplay::Default => tr("Primary").to_owned(),
                    };
                    regions.insert((source, bounds, rate.fps()));
                }
            }
        }
    }
    if regions.is_empty() {
        return false;
    }
    ui.label(if started {
        tr("Screen regions at start")
    } else {
        tr("Starting Ambient shares all of these screen regions.")
    });
    for (source, [x, y, right, bottom], rate) in regions {
        let rate = trf!("Up to {0} fps", rate);
        caption(
            ui,
            format!("{source} · {rate} · X {x}%–{right}% · Y {y}%–{bottom}%"),
        );
    }
    if started {
        caption(
            ui,
            tr("Changes to Ambient settings take effect the next time you start it."),
        );
    }
    true
}

impl State {
    /// Two unlinked ports can exchange regions without changing the list
    /// of unique rectangles. Include each destination in the button ID.
    pub(in crate::ui) fn ambient_start_scope(&self, program: &Program) -> Id {
        let mut id = self
            .playback_scope()
            .with("start-ambient")
            .with(self.ambient.displays.choice(wayland()));
        if let Program::Layers(t) = program {
            for l in t.layers.iter().filter(|l| l.enabled()) {
                if let Some(q) = l.quick
                    && let Some(Area(bounds)) = q.screen
                {
                    let pixels = l.pixels.as_ref().map(|p| (p.layout, &p.cells));
                    id = id.with((l.target, &l.mask, pixels, bounds, q.rate.fps()));
                }
            }
        }
        id
    }
    pub(in crate::ui) fn live_regions(&self, ui: &mut Ui, target: Output) {
        let Some((_, run)) = self.running(target) else {
            return;
        };
        if requested_regions(ui, std::iter::once(&run.targets[&target]), true)
            && let Some((pid, _)) = run.routes.get(&target)
        {
            caption(ui, format!("{} · 1532:{pid:04X}", output_name(target)));
        }
    }
}

pub(in crate::ui) fn ambient_notice(wayland: bool) -> &'static str {
    if wayland {
        tr(
            "Wayland shares one display for all Ambient effects, including in the tray. No images are saved.",
        )
    } else {
        tr(
            "Ambient samples the selected display while running, including in the tray. No images are saved.",
        )
    }
}

fn wayland() -> bool {
    #[cfg(target_os = "linux")]
    {
        crate::foreground::LINUX_SESSION.wayland
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

/// Swatches are a small aggregate of LED colors. Reserving the strip before
/// subscribing avoids both layout jumps and work for scrolled-off previews.
fn palette(ui: &mut Ui, handle: &crate::studio::ambient::Preview) -> bool {
    let (r, _) = ui.allocate_exact_size(vec2(128., 18.), Sense::hover());
    if !ui.is_rect_visible(r) {
        return false;
    }
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_millis(250));
    if let Some(colors) = handle.colors() {
        let [cols, rows] = handle.dimensions();
        let step = r.size() / vec2(cols as f32, rows as f32);
        for (i, [red, green, blue]) in colors.into_iter().enumerate() {
            let offset = vec2((i % cols) as f32, (i / cols) as f32) * step;
            let cell = Rect::from_min_size(r.min + offset, step - Vec2::splat(1.));
            ui.painter()
                .rect_filled(cell, 1., Color32::from_rgb(red, green, blue));
        }
    } else {
        ui.painter()
            .rect_stroke(r, 2., Stroke::new(1., SOFT), StrokeKind::Inside);
    }
    true
}

impl State {
    pub(in crate::ui) fn load_ambient(&mut self, preset: Option<Preset>) {
        // The display picker is shared with quick effects. Keep pending
        // permission changes alive, but don't arm outputs from another scene.
        self.ambient = Controls {
            displays: std::mem::take(&mut self.ambient.displays),
            ..Default::default()
        };
        self.ambient.restore(preset);
    }

    fn ambient_preview(&self, ui: &mut Ui) {
        let mut showing = false;
        for (&out, program) in self.current.values().flat_map(|run| &run.targets) {
            let Some(handle) = crate::studio::ambient::preview(program) else {
                continue;
            };
            if !showing {
                ui.label(tr("Live Ambient colors before blending"));
                showing = true;
            }
            ui.horizontal_wrapped(|ui| {
                palette(ui, handle);
                ui.label(output_name(out));
            });
        }
    }

    pub(in crate::ui) fn ambient_monitor(&self) -> Option<scenes::Monitor> {
        self.ambient.displays.selected()
    }

    pub(in crate::ui) fn ambient_source(&mut self, ui: &mut Ui, program: &mut Program) -> bool {
        let wayland = wayland();
        let ready = self.ambient.displays.draw(ui, wayland);
        caption(ui, ambient_notice(wayland));
        if ready {
            scenes::select_display(program, self.ambient.displays.choice(wayland));
        }
        ready
    }
}

fn adjust_tone(ui: &mut Ui, tone: &mut Tuning) {
    // Advanced labels have their own line. Size each rail for the value
    // independently rather than shrinking every following control.
    fn adjust_value(ui: &mut Ui, label: &str, slider: impl Widget) -> Response {
        let caption = ui.label(tr(label));
        ui.scope(|ui| {
            ui.spacing_mut().slider_width = ui
                .spacing()
                .slider_width
                .min((ui.available_width() - 88.).max(24.));
            ui.add(slider).labelled_by(caption.id)
        })
        .inner
    }
    for (label, field) in [
        ("Brightness", &mut tone.brightness),
        ("Saturation", &mut tone.saturation),
    ] {
        adjust_value(
            ui,
            label,
            numeric_slider(field, 0..=200, |field| field.suffix("%")),
        );
    }
    let mut gamma = f32::from(tone.gamma) / 100.;
    if adjust_value(
        ui,
        "Gamma",
        numeric_slider(&mut gamma, 0.5..=2.5, |field| field.fixed_decimals(2)),
    )
    .changed()
    {
        tone.gamma = (gamma * 100.).round() as u16;
    }
    adjust_value(
        ui,
        "Smoothing",
        numeric_slider(&mut tone.smoothing_ms, 0..=2000, |field| {
            field.suffix(" ms")
        }),
    );
    ui.checkbox(&mut tone.linear, tr("Average tile colors in linear light"));
    let mut threshold = tone.black.is_some();
    if ui
        .checkbox(&mut threshold, tr("Use black for dark areas"))
        .changed()
    {
        tone.black = threshold.then_some(8);
    }
    if let Some(level) = &mut tone.black {
        adjust_value(
            ui,
            "Black threshold",
            numeric_slider(level, 0..=64, |field| field),
        );
    }
    if ui.button(tr("Reset")).clicked() {
        *tone = Tuning::default();
    }
}

fn slider_rail(ui: &Ui, label: &str, value: &str) -> f32 {
    let font = TextStyle::Body.resolve(ui.style());
    let text_width = |text: &str| {
        ui.painter()
            .layout_no_wrap(text.to_owned(), font.clone(), Color32::PLACEHOLDER)
            .size()
            .x
    };
    let spacing = ui.spacing().item_spacing.x;
    let padding = ui.spacing().button_padding.x * 2.;
    let reserve = text_width(tr(label)) + text_width(value) + padding + spacing * 2. + 2.;
    (ui.available_width() - reserve).clamp(24., ui.spacing().slider_width.max(24.))
}

pub(in crate::ui) fn ambient_rate(
    ui: &mut Ui,
    label: &str,
    selected: Option<Rate>,
) -> Option<Rate> {
    limited_rate(ui, label, selected, FPS_MAX)
}

fn limited_rate(ui: &mut Ui, label: &str, selected: Option<Rate>, max: u8) -> Option<Rate> {
    let mut picked = None;
    let mut fps = selected.unwrap_or_default().fps() as u8;
    // Leave room for the label and the value so the rail still fits narrow
    // windows and every translation.
    let rail = slider_rail(ui, label, &format!("{max} fps"));
    let changed = ui
        .scope(|ui| {
            ui.spacing_mut().slider_width = rail;
            ui.add(numeric_slider(&mut fps, FPS_MIN..=max, |field| {
                field.text(tr(label)).suffix(" fps")
            }))
            .changed()
        })
        .inner;
    if changed && Some(Rate::new(fps)) != selected {
        picked = Some(Rate::new(fps));
    }
    picked
}

impl State {
    /// Ambient and Studio are separate tabs. Keep the eyedropper beside
    /// an explicit preview in Properties, using the same display and crop.
    pub(in crate::ui) fn color_preview(
        &mut self,
        ui: &mut Ui,
        preset: Option<Preset>,
        armed: bool,
    ) -> Option<crate::studio::Rgb> {
        let wayland = wayland();
        let bounds = preset.map_or(self.ambient.area, |p| p.region.map(i32::from));
        // CollapsingHeader normally extends to the unwrapped title, which
        // can also push the display picker outside a narrow Properties panel.
        let width = ui.available_width() - ui.spacing().indent - ui.spacing().button_padding.x;
        let title = ui.painter().layout(
            tr("Ambient preview").to_owned(),
            TextStyle::Button.resolve(ui.style()),
            Color32::PLACEHOLDER,
            width.max(1.),
        );
        CollapsingHeader::new(title)
            .id_salt("ambient-color-preview")
            .show(ui, |ui| {
                // Preview cannot change the sharing policy of a live Wayland
                // session. Keep the next playback's settings in the Ambient tab.
                if wayland || self.ambient.displays.draw(ui, false) {
                    self.ambient
                        .screen_preview(ui, wayland, bounds, Some(armed))
                } else {
                    self.ambient.preview = None;
                    None
                }
            })
            .body_returned
            .flatten()
    }

    pub(in crate::ui) fn stop_ambient_preview(&mut self) {
        self.ambient.preview = None;
        self.ambient.preview_notice = false;
    }

    /// A hidden tab, scrolled-off pane or closed editor may not keep
    /// requesting images. This is independent of live Ambient playback.
    pub(in crate::ui) fn finish_preview_frame(&mut self) {
        if self
            .ambient
            .preview
            .as_mut()
            .is_some_and(|p| !p.was_drawn())
        {
            self.stop_ambient_preview();
        }
    }
}

struct AmbientView<'a> {
    ready: bool,
    wayland: bool,
    scope: Id,
    runs: &'a BTreeMap<u64, Run>,
}

impl Controls {
    /// An opened preview with a delivered frame that the eyedropper can sample.
    pub(in crate::ui) fn preview_open(&self) -> bool {
        self.preview
            .as_ref()
            .is_some_and(|p| !p.failed() && !p.stale() && p.has_frame())
    }

    fn restore(&mut self, preset: Option<Preset>) {
        self.keep = preset.is_some();
        if let Some(value) = preset {
            self.area = value.region.map(i32::from);
            self.rate = value.rate;
            self.spatial = value.spatial;
            self.tuning = value.tuning;
            self.overlay = value.overlay.is_some();
            if let Some((blend, opacity)) = value.overlay {
                self.blend = blend;
                self.opacity = opacity;
            }
        }
    }

    fn preset(&self) -> Option<Preset> {
        self.keep.then(|| Preset {
            region: self.area.map(|n| n as u8),
            spatial: self.spatial,
            rate: self.rate,
            tuning: self.tuning,
            overlay: self.overlay.then_some((self.blend, self.opacity)),
        })
    }

    fn adjust(&mut self, ui: &mut Ui) {
        adjust_tone(ui, &mut self.tuning);
        if let Some(rate) = ambient_rate(ui, "Refresh Rate", Some(self.rate)) {
            self.rate = rate;
        }
        ui.checkbox(&mut self.overlay, tr("Blend Ambient over this timeline"));
        if self.overlay {
            ui.horizontal_wrapped(|ui| {
                ComboBox::from_id_salt("ambient-blend")
                    .selected_text(blend_label(self.blend))
                    .width((text_width(ui, blend_label(self.blend), 14.) + 44.).clamp(100., 220.))
                    .show_ui(ui, |ui| {
                        for mode in Blend::ALL {
                            ui.selectable_value(&mut self.blend, mode, blend_label(mode));
                        }
                    });
                ui.label(tr("Opacity"));
                ui.add(numeric_drag(&mut self.opacity, 1..=100, |field| {
                    field.suffix("%")
                }));
            });
            caption(
                ui,
                tr(
                    "The live layer is temporary. Saving the timeline won’t save or start screen capture.",
                ),
            );
        }
        ui.checkbox(
            &mut self.keep,
            tr("Include Ambient settings when saving the timeline"),
        );
    }

    /// Explicit, in-memory preview of the selected display. Capture runs
    /// only while the pane is open and closes when the preview is stopped,
    /// the display changes or the editor has not drawn for a moment.
    fn screen_preview(
        &mut self,
        ui: &mut Ui,
        wayland: bool,
        area: [i32; 4],
        eyedropper: Option<bool>,
    ) -> Option<crate::studio::Rgb> {
        // Properties borrows a fixed region. A different preset needs a
        // fresh Preview click. Only Ambient edits the region interactively.
        let owner = ui.id().with(eyedropper.map(|_| area));
        if self
            .preview
            .as_ref()
            .is_some_and(|p| p.stale() || !p.belongs_to(owner))
        {
            self.preview = None;
        }
        let open = self.preview.is_some();
        let label = if open { "Stop preview" } else { "Preview" };
        if ui.button(tr(label)).clicked() {
            self.preview_notice = false;
            if open {
                self.preview = None;
            } else {
                self.preview = preview_pane::Pane::start(owner, self.displays.selected(), area);
                self.preview_notice = self.preview.is_none();
            }
        }
        let Some(pane) = &mut self.preview else {
            if self.preview_notice {
                caption(
                    ui,
                    if eyedropper.is_some() {
                        tr("Could not read the selected screen region.")
                    } else {
                        tr("Screen preview is unavailable. Drag to choose the region instead.")
                    },
                );
            }
            return None;
        };
        // A different display is a different capture. Close the old one
        // rather than showing it under the new display's name.
        if !wayland && pane.display() != self.displays.selected() {
            self.preview = None;
            return None;
        }
        let picked = pane.show(ui, area, eyedropper.unwrap_or(false));
        if !open {
            // A click at the foot of a scrolling panel reveals the image.
            ui.scroll_to_cursor_animation(None, eframe::egui::style::ScrollAnimation::none());
            ui.ctx().request_repaint();
        }
        if pane.failed() {
            self.preview = None;
            self.preview_notice = true;
        }
        picked
    }

    fn device_controls(
        &mut self,
        ui: &mut Ui,
        choices: &BTreeMap<Output, (Unit, usize)>,
        thumbnail: &mut impl FnMut(&mut Ui, Output),
    ) {
        if !choices.is_empty() {
            ui.label(RichText::new(tr("Devices")).strong());
            ui.push_id(("ambient-bulk", choices), |ui| {
                ui.horizontal_wrapped(|ui| {
                    if command(ui, tr("Select all")).clicked() {
                        self.checked = choices.iter().map(|(&t, &(unit, _))| (t, unit)).collect();
                    }
                    if command(ui, tr("Deselect all")).clicked() {
                        self.checked.clear();
                    }
                })
            });
            for (&target, &(unit, lights)) in choices {
                let mut enabled = self.checked.contains_key(&target);
                ui.push_id(("ambient-target", target, unit), |ui| {
                    let width = ui.available_width().max(1.);
                    let name = output_name(target);
                    let label = if lights == 0 {
                        tr("Zones").to_owned()
                    } else {
                        format!("{} · {lights}", tr("LEDs"))
                    };
                    let status_width = text_width(ui, &label, 12.) + 12.;
                    let inline = width >= 48. + text_width(ui, name, 14.) + 42. + status_width;
                    ui.horizontal(|ui| {
                        let (image, _) = ui.allocate_exact_size(vec2(40., 40.), Sense::hover());
                        thumbnail(&mut child(ui, image, "photo"), target);
                        if inline {
                            let right = ui.max_rect().right();
                            ui.checkbox(&mut enabled, name);
                            let status = Rect::from_center_size(
                                pos2(right - status_width * 0.5, image.center().y),
                                vec2(status_width, 40.),
                            );
                            fit_label(ui, status, Align::Max, &label, 12., SOFT);
                        } else {
                            ui.vertical(|ui| {
                                ui.checkbox(&mut enabled, name);
                                ui.weak(label);
                            });
                        }
                    });
                    if enabled != self.checked.contains_key(&target) {
                        if enabled {
                            self.checked.insert(target, unit);
                        } else {
                            self.checked.remove(&target);
                        }
                    }
                });
            }
        }
        ui.add_space(8.);
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.spatial, true, tr("Map colors to LEDs"));
            ui.selectable_value(&mut self.spatial, false, tr("One color"));
        });
        if self.spatial {
            caption(
                ui,
                tr(
                    "Use Studio > Move to arrange the devices. Devices limited to zones show one color.",
                ),
            );
        }
    }

    fn region_controls(
        &mut self,
        ui: &mut Ui,
        wayland: bool,
        runs: &BTreeMap<u64, Run>,
        has_devices: bool,
    ) -> bool {
        // A saved Wayland display can always be forgotten, including after
        // the last light is unplugged or management has been turned off.
        let found = (wayland || has_devices) && self.displays.draw(ui, wayland);
        ui.label(tr("Region"));
        if found {
            self.screen_preview(ui, wayland, self.area, None);
        } else {
            self.preview = None;
        }
        ui.label(tr("Presets"));
        region::presets(ui, &mut self.area);
        ui.label(tr("Edit region"));
        region::edit_region(
            ui,
            &mut self.area,
            self.displays.selected(),
            found.then(|| (runs, self.displays.choice(wayland))),
        );
        let mut blend = self.tuning.blend_percent();
        let changed = ui
            .scope(|ui| {
                ui.spacing_mut().slider_width = slider_rail(ui, "Blend", "100%");
                ui.add(numeric_slider(&mut blend, 0..=100, |field| {
                    field.suffix("%").text(tr("Blend"))
                }))
                .on_hover_text(tr("Higher values smooth color changes over a longer time."))
                .changed()
            })
            .inner;
        if changed {
            self.tuning.set_blend_percent(blend);
        }
        CollapsingHeader::new(tr("Advanced"))
            .default_open(false)
            .show(ui, |ui| self.adjust(ui));
        found
    }

    fn draw(
        &mut self,
        ui: &mut Ui,
        choices: &BTreeMap<Output, (Unit, usize)>,
        view: AmbientView<'_>,
        mut thumbnail: impl FnMut(&mut Ui, Output),
    ) -> bool {
        let AmbientView {
            ready,
            wayland,
            scope,
            runs,
        } = view;
        self.checked.retain(|target, unit| {
            choices
                .get(target)
                .is_some_and(|(current, _)| current == unit)
        });
        let found = if ui.available_width() >= 760. {
            ui.columns(2, |columns| {
                self.device_controls(&mut columns[0], choices, &mut thumbnail);
                self.region_controls(&mut columns[1], wayland, runs, !choices.is_empty())
            })
        } else {
            self.device_controls(ui, choices, &mut thumbnail);
            ui.separator();
            self.region_controls(ui, wayland, runs, !choices.is_empty())
        };
        caption(ui, ambient_notice(wayland));
        // A press made under a different set of permissions must not start a new capture.
        let request = (
            "start-ambient",
            scope,
            choices,
            &self.checked,
            self.area,
            self.rate.fps(),
            self.spatial,
            self.tuning,
            self.overlay.then_some((self.blend, self.opacity)),
            self.displays.choice(wayland),
        );
        ui.push_id(request, |ui| {
            primary(
                ui,
                tr("Start Ambient"),
                found && ready && !self.checked.is_empty(),
            )
        })
        .inner
    }
}

impl App {
    fn dedicated_ambient_unit(&self, target: Output) -> Option<Unit> {
        // An offline profile can put the dock on the canvas. Only the live
        // paired route and this physical arrival can grant zone playback.
        target.dedicated()?;
        let active = route(self.pid);
        if !self.can_play_target(target)
            || !self.hardware.allows_lighting(active.pid)
            || (active.paired().is_some() && !self.hardware.paired_routes.contains(&self.pid))
        {
            return None;
        }
        self.hardware
            .arrival(active.pid)
            .filter(|unit| !unit.bluetooth)
    }

    fn ambient_panel(&self, target: Output) -> Option<(Unit, Panel, usize)> {
        let Output::Product(model) = target else {
            return None;
        };
        let panel = self.prepared_panel(model)?;
        self.panel_playback_profile(&panel)?;
        let unit = self.hardware.arrival(panel.pid)?;
        let lights = panel.ambient_lights()?;
        Some((unit, panel, lights))
    }

    pub(in crate::ui) fn studio_ambient(
        &mut self,
        ui: &mut Ui,
        positions: &BTreeMap<Output, [i16; 2]>,
        add_layer: bool,
    ) {
        let stored = self.ambient_draft().ambient;
        self.studio.ambient.restore(stored);
        if add_layer {
            self.studio.ambient.overlay = true;
            self.edit_ambient_preset(self.studio.ambient.preset(), false);
        }
        compact_card(ui, |ui| {
            heading(ui, tr("Ambient"));
            self.wifi.room_screen_status(ui);
            self.ambient_controls(ui, positions);
        });
    }

    fn ambient_controls(&mut self, ui: &mut Ui, positions: &BTreeMap<Output, [i16; 2]>) {
        let mut choices = BTreeMap::new();
        let mut targets = BTreeMap::new();
        let mut dedicated = BTreeMap::new();
        let mut unavailable = Vec::new();
        for (&target, &position) in positions
            .iter()
            .filter(|_| !self.hardware.lighting_disabled)
        {
            if let Some((unit, panel, n)) = self.ambient_panel(target) {
                choices.insert(target, (unit, n));
                targets.insert(target, (panel, position));
            } else if let Some(unit) = self.dedicated_ambient_unit(target) {
                choices.insert(target, (unit, 0));
                dedicated.insert(target, position);
            } else if let Output::Product(model) = target
                && let Some(panel) = self.prepared_panel(model)
                && scenes::ambient_candidate(panel.pid)
                && self.hardware.arrival(panel.pid).is_some()
                && self.panel_playback_profile(&panel).is_some()
                && panel.ambient_lights().is_none()
            {
                unavailable.push((target, panel.pid, panel.frame_check().err()));
            }
        }
        for (target, pid, issue) in unavailable {
            ui.horizontal_wrapped(|ui| {
                output_thumbnail(ui, &mut self.photos, &self.artwork, target, 32.);
                ui.label(output_name(target));
                ui.weak(match issue {
                    Some(
                        issue @ (scenes::FrameIssue::Dimensions(_)
                        | scenes::FrameIssue::NotRgb
                        | scenes::FrameIssue::OtherRegions),
                    ) => frame_issue(issue),
                    _ => tr("Check the lighting layout and live frame support").to_owned(),
                });
                if command(ui, tr("Check lighting again")).clicked() {
                    self.studio.refresh_panel(pid);
                }
            });
        }
        if choices.is_empty() {
            if self.hardware.lighting_disabled {
                caption(
                    ui,
                    tr(
                        "Scenes are saved locally. Enable Manage device lighting in Settings to play them on devices.",
                    ),
                );
            } else {
                caption(
                    ui,
                    tr("Connect the device and refresh its lighting controls to start playback."),
                );
            }
        }
        let wayland = wayland();
        if !scenes::ambient_available() {
            caption(
                ui,
                tr("Ambient needs a compatible desktop screen capture service."),
            );
        }
        let ready = self.scene_ready() && scenes::ambient_available();
        let scope = self.scene_command_scope(choices.keys().copied()).with((
            positions,
            &self.ambient_draft().extents,
            &self.ambient_draft().orientations,
            self.snap.slot,
            self.pid,
        ));
        let controls = &mut self.studio.ambient;
        controls.focus_device(&choices);
        let photos = &mut self.photos;
        let artwork = &self.artwork;
        let start = controls.draw(
            ui,
            &choices,
            AmbientView {
                ready,
                wayland,
                scope,
                runs: &self.studio.current,
            },
            |ui, target| {
                output_thumbnail(ui, photos, artwork, target, 40.);
            },
        );
        let preset = controls.preset();
        self.edit_ambient_preset(preset, ui.input(|i| i.pointer.primary_down()));
        if !start {
            self.studio.ambient_preview(ui);
            return;
        }
        let controls = &self.studio.ambient;
        targets.retain(|t, _| controls.checked.contains_key(t));
        dedicated.retain(|t, _| controls.checked.contains_key(t));
        let area = Area(controls.area.map(|n| n as u8));
        let draft = self.ambient_draft();
        let options = scenes::AmbientOptions {
            rate: controls.rate,
            spatial: controls.spatial,
            display: controls.displays.choice(wayland),
            tuning: controls.tuning,
            orientations: draft
                .orientations
                .iter()
                .filter_map(|(k, &v)| controls.checked.contains_key(k).then_some((*k, v)))
                .collect(),
            extents: draft
                .extents
                .iter()
                .filter_map(|(k, &v)| controls.checked.contains_key(k).then_some((*k, v)))
                .collect(),
            dedicated,
            canvas_count: Some(positions.len()),
            overlay: controls
                .overlay
                .then_some((draft, controls.blend, controls.opacity)),
        };
        match scenes::ambient_layers(&targets, area, &options) {
            Ok(programs) => self.start_scene(tr("Ambient").into(), programs, false),
            Err(e) => self.info(format!("{e:#}")),
        }
    }
}

#[cfg(test)]
pub(super) fn panel_for_test(ui: &mut Ui) {
    let mut controls = Controls::default();
    let _ = controls.draw(
        ui,
        &BTreeMap::new(),
        AmbientView {
            ready: false,
            wayland: false,
            scope: Id::NULL,
            runs: &BTreeMap::new(),
        },
        |_, _| {},
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio::{Kind, Layer, Timeline, quick::Live};

    fn point(out: &FullOutput, name: &str) -> Pos2 {
        out.shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.text() == name => {
                    Some(t.visual_bounding_rect().center())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("Missing label {name}"))
    }

    #[test]
    fn only_the_start_button_can_request_capture_and_a_replacement_needs_reselection() {
        let ctx = Context::default();
        ctx.global_style_mut(|s| s.animation_time = 0.);
        let pid = 0x026c;
        let target = Output::Product(pid);
        let current = Unit::new(pid, b"test", 1);
        let replacement = Unit::new(pid, b"test", 2);
        let mut controls = Controls::default();
        let scope = std::cell::Cell::new(Id::NULL);
        let draw = |state: &mut Controls, unit, ready, events| {
            let mut start = false;
            let choices = [(target, (unit, 104))].into();
            let frame = crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(600., 1800.))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    start |= state.draw(
                        ui,
                        &choices,
                        AmbientView {
                            ready,
                            wayland: false,
                            scope: scope.get(),
                            runs: &BTreeMap::new(),
                        },
                        |_, _| {},
                    )
                },
            );
            (frame, start)
        };
        let pointer = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let click = |state: &mut Controls, unit, ready, label| {
            let (frame, start) = draw(state, unit, ready, vec![]);
            assert!(!start);
            let pos = point(&frame, label);
            assert!(
                !draw(
                    state,
                    unit,
                    ready,
                    vec![Event::PointerMoved(pos), pointer(pos, true)]
                )
                .1
            );
            draw(state, unit, ready, vec![pointer(pos, false)]).1
        };
        assert!(!click(&mut controls, current, true, "Start Ambient"));
        assert!(!click(&mut controls, current, true, output_name(target)));
        assert_eq!(controls.checked.get(&target), Some(&current));
        assert_eq!(controls.rate.fps(), 5);
        // Refresh Rate now lives behind the Advanced disclosure.
        assert!(!click(&mut controls, current, true, "Advanced"));
        let frame = draw(&mut controls, current, true, vec![]).0;
        let rate_y = point(&frame, tr("Refresh Rate")).y;
        let rail = frame
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                Shape::Rect(r)
                    if r.rect.height() <= 14.
                        && r.rect.width() >= 24.
                        && (r.rect.center().y - rate_y).abs() < 14. =>
                {
                    Some(r.rect)
                }
                _ => None,
            })
            .max_by(|a, b| a.width().total_cmp(&b.width()))
            .expect("Missing Refresh Rate slider track");
        let pos = pos2(rail.max.x - 1., rail.center().y);
        assert!(
            !draw(
                &mut controls,
                current,
                true,
                vec![Event::PointerMoved(pos), pointer(pos, true)]
            )
            .1
        );
        assert!(!draw(&mut controls, current, true, vec![pointer(pos, false)]).1);
        assert_eq!(controls.rate, Rate::new(FPS_MAX));
        assert!(!click(&mut controls, current, true, "One color"));
        assert!(!controls.spatial);
        let frame = draw(&mut controls, current, true, vec![]).0;
        let area = frame
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Rect(r) if r.fill == Color32::from_gray(47) && r.rect.height() == 112. => {
                    Some(r.rect)
                }
                _ => None,
            })
            .unwrap();
        let start = area.min + area.size() * 0.75;
        let end = area.min + area.size() * 0.25;
        for events in [
            vec![Event::PointerMoved(start), pointer(start, true)],
            vec![Event::PointerMoved(end)],
            vec![pointer(end, false)],
        ] {
            assert!(!draw(&mut controls, current, true, events).1);
        }
        assert_eq!(controls.area, [25, 25, 75, 75]);
        assert!(!click(&mut controls, current, false, "Start Ambient"));
        let pos = point(
            &draw(&mut controls, current, true, vec![]).0,
            "Start Ambient",
        );
        assert!(
            !draw(
                &mut controls,
                current,
                true,
                vec![Event::PointerMoved(pos), pointer(pos, true)]
            )
            .1
        );
        controls.area = [0, 0, 100, 100];
        assert!(!draw(&mut controls, current, true, vec![pointer(pos, false)]).1);
        let press = vec![Event::PointerMoved(pos), pointer(pos, true)];
        assert!(!draw(&mut controls, current, true, vec![]).1);
        assert!(!draw(&mut controls, current, true, press.clone()).1);
        scope.set(Id::new("moved a device"));
        assert!(!draw(&mut controls, current, true, vec![pointer(pos, false)]).1);
        assert!(!draw(&mut controls, current, true, vec![]).1);
        assert!(!draw(&mut controls, current, true, press).1);
        controls.tuning.brightness = 25;
        assert!(!draw(&mut controls, current, true, vec![pointer(pos, false)]).1);
        assert!(click(&mut controls, current, true, "Start Ambient"));
        assert!(!click(&mut controls, replacement, true, "Start Ambient"));
        assert!(controls.checked.is_empty());
    }

    fn ambient() -> Program {
        let mut layer = Layer::new(Kind::Static, 4000);
        layer.quick = Some(Live {
            rate: Default::default(),
            screen: Some(Area([0, 0, 100, 100])),
            random: false,
            argb_fps: None,
        });
        Program::Layers(Timeline {
            layers: vec![layer],
            ..Default::default()
        })
    }

    #[test]
    fn equal_region_lists_do_not_authorize_reordered_ports_or_a_new_rate() {
        let Program::Layers(mut t) = ambient() else {
            unreachable!()
        };
        let mut b = t.layers[0].clone();
        t.layers[0].mask = [26].into();
        t.layers[0].quick.as_mut().unwrap().screen = Some(Area([0, 0, 50, 100]));
        b.mask = [27].into();
        b.quick.as_mut().unwrap().screen = Some(Area([50, 0, 100, 100]));
        t.layers.push(b);
        let state = State::default();
        let id = |t: &Timeline| state.ambient_start_scope(&Program::Layers(t.clone()));
        let original = id(&t);
        let (a, b) = t.layers.split_at_mut(1);
        std::mem::swap(&mut a[0].mask, &mut b[0].mask);
        assert_ne!(original, id(&t));
        let swapped = id(&t);
        let q = t.layers[1].quick.as_mut().unwrap();
        q.rate = if q.rate == Rate::TEN {
            Rate::TWO
        } else {
            Rate::TEN
        };
        assert_ne!(swapped, id(&t));
    }

    #[test]
    fn stop_click_cannot_move_between_playbacks_in_the_same_row() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let run = || Run {
            startup: None,
            title: tr("Ambient").into(),
            targets: [(Output::Mouse, ambient()), (Output::Dock, ambient())].into(),
            routes: BTreeMap::new(),
            game: false,
            start: Instant::now(),
        };
        let render = |app: &App, events| {
            let mut stop = None;
            let out = crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    stop = app.requested_stop(ui);
                },
            );
            (point(&out, tr("Stop")), stop)
        };
        app.studio.started(1, run());
        let two = app.studio.playback_scope();
        app.studio.tokens(&[(Output::Mouse, 1)].into());
        assert_ne!(two, app.studio.playback_scope());
        app.studio.started(2, run());
        let pos = render(&app, vec![]).0;
        let button = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let press = || vec![Event::PointerMoved(pos), button(true)];
        assert_eq!(render(&app, press()).1, None);
        app.studio.started(3, run());
        assert_eq!(render(&app, vec![button(false)]).1, None);
        assert_eq!(render(&app, press()).1, None);
        assert_eq!(render(&app, vec![button(false)]).1, Some(3));
    }

    #[test]
    fn replacing_one_target_and_a_failed_stop_keep_other_captures_visible() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let [a, b] = [0x26c, 0x78].map(Output::Product);
        for (token, targets) in [
            (1, [(a, ambient()), (b, ambient())].into()),
            (2, [(a, ambient())].into()),
        ] {
            app.studio.started(
                token,
                Run {
                    startup: None,
                    title: tr("Ambient").into(),
                    targets,
                    routes: BTreeMap::new(),
                    game: false,
                    start: Instant::now(),
                },
            );
        }
        app.studio.pending = Some(Pending::Stop(1, None, None));
        app.scene_result(Err("Check live brightness before continuing".into()));
        let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            app.scene_stop_controls(ui);
        });
        for target in [a, b] {
            point(&frame, &format!("{} · {}", target.name(), tr("Ambient")));
        }
        app.studio.tokens(&[(a, 2)].into());
        assert!(app.studio.running(b).is_none());
        assert_eq!(app.studio.running(a).unwrap().0, 2);
    }

    #[test]
    fn device_shortcuts_preserve_the_timeline_and_only_select_the_reviewed_arrival() {
        use crate::studio::Output::*;
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let pid = 0x0226;
        let target = Product(PRODUCTS[&pid].model);
        let unit = Unit::new(pid, b"keyboard", 1);
        let other = Unit::new(pid, b"keyboard", 2);
        app.hardware.connected = vec![pid];
        app.hardware.arrivals.insert(pid, unit);
        app.open_product(pid);
        assert!(app.ambient_entry(Mouse, pid).is_none());
        let first = app.ambient_entry(target, pid).expect("supported keyboard");
        app.hardware.arrivals.insert(pid, other);
        app.follow_ambient_entry(first);
        assert!(app.page == Screen::Product);
        let next = app.ambient_entry(target, pid).unwrap();
        let original = app.ambient_draft().clone();
        app.studio.ambient.checked.insert(Mouse, unit);
        app.follow_ambient_entry(next);
        assert!(app.page == Screen::GamerRoom);
        assert!(app.studio.ambient.checked.is_empty());
        app.studio
            .ambient
            .focus_device(&[(target, (other, 164))].into());
        assert_eq!(app.studio.ambient.checked, [(target, other)].into());
        assert_eq!(app.ambient_draft(), &original);
        assert!(app.studio.current.is_empty() && app.studio.pending.is_none());
        app.open_product(pid);
        app.follow_ambient_entry(next);
        app.studio
            .ambient
            .focus_device(&[(target, (unit, 164))].into());
        assert!(app.studio.ambient.checked.is_empty());
    }

    #[test]
    fn lighting_shortcuts_fit_the_mouse_and_dock_in_each_language() {
        let old = Language::current();
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        app.pid = DOCK;
        app.online = true;
        app.snap.slot = 1;
        let pid = route(DOCK).pid;
        let unit = Unit::new(pid, b"dock", 1);
        app.hardware.connected = vec![pid];
        app.hardware.arrivals.insert(pid, unit);
        app.hardware.paired_routes.insert(DOCK);
        app.zone = route(DOCK).model.zones[0].0;
        for zone in [app.zone, DOCK_ZONE] {
            app.p.lights.insert(zone, Light::for_zone(zone));
        }
        let bounds = Rect::from_min_size(Pos2::ZERO, vec2(1280., 720.));
        for active in [false, true] {
            if active {
                let targets = [Output::Mouse, Output::Dock];
                app.studio.started(
                    7,
                    Run {
                        startup: None,
                        routes: targets.map(|o| (o, (pid, unit))).into(),
                        targets: targets.map(|o| (o, ambient())).into(),
                        title: "Ambient".into(),
                        game: false,
                        start: Instant::now(),
                    },
                );
            }
            for &language in Language::ALL {
                language.activate();
                crate::ui::style::configure(&ctx);
                let label = tr(if active { "Stop Ambient" } else { "Ambient" });
                for page in [Screen::Lighting, Screen::DockLighting] {
                    app.page = page;
                    let frame = crate::ui::offscreen_frame(
                        &ctx,
                        RawInput {
                            screen_rect: Some(bounds),
                            ..Default::default()
                        },
                        |ui| app.lights(ui),
                    );
                    let shown=frame.shapes.iter().any(|s|matches!(&s.shape,Shape::Text(t) if t.galley.text()==label && !t.galley.elided &&
                        s.clip_rect.intersect(bounds).expand(3.).contains_rect(t.visual_bounding_rect())));
                    assert!(shown, "{} {label}", language.code());
                    assert!(app.studio.pending.is_none() && app.pending.is_none());
                }
            }
        }
        old.activate();
    }

    #[test]
    fn a_stop_button_cannot_follow_a_new_run_or_a_different_output() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        app.pid = DOCK;
        app.snap.slot = 1;
        app.online = true;
        let pid = route(DOCK).pid;
        let unit = Unit::new(pid, b"dock", 1);
        app.hardware.connected = vec![pid];
        app.hardware.arrivals.insert(pid, unit);
        app.hardware.paired_routes.insert(DOCK);
        let entry = app.ambient_entry(Output::Mouse, pid).unwrap();
        let dock = app.ambient_entry(Output::Dock, pid).unwrap();
        let start = |app: &mut App, id| {
            app.studio.started(
                id,
                Run {
                    startup: None,
                    routes: [(Output::Mouse, (pid, unit))].into(),
                    targets: [(Output::Mouse, ambient())].into(),
                    title: "Ambient".into(),
                    game: false,
                    start: Instant::now(),
                },
            );
        };
        start(&mut app, 1);
        let stop = app.ambient_entry(Output::Mouse, pid).unwrap();
        assert_ne!(entry, stop);
        assert_eq!(app.ambient_entry(Output::Dock, pid), Some(dock));
        start(&mut app, 2);
        app.follow_ambient_entry(stop);
        assert!(app.studio.pending.is_none() && app.pending.is_none());
        assert_eq!(app.studio.running(Output::Mouse).unwrap().0, 2);
    }

    #[test]
    fn known_irreversible_routes_do_not_offer_a_device_ambient_shortcut() {
        for pid in [0x0f35, 0x055a, 0x055c] {
            assert!(!scenes::ambient_candidate(pid));
        }
        for pid in [0x0226, 0x0078, 0x0568] {
            assert!(scenes::ambient_candidate(pid), "{pid:04x}");
        }
    }

    #[test]
    fn ambient_checks_each_background_keyboard_against_its_own_onboard_profile() {
        let mut app = App::workspace(&Context::default());
        let pids = [0x28d, 0x298];
        let target = |pid| Output::Product(PRODUCTS[&pid].model);
        let keyboard = |pid, slot| {
            let (layout, _) = crate::studio::layout::variants(PRODUCTS[&pid].model)
                .find(|(_, info)| info.frames)
                .unwrap();
            Panel::ambient_sample(pid, 5, layout, true).with_sample_slot(slot)
        };
        for (pid, id) in pids.into_iter().zip([2, 3]) {
            let unit = Unit::new(pid, b"keyboard", 1);
            let slot = Slot::named(id, "Desk");
            app.hardware.connected.push(pid);
            app.hardware.arrivals.insert(pid, unit);
            let set = app
                .library
                .products
                .entry(PRODUCTS[&pid].model)
                .or_default();
            set.onboard.insert(id, "Default".into());
            set.stored_slots.insert(id, slot.clone());
            app.studio
                .panels
                .insert(pid, (unit, Ok(keyboard(pid, slot))));
            assert!(app.catalog_preview(pid));
        }
        for pid in pids {
            assert!(
                app.ambient_panel(target(pid)).is_some(),
                "keyboard {pid:04X}"
            );
        }
        let (unit, panel) = app.studio.panels.get_mut(&pids[0]).unwrap();
        *panel = Ok(keyboard(unit.pid, Slot::named(2, "New")));
        assert!(app.ambient_panel(target(pids[0])).is_none());
        assert!(app.ambient_panel(target(pids[1])).is_some());
        assert!(app.studio.current.is_empty() && app.studio.pending.is_none());
    }

    #[test]
    fn dedicated_ambient_requires_the_current_slot_and_matching_live_route() {
        let mut app = App::workspace(&Context::default());
        app.pid = WIRED;
        app.snap.slot = 1;
        let mouse = Unit::new(WIRED, b"mouse", 1);
        app.hardware.connected = vec![WIRED];
        app.hardware.arrivals.insert(WIRED, mouse);
        assert!(app.dedicated_ambient_unit(Output::Mouse).is_none());
        app.online = true;
        assert_eq!(app.dedicated_ambient_unit(Output::Mouse), Some(mouse));
        assert!(app.dedicated_ambient_unit(Output::Dock).is_none());
        assert!(app.dedicated_ambient_unit(Output::Product(WIRED)).is_none());
        app.snap.slot = 0;
        assert!(app.dedicated_ambient_unit(Output::Mouse).is_none());
        app.snap.slot = 1;
        app.pid = DOCK;
        let dock_pid = route(app.pid).pid;
        let unit = Unit::new(dock_pid, b"dock", 1);
        app.hardware.connected = vec![dock_pid];
        app.hardware.arrivals.insert(dock_pid, unit);
        assert!(app.dedicated_ambient_unit(Output::Dock).is_none());
        assert!(app.dedicated_ambient_unit(Output::Mouse).is_none());
        app.hardware.paired_routes.insert(app.pid);
        assert_eq!(app.dedicated_ambient_unit(Output::Dock), Some(unit));
        assert_eq!(app.dedicated_ambient_unit(Output::Mouse), Some(unit));
        app.hardware.lighting_disabled = true;
        assert!(app.dedicated_ambient_unit(Output::Dock).is_none());
        app.hardware.lighting_disabled = false;
        app.hardware.arrivals.get_mut(&dock_pid).unwrap().bluetooth = true;
        assert!(app.dedicated_ambient_unit(Output::Mouse).is_none());
        assert!(app.pending.is_none());
    }

    #[test]
    fn a_saved_preset_retains_the_edit_but_never_selects_a_device_or_a_display() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let active = Controls {
            checked: [(Output::Product(0x226), Unit::new(0x226, b"first", 8))].into(),
            area: [1, 5, 70, 98],
            keep: true,
            spatial: false,
            rate: Rate::TEN,
            overlay: true,
            blend: Blend::Screen,
            opacity: 38,
            tuning: Tuning {
                smoothing_ms: 150,
                ..Default::default()
            },
            ..Default::default()
        };
        let preset = active.preset();
        app.edit_ambient_preset(preset, false);
        let serialized = serde_json::to_vec(app.ambient_draft()).unwrap();
        let t: Timeline = serde_json::from_slice(&serialized).unwrap();
        t.validate().unwrap();
        assert!(t.layers.iter().all(|l| l.quick.is_none()));
        assert!(crate::studio::ambient::preview(&Program::Layers(t.clone())).is_none());
        app.studio.ambient = active;
        app.studio.load_ambient(t.ambient);
        let other = &app.studio.ambient;
        assert_eq!(other.preset(), preset);
        assert!(other.checked.is_empty() && other.displays.selected().is_none());
        assert!(app.studio.current.is_empty());
        app.studio.load_ambient(None);
        assert!(!app.studio.ambient.keep && !app.studio.ambient.overlay);
        assert_eq!(app.studio.ambient.area, [0, 0, 100, 100]);
        app.edit_ambient_preset(None, false);
        assert!(app.ambient_draft().ambient.is_none());
    }

    #[test]
    fn choosing_the_live_layer_opens_an_offline_editor_and_never_starts_capture() {
        let ctx = Context::default();
        ctx.global_style_mut(|s| s.animation_time = 0.);
        let mut app = App::workspace(&ctx);
        let before = app.ambient_draft().clone();
        let mut draw = |add_layer, events| {
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(920., 1800.))),
                    events,
                    ..Default::default()
                },
                |ui| app.studio_ambient(ui, &BTreeMap::new(), add_layer),
            )
        };
        draw(false, vec![]);
        draw(true, vec![]);
        let frame = draw(false, vec![]);
        // Overlay opacity lives behind the Advanced disclosure.
        let at = point(&frame, tr("Advanced"));
        let pointer = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        draw(false, vec![Event::PointerMoved(at), pointer(at, true)]);
        draw(false, vec![pointer(at, false)]);
        let frame = draw(false, vec![]);
        point(&frame, tr("Opacity"));
        assert!(app.studio.ambient.overlay);
        assert!(app.studio.ambient.checked.is_empty());
        assert!(app.studio.ambient.displays.selected().is_none());
        assert!(app.studio.current.is_empty());
        assert_eq!(app.ambient_draft(), &before);
    }

    #[test]
    fn palette_reads_and_repaints_only_inside_the_visible_clip() {
        let ctx = Context::default();
        let handle = crate::studio::ambient::Preview::default();
        crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            assert!(palette(ui, &handle));
            let y = ui.cursor().top();
            ui.set_clip_rect(Rect::from_min_max(Pos2::ZERO, pos2(320., y - 1.)));
            assert!(!palette(ui, &handle));
            assert!(ui.cursor().top() >= y + 18.);
        });
    }

    #[test]
    fn linked_games_cannot_resume_screen_capture() {
        let mut state = State::default();
        let target = Output::Product(0x26c);
        for (token, program, game) in [
            (1, ambient(), false),
            (2, Program::Preset(Light::default()), true),
        ] {
            state.started(
                token,
                Run {
                    startup: None,
                    title: String::new(),
                    targets: [(target, program)].into(),
                    routes: BTreeMap::new(),
                    game,
                    start: Instant::now(),
                },
            );
        }
        assert!(state.paused.is_empty());
        assert_eq!(state.running(target).unwrap().0, 2);
    }

    #[test]
    fn wayland_preference_is_accessible_with_all_lights_disconnected() {
        let mut controls = Controls::default();
        let ctx = Context::default();
        let output = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            assert!(!controls.draw(
                ui,
                &BTreeMap::new(),
                AmbientView {
                    ready: false,
                    wayland: true,
                    scope: Id::NULL,
                    runs: &BTreeMap::new()
                },
                |_, _| {}
            ));
        });
        point(&output, tr("Remember this display on Wayland"));
    }

    #[test]
    fn translated_ambient_controls_fit_narrow_windows_without_starting_capture() {
        let old = Language::current();
        let mut controls = Controls::default();
        let target = Output::Product(0x78);
        let choices: BTreeMap<Output, (Unit, usize)> =
            [(target, (Unit::new(0x78, b"test", 1), 0))].into();
        for &lang in Language::ALL {
            lang.activate();
            for wayland in [false, true] {
                let ctx = Context::default();
                crate::ui::style::configure_fonts(&ctx);
                ctx.global_style_mut(|s| s.animation_time = 0.);
                ctx.set_pixels_per_point(1.5);
                let mut draw = |events: Vec<Event>| {
                    crate::ui::offscreen_frame(
                        &ctx,
                        RawInput {
                            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(300., 1800.))),
                            events,
                            ..Default::default()
                        },
                        |ui| {
                            ui.set_max_width(280.);
                            ui.set_width(280.);
                            assert!(!controls.draw(
                                ui,
                                &choices,
                                AmbientView {
                                    ready: true,
                                    wayland,
                                    scope: Id::NULL,
                                    runs: &BTreeMap::new()
                                },
                                |_, _| {}
                            ));
                        },
                    )
                };
                let fits = |out: &FullOutput, label: &str| {
                    out.shapes.iter().any(|s| {
                        matches!(&s.shape, Shape::Text(t)
                        if t.galley.text() == label && t.galley.size().x <= 281.)
                    })
                };
                let out = draw(vec![]);
                for label in [
                    tr("Region"),
                    tr("Presets"),
                    tr("Edit region"),
                    tr("Blend"),
                    tr("Advanced"),
                    ambient_notice(wayland),
                    tr("Map colors to LEDs"),
                    tr("One color"),
                    tr("Start Ambient"),
                    tr("Left edge"),
                    tr("Right edge"),
                    tr("Top edge"),
                    tr("Bottom edge"),
                    tr(
                        "Use Studio > Move to arrange the devices. Devices limited to zones show one color.",
                    ),
                ] {
                    assert!(fits(&out, label), "{lang:?} {wayland}: {label}");
                }
                // The moved controls stay out of the default view.
                for label in [
                    tr("Refresh Rate"),
                    tr("Brightness"),
                    tr("Saturation"),
                    tr("Gamma"),
                    tr("Smoothing"),
                    tr("Blend Ambient over this timeline"),
                    tr("Include Ambient settings when saving the timeline"),
                ] {
                    assert!(
                        !out.shapes.iter().any(|s| matches!(&s.shape, Shape::Text(t)
                            if t.galley.text() == label)),
                        "{lang:?} {wayland}: {label} must stay behind Advanced"
                    );
                }
                let at = point(&out, tr("Advanced"));
                let pointer = |pos, pressed| Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                };
                draw(vec![Event::PointerMoved(at), pointer(at, true)]);
                draw(vec![pointer(at, false)]);
                let out = draw(vec![]);
                for label in [
                    tr("Refresh Rate"),
                    tr("Brightness"),
                    tr("Saturation"),
                    tr("Gamma"),
                    tr("Smoothing"),
                    tr("Blend Ambient over this timeline"),
                    tr("Include Ambient settings when saving the timeline"),
                ] {
                    assert!(fits(&out, label), "{lang:?} {wayland}: {label}");
                }
            }
        }
        old.activate();
    }
    #[test]
    fn preview_heading_and_display_picker_fit_the_narrowest_properties_panel() {
        let ctx = Context::default();
        let old = Language::current();
        for &lang in Language::ALL {
            lang.activate();
            crate::ui::style::configure_fonts(&ctx);
            let mut state = State::default();
            crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                ui.set_width(200.);
                let right = ui.max_rect().right();
                state.color_preview(ui, None, false);
                assert!(
                    ui.min_rect().right() <= right + 1.,
                    "{lang:?} preview title"
                );
                ui.indent("display", |ui| {
                    assert!(state.ambient.displays.draw(ui, false));
                    assert!(
                        ui.min_rect().right() <= right + 1.,
                        "{lang:?} display picker"
                    );
                });
            });
            assert!(state.ambient.preview.is_none());
        }
        old.activate();
    }

    #[test]
    fn preview_starts_only_on_request_and_reports_unavailable_capture() {
        let ctx = Context::default();
        let mut controls = Controls::default();
        let draw = |state: &mut Controls, events| {
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(600., 1200.))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    let _ = state.draw(
                        ui,
                        &[(Output::Product(0x78), (Unit::new(0x78, b"preview", 1), 0))].into(),
                        AmbientView {
                            ready: false,
                            wayland: false,
                            scope: Id::NULL,
                            runs: &BTreeMap::new(),
                        },
                        |_, _| {},
                    );
                },
            )
        };
        let pointer = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let frame = draw(&mut controls, vec![]);
        assert!(
            controls.preview.is_none(),
            "no preview before it is requested"
        );
        assert!(!controls.preview_notice);
        let pos = point(&frame, tr("Preview"));
        draw(
            &mut controls,
            vec![Event::PointerMoved(pos), pointer(pos, true)],
        );
        let frame = draw(&mut controls, vec![pointer(pos, false)]);
        assert!(controls.preview.is_none());
        assert!(controls.preview_notice);
        point(
            &frame,
            tr("Screen preview is unavailable. Drag to choose the region instead."),
        );
    }
}
