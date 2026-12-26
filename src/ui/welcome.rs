//! A first-run import is read-only until the user accepts the preview.
use super::*;
use crate::synapse;
use anyhow::{Result, ensure};
use imports::{Change as Review, Data, Pending};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    None,
    Skip,
    Read,
    Refresh,
    Back,
    Save,
    Done,
    Start,
    Finish,
    Previous,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Devices,
    Import,
    Features,
}

pub(super) struct Welcome {
    step: Step,
    scan_started: bool,
    scan_since: Option<std::time::Instant>,
    device_order: Vec<u16>,
    lookup: Option<Pending<Option<PathBuf>>>,
    detected: Option<PathBuf>,
    libraries: imports::Libraries,
    selected: Option<synapse::sources::Library>,
    manual: bool,
    path: String,
    browser: file_browser::Browser,
    profiles: bool,
    macros: bool,
    pending: Option<Pending<(Review, Option<String>)>>,
    review: Option<Review>,
    error: Option<String>,
}

fn is_export(path: &Path) -> bool {
    synapse::sources::accepts(path)
}

fn stage(
    path: &Path,
    before: Library,
    model: &'static Model,
    profiles: bool,
    macros: bool,
    cancelled: impl Fn() -> bool,
) -> Result<Review> {
    ensure!(!cancelled(), "Import cancelled");
    ensure!(profiles || macros, "Select profiles, macros or both.");
    if path.join("CURRENT").is_file() {
        Review::database(before, model, path, None, profiles, macros)
    } else {
        let folder = path.is_dir();
        ensure!(
            macros && (!profiles || folder),
            "Profiles require a Synapse 4 database folder containing CURRENT. For a macro export, select only Macros."
        );
        ensure!(
            folder || (path.is_file() && is_export(path)),
            "Choose a supported macro file, a folder of macro files or a copied Synapse database."
        );
        let mut group = synapse::read_group_cancellable(&[path.to_owned()], cancelled)?;
        if profiles {
            group.warnings.insert(0, "Only macros were found in this folder. Device profiles require a Synapse 4 database.".into());
        }
        Review::read(before, model, Data::Macros(group), None)
    }
}

impl Welcome {
    pub(super) fn new() -> Self {
        Self {
            step: Step::Devices,
            scan_started: false,
            scan_since: None,
            device_order: Vec::new(),
            manual: false,
            lookup: None,
            detected: None,
            libraries: Default::default(),
            selected: None,
            profiles: true,
            macros: true,
            path: String::new(),
            browser: Default::default(),
            pending: None,
            review: None,
            error: None,
        }
    }

    fn source(&self) -> Option<PathBuf> {
        if self.manual {
            let path = file_browser::input_path(&self.path);
            (!path.as_os_str().is_empty()).then(|| path.to_owned())
        } else {
            self.detected.clone()
        }
    }

    fn drop_file(&mut self, path: &Path) {
        self.browser.close();
        self.selected = None;
        self.manual = true;
        self.error = None;
        self.path = path.to_string_lossy().into_owned();
        if is_export(path) {
            self.profiles = false;
            self.macros = true;
        }
    }

    fn read(&mut self, lib: &Library, model: &'static Model) {
        let before = lib.clone();
        let manual = self.source();
        let installed = self.selected.as_ref().map(|s| s.paths.clone());
        let (profiles, macros) = (self.profiles, self.macros);
        self.error = None;
        match Pending::spawn_cancellable(move |flag| {
            let cancelled = || flag.load(std::sync::atomic::Ordering::Relaxed);
            let review = if let Some(paths) = installed {
                Review::read(
                    before,
                    model,
                    Data::Macros(synapse::read_group_cancellable(&paths, cancelled)?),
                    None,
                )
            } else if let Some(source) = manual {
                stage(&source, before, model, profiles, macros, cancelled)
            } else {
                anyhow::bail!("Select a source to import")
            }?;
            Ok((review, None))
        }) {
            Ok(task) => self.pending = Some(task),
            Err(e) => self.error = Some(format!("Could not start import. {e}")),
        }
    }

    fn poll(&mut self, ctx: &Context) {
        if let Some(found) = self.lookup.as_ref().and_then(|task| task.poll(ctx)) {
            self.lookup = None;
            match found {
                Ok(path) => self.detected = path,
                Err(e)
                    if !self.manual
                        && self.selected.is_none()
                        && self.pending.is_none()
                        && self.review.is_none() =>
                {
                    self.error = Some(format!("{e:#}"));
                }
                Err(_) => {}
            }
            self.manual |= self.detected.is_none();
        }
        let Some(result) = self.pending.as_ref().and_then(|task| task.poll(ctx)) else {
            return;
        };
        self.pending = None;
        match result {
            Ok((review, error)) => {
                self.review = Some(review);
                self.error = error;
            }
            Err(e) => self.error = Some(format!("{e:#}")),
        }
    }

