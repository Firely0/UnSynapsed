//! A first-run import is read-only until the user accepts the preview.
use super::*;
use crate::synapse;
use anyhow::{Result, ensure};
use imports::{Change as Review, Destination, Pending, SetupRead};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
mod source;
use source::stage;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    None,
    Skip,
    Read,
    Refresh,
    Back,
    Save,
    Done,
    Features,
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
    // Only public product IDs, display numbers and read-only disclosures cross
    // workspace boundaries. Resolve text after the language picker runs.
    pub(super) other_features: Vec<Features>,
    step: Step,
    scan_started: bool,
    from_import: bool,
    scan_since: Option<std::time::Instant>,
    lookup: Option<Pending<Option<PathBuf>>>,
    detected: Option<PathBuf>,
    libraries: imports::Libraries,
    selected: Option<synapse::sources::Library>,
    manual: bool,
    path: String,
    browser: file_browser::Browser,
    picked: Option<file_browser::Kind>,
    profiles: bool,
    macros: bool,
    chosen_scope: bool,
    pending: Option<Pending<(SetupRead, Option<String>)>>,
    pub(super) review: Option<Review>,
    error: Option<String>,
}

#[derive(Clone)]
pub(super) struct Features {
    pub pid: u16,
    pub receiver: Option<u16>,
    pub number: Option<usize>,
    pub rows: Vec<(&'static str, style::FeatureDisclosure)>,
}

impl Welcome {
    pub(super) fn new() -> Self {
        Self {
            other_features: Vec::new(),
            step: Step::Devices,
            scan_started: false,
            from_import: false,
            scan_since: None,
            manual: false,
            lookup: None,
            detected: None,
            libraries: Default::default(),
            selected: None,
            profiles: true,
            macros: true,
            chosen_scope: false,
            path: String::new(),
            browser: Default::default(),
            picked: None,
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
        let Some(path) = path.to_str() else {
            self.path.clear();
            self.error = Some("The selected path contains unsupported characters.".into());
            return;
        };
        self.path = path.to_owned();
        self.suggest_scope(None);
    }

    fn read(&mut self, before: Destination, model: &'static Model) {
        let manual = self.source();
        let installed = self.selected.as_ref().map(|s| s.paths.clone());
        let (profiles, macros) = (self.profiles, self.macros);
        self.error = None;
        match Pending::spawn_cancellable(move |flag| {
            let review = if let Some(paths) = installed {
                SetupRead::macros(&paths, before, model, false, flag)
            } else if let Some(source) = manual {
                stage(&source, before, model, profiles, macros, flag)
            } else {
                anyhow::bail!("Select a source to import")
            }?;
            Ok((review, None))
        }) {
            Ok(task) => self.pending = Some(task),
            Err(e) => self.error = Some(format!("Could not start import. {e}")),
        }
    }

    fn poll(&mut self, ctx: &Context) -> Option<imports::SetupOptions> {
        if let Some(found) = self.lookup.as_ref().and_then(|task| task.poll(ctx)) {
            ctx.request_repaint();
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
        let result = self.pending.as_ref()?.poll(ctx)?;
        ctx.request_repaint();
        self.pending = None;
        match result {
            Ok((SetupRead::Options(options), _)) => return Some(options),
            Ok((SetupRead::Preview(review), error)) => {
                self.review = Some(*review);
                self.error = error;
            }
            Err(e) => self.error = Some(format!("{e:#}")),
        }
        None
    }

    fn open_import(&mut self, locate: impl FnOnce() -> Option<PathBuf> + Send + 'static) {
        self.step = Step::Import;
        if self.manual || self.detected.is_some() || self.lookup.is_some() {
            return;
        }
        match Pending::spawn(move || Ok(locate().filter(|p| synapse::sources::database_folder(p))))
        {
            Ok(task) => self.lookup = Some(task),
            Err(e) => {
                self.manual = true;
                self.error = Some(format!("Could not start import. {e}"));
            }
        }
    }

    fn connected_features(&self, app: &App) -> Vec<Features> {
        let mut features = self.other_features.clone();
        app.collect_setup_features(&mut features);
        features.sort_by_cached_key(|entry| {
            let p = &crate::catalog::PRODUCTS[&entry.pid];
            (device_order(p.family, p.name, p.model), p.pid, entry.number)
        });
        features
    }

    fn features(
        ui: &mut Ui,
        app: &mut App,
        products: &[&crate::catalog::Product],
        features: &[Features],
    ) {
        for entry in features {
            let p = &crate::catalog::PRODUCTS[&entry.pid];
            ui.add_space(6.);
            let multiple = products
                .iter()
                .any(|other| other.model == p.model && other.pid != p.pid);
            let name = entry
                .number
                .map_or_else(|| p.name.to_owned(), |n| format!("{} ({n})", p.name));
            let name = if multiple || entry.receiver.is_some() {
                let connection = entry
                    .receiver
                    .as_ref()
                    .and_then(|radio| crate::catalog::PRODUCTS.get(radio))
                    .map_or_else(|| tr(p.variant).to_owned(), |r| trf!("via {0}", r.name));
                format!("{name} · {connection} ({:04X})", p.pid)
            } else {
                name
            };
            Frame::new()
                .fill(BG)
                .inner_margin(12)
                .corner_radius(4)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        let (image, _) = ui.allocate_exact_size(vec2(82., 64.), Sense::hover());
                        if !app.photos.draw(ui, p.model, image) {
                            app.artwork.device_symbol(ui, p.family, image.center(), 44.);
                        }
                        ui.label(RichText::new(name).strong().color(GREEN));
                    });
                    for &(title, badge) in &entry.rows {
                        ui.separator();
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(tr(title)).color(INK).strong());
                            badge.show(ui);
                        });
                        if let Some(help) = feature_description(
                            title,
                            badge == style::FeatureDisclosure::UNOFFICIAL_NATIVE_BETA,
                        ) {
                            caption(ui, tr(help));
                        }
                    }
                });
        }
        if features.is_empty() {
            caption(
                ui,
                tr("No experimental features are enabled by this setup."),
            );
        }
    }

    fn progress(&self, ui: &mut Ui, show_features: bool) {
        let steps = [
            (Step::Devices, "Connected hardware"),
            (Step::Import, "Import"),
            (Step::Features, "Experimental features"),
        ];
        let steps = if show_features {
            &steps[..]
        } else {
            &steps[..2]
        };
        ui.horizontal_top(|ui| {
            let count = steps.len() as f32;
            let width = (ui.available_width() - (count - 1.) * ui.spacing().item_spacing.x) / count;
            for (index, &(step, label)) in steps.iter().enumerate() {
                ui.vertical(|ui| {
                    ui.set_width(width);
                    let (bar, _) = ui.allocate_exact_size(vec2(width, 3.), Sense::hover());
                    let current = self.step as usize;
                    ui.painter()
                        .rect_filled(bar, 1., if index <= current { GREEN } else { EDGE });
                    ui.label(
                        RichText::new(tr(label))
                            .size(12.)
                            .color(if self.step == step { GREEN } else { INK }),
                    );
                });
            }
        });
    }

    fn hardware(
        &mut self,
        ui: &mut Ui,
        app: &mut App,
        products: &[&crate::catalog::Product],
        scanning: bool,
    ) {
        // Group duplicate transport artwork only. Feature
        // eligibility below stays per real connection.
        let mut names = products.to_vec();
        let mut seen = std::collections::BTreeSet::new();
        names.retain(|p| seen.insert(p.model));
        ui.horizontal_wrapped(|ui| {
            heading(ui, tr("Connected hardware"));
            ui.label(RichText::new(format!("({})", names.len())).color(Color32::GRAY));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if !scanning
                    && app.pending.is_none()
                    && !app.stopped
                    && command(ui, tr("Rescan USB")).clicked()
                {
                    self.scan_since = Some(std::time::Instant::now());
                    app.discover();
                }
            });
        });
        let columns = if ui.available_width() >= 560. {
            3
        } else if ui.available_width() >= 350. {
            2
        } else {
            1
        };
        let width = (ui.available_width() - (columns - 1) as f32 * 8.) / columns as f32;
        let mut products: Vec<_> = names.iter().copied().map(Some).collect();
        if scanning
            && self
                .scan_since
                .is_some_and(|s| s.elapsed() < Duration::from_secs(15))
        {
            products.push(None);
        }
        for chunk in products.chunks(columns) {
            ui.horizontal(|ui| {
                for p in chunk {
                    Frame::new()
                        .fill(BG)
                        .corner_radius(5)
                        .inner_margin(8)
                        .show(ui, |ui| {
                            ui.set_width((width - 16.).max(40.));
                            ui.vertical_centered(|ui| {
                                if let Some(p) = p {
                                    let (image, _) = ui.allocate_exact_size(
                                        vec2(ui.available_width(), 80.),
                                        Sense::hover(),
                                    );
                                    if !app.photos.draw(ui, p.model, image) {
                                        app.artwork.device_symbol(
                                            ui,
                                            p.family,
                                            image.center(),
                                            44.,
                                        );
                                    }
                                    ui.label(RichText::new(p.name).size(13.).color(INK));
                                } else {
                                    ui.allocate_ui_with_layout(
                                        vec2(ui.available_width(), 80.),
                                        Layout::centered_and_justified(
                                            eframe::egui::Direction::TopDown,
                                        ),
                                        |ui| {
                                            ui.spinner();
                                        },
                                    );
                                    ui.label(tr("Checking USB devices…"));
                                }
                            });
                        });
                }
            });
            ui.add_space(5.);
        }
        if products.is_empty() {
            caption(
                ui,
                tr("No devices detected. Browse offline or reconnect a device."),
            );
        }
    }

    fn show(&mut self, ctx: &Context, app: &mut App) -> Action {
        if self.step == Step::Devices && !self.scan_started {
            self.scan_started = true;
            // Reuse the startup inventory. Never reconnect a live editor or
            // start another scan just because setup reopened.
            if app.scan.is_none()
                && !app.hardware.inventory_current
                && app.connected_products().is_empty()
                && app.pending.is_none()
                && !app.stopped
                && !app.online
            {
                app.discover();
            }
            self.scan_since = Some(std::time::Instant::now());
        }
        let scanning = app.scan.is_some();
        if scanning {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        let mut products = app.connected_products();
        products.sort_by_cached_key(|p| (device_order(p.family, p.name, p.model), p.pid));
        let features = self.connected_features(app);
        let show_features = self.step == Step::Features || !features.is_empty();
        if self.step == Step::Import && self.pending.is_none() && self.review.is_none() {
            ctx.input(|i| match i.raw.dropped_files.as_slice() {
                [one] => self.drop_file(one.path()),
                [] => {}
                _ => self.error = Some("Drop one file or folder at a time.".into()),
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
                app.artwork.symbol(ui, "home", icon, 36.);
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
                self.progress(ui, show_features);
                ui.separator();
                let mut allow = false;
                ScrollArea::vertical()
                    .id_salt(("setup-body", self.step as usize, self.review.is_some()))
                    .max_height((available.height() - 250.).clamp(100., 520.))
                    .auto_shrink([false, true])
                    .show(ui, |ui| match self.step {
                        Step::Devices => self.hardware(ui, app, &products, scanning),
                        Step::Import => allow = self.body(ui, load_error.as_deref()),
                        Step::Features => {
                            ui.horizontal_wrapped(|ui| {
                                heading(ui, tr("Experimental features"));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    let id = Id::new("welcome-feature-about");
                                    let open =
                                        ui.ctx().data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
                                    if command(ui, tr("About feature labels")).clicked() {
                                        ui.ctx().data_mut(|d| d.insert_temp(id, !open));
                                    }
                                });
                            });
                            if ui
                                .ctx()
                                .data(|d| d.get_temp::<bool>(Id::new("welcome-feature-about")))
                                .unwrap_or(false)
                            {
                                feature_about(ui);
                            }
                            caption(
                                ui,
                                tr("Available experimental features for your connected devices."),
                            );
                            Self::features(ui, app, &products, &features);
                        }
                    });
                ui.add_space(14.);
                ui.separator();
                ui.add_space(8.);
                action = match self.step {
                    Step::Import => self.buttons(ui, allow, load_error.is_none()),
                    step => {
                        let mut next = Action::None;
                        ui.horizontal_wrapped(|ui| {
                            if step == Step::Devices
                                && command(ui, tr("Import profiles and macros…")).clicked()
                            {
                                next = Action::Start;
                            }
                            if step == Step::Features && command(ui, tr("Back")).clicked() {
                                next = Action::Previous;
                            }
                            if primary(ui, tr("Continue to Dashboard"), true) {
                                next = Action::Finish;
                            }
                            if step == Step::Devices
                                && show_features
                                && command(ui, tr("Experimental features")).clicked()
                            {
                                next = Action::Features;
                            }
                        });
                        next
                    }
                };
            });
        app.import_window_controls(&modal.backdrop_response, false);
        // Honor Cancel before presenting a file picker that finished while
        // the button was down. The original path and choices remain visible.
        if action == Action::None
            && self.step == Step::Import
            && !ctx.input(|i| i.pointer.any_down())
            && let Some(options) = self.poll(ctx)
        {
            options.open(app);
        }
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
                "Import device profiles or macros from a local file or database.",
            ));
            ui.add_space(10.);
            self.choose_source(ui);
            ui.add_space(9.);
            let valid = self.scope(ui);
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
                    || (valid && self.source().is_some() && self.browser.kind().is_none()));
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
            let hint = path.display().to_string();
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(GREEN, tr("Synapse 4 database found"))
                    .on_hover_text(hint);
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
                    self.suggest_scope(self.picked);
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
                tr(
                    "Drop a copied database, profile file, macro file or folder here, or paste its path.",
                ),
            );
            let picker = match &self.browser {
                file_browser::Browser::Native(kind, _) => Some(*kind),
                _ => None,
            };
            if self.browser.setup_row(ui, &mut self.path) {
                self.error = None;
                self.suggest_scope(picker);
            }
        }
    }
}

