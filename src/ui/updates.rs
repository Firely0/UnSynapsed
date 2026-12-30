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
    // The foreground editor cannot know whether another workspace can exit.
    // Window owns the final decision, including any failed device cleanup.
    pub(super) staged: Option<Staged>,
    incoming: Option<Receiver<Event>>,
    offer: Option<Offer>,
    received: u64,
    notes: Option<Notes>,
    preview: Option<Preview>,
    startup_checked: bool,
    waiting_for_reveal: bool,
    status: String,
    #[cfg(test)]
    tasks_started: usize,
}

impl State {
    pub(super) fn hiding_window(&mut self) {
        // The viewport can continue to report focus in the same frame as
        // the hide command. No modal may take over the first tray action.
        self.waiting_for_reveal = !self.startup_checked;
    }

    fn foreground(&mut self, ctx: &Context) -> bool {
        ctx.input(|i| {
            // eframe updates raw focus during logic-only tray ticks. The
            // processed input can still describe the previous painted frame.
            let visible = i.raw.focused
                && i.viewport().focused != Some(false)
                && i.viewport().visible() != Some(false);
            if !visible {
                self.waiting_for_reveal = false;
            }
            visible && !self.waiting_for_reveal && !i.viewport().close_requested()
        })
    }

    pub(super) fn modal(&self) -> bool {
        self.offer.is_some() || self.notes.is_some()
    }

    fn run(
        &mut self,
        ctx: &Context,
        task: impl FnOnce(&Sender<Event>) -> anyhow::Result<Event> + Send + 'static,
    ) {
        #[cfg(test)]
        {
            self.tasks_started += 1;
        }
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
        self.staged = None;
        self.incoming = None;
        self.offer = None;
        self.notes = None;
        self.status.clear();
    }

    pub(super) fn finalize_install(&mut self, allow: bool) -> bool {
        let Some(staged) = self.staged.take() else {
            return true;
        };
        if allow
            && self
                .install
                .as_ref()
                .is_some_and(|tx| tx.send(staged).is_ok())
        {
            return true;
        }
        // Dropping the staged file here is final. A later ordinary exit must
        // never pick up an update from a failed or canceled attempt.
        self.status = "Could not schedule a restart.".into();
        false
    }

    fn poll(&mut self) -> Option<Staged> {
        // Let someone finish reading installed notes during a manual check.
        // Leave the reply queued until it has a separate surface to show on.
        if self.notes.is_some() {
            return None;
        }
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
                if changelog::current().is_some() && command(ui, tr("Changelog")).clicked() {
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

fn targets_devices_here(t: &Targets) -> bool {
    let platform = |os: &Platform| match os {
        Platform::Windows => cfg!(windows),
        Platform::Macos => cfg!(target_os = "macos"),
        Platform::Linux => cfg!(target_os = "linux"),
    };
    !(t.categories.is_empty()
        && t.capabilities.is_empty()
        && t.connections.is_empty()
        && t.models.is_empty()
        && t.pids.is_empty())
        && (t.platforms.is_empty() || t.platforms.iter().any(platform))
}

// A target matches one actual connected catalog entry. Do not combine a
// capability from one endpoint with a transport or model from another.
fn relevant(p: &Product, t: &Targets) -> bool {
    use crate::catalog::{Control as C, scenes};
    let has = |f: fn(&C) -> bool| p.controls.iter().any(f);
    let category = |c: &Category| match c {
        Category::Mice => p.family == "Mouse",
        Category::Keyboards => p.family == "Keyboard",
        Category::Keypads => p.family == "Keypad",
        Category::Gamepads => p.family == "Gamepad",
        Category::Headsets => p.family == "Audio" && crate::catalog::restore::headset(p.pid),
        Category::MouseDocks => p.family == "Accessory" && p.name.starts_with("Mouse Dock "),
        Category::MouseMats => p.family == "Mouse mat",
        Category::RgbControllers => p.family == "Argb controller",
        Category::Accessories => p.family == "Accessory",
    };
    let capability = |cap: &Capability| match cap {
        Capability::PollingRate => p.controls.iter().any(|c| c.polling_control()),
        Capability::HighPollingRate => p
            .controls
            .iter()
            .any(|c| c.polling_control() && c.rates_for(p.pid).iter().any(|&rate| rate > 1000)),
        Capability::SmartPolling => p.switching(),
        Capability::Dpi => has(|c| matches!(c, C::Dpi { .. })),
        Capability::SensitivityStages => {
            has(|c| matches!(c, C::Stages { .. })) || crate::catalog::local_stages(p.pid)
        }
        Capability::OnTheFlySensitivity => App::software_fly_card_available(p),
        Capability::SensitivityClutch => App::software_clutch_card_available(p),
        Capability::ButtonMapping => p.can_assign(),
        Capability::LinkedOnboardSlots => {
            // A dock by itself does not establish which mouse is awake.
            !p.bluetooth
                && ((p.dedicated() && p.family == "Mouse")
                    || crate::catalog::onboard::spec(p.pid).is_some_and(|s| s.slots > 1))
        }
        Capability::WaylandGameInput => crate::game_keys::wayland_usb_game_input(p),
        Capability::MultimediaRow => {
            cfg!(any(windows, target_os = "linux"))
                && crate::product::function_row::software_media(p)
        }
        Capability::SnapTap => {
            crate::catalog::onboard::actuation::priority::Feature::Tap.available(p.pid)
                || App::software_snap_tap_available(p)
        }
        Capability::SoftwareSnapTap => App::software_snap_tap_available(p),
        // Match the editor's candidate routes. A live session still needs
        // its own zone, power listener and connection checks.
        Capability::StudioLighting => p.dedicated() || scenes::candidate(p.pid),
        Capability::GameLighting => p.dedicated() || scenes::game_candidate(p.pid),
        Capability::AmbientLighting => p.dedicated() || scenes::ambient_candidate(p.pid),
        Capability::SleepLighting => {
            cfg!(any(windows, target_os = "macos")) && scenes::adaptive::idle_range(p.pid).is_some()
        }
        Capability::RgbLighting => {
            has(|c| matches!(c, C::Chroma(_) | C::Zone { .. } | C::Effect { .. }))
        }
        Capability::LightingEffects => has(|c| matches!(c, C::Effect { .. })),
        Capability::Brightness => has(|c| matches!(c, C::Brightness { .. })),
        Capability::IdleLighting => scenes::adaptive::idle_range(p.pid).is_some(),
        Capability::SmartDimming => {
            has(|c| matches!(c, C::SmartDimming))
                || crate::catalog::scenes::adaptive::unofficial_dimming(p.pid)
        }
        Capability::Battery => p.battery_control().is_some(),
        Capability::Oled => has(|c| matches!(c, C::Oled(_))),
        Capability::ScrollWheel => has(|c| matches!(c, C::Scroll(_) | C::FreeSpin | C::SmartReel)),
        Capability::SmartReel => has(|c| matches!(c, C::SmartReel)),
        Capability::Calibration => {
            has(|c| matches!(c, C::Surface | C::SurfaceTracking | C::Tracking))
        }
    };
    let connection = |c: &Connection| match c {
        // A Main entry may be a radio-only device. Use only routes with
        // positive cable evidence. Authors can name other exact PIDs.
        Connection::Wired => {
            !p.bluetooth
                && (p.variant == "USB"
                    || (p.variant == "Main"
                        && crate::catalog::gaming::hybrid::test_connection(p.pid))
                    || crate::routes::ROUTES.iter().any(|route| {
                        route.pid == p.pid && route.connection == crate::routes::Connection::Cable
                    }))
        }
        Connection::Bluetooth => p.bluetooth,
        Connection::Receiver => !p.bluetooth && (p.variant == "Receiver" || p.mouse_receiver()),
    };
    targets_devices_here(t)
        && (t.pids.is_empty() || t.pids.iter().any(|id| id.0 == p.pid))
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

// Match each authored change once. Both the summary and the full notes
// borrow the same entries, including the exact connected-device matches.
struct ReleaseEntry<'a> {
    change: &'a Change,
    devices: Vec<&'static str>,
}

struct ReleaseSection<'a> {
    section: &'a changelog::Section,
    entries: Vec<ReleaseEntry<'a>>,
}

fn release_sections<'a>(doc: &'a Document, devices: &[&Product]) -> Vec<ReleaseSection<'a>> {
    doc.sections
        .iter()
        .map(|section| ReleaseSection {
            section,
            entries: section
                .changes
                .iter()
                .map(|change| {
                    let mut names: Vec<_> = devices
                        .iter()
                        .filter(|p| relevant(p, &change.targets))
                        .map(|p| p.name)
                        .collect();
                    names.sort_unstable();
                    names.dedup();
                    ReleaseEntry {
                        change,
                        devices: names,
                    }
                })
                .collect(),
        })
        .collect()
}