    fn open_import(&mut self, locate: impl FnOnce() -> Option<PathBuf> + Send + 'static) {
        self.step = Step::Import;
        if self.manual || self.detected.is_some() || self.lookup.is_some() {
            return;
        }
        match Pending::spawn(move || Ok(locate().filter(|p| p.join("CURRENT").is_file()))) {
            Ok(task) => self.lookup = Some(task),
            Err(e) => {
                self.manual = true;
                self.error = Some(format!("Could not start import. {e}"));
            }
        }
    }

    fn show(&mut self, ctx: &Context, app: &mut App) -> Action {
        if self.step == Step::Devices && !self.scan_started {
            self.scan_started = true;
            self.scan_since = Some(std::time::Instant::now());
            app.discover();
        }
        let scanning = app.scan.is_some();
        let can_continue = !scanning
            || self
                .scan_since
                .is_some_and(|start| start.elapsed() >= Duration::from_secs(15));
        if scanning {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        // Preserve discovery order, deduplicating connection variants by model.
        let mut names = std::collections::BTreeMap::new();
        for pid in app.hardware.connected_models() {
            if let Some(p) = crate::catalog::PRODUCTS.get(&pid) {
                names.entry(p.model).or_insert(p);
                if !self.device_order.contains(&p.model) {
                    self.device_order.push(p.model);
                }
            }
        }
        if !scanning {
            self.device_order.retain(|model| names.contains_key(model));
        }
        self.poll(ctx);
        if self.step == Step::Import && self.pending.is_none() && self.review.is_none() {
            ctx.input(|i| match i.raw.dropped_files.as_slice() {
                [one] => self.drop_file(one.path()),
                [] => {}
                _ => {
                    self.error =
                        Some("Drop one file or a folder containing your XML exports.".into())
                }
            });
        }
        let mut action = Action::None;
        let available = ctx.content_rect();
        let modal = Modal::new(Id::new("welcome"))
            .frame(
                Frame::new()
                    .fill(PANEL)
                    .corner_radius(7)
                    .inner_margin(26)
                    .stroke(Stroke::new(1., EDGE)),
            )
            .backdrop_color(Color32::from_black_alpha(172))
            .show(ctx, |ui| {
                ui.set_width((available.width() - 86.).clamp(270., 700.));
                // The modal blocks the toolbar. Let users correct the detected
                // language before deciding whether to import anything.
                let (header, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 38.), Sense::hover());
                let icon = header.left_center() + vec2(19., 0.);
                ui.painter().circle_filled(icon, 18., GREEN);
                text(ui, icon, Align2::CENTER_CENTER, "US", 16., BLACK);
                let picker = app.language_menu(ui, header.right_center());
                let title = trf!("Welcome to {0}", crate::APP_NAME);
                let start = header.left_center() + vec2(50., 0.);
                let available_width = picker.left() - start.x - 10.;
                let size = (24. * available_width / text_width(ui, &title, 24.)).clamp(14., 24.);
                let galley = input_line(ui, &title, size, available_width, INK);
                ui.painter()
                    .galley(start - vec2(0., galley.size().y / 2.), galley, INK);
                let load_error = app.load_error.clone();
                ui.add_space(12.);
                ui.horizontal(|ui| {
                    let width = (ui.available_width() - 2. * ui.spacing().item_spacing.x) / 3.;
                    for (index, (step, label)) in [(Step::Devices, "Connected hardware"), (Step::Import, "Import"), (Step::Features, "Experimental features")].into_iter().enumerate() {
                        ui.vertical(|ui| {
                            ui.set_width(width);
                            let (bar, _) = ui.allocate_exact_size(vec2(width, 3.), Sense::hover());
                            let current = self.step as usize;
                            ui.painter().rect_filled(bar, 1., if index <= current { GREEN } else { EDGE });
                            ui.label(RichText::new(tr(label)).size(12.).color(if self.step == step { GREEN } else { INK }));
                        });
                    }
                });
                ui.separator();
                let mut allow = false;
                ScrollArea::vertical()
                    .id_salt(("setup-body", self.step as usize, self.review.is_some()))
                    .max_height((available.height() - 250.).clamp(100., 520.))
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        match self.step {
                            Step::Devices => {
                                ui.horizontal(|ui| {
                                    heading(ui, tr("Connected hardware"));
                                    ui.label(RichText::new(format!("({})", names.len())).color(Color32::GRAY));
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if !scanning && command(ui, tr("Rescan USB")).clicked() {
                                            self.scan_since = Some(std::time::Instant::now());
                                            app.discover();
                                        }
                                    });
                                });
                                let columns = if ui.available_width() >= 560. { 3 } else { 2 };
                                let width = (ui.available_width() - (columns - 1) as f32 * 8.) / columns as f32;
                                let mut products: Vec<_> = self.device_order.iter()
                                    .filter_map(|model| names.get(model).copied().map(Some))
                                    .collect();
                                products.sort_by_key(|p| p.map(|p| device_order(p.family, p.name, p.model)));
                                if scanning { products.push(None); }
                                for chunk in products.chunks(columns) {
                                    ui.horizontal(|ui| {
                                        for p in chunk {
                                            Frame::new().fill(BG).corner_radius(5).inner_margin(8).show(ui, |ui| {
                                                ui.set_width((width - 16.).max(40.));
                                                ui.vertical_centered(|ui| {
                                                    if let Some(p) = p {
                                                    let (image, _) = ui.allocate_exact_size(vec2(ui.available_width(), 80.), Sense::hover());
                                                    if !app.photos.draw(ui, p.model, image) {
                                                        app.artwork.device_symbol(ui, p.family, image.center(), 44.);
                                                    }
                                                    ui.label(RichText::new(p.name).size(13.).color(INK));
                                                    } else {
                                                        ui.allocate_ui_with_layout(vec2(ui.available_width(), 80.), Layout::centered_and_justified(eframe::egui::Direction::TopDown), |ui| { ui.spinner(); });
                                                        ui.label(tr("Checking USB devices…"));
                                                    }
                                                });
                                            });
                                        }
                                    });
                                    ui.add_space(5.);
                                }
                                if names.is_empty() && app.scan.is_none() {
                                    caption(ui, tr("No devices detected. Browse offline or reconnect a device."));
                                }
                            }
                            Step::Import => allow = self.body(ui, load_error.as_deref()),
                            Step::Features => {
                                ui.horizontal(|ui| {
                                    heading(ui, tr("Experimental features"));
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        let id = Id::new("welcome-feature-about");
                                        let open = ui.ctx().data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
                                        if command(ui, tr("About feature labels")).clicked() {
                                            ui.ctx().data_mut(|d| d.insert_temp(id, !open));
                                        }
                                    });
                                });
                                if ui.ctx().data(|d| d.get_temp::<bool>(Id::new("welcome-feature-about"))).unwrap_or(false) {
                                    feature_about(ui);
                                }
                                caption(ui, tr("Available experimental features for your connected devices."));
                                let devices = experimental(app);
                                if devices.is_empty() {
                                    caption(ui, tr("No experimental features are enabled by this setup."));
                                }
                                for (model, name, features) in devices {
                                    ui.add_space(8.);
                                    Frame::new().fill(BG).inner_margin(12).corner_radius(4).show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.horizontal(|ui| {
                                            let (image, _) = ui.allocate_exact_size(vec2(82., 64.), Sense::hover());
                                            app.photos.draw(ui, model, image);
                                            ui.label(RichText::new(name).strong().color(GREEN));
                                        });
                                        for (feature, native, official) in features {
                                            ui.separator();
                                            ui.horizontal_wrapped(|ui| {
                                                ui.label(RichText::new(tr(feature)).color(INK).strong());
                                                let disclosure = match (feature, native) {
                                                    ("Advanced Shortcut Control", _) => crate::ui::style::FeatureDisclosure::hybrid_gaming(),
                                                    ("On-the-fly Sensitivity", false) => crate::ui::style::FeatureDisclosure::fly(),
                                                    ("Smart Dimming", false) => crate::ui::style::FeatureDisclosure::software_dimming(model),
                                                    ("Sleep or Shutdown" | "Sleep" | "Shutdown", _) => crate::ui::style::FeatureDisclosure::software_with_origin(true, true),
                                                    ("Dim lighting when idle", _) => crate::ui::style::FeatureDisclosure::software_with_origin(true, true),
                                                    (_, true) => crate::ui::style::FeatureDisclosure::UNOFFICIAL_NATIVE_BETA,
                                                    _ => crate::ui::style::FeatureDisclosure::software_with_origin(official, true),
                                                };
                                                disclosure.show(ui);
                                            });
                                            if let Some(description) = feature_description(feature, native) {
                                                caption(ui, tr(description));
                                            }
                                        }
                                    });
                                }
                            }
                        }
                    });
                ui.add_space(14.);
                ui.separator();
                ui.add_space(8.);
                action = match self.step {
                    Step::Import => self.buttons(ui, allow, load_error.is_none()),
                    step => {
                        let mut next = Action::None;
                        ui.horizontal(|ui| {
                            if step == Step::Features && command(ui, tr("Back")).clicked() { next = Action::Previous; }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if step == Step::Devices && primary(ui, tr("Get Started"), can_continue) { next = Action::Start; }
                                if step == Step::Features && primary(ui, tr("Continue to Dashboard"), true) { next = Action::Finish; }
                            });
                        });
                        next
                    }
                };
            });
        app.import_window_controls(&modal.backdrop_response, false);
        action
    }

    fn body(&mut self, ui: &mut Ui, load_error: Option<&str>) -> bool {
        let mut allow = false;
        if let Some(review) = &mut self.review {
            if !review.pending() && review.before == review.after {
                heading(ui, tr("No new changes"));
                ui.label(tr(
                    "Your local library is unchanged. Check the details below for skipped items.",
                ));
            } else {
                heading(ui, tr("Review your import"));
                ui.label(tr("Only your local library will change. Your devices and the original files will stay as they are."));
            }
            ui.add_space(8.);
            Frame::new()
                .fill(BG)
                .corner_radius(4)
                .inner_margin(13)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    review.show(ui);
                });
        } else if self.pending.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(tr("Checking profiles and macros…"));
            });
            caption(ui, tr("Nothing has been saved yet."));
        } else if let Some(source) = &self.selected {
            ui.label(trf!("Import macros from {0}?", notice(&source.title)));
            caption(
                ui,
                tr(
                    "Review the macros before saving them locally. Device settings and the original library stay unchanged.",
                ),
            );
            if ui.link(tr("Choose another source")).clicked() {
                self.selected = None;
                self.error = None;
            }
            allow = self.selected.is_some() && load_error.is_none();
        } else {
            ui.label(tr(
                "Import device profiles from Synapse 4 or bring in macros from another app.",
            ));
            ui.add_space(10.);
            self.choose_source(ui);
            ui.add_space(9.);
            option(
                ui,
                &mut self.profiles,
                tr("Device profiles"),
                tr("Settings, button assignments and the macros they use."),
            );
            ui.add_space(6.);
            option(
                ui,
                &mut self.macros,
                tr("Macros"),
                tr("Supported macros, including their names and delays."),
            );
            ui.add_space(10.);
            caption(
                ui,
                tr(
                    "Review skipped items before saving. Matching profiles can gain missing settings. Conflicting edits are kept in separate copies.",
                ),
            );
            ui.separator();
            ui.label(tr("Other installed macro libraries"));
            if let Some(source) = self.libraries.choose(ui, self.detected.as_deref()) {
                self.browser.close();
                self.error = None;
                self.selected = Some(source);
            }
            allow = load_error.is_none()
                && (self.selected.is_some()
                    || ((self.profiles || self.macros) && self.source().is_some()));
        }
        if let Some(error) = load_error.or(self.error.as_deref()) {
            ui.add_space(8.);
            ui.colored_label(Color32::from_rgb(255, 178, 105), notice(error));
        }
        allow
    }

    fn buttons(&self, ui: &mut Ui, allow: bool, can_save: bool) -> Action {
        let mut action = Action::None;
        ui.horizontal(|ui| {
            if self.pending.is_some() || self.review.is_some() {
                if command(
                    ui,
                    if self.pending.is_some() {
                        tr("Cancel")
                    } else {
                        tr("Back")
                    },
                )
                .clicked()
                {
                    action = Action::Back;
                }
            } else {
                if command(ui, tr("Back")).clicked() {
                    action = Action::Previous;
                }
                if command(ui, tr("Skip for now")).clicked() {
                    action = Action::Skip;
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if let Some(review) = &self.review {
                    if review.pending() {
                        if primary(ui, tr("Update preview"), can_save && review.can_refresh()) {
                            action = Action::Refresh;
                        }
                    } else if review.before == review.after {
                        if primary(ui, tr("Done"), true) {
                            action = Action::Done;
                        }
                    } else if primary(
                        ui,
                        tr("Import"),
                        can_save && self.error.is_none() && review.can_save(),
                    ) {
                        action = Action::Save;
                    }
                } else if self.pending.is_none() && primary(ui, tr("Review import"), allow) {
                    action = Action::Read;
                }
            });
        });
        action
    }

    fn choose_source(&mut self, ui: &mut Ui) {
        if let Some(path) = &self.detected {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(GREEN, tr("Synapse 4 database found"))
                    .on_hover_text(path.display().to_string());
                ui.separator();
                if ui
                    .link(
                        RichText::new(if self.manual {
                            tr("Use detected database")
                        } else {
                            tr("Use a backup")
                        })
                        .underline(),
                    )
                    .clicked()
                {
                    self.browser.close();
                    self.manual = !self.manual;
                    self.error = None;
                }
            });
        } else if self.lookup.is_some() {
            caption(ui, tr("Looking for local macro libraries…"));
            if !self.manual && ui.link(tr("Use a backup")).clicked() {
                self.manual = true;
            }
        } else {
            caption(ui, tr("No local Synapse 4 database detected."));
        }
        if self.manual {
            caption(
                ui,
                tr("Drop a copied database, macro file or folder here, or paste its path."),
            );
            if self.browser.import_row(ui, &mut self.path) {
                self.error = None;
                if is_export(file_browser::input_path(&self.path)) {
                    self.profiles = false;
                    self.macros = true;
                }
            }
        }
    }
}