fn option(ui: &mut Ui, mut value: bool, exclusive: bool, label: &str, detail: &str) -> bool {
    Frame::new()
        .fill(BG)
        .corner_radius(4)
        .inner_margin(12)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let label_text = RichText::new(label).size(16.).color(INK);
            let selected = if exclusive {
                ui.radio(value, label_text).clicked()
            } else {
                ui.checkbox(&mut value, label_text).changed()
            };
            ui.indent(label, |ui| caption(ui, detail));
            selected
        })
        .inner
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
        "Smart Dimming" if native => product_page::settings::EXPERIMENTAL_NATIVE_DIMMING,
        "Smart Dimming" => product_page::settings::POINTER_DIMMING,
        "Sensitivity Clutch" => {
            "Hold the assigned mouse button to temporarily change DPI. Release it to restore your previous DPI."
        }
        "Gaming Mode" => product_page::settings::AUTO_GAMING_MODE,
        "Dim lighting when idle" => "Display and idle detection run while UnSynapsed is open.",
        "Sleep" | "Shutdown" | "Sleep or Shutdown" => {
            product_page::settings::power_description(feature)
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

const FEATURE_LABELS: [(&str, &str); 5] = [
    ("BETA", style::BETA_TOOLTIP),
    ("Unofficial", style::UNOFFICIAL_TOOLTIP),
    (
        "Native feature",
        "The device handles this feature. Availability depends on the connection.",
    ),
    ("Software-based", style::SOFTWARE_TOOLTIP),
    (
        "Software-based (Windows)",
        "Requires UnSynapsed running on Windows.",
    ),
];

fn feature_about(ui: &mut Ui) {
    Frame::new()
        .fill(BG)
        .inner_margin(12)
        .corner_radius(4)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            for (label, detail) in FEATURE_LABELS {
                ui.label(RichText::new(tr(label)).strong().color(INK));
                caption(ui, tr(detail));
                ui.add_space(4.);
            }
        });
}