// Group related, explicitly targeted capabilities without guessing from prose.
// A change spanning unrelated capabilities (or only PIDs/models) keeps its
// authored section. This affects presentation only, never target eligibility.
fn feature_heading(capability: &Capability) -> (&'static str, &'static str) {
    match capability {
        Capability::SmartPolling => ("Smart Polling", "polling"),
        Capability::PollingRate | Capability::HighPollingRate => ("Polling Rate", "polling"),
        Capability::Dpi
        | Capability::SensitivityStages
        | Capability::OnTheFlySensitivity
        | Capability::SensitivityClutch => ("Sensitivity & DPI", "polling"),
        Capability::SnapTap | Capability::SoftwareSnapTap => ("Snap Tap", "sparkles"),
        Capability::StudioLighting => ("Lighting Studio", "lighting"),
        Capability::GameLighting => ("Game Lighting", "lighting"),
        Capability::AmbientLighting => ("Ambient Lighting", "lighting"),
        Capability::SleepLighting | Capability::IdleLighting => ("Lighting & Power", "lighting"),
        Capability::RgbLighting | Capability::LightingEffects => ("RGB Lighting", "lighting"),
        Capability::Brightness | Capability::SmartDimming => ("Brightness & Dimming", "lighting"),
        Capability::SmartReel => ("Smart-Reel", "polling"),
        Capability::ScrollWheel => ("Scroll Wheel", "polling"),
        Capability::ButtonMapping | Capability::WaylandGameInput => ("Button Mapping", "code"),
        Capability::LinkedOnboardSlots => ("Linked Games", "code"),
        Capability::MultimediaRow => ("Multimedia Keys", "code"),
        Capability::Battery => ("Battery", "sparkles"),
        Capability::Oled => ("OLED", "sparkles"),
        Capability::Calibration => ("Calibration", "polling"),
    }
}

fn summary_heading<'a>(section: &'a changelog::Section, change: &Change) -> (&'a str, &'a str) {
    let capabilities = &change.targets.capabilities;
    if let Some(first) = capabilities.first() {
        let feature = feature_heading(first);
        if capabilities
            .iter()
            .all(|cap| feature_heading(cap) == feature)
        {
            return feature;
        }
    }
    // Section IDs survive copy edits. Use them only for display,
    // never to infer a match or promote a device capability.
    match section.id.as_str() {
        "ambient" => ("Ambient Lighting", "lighting"),
        "lighting-studio" => ("Lighting Studio", "lighting"),
        _ => (&section.title, &section.icon),
    }
}

fn summary_priority(title: &str) -> usize {
    [
        "Sensitivity & DPI",
        "Polling Rate",
        "Smart Polling",
        "Gaming Mode",
        "Snap Tap",
        "Button Mapping",
        "Linked Games",
        "Multimedia Keys",
        "Scroll Wheel",
        "Smart-Reel",
        "Lighting Studio",
        "Game Lighting",
        "Ambient Lighting",
        "RGB Lighting",
        "Brightness & Dimming",
        "Lighting & Power",
        "Docks & Receivers",
        "Calibration",
        "Battery",
        "OLED",
        "Audio & Haptics",
    ]
    .iter()
    .position(|name| title.eq_ignore_ascii_case(name))
    .unwrap_or(usize::MAX)
}

struct DeviceGroup<'a> {
    names: &'a [&'static str],
    changes: Vec<&'a Change>,
}

struct SummaryGroup<'a> {
    title: &'a str,
    icon: &'a str,
    devices: Vec<DeviceGroup<'a>>,
}