fn option(ui: &mut Ui, value: &mut bool, label: &str, detail: &str) {
    Frame::new()
        .fill(BG)
        .corner_radius(4)
        .inner_margin(12)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.checkbox(value, RichText::new(label).size(16.).color(INK));
            ui.indent(label, |ui| caption(ui, detail));
        });
}

// Reuse the existing localized descriptions from the device cards.
fn feature_description(feature: &str, native: bool) -> Option<&'static str> {
    Some(match feature {
        "Smart Polling Rate Switcher" => {
            "Use a separate polling rate for full-screen apps while UnSynapsed is running."
        }
        "On-the-fly Sensitivity" => "Hold a button and scroll to adjust DPI.",
        "Sensitivity Stages" => {
            "Stages are saved in this profile. Only the selected DPI is sent to the mouse."
        }
        "Sensitivity Matcher" => {
            "Match the sensitivity of your mouse to a previously calibrated mouse."
        }
        "Smart Dimming" if native => "Dim the mouse during wireless use with its onboard sensor.",
        "Smart Dimming" => "Dim lighting during wireless use to save power.",
        "Dim lighting when idle" => "Display and idle detection run while UnSynapsed is open.",
        "Sleep" => "Turn off lighting before sleep. Brightness returns on wake.",
        "Shutdown" => "Turn off lighting before shutdown.",
        "Sleep or Shutdown" => {
            "Turn off lighting before sleep or shutdown. Brightness returns on wake."
        }
        "Advanced Shortcut Control" => {
            "Alt+Tab and Alt+F4 pass through unless selected for blocking. Uses the native Gaming Mode indicator; optional blocking affects all keyboards."
        }
        "Snap Tap" => {
            "Prioritize the latest pressed key. Set up Local key playback for a game. Gaming Mode can additionally gate Snap Tap."
        }
        _ => return None,
    })
}