impl App {
    pub(super) fn collect_setup_features(&self, features: &mut Vec<Features>) {
        let mut seen = std::collections::BTreeSet::new();
        for pid in self.local_endpoints().filter(|&pid| seen.insert(pid)) {
            let Some(p) = crate::catalog::PRODUCTS.get(&pid) else {
                continue;
            };
            let rows = product_page::settings::experimental(self, p);
            if rows.is_empty() {
                continue;
            }
            let receiver = self.hardware.radios.get(&pid).copied();
            // Twins may have different rules or routes. Only coalesce cards
            // whose disclosure and connection are actually identical.
            if let Some(shared) = features
                .iter_mut()
                .find(|entry| entry.pid == pid && entry.receiver == receiver && entry.rows == rows)
            {
                shared.number = None;
            } else {
                features.push(Features {
                    pid,
                    receiver,
                    number: self.devices.current.map(|(_, number)| number),
                    rows,
                });
            }
        }
    }

    fn advance_welcome(&mut self, dialog: &mut Welcome) -> bool {
        if dialog.connected_features(self).is_empty() {
            self.finish_welcome();
            self.go(Screen::Dashboard);
            return true;
        } else {
            dialog.from_import = dialog.step == Step::Import;
            dialog.browser.close();
            dialog.pending = None;
            // Skip can be reversed with Back. Retain the existing path lookup
            // without running it twice or discarding the manual fallback.
            dialog.review = None;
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
                // The import has already been saved. Back returns to the
                // device inventory, not the source we have just applied.
                dialog.from_import = false;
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
                dialog.browser.close();
                dialog.pending = None;
                dialog.review = None;
                dialog.error = None;
                dialog.step = if dialog.step == Step::Features && dialog.from_import {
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
                dialog.read(self.import_destination(), route(self.pid).model);
                ctx.request_repaint();
            }
            Action::Refresh => {
                if let Some(review) = dialog.review.take() {
                    dialog.error = None;
                    match Pending::spawn_with_input(review, |review| {
                        let (review, error) = review.refresh_recoverable();
                        Ok((SetupRead::preview(review), error))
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
            Action::Features | Action::Done | Action::Skip => {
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
    mod files;

    fn frame(ctx: &Context, app: &mut App, events: Vec<Event>) -> FullOutput {
        crate::ui::offscreen_frame(
            ctx,
            RawInput {
                screen_rect: Some(rect(Pos2::ZERO, 0., 0., 840., 560.)),
                events,
                ..Default::default()
            },
            |ui| app.import_screen(ui.ctx()),
        )
    }

    fn click(ctx: &Context, app: &mut App, text: &str) {
        click_before_release(ctx, app, text, || {});
    }

    fn click_before_release(
        ctx: &Context,
        app: &mut App,
        text: &str,
        before_release: impl FnOnce(),
    ) {
        // Allow the modal to settle after the step or language changes.
        for _ in 0..4 {
            frame(ctx, app, vec![]);
        }
        let output = frame(ctx, app, vec![]);
        let pos = output
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.text() == text => {
                    Some(t.visual_bounding_rect().center())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing {text}"));
        assert!(pos.x > 0. && pos.x < 840. && pos.y > 40. && pos.y < 560.);
        frame(ctx, app, vec![Event::PointerMoved(pos)]);
        let mut button = |pressed| {
            frame(
                ctx,
                app,
                vec![Event::PointerButton {
                    pos,
                    pressed,
                    button: PointerButton::Primary,
                    modifiers: Modifiers::NONE,
                }],
            );
        };
        button(true);
        before_release();
        button(false);
    }

    #[test]
    fn feature_legend_is_localized_and_read_only_in_every_language() {
        let ctx = Context::default();
        configure(&ctx);
        let original = Language::current();
        for &language in Language::ALL {
            language.activate();
            configure_fonts(&ctx);
            if language != Language::English {
                for key in FEATURE_LABELS
                    .iter()
                    .map(|pair| pair.1)
                    .chain(["About feature labels"])
                {
                    assert_ne!(tr(key), key, "{language:?} · {key}");
                }
            }
            for width in [280., 560.] {
                let output = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                    ui.set_width(width);
                    feature_about(ui);
                });
                assert!(output.shapes.iter().any(|shape| {
                    matches!(&shape.shape, Shape::Text(t) if t.galley.text() == tr("Native feature"))
                }));
            }
        }
        original.activate();
    }

    #[test]
    fn welcome_only_lists_eligible_features_on_the_connected_route() {
        use crate::ui::style::FeatureDisclosure as Badge;
        let mut app = App::workspace(&Context::default());
        let features =
            |a: &App, pid| product_page::settings::experimental(a, &crate::catalog::PRODUCTS[&pid]);
        let dim = |a: &App, pid| {
            features(a, pid)
                .into_iter()
                .find(|row| row.0 == "Smart Dimming")
                .map(|row| row.1)
        };
        assert!(features(&app, 0xab).is_empty());
        app.hardware.connected = vec![0xaa, 0xab, 0x10d];
        assert_eq!(dim(&app, 0xaa), Some(Badge::UNOFFICIAL_NATIVE_BETA));
        assert_eq!(dim(&app, 0xab), Some(Badge::software_dimming(0xaa)));
        app.hardware.radios.insert(0xab, 0xa4);
        assert_eq!(dim(&app, 0xab), Some(Badge::UNOFFICIAL_NATIVE_BETA));
        app.hardware.lighting_disabled = true;
        assert_eq!(dim(&app, 0xab), None);
        assert_eq!(
            features(&app, 0x10d).iter().any(|row| row.0 == "Snap Tap"),
            product_page::settings::local_keyboard_session()
        );
        assert!(app.pending.is_none());
        assert!(device_order("Mouse", "Z", 99) < device_order("Keyboard", "A", 1));
        assert!(device_order("Keyboard", "Z", 99) < device_order("Accessory", "Mouse Dock Pro", 1));
    }

    #[test]
    fn setup_displays_both_connected_routes_when_their_features_differ() {
        let ctx = Context::default();
        configure(&ctx);
        let mut app = App::workspace(&ctx);
        app.hardware.connected = vec![0xaa, 0xab];
        let products = app.connected_products();
        let features = Welcome::new().connected_features(&app);
        let output = crate::ui::offscreen_frame(
            &ctx,
            RawInput {
                screen_rect: Some(rect(Pos2::ZERO, 0., 0., 900., 1200.)),
                ..Default::default()
            },
            |ui| Welcome::features(ui, &mut app, &products, &features),
        );
        let labels: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                Shape::Text(t) => Some(t.galley.text()),
                _ => None,
            })
            .collect();
        let name = crate::catalog::PRODUCTS[&0xaa].name;
        for suffix in ["(00AA)", "(00AB)"] {
            assert!(
                labels
                    .iter()
                    .any(|title| title.starts_with(name) && title.ends_with(suffix)),
                "{labels:?}"
            );
        }
        assert_eq!(
            labels
                .iter()
                .filter(|&&title| title == tr("Smart Dimming"))
                .count(),
            2
        );
    }

    #[test]
    fn setup_uses_existing_devices_and_can_go_straight_to_dashboard() -> Result<()> {
        let ctx = Context::default();
        configure(&ctx);
        let dir = tempfile::tempdir()?;
        let mut app = App::workspace(&ctx);
        app.test_desktop(&dir);
        app.page = Screen::Settings;
        app.welcome = Some(Welcome::new());
        app.hardware.connected = vec![WIRED, DONGLE, 0x022b];
        let before = app.library.clone();
        for language in [Language::German, Language::Japanese, Language::English] {
            language.activate();
            configure_fonts(&ctx);
            frame(&ctx, &mut app, vec![]);
            let output = frame(&ctx, &mut app, vec![]);
            let labels = output
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    Shape::Text(t) => Some(t.galley.text()),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(
                labels
                    .iter()
                    .filter(|&&s| s == crate::catalog::PRODUCTS[&WIRED].name)
                    .count(),
                1
            );
            assert!(labels.contains(&crate::catalog::PRODUCTS[&0x022b].name));
            assert!(labels.contains(&tr("Continue to Dashboard")));
            assert!(labels.contains(&tr("Import profiles and macros…")));
            assert!(!labels.contains(&tr("Looking for local macro libraries…")));
            assert!(app.scan.is_none());
            let setup = app.welcome.as_ref().unwrap();
            assert!(setup.lookup.is_none() && setup.pending.is_none() && setup.detected.is_none());
        }
        click(&ctx, &mut app, tr("Continue to Dashboard"));
        assert!(app.page == Screen::Dashboard && !app.import_modal());
        assert_eq!(app.library, before);
        assert!(app.scan.is_none());
        assert!(app.start_desktop() && app.welcome.is_none());
        Ok(())
    }

    #[test]
    fn an_empty_completed_inventory_does_not_rescan_or_advertise_a_missing_step() {
        let ctx = Context::default();
        configure(&ctx);
        let mut app = App::workspace(&ctx);
        app.hardware.inventory_current = true;
        app.welcome = Some(Welcome::new());
        frame(&ctx, &mut app, vec![]);
        let output = frame(&ctx, &mut app, vec![]);
        assert!(app.scan.is_none());
        assert!(!output.shapes.iter().any(
            |s| matches!(&s.shape, Shape::Text(t) if t.galley.text() == tr("Experimental features"))
        ));
        assert!(output.shapes.iter().any(|s| matches!(&s.shape, Shape::Text(t) if t.galley.text() == tr("Import profiles and macros…"))));
    }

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
        setup.other_features.push(Features {
            pid: 0x0226,
            receiver: None,
            number: Some(2),
            rows: vec![],
        });
        let mut app = App::workspace(&ctx);
        assert!(!app.advance_welcome(&mut setup));
        assert!(setup.from_import && setup.step == Step::Features);
        assert!(setup.lookup.is_some());
        setup.open_import(|| panic!("Back restarted a pending lookup"));
        let dropped = dir.path().join("Macro.xml");
        setup.drop_file(&dropped);
        tx.send(())?;
        let start = std::time::Instant::now();
        while setup.lookup.is_some() {
            ensure!(start.elapsed() < Duration::from_secs(5), "Lookup timed out");
            assert!(setup.poll(&ctx).is_none());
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
                Library::default().into(),
                route(WIRED).model,
                false,
                true,
                &AtomicBool::new(true)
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
            other_features: Vec::new(),
            step: Step::Import,
            scan_started: true,
            from_import: false,
            scan_since: None,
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
            picked: None,
            profiles: true,
            macros: true,
            chosen_scope: false,
            pending: None,
            review: None,
            error: None,
        };
        let ctx = Context::default();
        let before = Library::default();
        setup.read(before.clone().into(), route(WIRED).model);
        let start = std::time::Instant::now();
        while setup.pending.is_some() {
            ensure!(
                start.elapsed() < std::time::Duration::from_secs(10),
                "Preview timed out"
            );
            assert!(setup.poll(&ctx).is_none());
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
        let SetupRead::Preview(preview) = stage(
            dir.path(),
            Library::default().into(),
            route(WIRED).model,
            true,
            true,
            &AtomicBool::new(false),
        )?
        else {
            panic!("XML has no conversion options")
        };
        assert!(preview.macros_only && preview.report.contains("Only macros were found"));
        assert!(
            stage(
                dir.path(),
                Library::default().into(),
                route(WIRED).model,
                true,
                false,
                &AtomicBool::new(false),
            )
            .is_err()
        );
        assert_eq!(preview.after.macros.len(), 2);
        let mut welcome = Welcome {
            other_features: Vec::new(),
            step: Step::Import,
            scan_started: true,
            from_import: false,
            scan_since: None,
            lookup: None,
            detected: None,
            libraries: Default::default(),
            selected: None,
            manual: true,
            path: String::new(),
            browser: Default::default(),
            picked: None,
            profiles: false,
            macros: true,
            chosen_scope: false,
            pending: None,
            review: Some(*preview),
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
