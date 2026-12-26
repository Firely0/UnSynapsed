//! Manual updates keep their verification and install path. The installed
//! changelog is embedded and all device targeting happens locally.
use super::*;
use crate::catalog::Product;
use crate::update::{
    self, Offer, Staged,
    changelog::{
        self, Capability, Category, Change, Connection, Document, Kind, Platform, Preview, Targets,
    },
};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Notes {
    Installed,
    AfterUpdate,
    Offered,
}

enum Event {
    Checked(Option<Offer>, Option<Preview>),
    Progress(u64),
    Ready(Staged),
    Failed(String),
}

#[derive(Default)]
pub(super) struct State {
    pub(super) install: Option<Sender<Staged>>,
    incoming: Option<Receiver<Event>>,
    offer: Option<Offer>,
    received: u64,
    notes: Option<Notes>,
    preview: Option<Preview>,
    startup_checked: bool,
    status: String,
}

impl State {
    pub(super) fn modal(&self) -> bool {
        self.offer.is_some() || self.notes.is_some()
    }

    fn run(
        &mut self,
        ctx: &Context,
        task: impl FnOnce(&Sender<Event>) -> anyhow::Result<Event> + Send + 'static,
    ) {
        self.status.clear();
        self.received = 0;
        let (send, rx) = mpsc::channel();
        let ctx = ctx.clone();
        let worker = std::thread::Builder::new()
            .name("release".into())
            .spawn(move || {
                let event = task(&send).unwrap_or_else(|e| Event::Failed(e.to_string()));
                let _ = send.send(event);
                ctx.request_repaint();
            });
        if worker.is_ok() {
            self.incoming = Some(rx);
        } else {
            self.cancel();
            self.status = "Could not start the update task.".into();
        }
    }

    pub(super) fn cancel(&mut self) {
        self.incoming = None;
        self.offer = None;
        self.notes = None;
        self.status.clear();
    }

    fn poll(&mut self) -> Option<Staged> {
        let rx = self.incoming.as_ref()?;
        let event = loop {
            match rx.try_recv() {
                Ok(Event::Progress(done)) => self.received = done,
                Ok(event) => break event,
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Disconnected) => {
                    break Event::Failed("Update interrupted.".into());
                }
            }
        };
        self.cancel();
        match event {
            Event::Checked(offer, preview) => {
                if offer.is_none() {
                    self.status = "UnSynapsed is up to date.".into();
                }
                self.offer = offer;
                self.preview = preview;
            }
            Event::Ready(staged) => return Some(staged),
            Event::Failed(reason) => self.status = reason,
            Event::Progress(_) => unreachable!(),
        }
        None
    }

    pub(super) fn card(
        &mut self,
        left: &mut Ui,
        show_changelog: &mut bool,
    ) -> Option<&'static str> {
        let mut open = None;
        card(left, |ui| {
            heading(ui, tr("Updates"));
            ui.horizontal_wrapped(|ui| {
                ui.label(format!("UnSynapsed {}", update::CURRENT));
                ui.add_space(8.);
                let busy = self.incoming.is_some();
                if primary(ui, tr("Check for updates"), update::enabled() && !busy) {
                    self.preview = None;
                    self.run(ui.ctx(), |_| {
                        update::check().map(|(offer, notes)| Event::Checked(offer, notes))
                    });
                }
                if let Some(url) = update::repository_url()
                    && command(ui, tr("View repository"))
                        .on_hover_text(url)
                        .clicked()
                {
                    open = Some(url);
                }
                if changelog::current().is_some()
                    && ui
                        .add_enabled(!busy, Button::new(tr("Changelog")))
                        .clicked()
                {
                    self.notes = Some(Notes::Installed);
                }
                if self.preview.is_some()
                    && ui
                        .add_enabled(!busy, Button::new(tr("What's New")))
                        .clicked()
                {
                    self.notes = Some(Notes::Offered);
                }
                if busy && !self.modal() {
                    ui.spinner();
                    caption(ui, tr("Checking GitHub…"));
                }
            });
            if !self.status.is_empty() {
                caption(ui, notice(&self.status));
            }
            ui.separator();
            ui.checkbox(show_changelog, tr("Show changelog after updates"));
        });
        open
    }
}