// Keep primary input devices ahead of lighting accessories, independently of PID.
fn device_order(family: &str, name: &str, model: u16) -> (u8, String, u16) {
    let priority = match family {
        "Mouse" => 0,
        "Keyboard" | "Keypad" => 1,
        "Gamepad" | "Arcade controller" => 2,
        "Audio" | "Audio earphones" | "Earbuds" => 3,
        "Accessory" if name.starts_with("Mouse Dock") => 4,
        "Mouse mat" => 5,
        "Accessory" => 6,
        "Argb controller" => 8,
        _ => 7,
    };
    (priority, name.to_lowercase(), model)
}

fn feature_about(ui: &mut Ui) {
    Frame::new().fill(BG).inner_margin(12).corner_radius(4).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(tr("Understanding experimental features")).strong().color(INK));
        caption(ui, tr("UnSynapsed expands device functionality through hardware capabilities, software implementations and experimental integrations. These labels help you understand how each feature works, its requirements and potential limitations."));
        for (label, detail) in [
            ("BETA", "This feature is under active development. Behavior may vary depending on your device, firmware version, connection type and operating system. Unexpected behavior or temporary interruptions may occur. User feedback helps improve compatibility and reliability."),
            ("Unofficial", "This feature extends your device beyond the functionality officially offered by Razer. Although the hardware may be capable of supporting it, the implementation has not been officially validated by the manufacturer. Compatibility may change with firmware updates."),
            ("Native", "This feature communicates directly with capabilities provided by your device's hardware or firmware. Depending on the implementation, settings may continue to work without UnSynapsed running. Availability can vary between wired and wireless connections."),
            ("Software-based", "This feature is implemented and managed by UnSynapsed rather than independently by the device firmware. The application must remain running, including in the system tray. Device disconnections, system sleep or another application controlling the device may temporarily interrupt its operation."),
            ("Software-based (Windows)", "This implementation relies on Windows-specific system services or APIs, such as input monitoring, application detection or power events. It requires UnSynapsed to remain running and may not be available on other operating systems."),
        ] {
            ui.separator();
            ui.label(RichText::new(tr(label)).strong().color(INK));
            caption(ui, tr(detail));
            ui.add_space(4.);
        }
        ui.separator();
        caption(ui, tr("Multiple labels may appear together because they describe different aspects of a feature: its implementation, official support, platform requirements and development status."));
    });
}

