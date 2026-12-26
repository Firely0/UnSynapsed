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
    Start,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Devices,
    Import,
}

pub(super) struct Welcome {
    step: Step,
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

impl Welcome {
    pub(super) fn new() -> Self {
        Self {
            step: Step::Devices,
            lookup: None,
            manual: false,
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
                Err(e) if !self.manual => self.error = Some(format!("{e:#}")),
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
        // Opening setup and reviewing the hardware list never examines an
        // installed library. Reuse one lookup across Back and Import.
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

    fn features(ui: &mut Ui, app: &App, products: &[&crate::catalog::Product]) {
        caption(ui, tr(style::BETA_TOOLTIP));
        caption(ui, tr(style::SOFTWARE_TOOLTIP));
        caption(ui, tr(style::UNOFFICIAL_TOOLTIP));
        let mut shown = false;
        for &p in products {
            let rows = product_page::settings::experimental(app, p);
            if rows.is_empty() {
                continue;
            }
            shown = true;
            ui.add_space(6.);
            let multiple = products
                .iter()
                .any(|other| other.model == p.model && other.pid != p.pid);
            let name = if multiple {
                let connection = app
                    .hardware
                    .radios
                    .get(&p.pid)
                    .and_then(|radio| crate::catalog::PRODUCTS.get(radio))
                    .map_or_else(|| tr(p.variant).to_owned(), |r| trf!("via {0}", r.name));
                format!("{} · {} ({:04X})", p.name, connection, p.pid)
            } else {
                p.name.to_owned()
            };
            ui.label(RichText::new(name).strong().color(INK));
            for (title, badge) in rows {
                ui.horizontal_wrapped(|ui| {
                    ui.label(tr(title));
                    badge.show(ui);
                });
            }
        }
        if !shown {
            caption(
                ui,
                tr("No experimental features are enabled by this setup."),
            );
        }
    }

    fn devices(ui: &mut Ui, app: &mut App) {
        // Startup already queued discovery. Reopening setup, changing the
        // language or going Back must not submit another request.
        let mut products = app.connected_products();
        products.sort_by_key(|p| device_order(p.family, p.name, p.model));
        // One picture per model, but a receiver and a cable can expose
        // different features on the same model.
        let mut cards = products.clone();
        cards.dedup_by_key(|p| p.model);
        ui.horizontal_wrapped(|ui| {
            overline(ui, tr("Connected hardware"));
            if app.scan.is_some() {
                ui.spinner();
                caption(ui, tr("Checking USB devices…"));
            } else if !app.stopped && command(ui, tr("Rescan USB")).clicked() {
                app.discover();
            }
        });
        if products.is_empty() && app.scan.is_none() {
            caption(
                ui,
                tr("No devices detected. Browse offline or reconnect a device."),
            );
        }
        let columns = ((ui.available_width() / 190.) as usize)
            .clamp(1, 3)
            .min(cards.len().max(1));
        for row in cards.chunks(columns) {
            ui.columns(columns, |columns| {
                for (ui, p) in columns.iter_mut().zip(row) {
                    Frame::new()
                        .fill(BG)
                        .corner_radius(5)
                        .inner_margin(10)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.set_min_height(132.);
                            ui.vertical_centered(|ui| {
                                let (image, _) = ui.allocate_exact_size(
                                    vec2(ui.available_width(), 90.),
                                    Sense::hover(),
                                );
                                if !app.photos.draw(ui, p.model, image) {
                                    app.artwork.device_symbol(ui, p.family, image.center(), 44.);
                                }
                                ui.label(RichText::new(p.name).size(13.).color(INK));
                            });
                        });
                }
            });
        }
        if !products.is_empty() {
            ui.collapsing(tr("Experimental features"), |ui| {
                Self::features(ui, app, &products);
            });
        }
        ui.add_space(8.);
        caption(
            ui,
            tr("Import Synapse 4 profiles or review macros from Synapse and other installed apps."),
        );
    }