fn summary_groups<'a>(sections: &'a [ReleaseSection<'_>]) -> Vec<SummaryGroup<'a>> {
    let mut groups: Vec<SummaryGroup<'a>> = Vec::new();
    for section in sections {
        for entry in &section.entries {
            if entry.devices.is_empty() {
                continue;
            }
            let (title, icon) = summary_heading(section.section, entry.change);
            let index = groups
                .iter()
                .position(|g| g.title.eq_ignore_ascii_case(title))
                .unwrap_or_else(|| {
                    groups.push(SummaryGroup {
                        title,
                        icon,
                        devices: Vec::new(),
                    });
                    groups.len() - 1
                });
            let devices = &mut groups[index].devices;
            if let Some(group) = devices
                .iter_mut()
                .find(|g| g.names == entry.devices.as_slice())
            {
                group.changes.push(entry.change);
            } else {
                devices.push(DeviceGroup {
                    names: &entry.devices,
                    changes: vec![entry.change],
                });
            }
        }
    }
    // Stable sorting keeps unrecognized headings and the authored entries
    // in their original relative order.
    groups.sort_by_key(|group| summary_priority(group.title));
    groups
}

const DEVICE_NOTE_FILL: Color32 = Color32::from_rgb(34, 43, 32);

fn device_names(ui: &mut Ui, names: &[&str]) {
    ui.add(Label::new(RichText::new(names.join(" · ")).color(GREEN)).wrap());
}

// Ordinary entries stay compact; only caution-worthy types get an extra label.
// The kind remains available to the JSON author and validation tools.
fn release_change(ui: &mut Ui, change: &Change) {
    let caution = match change.kind {
        Kind::BreakingChange => Some("Breaking change"),
        Kind::Compatibility => Some("Compatibility"),
        _ => None,
    };
    if let Some(label) = caution {
        ui.add(Label::new(RichText::new(tr(label)).strong().color(SOFT)).wrap());
    }
    structured_change(ui, change);
}

fn relevant_summary(ui: &mut Ui, sections: &[ReleaseSection<'_>], expanded: &mut bool) {
    let count = sections
        .iter()
        .flat_map(|section| &section.entries)
        .filter(|entry| !entry.devices.is_empty())
        .count();
    if count == 0 {
        return;
    }
    let arrow = if *expanded { "▾" } else { "▸" };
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
        for group in summary_groups(sections) {
            Frame::new()
                .fill(DEVICE_NOTE_FILL)
                .corner_radius(5)
                .inner_margin(10)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 4.;
                    structured_heading(ui, tr(group.title), group.icon);
                    for (index, devices) in group.devices.iter().enumerate() {
                        if index != 0 {
                            ui.separator();
                        }
                        device_names(ui, devices.names);
                        for change in &devices.changes {
                            release_change(ui, change);
                        }
                    }
                });
            ui.add_space(4.);
        }
    }
    ui.separator();
}

// Preserve authored order. Consecutive entries for the same connected devices
// share a highlight card; general notes cannot be swallowed by a device card.
fn full_section(ui: &mut Ui, section: &ReleaseSection<'_>) {
    structured_heading(ui, &section.section.title, &section.section.icon);
    let mut entries = section.entries.as_slice();
    while let Some((first, rest)) = entries.split_first() {
        if first.devices.is_empty() {
            release_change(ui, first.change);
            entries = rest;
            continue;
        }
        let count = 1 + rest
            .iter()
            .take_while(|entry| entry.devices == first.devices)
            .count();
        Frame::new()
            .fill(DEVICE_NOTE_FILL)
            .corner_radius(5)
            .inner_margin(8)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                device_names(ui, &first.devices);
                for entry in &entries[..count] {
                    release_change(ui, entry.change);
                }
            });
        entries = &entries[count..];
    }
}

fn contributor_heart(ui: &mut Ui) {
    // Draw the original green heart independently of the selected font.
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(18.), Sense::hover());
    let c = rect.center();
    let points = [
        (0., -3.),
        (-3., -7.),
        (-6., -7.),
        (-8., -4.),
        (-8., -1.),
        (-6., 2.),
        (0., 7.),
        (6., 2.),
        (8., -1.),
        (8., -4.),
        (6., -7.),
        (3., -7.),
        (0., -3.),
    ];
    ui.painter().add(Shape::line(
        points.into_iter().map(|(x, y)| c + vec2(x, y)).collect(),
        Stroke::new(1.5, GREEN),
    ));
}

fn structured_release(ui: &mut Ui, doc: &Document, devices: &[&Product], expanded: &mut bool) {
    if !doc.contributors.is_empty() {
        ui.horizontal(|ui| {
            contributor_heart(ui);
            ui.add(Label::new(RichText::new(tr("Thanks to our contributors")).strong()).wrap());
        });
        ui.horizontal_wrapped(|ui| {
            for name in &doc.contributors {
                ui.label(RichText::new(format!("@{name}")).color(GREEN));
            }
        });
        ui.separator();
    }
    let sections = release_sections(doc, devices);
    relevant_summary(ui, &sections, expanded);
    heading(ui, tr("Full changelog"));
    for section in &sections {
        Frame::new()
            .fill(ui.visuals().faint_bg_color)
            .corner_radius(5)
            .inner_margin(10)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 4.;
                full_section(ui, section);
            });
        ui.add_space(6.);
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

// The release date belongs to the validated bundled document, not the
// system clock or a remote preview. Wrap only when the header is narrow.
fn release_header(ui: &mut Ui, artwork: &art::Artwork, version: &str, date: Option<&str>) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(44.), Sense::hover());
        artwork.draw(ui, "home", rect);
        ui.vertical(|ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 10.;
                ui.add(
                    Label::new(
                        RichText::new(format!("UnSynapsed {version}"))
                            .strong()
                            .size(21.),
                    )
                    .wrap(),
                );
                if let Some(date) = date {
                    caption(ui, date);
                }
            });
        });
    });
}