// A target matches one actual connected catalog entry. Do not combine a
// capability from one endpoint with a transport or model from another.
fn relevant(p: &Product, t: &Targets) -> bool {
    use crate::catalog::Control as C;
    let has = |f: fn(&C) -> bool| p.controls.iter().any(f);
    let category = |c: &Category| match c {
        Category::Mice => p.family == "Mouse",
        Category::Keyboards => p.family == "Keyboard",
        Category::Keypads => p.family == "Keypad",
        Category::Headsets => p.family == "Audio",
        Category::MouseDocks => p.family == "Accessory" && p.name.starts_with("Mouse Dock "),
        Category::RgbControllers => p.family == "Argb controller",
    };
    let capability = |cap: &Capability| match cap {
        Capability::PollingRate => p.controls.iter().any(|c| c.polling_control()),
        Capability::SmartPolling => p.switching(),
        Capability::ButtonMapping => p.can_assign(),
        Capability::RgbLighting => {
            has(|c| matches!(c, C::Chroma(_) | C::Zone { .. } | C::Effect { .. }))
        }
        Capability::LightingEffects => has(|c| matches!(c, C::Effect { .. })),
        Capability::Oled => has(|c| matches!(c, C::Oled(_))),
        Capability::SmartReel => has(|c| matches!(c, C::SmartReel)),
    };
    let connection = |c: &Connection| match c {
        Connection::Bluetooth => p.bluetooth,
        Connection::Receiver => !p.bluetooth && (p.variant == "Receiver" || p.mouse_receiver()),
    };
    let platform = |os: &Platform| match os {
        Platform::Windows => cfg!(windows),
        Platform::Macos => cfg!(target_os = "macos"),
        Platform::Linux => cfg!(target_os = "linux"),
    };
    !(t.categories.is_empty()
        && t.capabilities.is_empty()
        && t.connections.is_empty()
        && t.models.is_empty())
        && (t.platforms.is_empty() || t.platforms.iter().any(platform))
        && (t.models.is_empty()
            || t.models
                .iter()
                .any(|name| p.name.eq_ignore_ascii_case(name)))
        && (t.categories.is_empty() || t.categories.iter().any(category))
        && (t.connections.is_empty() || t.connections.iter().any(connection))
        && (t.capabilities.is_empty() || t.capabilities.iter().any(capability))
}

fn markdown_heading(line: &str) -> Option<(usize, &str)> {
    let line = line.trim();
    let count = line.bytes().take_while(|&b| b == b'#').count();
    if !(1..=6).contains(&count) {
        return None;
    }
    let tail = &line[count..];
    if !tail.starts_with(char::is_whitespace) {
        return None;
    }
    let title = tail.trim();
    let title = title.trim_end_matches('#');
    let title = if title.ends_with(char::is_whitespace) {
        title.trim_end()
    } else {
        tail.trim()
    };
    Some((count, title))
}

fn table_cells(line: &str) -> Vec<String> {
    let line = line.trim().strip_prefix('|').unwrap_or(line.trim());
    let mut cells = Vec::new();
    let mut cell = String::new();
    let mut chars = line.chars().peekable();
    let mut ended = false;
    while let Some(c) = chars.next() {
        ended = false;
        if c == '\\' && chars.peek() == Some(&'|') {
            chars.next();
            cell.push('|');
        } else if c == '|' {
            cells.push(cell.trim().to_owned());
            cell.clear();
            ended = true;
        } else {
            cell.push(c);
        }
    }
    if !ended {
        cells.push(cell.trim().to_owned());
    }
    cells
}
fn table_rule(line: &str) -> bool {
    let cells = table_cells(line);
    line.contains('|')
        && !cells.is_empty()
        && cells.iter().all(|cell| {
            let cell = cell.trim_matches(':');
            cell.len() >= 3 && cell.bytes().all(|b| b == b'-')
        })
}