    fn show(&mut self, ctx: &Context, app: &mut App) -> Action {
        self.poll(ctx);
        if self.pending.is_none() && self.review.is_none() {
            ctx.input(|i| match i.raw.dropped_files.as_slice() {
                [one] => {
                    self.step = Step::Import;
                    self.drop_file(one.path());
                }
                [] => {}
                _ => {
                    self.step = Step::Import;
                    self.manual = true;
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
                app.artwork.symbol(ui, "home", icon, 38.);
                let picker = app.language_menu(ui, header.right_center());
                let title = trf!("Welcome to {0}", crate::APP_NAME);
                let start = header.left_center() + vec2(50., 0.);
                let available_width = picker.left() - start.x - 10.;
                let size = (24. * available_width / text_width(ui, &title, 24.)).clamp(14., 24.);
                let galley = input_line(ui, &title, size, available_width, INK);
                ui.painter()
                    .galley(start - vec2(0., galley.size().y / 2.), galley, INK);
                ui.add_space(12.);
                ui.separator();
                let allow = ScrollArea::vertical()
                    .id_salt(("setup-body", self.step as usize, self.review.is_some()))
                    .max_height((available.height() - 230.).clamp(100., 520.))
                    .auto_shrink([false, true])
                    .show(ui, |ui| match self.step {
                        Step::Devices => {
                            Self::devices(ui, app);
                            false
                        }
                        Step::Import => self.body(ui, app.load_error.as_deref()),
                    })
                    .inner;
                ui.add_space(12.);
                ui.separator();
                ui.add_space(6.);
                action = self.buttons(ui, allow, app.load_error.is_none());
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
                    let pending = review.pending();
                    review.show(ui);
                    if pending && !review.pending() {
                        self.error = None;
                    }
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
            ui.collapsing(tr("Other installed macro libraries"), |ui| {
                if let Some(source) = self.libraries.choose(ui, self.detected.as_deref()) {
                    self.browser.close();
                    self.error = None;
                    self.selected = Some(source);
                }
            });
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
        ui.horizontal_wrapped(|ui| {
            let (next, label, enabled) = if self.step == Step::Devices {
                if command(ui, tr("Import profiles and macros…")).clicked() {
                    action = Action::Start;
                }
                (Action::Skip, tr("Continue to Dashboard"), true)
            } else {
                let back = if self.pending.is_some() {
                    tr("Cancel")
                } else {
                    tr("Back")
                };
                if command(ui, back).clicked() {
                    action = Action::Back;
                }
                if command(ui, tr("Skip for now")).clicked() {
                    action = Action::Skip;
                }
                match &self.review {
                    Some(review) if review.pending() => (
                        Action::Refresh,
                        tr("Update preview"),
                        can_save && review.can_refresh(),
                    ),
                    Some(review) if review.before == review.after => {
                        (Action::Skip, tr("Done"), true)
                    }
                    Some(review) => (
                        Action::Save,
                        tr("Import"),
                        can_save && self.error.is_none() && review.can_save(),
                    ),
                    None if self.pending.is_some() => return,
                    None => (Action::Read, tr("Review import"), allow),
                }
            };
            let show = |ui: &mut Ui| primary(ui, label, enabled);
            let clicked = if ui.available_width() > (text_width(ui, label, 14.) + 36.).max(140.) {
                ui.with_layout(Layout::right_to_left(Align::Center), show)
                    .inner
            } else {
                show(ui)
            };
            if clicked {
                action = next;
            }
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
        } else if self.path.trim().is_empty() && self.error.is_none() {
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

impl App {
    pub(super) fn leave_setup(&mut self) -> bool {
        // A failed preference write is reported by finish_welcome. It must
        // not trap the user in setup or prompt them to import a second time.
        let saved = self.finish_welcome();
        self.go(Screen::Dashboard);
        saved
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
                if dialog.pending.is_none() && dialog.review.is_none() {
                    dialog.step = Step::Devices;
                    dialog.browser.close();
                }
                dialog.pending = None;
                dialog.review = None;
                dialog.error = None;
            }
            Action::Skip => {
                self.leave_setup();
                return;
            }
            Action::Save => {
                if let Some(review) = dialog.review.take() {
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
        for pressed in [true, false] {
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
        }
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
        let output = crate::ui::offscreen_frame(
            &ctx,
            RawInput {
                screen_rect: Some(rect(Pos2::ZERO, 0., 0., 900., 1200.)),
                ..Default::default()
            },
            |ui| Welcome::features(ui, &app, &products),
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
    fn database_lookup_is_opt_in_and_does_not_override_a_drop_or_repeat_after_back() -> Result<()> {
        use std::sync::mpsc;
        let dir = tempfile::tempdir()?;
        let db = dir.path().join("Database");
        std::fs::create_dir(&db)?;
        std::fs::write(db.join("CURRENT"), "MANIFEST-000001\n")?;
        let worker_path = db.clone();
        let (tx, rx) = mpsc::channel();
        let ctx = Context::default();
        configure(&ctx);
        let mut app = App::workspace(&ctx);
        app.test_desktop(&dir);
        app.page = Screen::Settings;
        let mut setup = Welcome::new();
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
        app.welcome = Some(setup);
        click(&ctx, &mut app, tr("Back"));
        assert!(app.welcome.as_ref().unwrap().step == Step::Devices);
        click(&ctx, &mut app, tr("Import profiles and macros…"));
        let setup = app.welcome.as_ref().unwrap();
        assert!(setup.step == Step::Import && setup.lookup.is_none());
        click(&ctx, &mut app, tr("Skip for now"));
        assert!(app.page == Screen::Dashboard && !app.import_modal());
        assert!(app.library == Library::default());
        Ok(())
    }

    #[test]
    fn skip_during_a_read_ignores_late_results_and_a_preferences_conflict() -> Result<()> {
        let ctx = Context::default();
        configure(&ctx);
        let dir = tempfile::tempdir()?;
        let mut app = App::workspace(&ctx);
        app.test_desktop(&dir);
        let path = dir.path().join("desktop.json");
        let other = br#"{"hide_notices":true}"#;
        std::fs::write(&path, other)?;
        let (tx, rx) = std::sync::mpsc::channel();
        app.welcome = Some(Welcome {
            step: Step::Import,
            pending: Some(Pending::spawn(move || {
                rx.recv_timeout(Duration::from_secs(5))?;
                anyhow::bail!("late read")
            })?),
            ..Welcome::new()
        });
        app.page = Screen::Settings;
        click(&ctx, &mut app, tr("Skip for now"));
        tx.send(())?;
        assert!(app.page == Screen::Dashboard && !app.import_modal());
        assert!(
            app.desk
                .message
                .as_ref()
                .is_some_and(|m| m.contains("Could not save preferences"))
        );
        assert_eq!(std::fs::read(path)?, other);
        assert_eq!(app.library, Library::default());
        Ok(())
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
            selected: Some(synapse::sources::Library {
                title: "Glorious CORE".into(),
                paths: vec![source.clone()],
            }),
            manual: true,
            path: dir.path().join("unused").to_string_lossy().into_owned(),
            ..Welcome::new()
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
        assert!(
            stage(
                dir.path(),
                Library::default(),
                route(WIRED).model,
                false,
                true,
                || true
            )
            .is_err_and(|e| e.to_string() == "Import cancelled")
        );
        let mut welcome = Welcome {
            step: Step::Import,
            manual: true,
            profiles: false,
            review: Some(preview),
            ..Welcome::new()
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
        assert!(names.contains_key("Keep “Second”") && import_count == 1);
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
        assert!(names.contains_key("Update preview") && import_count == 0);
        let review = welcome.review.take().unwrap().refresh()?;
        assert_eq!(review.after.macros.len(), 1);
        assert_eq!(review.after.macros[0].name, "First");
        assert!(review.before.macros.is_empty());
        assert_eq!(std::fs::read_dir(dir.path())?.count(), 2);
        Ok(())
    }
}