fn release_notes(
    ui: &mut Ui,
    view: Notes,
    preview: Option<&Preview>,
    devices: &[&Product],
    expanded: &mut bool,
    open: &mut Option<String>,
    artwork: &art::Artwork,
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
    if offered {
        caption(ui, tr("Release notes from GitHub are unsigned."));
    }
    let tag = if offered {
        preview.map(|p| p.tag.as_str())
    } else {
        Some(changelog::TAG)
    };
    let doc = if offered { None } else { changelog::current() };
    ScrollArea::vertical()
        .id_salt(("changelog", tag))
        .max_height((ui.ctx().content_rect().height() - 168.).clamp(48., 510.))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if let Some(tag) = tag {
                let version = tag.strip_prefix(['v', 'V']).unwrap_or(tag);
                release_header(
                    ui,
                    artwork,
                    version,
                    doc.and_then(|doc| doc.published_at.as_deref()),
                );
            }
            if offered {
                if let Some(preview) = preview {
                    preview_body(ui, preview);
                }
            } else if let Some(doc) = doc {
                structured_release(ui, doc, devices, expanded);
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
    pub(super) fn restart_blocker(&self) -> Option<&'static str> {
        if self.dirty() || self.recorder.is_some() {
            Some("Save or discard your macro changes before installing.")
        } else if self.studio_dirty() || self.animation_dirty() {
            Some("Save or discard your lighting changes before installing.")
        } else if self.game_library_pending() {
            Some("Wait for the animation library to finish.")
        } else if self.audio_route.active() || self.audio_route.writing() {
            Some("Stop system audio before installing.")
        } else if self.wifi.controlling_room() {
            Some("Stop Wi-Fi light overrides before installing.")
        } else if self.wifi.hue.streaming() {
            Some("Stop Hue Entertainment before installing.")
        } else if self.editor.loading
            || self.import_modal()
            || self.confirmation.is_some()
            || self.assignment_pending()
            || self.exit_after_io
            || self.close_after_edits
            || self.onboard.is_some()
            || self.pending.is_some()
            || self.edits_pending()
            || self.studio_writing()
            || self.backup_writing()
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
            && self.updates.foreground(ctx)
            && self.updates.install.is_some()
            && self.devices.current.is_none()
            && !self.devices.desktop_unavailable
            && self.startup == window::Startup::Normal
            && self.welcome.is_none()
            && self.load_error.is_none()
            && self.desk.message.is_none()
            && !self.updates.modal()
            && self.updates.incoming.is_none()
            && self.restart_blocker().is_none()
        {
            self.updates.startup_checked = true;
            if changelog::current().is_some() && self.changelog_startup() {
                self.updates.notes = Some(Notes::AfterUpdate);
            }
        }
        if (self.page != Screen::AboutSettings && self.updates.notes != Some(Notes::AfterUpdate))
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
            } else if self.updates.install.is_some() {
                self.request_exit(ctx);
                if self.closing {
                    self.updates.staged = Some(staged);
                } else {
                    self.exit_after_io = false;
                    self.updates.status = "Could not schedule a restart.".into();
                }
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
            let mut expanded = self.window_options().changelog_devices_expanded;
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
                    &self.artwork,
                )
            });
            if let Some(url) = open {
                self.open_website(url);
            }
            if expanded != self.window_options().changelog_devices_expanded {
                self.request_window_option(|options| options.changelog_devices_expanded = expanded);
            }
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
    fn manual_notes_follow_the_about_settings_tab() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        app.updates.startup_checked = true;
        app.updates.notes = Some(Notes::Installed);
        app.page = Screen::AboutSettings;
        offscreen_frame(&ctx, RawInput::default(), |ui| app.poll_update(ui.ctx()));
        assert!(app.updates.notes == Some(Notes::Installed));
        app.page = Screen::LightingSettings;
        offscreen_frame(&ctx, RawInput::default(), |ui| app.poll_update(ui.ctx()));
        assert!(!app.updates.modal());
        assert_eq!(app.updates.tasks_started, 0);
    }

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
        let radio = || targets(json!({"connections":["wireless"]}));
        assert!(matches(0xe8, radio()));
        assert!(!matches(0xe9, radio()));
        assert!(matches(0xb4, radio())); // Radio-only Main entry.
        assert!(!matches(0xb4, targets(json!({"connections":["wired"]}))));
        let keyboard = || {
            targets(json!({
                "models":["BlackWidow V4 Pro 75%"],
                "connections":["wired","receiver"]
            }))
        };
        assert!(matches(0x02b3, keyboard()));
        assert!(matches(0x02b4, keyboard()));
        assert!(!matches(0x02b5, keyboard()));
        let precise = || targets(json!({"pids":["02B3","02b4"]}));
        assert!(matches(0x02b3, precise()) && matches(0x02b4, precise()));
        assert!(!matches(0x02b5, precise()));
        assert!(!matches(
            0x02b3,
            targets(json!({"pids":["02B3"],"connections":["receiver"]}))
        ));
        assert!(!matches(
            0x02b3,
            targets(json!({"models":["BlackWidow V4 Pro"]}))
        ));
        assert!(matches(
            0x028d,
            targets(json!({"models":["blackwidow v4 pro"]}))
        ));
        assert!(!matches(0xe9, targets(json!({"models":["Naga"]}))));
        let playstation = || {
            targets(
                json!({"models":["BlackShark V3 Pro For Playstation"],"categories":["headsets"]}),
            )
        };
        assert!(matches(0x101c, playstation()));
        assert!(!matches(0x0576, playstation()));
        assert!(!matches(0x0a4e, playstation()));
        assert!(!matches(
            0x0524,
            targets(json!({"categories":["headsets"]}))
        ));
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
        // This release includes a receiver-specific Naga change. Later
        // releases can cover other devices without changing this fixture.
        let notes: Document =
            serde_json::from_slice(include_bytes!("../../assets/changelog/v0.4.0.json")).unwrap();
        let preview = release_sections(&notes, &[&products[&0xe8], &products[&0xe8]]);
        assert!(
            preview
                .iter()
                .flat_map(|s| &s.entries)
                .all(|entry| entry.devices.len() <= 1)
        );
        assert!(preview.iter().flat_map(|s| &s.entries).any(|entry| {
            !entry.devices.is_empty() && entry.change.text.starts_with("Naga V3 Pro")
        }));
        let bluetooth = release_sections(&notes, &[&products[&0xe9]]);
        assert!(
            bluetooth
                .iter()
                .flat_map(|s| &s.entries)
                .all(|entry| entry.devices.is_empty())
        );
    }

    #[test]
    fn each_device_highlight_has_a_matching_catalog_connection() {
        let notes = changelog::current().expect("bundled release notes");
        for change in notes.sections.iter().flat_map(|section| &section.changes) {
            if targets_devices_here(&change.targets) {
                assert!(
                    crate::catalog::PRODUCTS
                        .values()
                        .any(|p| relevant(p, &change.targets)),
                    "No connection matches this change on this platform: {}",
                    change.text
                );
            }
        }
    }

    #[test]
    fn release_sections_keep_each_change_once_with_local_device_tags() {
        let doc: Document =
            serde_json::from_slice(include_bytes!("../../assets/changelog/v0.5.0.json")).unwrap();
        let products = &crate::catalog::PRODUCTS;
        let connected = [
            &products[&0xe8],
            &products[&0xe8],
            &products[&0x02b3],
            &products[&0x0f1f],
        ];
        let view = release_sections(&doc, &connected);
        assert_eq!(view.len(), doc.sections.len());
        for (display, source) in view.iter().zip(&doc.sections) {
            assert!(std::ptr::eq(display.section, source));
            assert_eq!(display.entries.len(), source.changes.len());
            for (entry, change) in display.entries.iter().zip(&source.changes) {
                assert!(std::ptr::eq(entry.change, change));
                let mut expected: Vec<_> = connected
                    .iter()
                    .filter(|p| relevant(p, &change.targets))
                    .map(|p| p.name)
                    .collect();
                expected.sort_unstable();
                expected.dedup();
                assert_eq!(entry.devices, expected);
            }
        }
        assert!(
            view.iter()
                .flat_map(|s| &s.entries)
                .any(|e| !e.devices.is_empty())
        );
        let grouped = summary_groups(&view);
        let displayed: Vec<_> = grouped
            .iter()
            .flat_map(|group| &group.devices)
            .flat_map(|devices| &devices.changes)
            .copied()
            .collect();
        for entry in view.iter().flat_map(|section| &section.entries) {
            assert_eq!(
                displayed
                    .iter()
                    .filter(|&&change| std::ptr::eq(change, entry.change))
                    .count(),
                usize::from(!entry.devices.is_empty())
            );
        }
        let offline = release_sections(&doc, &[]);
        assert!(
            offline
                .iter()
                .flat_map(|s| &s.entries)
                .all(|e| e.devices.is_empty())
        );
        assert_eq!(
            offline.iter().map(|s| s.entries.len()).sum::<usize>(),
            doc.sections.iter().map(|s| s.changes.len()).sum::<usize>()
        );
    }

    #[test]
    fn release_view_keeps_full_highlights_when_summary_is_closed() {
        let doc: Document = serde_json::from_value(serde_json::json!({
            "schema_version": 1,
            "version": "1.2.3",
            "sections": [{
                "id": "lighting",
                "title": "Lighting changes",
                "icon": "lighting",
                "changes": [
                    {"text": "Mouse fix.", "type": "bug-fix", "targets": {"pids": ["00E8"]}},
                    {"text": "Keyboard fix.", "type": "bug-fix", "targets": {"pids": ["02B3"]}},
                    {"text": "General improvement.", "type": "improvement"}
                ]
            }]
        }))
        .unwrap();
        let products = &crate::catalog::PRODUCTS;
        let devices = [&products[&0xe8], &products[&0xe8], &products[&0x02b3]];
        let ctx = Context::default();
        configure(&ctx);
        for mut expanded in [true, false] {
            let frame = offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(620., 1000.))),
                    ..Default::default()
                },
                |ui| structured_release(ui, &doc, &devices, &mut expanded),
            );
            let count = |label: &str| {
                frame
                    .shapes
                    .iter()
                    .filter(|s| matches!(&s.shape, Shape::Text(t) if t.galley.text() == label))
                    .count()
            };
            for label in ["Lighting changes", "• Mouse fix.", "• Keyboard fix."] {
                assert_eq!(count(label), 1 + usize::from(expanded), "{label}");
            }
            assert_eq!(count("• General improvement."), 1);
            for product in [&products[&0xe8], &products[&0x02b3]] {
                assert_eq!(count(product.name), 1 + usize::from(expanded));
            }
            assert_eq!(count(tr("Bug fix")), 0);
            assert_eq!(count(tr("Improvement")), 0);
            assert!(frame.shapes.iter().any(|s| {
                matches!(&s.shape, Shape::Rect(rect) if rect.fill == DEVICE_NOTE_FILL)
            }));
            assert!(frame.platform_output.commands.is_empty());
        }
    }

    #[test]
    fn summary_groups_features_before_exact_device_sets() {
        let doc: Document = serde_json::from_value(serde_json::json!({
            "schema_version": 1,
            "version": "1.2.3",
            "sections": [
                {"id": "first", "title": "Input controls", "icon": "code", "changes": [
                    {"text": "A.", "type": "bug-fix", "targets": {"capabilities": ["dpi"]}},
                    {"text": "B.", "type": "bug-fix", "targets": {"capabilities": ["dpi"]}},
                    {"text": "C.", "type": "bug-fix", "targets": {"capabilities": ["dpi", "brightness"]}},
                    {"text": "D.", "type": "information"}
                ]},
                {"id": "second", "title": "Mouse controls", "icon": "polling", "changes": [
                    {"text": "E.", "type": "improvement", "targets": {"capabilities": ["sensitivity-stages"]}},
                    {"text": "F.", "type": "bug-fix", "targets": {"capabilities": ["dpi"]}}
                ]}
            ]
        }))
        .unwrap();
        let sections = vec![
            ReleaseSection {
                section: &doc.sections[0],
                entries: doc.sections[0]
                    .changes
                    .iter()
                    .zip([
                        vec!["Mouse A", "Mouse B"],
                        vec!["Mouse B"],
                        vec!["Mouse A"],
                        vec![],
                    ])
                    .map(|(change, devices)| ReleaseEntry { change, devices })
                    .collect(),
            },
            ReleaseSection {
                section: &doc.sections[1],
                entries: doc.sections[1]
                    .changes
                    .iter()
                    .zip([vec!["Mouse A", "Mouse B"], vec!["Mouse B"]])
                    .map(|(change, devices)| ReleaseEntry { change, devices })
                    .collect(),
            },
        ];
        let groups = summary_groups(&sections);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].title, "Sensitivity & DPI");
        assert_eq!(groups[0].devices.len(), 2);
        assert_eq!(groups[0].devices[0].names, ["Mouse A", "Mouse B"]);
        assert_eq!(groups[0].devices[1].names, ["Mouse B"]);
        let texts = |group: &DeviceGroup<'_>| {
            group
                .changes
                .iter()
                .map(|c| c.text.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(texts(&groups[0].devices[0]), ["A.", "E."]);
        assert_eq!(texts(&groups[0].devices[1]), ["B.", "F."]);
        assert_eq!(groups[1].title, "Input controls");
        assert_eq!(texts(&groups[1].devices[0]), ["C."]);
    }

    #[test]
    fn summary_uses_stable_section_ids_and_orders_feature_groups() {
        let doc: Document = serde_json::from_value(serde_json::json!({
            "schema_version": 1,
            "version": "1.2.3",
            "sections": [
                {"id": "ambient", "title": "Ambient lighting and display selection", "icon": "lighting", "changes": [
                    {"text": "A.", "type": "bug-fix", "targets": {"capabilities": ["ambient-lighting"]}},
                    {"text": "B.", "type": "bug-fix", "targets": {"pids": ["0F1F"]}}
                ]},
                {"id": "polling", "title": "Polling Rate", "icon": "polling", "changes": [
                    {"text": "C.", "type": "bug-fix", "targets": {"capabilities": ["polling-rate"]}}
                ]},
                {"id": "dpi", "title": "Sensitivity & DPI", "icon": "polling", "changes": [
                    {"text": "D.", "type": "bug-fix", "targets": {"capabilities": ["dpi"]}}
                ]},
                {"id": "lighting-studio", "title": "Gamer Room and Studio", "icon": "lighting", "changes": [
                    {"text": "E.", "type": "bug-fix", "targets": {"pids": ["0F1F"]}}
                ]}
            ]
        }))
        .unwrap();
        let sections: Vec<_> = doc
            .sections
            .iter()
            .map(|section| ReleaseSection {
                section,
                entries: section
                    .changes
                    .iter()
                    .map(|change| ReleaseEntry {
                        change,
                        devices: vec!["Device A"],
                    })
                    .collect(),
            })
            .collect();
        let groups = summary_groups(&sections);
        assert_eq!(
            groups.iter().map(|g| g.title).collect::<Vec<_>>(),
            [
                "Sensitivity & DPI",
                "Polling Rate",
                "Lighting Studio",
                "Ambient Lighting"
            ]
        );
        assert_eq!(groups[3].devices.len(), 1);
        assert_eq!(groups[3].devices[0].changes.len(), 2);
        assert!(std::ptr::eq(
            groups[3].devices[0].changes[1],
            &doc.sections[0].changes[1]
        ));
    }

    #[test]
    fn release_header_shows_date_beside_version_when_space_allows() {
        let ctx = Context::default();
        configure(&ctx);
        let artwork = art::Artwork::load(&ctx);
        for width in [280., 620.] {
            let frame = offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 240.))),
                    ..Default::default()
                },
                |ui| release_header(ui, &artwork, "1.2.3", Some("2026-12-27")),
            );
            let version = text_position(&frame, "UnSynapsed 1.2.3");
            let date = text_position(&frame, "2026-12-27");
            assert!(date.x <= width);
            if width == 620. {
                assert!(date.x > version.x);
                assert!((date.y - version.y).abs() < 12.);
            }
        }
        let frame = offscreen_frame(&ctx, RawInput::default(), |ui| {
            release_header(ui, &artwork, "1.2.3", None);
        });
        assert!(
            !frame
                .shapes
                .iter()
                .any(|s| { matches!(&s.shape, Shape::Text(t) if t.galley.text() == "2026-12-27") })
        );
    }

    #[test]
    fn feature_highlights_use_the_specific_connection_and_playback_mode() {
        let matches = |pid, capability| {
            let targets = Targets {
                capabilities: vec![capability],
                ..Targets::default()
            };
            relevant(&crate::catalog::PRODUCTS[&pid], &targets)
        };
        for feature in [Capability::StudioLighting, Capability::AmbientLighting] {
            assert!(!matches(0xe9, feature));
        }
        for pid in [0xe7, 0xe8, 0x00a7, 0x0290] {
            assert!(matches(pid, Capability::LinkedOnboardSlots));
        }
        for pid in [0xe9, 0x00f1, 0x0096] {
            assert!(!matches(pid, Capability::LinkedOnboardSlots));
        }
        assert_eq!(
            matches(0x010d, Capability::WaylandGameInput),
            cfg!(target_os = "linux")
        );
        assert!(!matches(0x02d6, Capability::WaylandGameInput));
        assert_eq!(
            matches(0x02b7, Capability::MultimediaRow),
            cfg!(any(windows, target_os = "linux"))
        );
        assert!(!matches(0x02c6, Capability::MultimediaRow));
        assert!(matches(0x007e, Capability::IdleLighting));
        assert!(matches(0x00af, Capability::IdleLighting));
        assert!(!matches(0x00b1, Capability::IdleLighting));
        assert!(matches(0xe8, Capability::AmbientLighting));
        assert!(matches(0x0568, Capability::AmbientLighting));
        assert!(!matches(0x0568, Capability::SleepLighting));
        assert!(matches(0x055a, Capability::StudioLighting));
        assert!(matches(0x00e8, Capability::GameLighting));
        assert!(matches(0x0568, Capability::GameLighting));
        assert!(!matches(0x0567, Capability::GameLighting));
        assert!(!matches(0x0572, Capability::GameLighting));
        assert!(!matches(0x055a, Capability::AmbientLighting));
        assert!(matches(0x0f2c, Capability::AmbientLighting));
        assert!(!matches(0x0f2d, Capability::AmbientLighting));
        assert!(matches(0x02d1, Capability::SnapTap));
        assert!(!matches(0x02d1, Capability::SoftwareSnapTap));
        assert_eq!(
            matches(0x0228, Capability::SoftwareSnapTap),
            App::software_snap_tap_available(&crate::catalog::PRODUCTS[&0x0228])
        );
        assert_eq!(
            matches(0x0228, Capability::SleepLighting),
            cfg!(any(windows, target_os = "macos"))
        );
    }

    #[test]
    fn installed_notes_and_untrusted_preview_render_offline_at_multiple_scales() {
        let ctx = Context::default();
        configure(&ctx);
        let original = Language::current();
        let artwork = art::Artwork::load(&ctx);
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
                assert_ne!(
                    tr("Release notes from GitHub are unsigned."),
                    "Release notes from GitHub are unsigned."
                );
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
                        &mut open,
                        &artwork,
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

    fn text_position(frame: &FullOutput, label: &str) -> Pos2 {
        frame
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                Shape::Text(t) if t.galley.text() == label => Some(t.pos + t.galley.size() * 0.5),
                _ => None,
            })
            .unwrap_or_else(|| panic!("Missing UI text: {label}"))
    }

    fn click_label(mut frame: impl FnMut(Vec<egui::Event>) -> FullOutput, label: &str) {
        let position = text_position(&frame(Vec::new()), label);
        frame(vec![egui::Event::PointerMoved(position)]);
        for pressed in [true, false] {
            let result = frame(vec![egui::Event::PointerButton {
                pos: position,
                pressed,
                button: PointerButton::Primary,
                modifiers: Modifiers::NONE,
            }]);
            assert!(result.platform_output.commands.is_empty());
        }
    }

    #[test]
    fn unsigned_text_is_inert_and_never_visible_in_the_install_prompt() {
        let ctx = Context::default();
        configure(&ctx);
        let artwork = art::Artwork::load(&ctx);
        let external = "[Get the update](https://example.invalid/download)";
        let html = r#"<a href="https://example.invalid">Install</a>"#;
        let preview = Preview {
            tag: "v1.2.3".into(),
            body: Some(format!("{external}\n{html}")),
        };
        let mut open = None;
        let mut frame = |events| {
            offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(rect(Pos2::ZERO, 0., 0., 620., 540.)),
                    events,
                    ..Default::default()
                },
                |ui| {
                    release_notes(
                        ui,
                        Notes::Offered,
                        Some(&preview),
                        &[],
                        &mut true,
                        &mut open,
                        &artwork,
                    );
                },
            )
        };
        click_label(&mut frame, external);
        click_label(&mut frame, html);
        assert!(open.is_none(), "Unsigned text attempted to open a browser");

        let mut app = App::workspace(&ctx);
        app.updates.offer = Some(update::test_offer());
        app.updates.preview = Some(preview);
        let draw = |app: &mut App| {
            offscreen_frame(&ctx, RawInput::default(), |ui| app.update_dialog(ui.ctx()))
        };
        draw(&mut app);
        let confirmation = draw(&mut app);
        text_position(&confirmation, tr("Yes, install and restart"));
        text_position(&confirmation, tr("What's New"));
        assert!(!confirmation.shapes.iter().any(|s| matches!(&s.shape, Shape::Text(t)
            if t.galley.text().contains("example.invalid") || t.galley.text() == tr("View release on GitHub"))));
        app.updates.notes = Some(Notes::Offered);
        draw(&mut app);
        let reading = draw(&mut app);
        text_position(&reading, external);
        assert!(
            !reading
                .shapes
                .iter()
                .any(|s| matches!(&s.shape, Shape::Text(t)
            if t.galley.text() == tr("Yes, install and restart")))
        );
        app.dismiss_notes();
        assert_eq!(
            app.updates.offer.as_ref().unwrap().version.to_string(),
            "1.2.3"
        );
        assert_eq!(app.updates.tasks_started, 0);
    }

    #[test]
    fn installed_notes_remain_available_while_a_manual_check_is_running() {
        let ctx = Context::default();
        configure(&ctx);
        for busy in [false, true] {
            let (send, rx) = mpsc::channel();
            let mut updates = State {
                incoming: busy.then_some(rx),
                ..Default::default()
            };
            let frame = |events| {
                offscreen_frame(
                    &ctx,
                    RawInput {
                        screen_rect: Some(rect(Pos2::ZERO, 0., 0., 395., 350.)),
                        events,
                        ..Default::default()
                    },
                    |ui| assert!(updates.card(ui, &mut true).is_none()),
                )
            };
            click_label(frame, tr("Changelog"));
            assert!(updates.notes == Some(Notes::Installed));
            assert_eq!(updates.tasks_started, 0);
            if busy {
                assert!(
                    send.send(Event::Checked(Some(update::test_offer()), None))
                        .is_ok()
                );
                assert!(updates.poll().is_none());
                assert!(updates.offer.is_none() && updates.incoming.is_some());
                updates.notes = None;
                assert!(updates.poll().is_none());
                assert!(updates.offer.is_some() && updates.incoming.is_none());
            }
        }
    }

    #[test]
    fn only_an_upgrade_shows_bundled_notes_and_never_starts_a_network_task() {
        let cached = serde_json::json!({
            "repository": update::repository_url(),
            "notes": {"version":format!("v{}", update::CURRENT), "body":"Cached text", "published_at":null}
        }).to_string();
        for (previous, enabled, shown, legacy_cache) in [
            (None, true, false, None),
            (Some("invalid"), true, false, None),
            (Some("0.3.0"), false, false, None),
            (Some("0.3.0"), true, true, None),
            (Some("0.3.0"), true, true, Some("{")),
            (Some("0.3.0"), true, true, Some(cached.as_str())),
            (Some(update::CURRENT), true, false, None),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join("desktop.json");
            let cache = dir
                .path()
                .join("release-notes")
                .join(format!("{}.json", update::CURRENT));
            if let Some(legacy) = legacy_cache {
                std::fs::create_dir(cache.parent().unwrap()).unwrap();
                std::fs::write(&cache, legacy).unwrap();
            }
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
            app.msg = "Device status".into();
            show(&mut app, false);
            assert!(!app.updates.startup_checked && !app.updates.modal());
            show(&mut app, true);
            assert!(app.updates.startup_checked);
            assert_eq!(app.msg, "Device status");
            assert_eq!(app.updates.notes == Some(Notes::AfterUpdate), shown);
            assert!(app.updates.incoming.is_none() && app.updates.offer.is_none());
            if shown {
                app.change_device(super::super::units::Destination::Primary(None));
                assert!(!app.devices.returning_home());
                assert_eq!(std::fs::read_to_string(&file).unwrap(), saved.to_string());
                app.dismiss_notes();
            }
            show(&mut app, true);
            assert!(!app.updates.modal() && app.updates.incoming.is_none());
            assert_eq!(app.updates.tasks_started, 0);
            assert_eq!(std::fs::read_to_string(cache).ok().as_deref(), legacy_cache);
            let stored: serde_json::Value =
                serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
            assert_eq!(stored["last_changelog_version"], update::CURRENT);
        }
    }

    #[test]
    fn starting_in_the_tray_waits_for_a_real_foreground_before_displaying_notes() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("desktop.json");
        let saved = br#"{"last_changelog_version":"0.3.0","welcome_complete":true}"#;
        std::fs::write(&file, saved).unwrap();
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        app.test_desktop(&dir);
        app.updates.install = Some(mpsc::channel().0);
        app.startup = window::Startup::ToTray(None);
        app.tray = Some(crate::tray::Tray::mock(&ctx, true, false));
        let tick = |app: &mut App, focused: bool, occluded: bool| {
            let mut input = RawInput {
                focused,
                ..Default::default()
            };
            input.viewports.get_mut(&ViewportId::ROOT).unwrap().occluded = Some(occluded);
            ctx.run_logic(&input, |ctx| {
                app.try_start_in_tray(ctx);
                app.poll_tray(ctx);
                app.poll_update(ctx);
            })
        };
        tick(&mut app, true, false);
        let hidden = tick(&mut app, true, false);
        assert!(
            hidden.viewport_commands[&ViewportId::ROOT].contains(&ViewportCommand::Visible(false))
        );
        for (focused, covered) in [(true, false), (false, true), (true, true)] {
            tick(&mut app, focused, covered);
            assert!(!app.updates.startup_checked && !app.updates.modal());
            assert!(!app.navigation_blocked());
        }
        assert_eq!(std::fs::read(&file).unwrap(), saved);
        tick(&mut app, true, false);
        assert!(app.updates.notes == Some(Notes::AfterUpdate));
        assert_eq!(app.updates.tasks_started, 0);
    }

    #[test]
    fn startup_never_acknowledges_updates_after_a_settings_load_failure() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("desktop.json");
        let saved = br#"{"schema_version":2}"#;
        std::fs::write(&file, saved).unwrap();
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        app.test_desktop(&dir);
        assert!(app.devices.desktop_unavailable);
        assert!(app.desk.message.take().is_some());
        app.updates.install = Some(mpsc::channel().0);
        offscreen_frame(
            &ctx,
            RawInput {
                focused: true,
                ..Default::default()
            },
            |ui| app.poll_update(ui.ctx()),
        );
        assert!(!app.updates.startup_checked && !app.updates.modal());
        assert!(app.desk.message.is_none());
        assert_eq!(app.updates.tasks_started, 0);
        assert_eq!(std::fs::read(file).unwrap(), saved);
    }

    #[test]
    fn post_update_notes_wait_for_the_primary_and_do_not_loop_after_a_save_conflict() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("desktop.json");
        let saved = r#"{"last_changelog_version":"0.3.0","welcome_complete":true}"#;
        std::fs::write(&file, saved).unwrap();
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        app.test_desktop(&dir);
        app.updates.install = Some(mpsc::channel().0);
        let display = |app: &mut App, minimized| {
            let mut input = RawInput {
                focused: true,
                ..Default::default()
            };
            input
                .viewports
                .get_mut(&ViewportId::ROOT)
                .unwrap()
                .minimized = Some(minimized);
            offscreen_frame(&ctx, input, |ui| app.poll_update(ui.ctx()));
        };
        display(&mut app, true);
        assert!(!app.updates.startup_checked && !app.updates.modal());
        app.startup = window::Startup::ToTray(None);
        display(&mut app, false);
        assert!(!app.updates.startup_checked && !app.updates.modal());
        app.startup = window::Startup::Normal;
        app.devices.current = Some((crate::catalog::units::Unit::new(0xc4, b"peer", 1), 2));
        display(&mut app, false);
        assert!(!app.updates.startup_checked && !app.updates.modal());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), saved);

        app.devices.current = None;
        display(&mut app, false);
        assert!(app.updates.notes == Some(Notes::AfterUpdate));
        let concurrent = br#"{"hide_notices":true}"#;
        std::fs::write(&file, concurrent).unwrap();
        app.dismiss_notes();
        assert!(app.desk.message.take().is_some());
        display(&mut app, false);
        assert!(app.updates.startup_checked && !app.updates.modal());
        assert_eq!(app.updates.tasks_started, 0);
        assert_eq!(std::fs::read(&file).unwrap(), concurrent);
    }

    #[test]
    fn only_a_committed_exit_can_hand_off_an_installer_once() {
        let dir = tempfile::tempdir().unwrap();
        let (send, receive) = mpsc::channel();
        let mut state = State {
            install: Some(send),
            staged: Some(update::test_staged(&dir)),
            ..State::default()
        };
        assert!(!state.finalize_install(false));
        assert!(!state.status.is_empty());
        assert!(state.staged.is_none() && state.finalize_install(true));
        assert!(matches!(receive.try_recv(), Err(TryRecvError::Empty)));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);

        state.staged = Some(update::test_staged(&dir));
        state.cancel();
        assert!(state.finalize_install(true));
        assert!(matches!(receive.try_recv(), Err(TryRecvError::Empty)));

        state.staged = Some(update::test_staged(&dir));
        assert!(state.finalize_install(true));
        assert!(state.staged.is_none() && receive.try_recv().is_ok());
        assert!(state.finalize_install(true));
        assert!(matches!(receive.try_recv(), Err(TryRecvError::Empty)));

        drop(receive);
        state.staged = Some(update::test_staged(&dir));
        assert!(!state.finalize_install(true));
        assert!(state.staged.is_none() && !state.status.is_empty());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        assert_eq!(std::fs::read(dir.path().join("app")).unwrap(), b"old");
    }

    #[test]
    fn restart_waits_for_pairing_and_queued_device_edits() {
        let mut app = App::workspace(&Context::default());
        assert!(app.restart_blocker().is_none());
        app.exit_after_io = true;
        assert!(app.restart_blocker().is_some());
        app.exit_after_io = false;
        app.pair.open_for_connected(&app.hardware, 0);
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
            let frame = |events| {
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
            click_label(frame, tr("View repository"));
            assert_eq!(
                opened,
                ["https://github.com/remesis/UnSynapsed"],
                "width={width} busy={busy}"
            );
            assert_eq!(updates.incoming.is_some(), busy);
        }
    }
}