fn structured_heading(ui: &mut Ui, title: &str, icon: &str) {
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(Vec2::splat(18.), eframe::egui::Sense::hover());
        let p = ui.painter();
        let c = r.center();
        let stroke = eframe::egui::Stroke::new(1.5, GREEN);
        let line = |a: (f32, f32), b: (f32, f32)| {
            p.line_segment([c + Vec2::new(a.0, a.1), c + Vec2::new(b.0, b.1)], stroke);
        };
        match icon {
            "polling" => {
                line((-7., 2.), (-3., 2.));
                line((-3., 2.), (0., -6.));
                line((0., -6.), (3., 6.));
                line((3., 6.), (7., -2.));
            }
            "download" => {
                line((0., -7.), (0., 4.));
                line((-4., 0.), (0., 4.));
                line((4., 0.), (0., 4.));
                line((-7., 7.), (7., 7.));
            }
            "code" => {
                line((-2., -5.), (-7., 0.));
                line((-7., 0.), (-2., 5.));
                line((2., -5.), (7., 0.));
                line((7., 0.), (2., 5.));
            }
            "lighting" | "sparkles" => {
                line((-7., 0.), (7., 0.));
                line((0., -7.), (0., 7.));
                line((-4., -4.), (4., 4.));
                line((-4., 4.), (4., -4.));
            }
            _ => {
                p.circle_stroke(c, 6., stroke);
                p.circle_filled(c, 2., GREEN);
            }
        }
        ui.add(
            Label::new(
                RichText::new(title)
                    .strong()
                    .size(17.)
                    .color(ui.visuals().text_color()),
            )
            .wrap(),
        );
    });
}

// Bundled entries support the archive table and code names. All other text,
// including Markdown links or embedded HTML, stays inert.
fn structured_change(ui: &mut Ui, change: &Change) {
    let mut lines = change.text.lines();
    if let (Some(header), Some(rule)) = (lines.next(), lines.next())
        && table_rule(rule)
        && table_cells(header).len() == 2
        && table_cells(rule).len() == 2
        && lines.clone().all(|line| table_cells(line).len() == 2)
    {
        for (index, line) in std::iter::once(header).chain(lines).enumerate() {
            let cells = table_cells(line);
            ui.columns(2, |columns| {
                for (col, value) in columns.iter_mut().zip(cells) {
                    let label = RichText::new(value.trim_matches('`'));
                    col.add(Label::new(if index == 0 { label.strong() } else { label }).wrap());
                }
            });
        }
        return;
    }
    let label = RichText::new(format!("• {}", change.text.replace('`', "")));
    ui.add(
        Label::new(match change.kind {
            Kind::BreakingChange => label.strong(),
            _ => label,
        })
        .wrap(),
    );
}

type Highlights<'a> =
    std::collections::BTreeMap<Vec<&'static str>, Vec<(&'a changelog::Section, &'a Change)>>;

fn highlights<'a>(doc: &'a Document, devices: &[&Product]) -> Highlights<'a> {
    let mut groups = Highlights::new();
    for section in &doc.sections {
        for change in &section.changes {
            let mut names: Vec<_> = devices
                .iter()
                .filter(|p| relevant(p, &change.targets))
                .map(|p| p.name)
                .collect();
            names.sort_unstable();
            names.dedup();
            if !names.is_empty() {
                groups.entry(names).or_default().push((section, change));
            }
        }
    }
    groups
}

fn structured_release(
    ui: &mut Ui,
    doc: &Document,
    devices: &[&Product],
    expanded: &mut bool,
    open: &mut Option<String>,
) {
    if let Some(date) = &doc.published_at {
        caption(ui, date);
    }
    if !doc.contributors.is_empty() {
        ui.label(RichText::new(tr("Thanks to our contributors")).strong());
        ui.horizontal_wrapped(|ui| {
            for name in &doc.contributors {
                let url = format!("https://github.com/{name}");
                if ui.link(format!("@{name}")).on_hover_text(&url).clicked() {
                    *open = Some(url);
                }
            }
        });
        ui.separator();
    }
    let groups = highlights(doc, devices);
    let count: usize = groups.values().map(Vec::len).sum();
    if count > 0 {
        let arrow = if *expanded { "−" } else { "+" };
        let label = format!("{arrow}  {} ({count})", tr("Relevant to your devices"));
        if ui
            .add(
                Button::new(RichText::new(label).color(GREEN))
                    .wrap()
                    .frame(false),
            )
            .clicked()
        {
            *expanded = !*expanded;
        }
        if *expanded {
            for (names, entries) in groups {
                Frame::new()
                    .fill(Color32::from_rgb(34, 43, 32))
                    .corner_radius(5)
                    .inner_margin(10)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.colored_label(GREEN, names.join(" · "));
                        let mut previous = None;
                        for (section, change) in entries {
                            if previous != Some(&section.title) {
                                structured_heading(ui, &section.title, &section.icon);
                                previous = Some(&section.title);
                            }
                            structured_change(ui, change);
                        }
                    });
            }
        }
        ui.separator();
    }
    heading(ui, tr("Full changelog"));
    for section in &doc.sections {
        ui.add_space(8.);
        structured_heading(ui, &section.title, &section.icon);
        for change in &section.changes {
            structured_change(ui, change);
        }
    }
}