type ExperimentalFeature = (&'static str, bool, bool);
type ExperimentalDevice = (u16, &'static str, Vec<ExperimentalFeature>);

fn experimental(app: &App) -> Vec<ExperimentalDevice> {
    let mut rows =
        std::collections::BTreeMap::<u16, (&'static str, Vec<ExperimentalFeature>)>::new();
    for pid in app.hardware.connected_models() {
        // A dock-synthesized wired endpoint is not proof of other live capabilities.
        if !app.hardware.connected.contains(&pid) {
            if crate::catalog::smart_dimming::unofficial_native(pid)
                && app.hardware.dock_route(pid).is_some()
                && let Some(p) = crate::catalog::PRODUCTS.get(&pid)
            {
                rows.entry(p.model)
                    .or_insert((p.name, vec![("Smart Dimming", true, false)]));
            }
            continue;
        }
        let Some(p) = crate::catalog::PRODUCTS.get(&pid) else {
            continue;
        };
        let mut features = Vec::new();
        if p.software_switching() {
            features.push((
                "Smart Polling Rate Switcher",
                false,
                crate::ui::style::official_polling(p.model),
            ));
        }
        if App::software_fly_card_available(p) {
            features.push(("On-the-fly Sensitivity", false, false));
        }
        if App::software_clutch_card_available(p) {
            features.push(("Sensitivity Clutch", false, false));
        }
        if crate::catalog::local_stages(pid) {
            features.push((
                "Sensitivity Stages",
                false,
                crate::ui::style::official_stages(p.model),
            ));
        }
        if cfg!(windows)
            && crate::catalog::gaming::hybrid::test_connection(pid)
            && app
                .hardware
                .arrival(pid)
                .is_some_and(|unit| unit.pid == pid && !unit.bluetooth)
        {
            features.push(("Advanced Shortcut Control", false, true));
        }
        if crate::game_keys::software_snap_tap(p) {
            features.push(("Snap Tap", false, crate::game_keys::official_snap_tap(p)));
        }
        if crate::catalog::scenes::adaptive::unofficial_dimming(pid) {
            features.push((
                "Smart Dimming",
                false,
                crate::catalog::smart_dimming::official_model(p.model),
            ));
        }
        if crate::catalog::smart_dimming::unofficial_native(pid)
            && app.hardware.dock_route(pid).is_some()
        {
            features.retain(|(name, _, _)| *name != "Smart Dimming");
            features.push(("Smart Dimming", true, false));
        }
        if crate::catalog::scenes::adaptive::idle_fallback(pid) {
            features.push(("Dim lighting when idle", false, false));
        }
        // Match the shared Switch Off Lighting card, including OS capabilities.
        let lighting = crate::catalog::scenes::adaptive::idle_range(pid).is_some()
            || crate::panels::for_tab(p.model, "Lighting")
                .iter()
                .any(|panel| panel.title == "Switch Off Lighting");
        if lighting && !crate::catalog::system::dual_power(pid) {
            #[cfg(any(target_os = "windows", target_os = "macos"))]
            if crate::catalog::scenes::adaptive::desktop_power_supported(
                pid,
                app.hardware.desktop_power_capabilities,
            ) {
                let caps = app.hardware.desktop_power_capabilities;
                let label = match (caps.sleep, caps.shutdown) {
                    (true, true) => "Sleep or Shutdown",
                    (true, false) => "Sleep",
                    (false, true) => "Shutdown",
                    (false, false) => unreachable!(),
                };
                features.push((label, false, true));
            }
            #[cfg(target_os = "linux")]
            if crate::catalog::scenes::adaptive::candidate(pid) {
                features.push(("Sleep or Shutdown", false, true));
            }
        }
        if product_page::settings::welcome_matcher(p) {
            features.push(("Sensitivity Matcher", false, false));
        }
        if !features.is_empty() {
            let row = rows.entry(p.model).or_insert((p.name, Vec::new()));
            for feature in features {
                if !row.1.contains(&feature) {
                    row.1.push(feature);
                }
            }
        }
    }
    let mut devices: Vec<_> = rows
        .into_iter()
        .map(|(model, (name, features))| (model, name, features))
        .collect();
    devices.sort_by_key(|(model, name, _)| {
        let family = crate::catalog::PRODUCTS
            .values()
            .find(|p| p.model == *model)
            .map_or("Other", |p| p.family);
        device_order(family, name, *model)
    });
    devices
}

impl App {
    fn advance_welcome(&mut self, dialog: &mut Welcome) -> bool {
        if experimental(self).is_empty() {
            self.finish_welcome();
            self.go(Screen::Dashboard);
            return true;
        } else {
            dialog.step = Step::Features;
        }
        false
    }

    pub(super) fn complete_setup_import(&mut self) {
        if let Some(mut dialog) = self.welcome.take() {
            dialog.review = None;
            dialog.error = None;
            self.info("Import complete. Your selections were saved locally. Device settings are unchanged.");
            if !self.advance_welcome(&mut dialog) {
                self.welcome = Some(dialog);
            }
        }
    }

    pub(super) fn welcome_screen(&mut self, ctx: &Context) {
        let Some(mut dialog) = self.welcome.take() else {
            return;
        };
        match dialog.show(ctx, self) {
            Action::None => {}
            Action::Start => {
                dialog.open_import(|| synapse::default_store().ok());
                ctx.request_repaint();
            }
            Action::Previous => {
                dialog.step = if dialog.step == Step::Features {
                    Step::Import
                } else {
                    Step::Devices
                }
            }
            Action::Finish => {
                // A failed preference write is reported by finish_welcome.
                // Do not trap the user or repeat an already saved import.
                self.finish_welcome();
                self.go(Screen::Dashboard);
                return;
            }
            Action::Read => {
                dialog.read(&self.library, route(self.pid).model);
                ctx.request_repaint();
            }
            Action::Refresh => {
                if let Some(review) = dialog.review.take() {
                    dialog.error = None;
                    match Pending::spawn_with_input(review, |review| {
                        Ok(review.refresh_recoverable())
                    }) {
                        Ok(task) => dialog.pending = Some(task),
                        Err((review, e)) => {
                            dialog.review = Some(review);
                            dialog.error = Some(format!("Could not update preview. {e}"));
                        }
                    }
                }
                ctx.request_repaint();
            }
            Action::Back => {
                dialog.pending = None;
                dialog.review = None;
                dialog.error = None;
            }
            Action::Done | Action::Skip => {
                if self.advance_welcome(&mut dialog) {
                    return;
                }
            }
            Action::Save => {
                if dialog.error.is_none()
                    && let Some(review) = dialog.review.take()
                {
                    self.save_setup_import(review);
                    ctx.request_repaint();
                }
            }
        }
        self.welcome = Some(dialog);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn database_lookup_is_lazy_and_does_not_override_manual_source() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = dir.path().join("Database");
        std::fs::create_dir(&db)?;
        std::fs::write(db.join("CURRENT"), "MANIFEST-000001\n")?;
        let worker_path = db.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = Context::default();
        let mut setup = Welcome::new();
        assert!(setup.lookup.is_none() && setup.detected.is_none());
        let caller = std::thread::current().id();
        setup.open_import(move || {
            assert_ne!(std::thread::current().id(), caller);
            rx.recv_timeout(Duration::from_secs(5)).ok()?;
            Some(worker_path)
        });
        setup.open_import(|| panic!("duplicate lookup"));
        let dropped = dir.path().join("Macro.xml");
        setup.drop_file(&dropped);
        tx.send(())?;
        let start = std::time::Instant::now();
        while setup.lookup.is_some() {
            ensure!(start.elapsed() < Duration::from_secs(5), "Lookup timed out");
            setup.poll(&ctx);
            std::thread::yield_now();
        }
        assert_eq!(setup.detected, Some(db));
        assert_eq!(setup.source(), Some(dropped));
        assert!(!setup.profiles && setup.macros);
        setup.step = Step::Devices;
        setup.open_import(|| panic!("lookup repeated after Back"));
        assert!(setup.step == Step::Import && setup.lookup.is_none());
        Ok(())
    }

    #[test]
    fn cancelled_setup_read_cannot_create_a_preview() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("macro.xml");
        assert!(
            stage(
                &path,
                Library::default(),
                route(WIRED).model,
                false,
                true,
                || true
            )
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn welcome_device_priority_is_category_then_name() {
        assert!(device_order("Mouse", "Z", 99) < device_order("Keyboard", "A", 1));
        assert!(device_order("Keyboard", "Z", 99) < device_order("Accessory", "Mouse Dock Pro", 1));
        assert!(
            device_order("Accessory", "Mouse Dock Pro", 99) < device_order("Mouse mat", "A", 1)
        );
        assert!(device_order("Mouse", "Alpha", 99) < device_order("Mouse", "Zulu", 1));
    }

    #[test]
    fn installed_source_uses_only_its_own_files_and_allows_a_partial_first_import() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("Macros.json");
        let bytes = br#"{"macros":[
            {"name":"One","schedule":{"entries":[{"componentIdentifier":"KeyA","actions":[{"startTime":0,"endTime":25}]}]}},
            {"name":"Two","schedule":{"entries":[{"componentIdentifier":"KeyB","actions":[{"startTime":0,"endTime":50}]}]}}
        ]}"#;
        std::fs::write(&source, bytes)?;
        let mut setup = Welcome {
            step: Step::Import,
            scan_started: true,
            scan_since: None,
            device_order: Vec::new(),
            lookup: None,
            detected: None,
            libraries: Default::default(),
            selected: Some(synapse::sources::Library {
                title: "Glorious CORE".into(),
                paths: vec![source.clone()],
            }),
            manual: true,
            path: dir.path().join("unused").to_string_lossy().into_owned(),
            browser: Default::default(),
            profiles: true,
            macros: true,
            pending: None,
            review: None,
            error: None,
        };
        let ctx = Context::default();
        let before = Library::default();
        setup.read(&before, route(WIRED).model);
        let start = std::time::Instant::now();
        while setup.pending.is_some() {
            ensure!(
                start.elapsed() < std::time::Duration::from_secs(10),
                "Preview timed out"
            );
            setup.poll(&ctx);
            std::thread::yield_now();
        }
        assert!(setup.error.is_none(), "{:?}", setup.error);
        let mut app = App::workspace(&ctx);
        let mut frame = |events| {
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(rect(Pos2::ZERO, 0., 0., 920., 630.)),
                    events,
                    ..Default::default()
                },
                |ui| {
                    assert!(setup.show(ui.ctx(), &mut app) == Action::None);
                },
            )
        };
        for _ in 0..3 {
            frame(vec![]);
        }
        let out = frame(vec![]);
        let pos = out
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.text() == "Two · 3 rows" => {
                    Some(t.visual_bounding_rect().center())
                }
                _ => None,
            })
            .expect("Installed library preview");
        frame(vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            frame(vec![Event::PointerButton {
                pos,
                pressed,
                button: PointerButton::Primary,
                modifiers: Modifiers::NONE,
            }]);
        }
        let mut preview = setup.review.take().unwrap();
        assert!(preview.macros_only && preview.before == before);
        preview.apply_selection()?;
        assert_eq!(preview.after.macros.len(), 1);
        assert_eq!(preview.after.macros[0].name, "One");
        assert!(preview.report.starts_with("1 of 2"));
        assert_eq!(std::fs::read(source)?, bytes);
        assert_eq!(std::fs::read_dir(dir.path())?.count(), 1);
        Ok(())
    }

    #[test]
    fn first_run_xml_offscreen_keeps_matching_names_and_reviews_reuse_before_saving() -> Result<()>
    {
        let dir = tempfile::tempdir()?;
        for name in ["First", "Second"] {
            let xml = format!(
                "<Macro><Name>{name}</Name><Version>4</Version><MacroEvents><MacroEvent><Type>0</Type><Number>0.025</Number></MacroEvent></MacroEvents></Macro>"
            );
            std::fs::write(dir.path().join(format!("{name}.xml")), xml)?;
        }
        let preview = stage(
            dir.path(),
            Library::default(),
            route(WIRED).model,
            true,
            true,
            || false,
        )?;
        assert!(preview.macros_only && preview.report.contains("Only macros were found"));
        assert!(
            stage(
                dir.path(),
                Library::default(),
                route(WIRED).model,
                true,
                false,
                || false,
            )
            .is_err()
        );
        assert_eq!(preview.after.macros.len(), 2);
        let mut welcome = Welcome {
            step: Step::Import,
            scan_started: true,
            scan_since: None,
            device_order: Vec::new(),
            lookup: None,
            detected: None,
            libraries: Default::default(),
            selected: None,
            manual: true,
            path: String::new(),
            browser: Default::default(),
            profiles: false,
            macros: true,
            pending: None,
            review: Some(preview),
            error: None,
        };
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let mut frame = |events| {
            let mut action = Action::None;
            let output = crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(rect(Pos2::ZERO, 0., 0., 920., 630.)),
                    events,
                    ..Default::default()
                },
                |ui| action = welcome.show(ui.ctx(), &mut app),
            );
            assert!(action == Action::None);
            let import_count = output
                .shapes
                .iter()
                .filter(|s| matches!(&s.shape, Shape::Text(t) if t.galley.text() == "Import"))
                .count();
            let names = output
                .shapes
                .into_iter()
                .filter_map(|s| match s.shape {
                    Shape::Text(t) => Some((
                        t.galley.text().to_owned(),
                        t.visual_bounding_rect().center(),
                    )),
                    _ => None,
                })
                .collect::<std::collections::BTreeMap<_, _>>();
            (names, import_count)
        };
        for _ in 0..3 {
            frame(vec![]);
        }
        let (names, import_count) = frame(vec![]);
        assert!(names.contains_key("Keep “Second”") && import_count == 2);
        let pos = names["Reuse “First”"];
        frame(vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            frame(vec![Event::PointerButton {
                pos,
                pressed,
                button: PointerButton::Primary,
                modifiers: Modifiers::NONE,
            }]);
        }
        let (names, import_count) = frame(vec![]);
        assert!(names.contains_key("Update preview") && import_count == 1);
        let review = welcome.review.take().unwrap().refresh()?;
        assert_eq!(review.after.macros.len(), 1);
        assert_eq!(review.after.macros[0].name, "First");
        assert!(review.before.macros.is_empty());
        assert_eq!(std::fs::read_dir(dir.path())?.count(), 2);
        Ok(())
    }
}