fn preview_body(ui: &mut Ui, preview: &Preview) {
    let Some(body) = preview.body.as_deref() else {
        caption(ui, tr("No release notes provided."));
        return;
    };
    // The GitHub body is unsigned. Keep it separate from install controls,
    // with no remote images, links, rich HTML, downloads or command actions.
    for line in body.lines() {
        if let Some((_, title)) = markdown_heading(line) {
            ui.add(Label::new(RichText::new(title).strong()).wrap());
        } else if line.trim().is_empty() {
            ui.add_space(5.);
        } else {
            ui.add(Label::new(line).wrap());
        }
    }
}

fn release_notes(
    ui: &mut Ui,
    view: Notes,
    preview: Option<&Preview>,
    devices: &[&Product],
    expanded: &mut bool,
    open: &mut Option<String>,
) -> bool {
    let offered = matches!(view, Notes::Offered);
    heading(
        ui,
        if view == Notes::Installed {
            tr("Changelog")
        } else {
            tr("What's New")
        },
    );
    let tag = if offered {
        preview.map(|p| p.tag.as_str())
    } else {
        Some(changelog::TAG)
    };
    ScrollArea::vertical()
        .id_salt(("changelog", tag))
        .max_height((ui.ctx().content_rect().height() - 168.).clamp(48., 510.))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if let Some(tag) = tag {
                let version = tag.strip_prefix(['v', 'V']).unwrap_or(tag);
                ui.add(
                    Label::new(
                        RichText::new(format!("UnSynapsed {version}"))
                            .strong()
                            .size(21.),
                    )
                    .wrap(),
                );
            }
            if offered {
                if let Some(preview) = preview {
                    preview_body(ui, preview);
                }
            } else if let Some(doc) = changelog::current() {
                structured_release(ui, doc, devices, expanded, open);
            }
        });
    ui.separator();
    ui.horizontal_wrapped(|ui| {
        let close = primary(ui, tr("Close"), true);
        if let Some(url) = tag.and_then(changelog::release_url)
            && ui
                .link(tr("View release on GitHub"))
                .on_hover_text(&url)
                .clicked()
        {
            *open = Some(url);
        }
        close
    })
    .inner
}

impl App {
    fn restart_blocker(&self) -> Option<&'static str> {
        if self.dirty() || self.recorder.is_some() {
            Some("Save or discard your macro changes before installing.")
        } else if self.studio_dirty() {
            Some("Save or discard your lighting changes before installing.")
        } else if self.wifi.controlling_room() {
            Some("Stop Wi-Fi light overrides before installing.")
        } else if self.wifi.hue.streaming() {
            Some("Stop Hue Entertainment before installing.")
        } else if self.editor.loading
            || self.import_modal()
            || self.confirmation.is_some()
            || self.assignment_pending()
            || self.exit_after_io
            || self.pending.is_some()
            || self.edits_pending()
            || self.studio_writing()
            || self.pair.busy()
            || self.wifi.busy()
            || self.closing
        {
            Some("Wait for the current operation to finish before installing.")
        } else {
            None
        }
    }

    pub(super) fn poll_update(&mut self, ctx: &Context) {
        // Each device editor shares the main preferences. Only the visible
        // primary window may acknowledge an installed version.
        if !self.updates.startup_checked
            && self.updates.install.is_some()
            && self.devices.current.is_none()
            && self.startup == window::Startup::Normal
            && self.welcome.is_none()
            && self.load_error.is_none()
            && self.onboard.is_none()
            && !self.updates.modal()
            && self.updates.incoming.is_none()
            && self.restart_blocker().is_none()
            && ctx.input(|i| i.focused && i.viewport().minimized != Some(true))
        {
            self.updates.startup_checked = true;
            if changelog::current().is_some() && self.changelog_startup() {
                self.updates.notes = Some(Notes::AfterUpdate);
            }
        }
        if (self.page != Screen::Settings && self.updates.notes != Some(Notes::AfterUpdate))
            || self.closing
        {
            if self.updates.incoming.is_some() || self.updates.modal() {
                self.updates.cancel();
            }
            return;
        }
        if let Some(staged) = self.updates.poll() {
            if let Some(reason) = self.restart_blocker() {
                self.updates.status = reason.into();
            } else if self
                .updates
                .install
                .as_ref()
                .is_some_and(|tx| tx.send(staged).is_ok())
            {
                self.request_exit(ctx);
            } else {
                self.updates.status = "Could not schedule a restart.".into();
            }
        }
    }

    fn dismiss_notes(&mut self) {
        if self.updates.notes.take() == Some(Notes::AfterUpdate) {
            self.changelog_seen();
        }
    }

    pub(super) fn update_dialog(&mut self, ctx: &Context) {
        if let Some(view) = self.updates.notes {
            let mut expanded = self.changelog_devices_expanded();
            let mut open = None;
            let devices = self.connected_products();
            let modal = Modal::new(Id::new("release-notes")).show(ctx, |ui| {
                ui.set_width((ctx.content_rect().width() - 48.).clamp(140., 660.));
                release_notes(
                    ui,
                    view,
                    self.updates.preview.as_ref(),
                    &devices,
                    &mut expanded,
                    &mut open,
                )
            });
            if let Some(url) = open {
                self.open_website(url);
            }
            self.set_changelog_devices_expanded(expanded);
            if modal.inner || modal.should_close() {
                // Closing the preview returns to its original verified offer.
                self.dismiss_notes();
            }
            return;
        }
        let Some(offer) = &self.updates.offer else {
            return;
        };
        let downloading = self.updates.incoming.is_some();
        let blocker = self.restart_blocker();
        let mut preview = false;
        let mut yes = false;
        let mut cancel = false;
        let modal = Modal::new(Id::new("install-release")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 48.).clamp(140., 460.));
            if downloading {
                heading(ui, tr("Downloading update"));
                let fraction = self.updates.received as f32 / offer.size as f32;
                ui.add(ProgressBar::new(fraction).show_percentage().fill(GREEN));
                caption(
                    ui,
                    tr("UnSynapsed will restart after verifying the download."),
                );
                cancel = command(ui, tr("Cancel")).clicked();
                ctx.request_repaint_after(Duration::from_millis(100));
            } else {
                heading(ui, tr("Update available"));
                ui.label(trf!(
                    "Download and install UnSynapsed {0} now?",
                    offer.version
                ));
                caption(
                    ui,
                    trf!(
                        "Installed version {0}  ·  {1} MB download",
                        update::CURRENT,
                        format_args!("{:.1}", offer.size as f64 / 1_000_000.)
                    ),
                );
                if self.updates.preview.is_some() {
                    preview = command(ui, tr("What's New")).clicked();
                }
                ui.add_space(6.);
                ui.label(tr(
                    "UnSynapsed will restart. Unsaved device edits will be lost.",
                ));
                if let Some(reason) = blocker {
                    caption(ui, notice(reason));
                }
                ui.add_space(10.);
                ui.horizontal_wrapped(|ui| {
                    cancel = command(ui, tr("Not now")).clicked();
                    yes = primary(ui, tr("Yes, install and restart"), blocker.is_none());
                });
            }
        });
        if cancel || modal.should_close() {
            self.updates.cancel();
        } else if preview {
            self.updates.notes = Some(Notes::Offered);
        } else if yes {
            let offer = offer.clone();
            self.updates.run(ctx, move |send| {
                offer
                    .download(|n| {
                        send.send(Event::Progress(n))
                            .map_err(|_| anyhow::anyhow!("Canceled"))
                    })
                    .map(Event::Ready)
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui;

    #[test]
    fn release_table_syntax() {
        assert_eq!(table_cells(r"| Platform | A\|B |"), vec!["Platform", "A|B"]);
        assert_eq!(
            table_cells("Platform | Archive"),
            vec!["Platform", "Archive"]
        );
        assert!(table_rule("| :--- | ---: |"));
        assert!(!table_rule("|"));
        assert!(!table_rule("| --- | text |"));
    }

    #[test]
    fn release_heading_syntax() {
        assert_eq!(markdown_heading("  ## Changes ##"), Some((2, "Changes")));
        assert_eq!(markdown_heading("### **Fixes**"), Some((3, "**Fixes**")));
        assert_eq!(markdown_heading("#123"), None);
        assert_eq!(markdown_heading("####### Invalid"), None);
    }

    #[test]
    fn notes_require_matching_the_actual_endpoint_and_all_target_groups() {
        let products = &crate::catalog::PRODUCTS;
        let matches = |pid, t| relevant(&products[&pid], &t);
        let targets = |value| serde_json::from_value::<Targets>(value).unwrap();
        use serde_json::json;
        assert!(!matches(0xe9, Targets::default()));
        assert!(!matches(
            0xe9,
            targets(json!({"platforms":["windows","linux","macos"]}))
        ));
        let naga = || {
            targets(
                json!({"categories":["keyboards","mice"],"connections":["bluetooth"],"models":["Naga V3 Pro"]}),
            )
        };
        assert!(matches(0xe9, naga()));
        assert!(!matches(0xe7, naga()));
        assert!(!matches(0xe8, naga()));
        let receiver = || targets(json!({"connections":["receiver"]}));
        assert!(matches(0xe8, receiver()));
        assert!(!matches(0xe7, receiver()));
        assert!(!matches(0xe9, receiver()));
        assert!(!matches(0xe9, targets(json!({"models":["Naga"]}))));
        let playstation = || {
            targets(
                json!({"models":["BlackShark V3 Pro For Playstation"],"categories":["headsets"]}),
            )
        };
        assert!(matches(0x101c, playstation()));
        assert!(!matches(0x0576, playstation()));
        assert!(!matches(0x0a4e, playstation()));
        assert!(matches(
            0xf1,
            targets(json!({"categories":["mouse-docks"]}))
        ));
        assert!(matches(
            0xf1f,
            targets(json!({"categories":["rgb-controllers"]}))
        ));
        assert!(!matches(
            0xf1,
            targets(json!({"categories":["mouse-docks"],"capabilities":["smart-polling"]}))
        ));
        let preview = highlights(
            changelog::current().unwrap(),
            &[&products[&0xe9], &products[&0xe9]],
        );
        assert!(preview.keys().all(|names| names.len() == 1));
        assert!(
            preview
                .values()
                .flatten()
                .any(|(_, change)| change.text.starts_with("Naga V3 Pro"))
        );
    }

    #[test]
    fn installed_notes_and_untrusted_preview_render_offline_at_multiple_scales() {
        let ctx = Context::default();
        configure(&ctx);
        let original = Language::current();
        let preview = Preview {
            tag: "v1.2.3".into(),
            body: Some("## Notes\n[Click](file:///tmp) <img src=\"https://example.org\">".into()),
        };
        let products = &crate::catalog::PRODUCTS;
        let devices = [&products[&0xe9], &products[&0xf1], &products[&0x101c]];
        for &language in Language::ALL {
            language.activate();
            configure_fonts(&ctx);
            if language != Language::English {
                assert_ne!(tr("Relevant to your devices"), "Relevant to your devices");
            }
            for (width, scale, view) in [
                (280., 1.25, Notes::Installed),
                (620., 2., Notes::AfterUpdate),
                (280., 1.5, Notes::Offered),
            ] {
                let mut input = RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 640.))),
                    ..Default::default()
                };
                input
                    .viewports
                    .get_mut(&ViewportId::ROOT)
                    .unwrap()
                    .native_pixels_per_point = Some(scale);
                let mut open = None;
                let mut expanded = true;
                let frame = offscreen_frame(&ctx, input, |ui| {
                    ui.set_width(width);
                    assert!(!release_notes(
                        ui,
                        view,
                        Some(&preview),
                        &devices,
                        &mut expanded,
                        &mut open
                    ));
                    assert!(
                        ui.min_size().x <= width + 1.,
                        "{language:?} {width} {:?}",
                        ui.min_size()
                    );
                });
                assert!(expanded && open.is_none());
                assert!(frame.platform_output.commands.is_empty());
                assert!(
                    frame
                        .shapes
                        .iter()
                        .any(|s| matches!(&s.shape,Shape::Text(t) if t.galley.text()==tr("Close")))
                );
                for shape in &frame.shapes {
                    if let Shape::Text(t) = &shape.shape {
                        assert!(
                            t.pos.x >= -2. && t.pos.x + t.galley.size().x <= width + 2.,
                            "{language:?} at {width} and {scale}x: {} starts at {:?}, size {:?}",
                            t.galley.text(),
                            t.pos,
                            t.galley.size()
                        );
                    }
                }
                if view == Notes::Offered {
                    assert!(frame.shapes.iter().any(|s|matches!(&s.shape,Shape::Text(t) if t.galley.text().contains("file:///tmp"))));
                }
            }
        }
        original.activate();
    }

    #[test]
    fn only_an_upgrade_shows_bundled_notes_and_never_starts_a_network_task() {
        for (previous, enabled, shown) in [
            (None, true, false),
            (Some("0.2.0"), false, false),
            (Some("0.2.0"), true, true),
            (Some(update::CURRENT), true, false),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join("desktop.json");
            let saved = serde_json::json!({
                "last_changelog_version":previous,
                "show_changelog_after_updates":enabled,
                "welcome_complete":true
            });
            std::fs::write(&file, saved.to_string()).unwrap();
            let ctx = Context::default();
            let mut app = App::workspace(&ctx);
            app.test_desktop(&dir);
            let (tx, _) = mpsc::channel();
            app.updates.install = Some(tx);
            let show = |app: &mut App, focused| {
                offscreen_frame(
                    &ctx,
                    RawInput {
                        focused,
                        ..Default::default()
                    },
                    |ui| app.poll_update(ui.ctx()),
                );
            };
            show(&mut app, false);
            assert!(!app.updates.startup_checked && !app.updates.modal());
            show(&mut app, true);
            assert!(app.updates.startup_checked);
            assert_eq!(app.updates.notes == Some(Notes::AfterUpdate), shown);
            assert!(app.updates.incoming.is_none() && app.updates.offer.is_none());
            if shown {
                assert_eq!(std::fs::read_to_string(&file).unwrap(), saved.to_string());
                app.dismiss_notes();
            }
            show(&mut app, true);
            assert!(!app.updates.modal() && app.updates.incoming.is_none());
            let stored: serde_json::Value =
                serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
            assert_eq!(stored["last_changelog_version"], update::CURRENT);
        }
    }

    #[test]
    fn restart_waits_for_pairing_and_queued_device_edits() {
        let mut app = App::workspace(&Context::default());
        assert!(app.restart_blocker().is_none());
        app.exit_after_io = true;
        assert!(app.restart_blocker().is_some());
        app.exit_after_io = false;
        app.pair.open_for_connected(&[]);
        assert!(app.restart_blocker().is_some());
        app.pair = Default::default();
        assert!(app.restart_blocker().is_none());

        app.online = true;
        app.snap.slot = 1;
        app.show_device_settings();
        let before = app.p.clone();
        app.p.options.dim = !before.options.dim;
        app.queue_edit(Section::Lights, before);
        assert!(app.pending.is_none() && app.writes.in_progress());
        assert!(app.restart_blocker().is_some());
    }

    #[test]
    fn repository_click_targets_the_project_even_while_checking_for_updates() {
        for (width, busy) in [(395., false), (395., true), (690., false), (690., true)] {
            let ctx = Context::default();
            let (_tx, rx) = mpsc::channel();
            let mut updates = State {
                incoming: busy.then_some(rx),
                ..Default::default()
            };
            let mut opened = vec![];
            let mut frame = |events| {
                offscreen_frame(
                    &ctx,
                    RawInput {
                        screen_rect: Some(rect(Pos2::ZERO, 0., 0., width, 260.)),
                        events,
                        ..Default::default()
                    },
                    |ui| opened.extend(updates.card(ui, &mut true)),
                )
            };
            let pos = frame(vec![])
                .shapes
                .into_iter()
                .find_map(|shape| match shape.shape {
                    Shape::Text(t) if t.galley.text() == "View repository" => {
                        Some(t.pos + t.galley.size() * 0.5)
                    }
                    _ => None,
                })
                .expect("Clickable repository link");
            frame(vec![egui::Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                frame(vec![egui::Event::PointerButton {
                    pos,
                    pressed,
                    button: PointerButton::Primary,
                    modifiers: Modifiers::NONE,
                }]);
            }
            assert_eq!(
                opened,
                ["https://github.com/remesis/UnSynapsed"],
                "width={width} busy={busy} pos={pos:?}"
            );
            assert_eq!(updates.incoming.is_some(), busy);
        }
    }
}
