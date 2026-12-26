use super::*;
use crate::update::{self, Changelog, Offer, Staged};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};

enum Event {
    Checked(Option<Offer>, Changelog),
    Notes(Changelog),
    NewNotes(Changelog),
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
    notes: Option<Changelog>,
    new_notes: Option<Changelog>,
    showing_new: bool,
    show_notes: bool,
    notes_error: String,
    status: String,
    startup_checked: bool,
    automatic_notes: bool,
}

impl State {
    pub(super) fn modal(&self) -> bool {
        self.offer.is_some() || self.show_notes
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
        self.show_notes = false;
        self.showing_new = false;
        self.automatic_notes = false;
        self.notes_error.clear();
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
        let showing_notes = self.show_notes;
        let automatic_notes = self.automatic_notes;
        let showing_new = self.showing_new;
        self.cancel();
        self.show_notes = showing_notes;
        self.automatic_notes = automatic_notes;
        self.showing_new = showing_new;
        match event {
            Event::Checked(offer, notes) => {
                if offer.is_some() {
                    self.new_notes = Some(notes);
                } else {
                    self.new_notes = None;
                    self.notes = Some(notes);
                }
                self.offer = offer;
                if self.offer.is_none() {
                    self.status = "UnSynapsed is up to date.".into();
                }
            }
            Event::Notes(notes) => self.notes = Some(notes),
            Event::NewNotes(notes) => self.new_notes = Some(notes),
            Event::Ready(staged) => return Some(staged),
            Event::Failed(reason) if showing_notes => self.notes_error = reason,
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
                    self.new_notes = None;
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
                if ui
                    .add_enabled_ui(update::enabled() && !busy, |ui| {
                        command(ui, tr("Changelog")).clicked()
                    })
                    .inner
                {
                    self.show_notes = true;
                    self.showing_new = false;
                    self.notes_error.clear();
                    if self.notes.is_none() {
                        self.run(ui.ctx(), |_| update::cached_changelog().map(Event::Notes));
                    }
                }
                if self.new_notes.is_some()
                    && ui
                        .add_enabled_ui(!busy, |ui| command(ui, tr("What's New")).clicked())
                        .inner
                {
                    self.show_notes = true;
                    self.showing_new = true;
                    self.notes_error.clear();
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

fn connected_names(app: &App) -> Vec<&'static crate::catalog::Product> {
    app.hardware
        .connected_models()
        .into_iter()
        .filter(|pid| app.hardware.connected.contains(pid))
        .filter_map(|pid| crate::catalog::PRODUCTS.get(&pid))
        .collect()
}

// Group 0 is descriptive, 1 category, 2 capability, 3 connection, 4 OS.
fn tag_group(tag: &str) -> u8 {
    match tag {
        "mice" | "keyboards" | "keypads" | "gamepads" | "headsets" | "mouse-docks"
        | "mouse-mats" | "rgb-controllers" | "accessories" => 1,
        "polling-rate"
        | "high-polling-rate"
        | "smart-polling"
        | "dpi"
        | "sensitivity-stages"
        | "on-the-fly-sensitivity"
        | "sensitivity-clutch"
        | "button-mapping"
        | "snap-tap"
        | "rgb-lighting"
        | "chroma"
        | "lighting-effects"
        | "brightness"
        | "idle-lighting"
        | "smart-dimming"
        | "battery"
        | "oled"
        | "scroll-wheel"
        | "smart-reel"
        | "calibration" => 2,
        "wired" | "wireless" | "bluetooth" | "hyperspeed" => 3,
        "windows" | "macos" | "linux" => 4,
        _ => 0,
    }
}

fn known_tag(tag: &str) -> bool {
    tag_group(tag) != 0
        || matches!(
            tag,
            "overall"
                | "ui"
                | "performance"
                | "stability"
                | "security"
                | "macros"
                | "rapid-trigger"
                | "charging"
                | "power-management"
                | "sleep"
                | "shutdown"
                | "pairing"
                | "profiles"
                | "onboard-memory"
                | "profile-switching"
                | "welcome"
                | "import"
                | "local-api"
                | "updates"
                | "system-tray"
                | "localization"
                | "native"
                | "software-based"
                | "new-feature"
                | "improvement"
                | "bug-fix"
                | "compatibility"
                | "breaking-change"
        )
}

fn note_tags(line: &str) -> (Vec<&str>, &str) {
    let mut rest = line.trim_start();
    rest = rest
        .strip_prefix("- ")
        .or_else(|| rest.strip_prefix("* "))
        .unwrap_or(rest);
    let mut tags = Vec::new();
    while let Some((tag, tail)) = rest.strip_prefix('[').and_then(|s| s.split_once(']')) {
        if !known_tag(tag) || tail.starts_with('(') {
            break;
        }
        tags.push(tag);
        rest = tail.trim_start();
    }
    if tags.is_empty() {
        (tags, line)
    } else {
        (tags, rest)
    }
}

fn tag_matches(p: &crate::catalog::Product, tag: &str) -> bool {
    use crate::catalog::Control as C;
    let has = |f: fn(&C) -> bool| p.controls.iter().any(f);
    match tag {
        "mice" => p.family == "Mouse",
        "keyboards" => p.family == "Keyboard",
        "keypads" => p.family == "Keypad",
        "gamepads" => p.family == "Gamepad",
        "headsets" => p.family == "Headset",
        "mouse-docks" => p.family.eq_ignore_ascii_case("Mouse dock"),
        "mouse-mats" => p.family.eq_ignore_ascii_case("Mouse mat"),
        "rgb-controllers" => p.name.to_ascii_lowercase().contains("rgb controller"),
        "accessories" => p.family.eq_ignore_ascii_case("Accessory"),
        "polling-rate" => p.controls.iter().any(|c| c.polling_control()),
        "high-polling-rate" => p
            .controls
            .iter()
            .any(|c| c.polling_control() && c.rates_for(p.pid).iter().any(|&hz| hz > 1000)),
        "smart-polling" => p.switching(),
        "dpi" => has(|c| matches!(c, C::Dpi { .. })),
        "sensitivity-stages" => {
            has(|c| matches!(c, C::Stages { .. })) || crate::catalog::local_stages(p.pid)
        }
        "on-the-fly-sensitivity" => App::software_fly_card_available(p),
        "sensitivity-clutch" => App::software_clutch_card_available(p),
        "button-mapping" => p.can_assign(),
        "snap-tap" => {
            crate::game_keys::software_snap_tap(p) || crate::game_keys::official_snap_tap(p)
        }
        "rgb-lighting" | "chroma" => {
            has(|c| matches!(c, C::Chroma(_) | C::Zone { .. } | C::Effect { .. }))
        }
        "lighting-effects" => has(|c| matches!(c, C::Effect { .. })),
        "brightness" => has(|c| matches!(c, C::Brightness { .. })),
        "idle-lighting" => crate::catalog::scenes::adaptive::idle_fallback(p.pid),
        "smart-dimming" => {
            has(|c| matches!(c, C::SmartDimming))
                || crate::catalog::scenes::adaptive::unofficial_dimming(p.pid)
        }
        "battery" => p.battery_control().is_some(),
        "oled" => has(|c| matches!(c, C::Oled(_))),
        "scroll-wheel" => has(|c| matches!(c, C::Scroll(_) | C::FreeSpin | C::SmartReel)),
        "smart-reel" => has(|c| matches!(c, C::SmartReel)),
        "calibration" => has(|c| matches!(c, C::Surface | C::SurfaceTracking | C::Tracking)),
        "bluetooth" => p.bluetooth,
        "wireless" => p.bluetooth || p.variant == "Receiver" || p.mouse_receiver(),
        "wired" => {
            !p.bluetooth
                && (p.variant == "Wired"
                    || p.variant == "Main"
                        && matches!(p.family, "Keyboard" | "Keypad")
                        && crate::catalog::gaming::hybrid::test_connection(p.pid))
        }
        // No reliable HyperSpeed proof from a generic USB receiver alone.
        "hyperspeed" => false,
        "windows" => cfg!(windows),
        "macos" => cfg!(target_os = "macos"),
        "linux" => cfg!(target_os = "linux"),
        _ => false,
    }
}

fn tagged_match(p: &crate::catalog::Product, tags: &[&str], line: &str) -> bool {
    let targeted = tags.iter().any(|t| matches!(tag_group(t), 1..=3));
    (targeted || matches_device(line, p.name))
        && (1..=4).all(|group| {
            !tags.iter().any(|t| tag_group(t) == group)
                || tags
                    .iter()
                    .any(|t| tag_group(t) == group && tag_matches(p, t))
        })
}

fn tag_chip(ui: &mut Ui, tag: &str) {
    let label = tag
        .split('-')
        .map(|word| match word {
            "dpi" => "DPI".to_owned(),
            "oled" => "OLED".to_owned(),
            "rgb" => "RGB".to_owned(),
            "macos" => "macOS".to_owned(),
            "ui" => "UI".to_owned(),
            _ => {
                let mut chars = word.chars();
                chars
                    .next()
                    .map(|c| c.to_uppercase().to_string() + chars.as_str())
                    .unwrap_or_default()
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    let color = match tag_group(tag) {
        1 => Color32::from_rgb(154, 219, 137),
        2 => Color32::from_rgb(155, 205, 236),
        3 => Color32::from_rgb(204, 191, 239),
        4 => Color32::from_rgb(210, 210, 210),
        _ => Color32::from_rgb(225, 194, 135),
    };
    Frame::new()
        .fill(Color32::from_gray(35))
        .stroke(eframe::egui::Stroke::new(1., color.gamma_multiply(0.45)))
        .corner_radius(8)
        .inner_margin(5)
        .show(ui, |ui| {
            ui.label(RichText::new(label).color(color).size(11.));
        });
}

fn tagged_note(ui: &mut Ui, line: &str) {
    let (tags, text) = note_tags(line);
    if !tags.is_empty() {
        ui.horizontal_wrapped(|ui| {
            for tag in tags {
                tag_chip(ui, tag);
            }
        });
    }
    note_line(ui, text);
}

fn matches_device(line: &str, name: &str) -> bool {
    let line = line.to_lowercase();
    let name = name.to_lowercase();
    let name = name.strip_prefix("razer ").unwrap_or(&name);
    !name.is_empty()
        && line.match_indices(name).any(|(start, matched)| {
            let end = start + matched.len();
            !line[..start]
                .chars()
                .next_back()
                .is_some_and(char::is_alphanumeric)
                && !line[end..]
                    .chars()
                    .next()
                    .is_some_and(char::is_alphanumeric)
        })
}

// The optional eframe URL opener is disabled. Use the checked OS launcher.
fn changelog_link(ui: &mut Ui, label: impl Into<eframe::egui::WidgetText>, url: &str) {
    if ui.link(label).on_hover_text(url).clicked()
        && let Err(e) = crate::launcher::Launch::Website(url.to_owned()).open()
    {
        ui.ctx().data_mut(|data| {
            data.insert_temp(
                Id::new("changelog-browser-error"),
                format!("Could not open the browser. {e}"),
            );
        });
    }
}

fn take_changelog_browser_error(ctx: &Context) -> Option<String> {
    ctx.data_mut(|data| {
        let id = Id::new("changelog-browser-error");
        let error = data.get_temp::<String>(id);
        data.remove::<String>(id);
        error
    })
}

// Render a bounded Markdown subset; never execute HTML or fetch remote images.
fn inline_note(ui: &mut Ui, mut line: &str) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 0.;
        while !line.is_empty() {
            if let Some(rest) = line.strip_prefix("<a href=\"")
                && let Some((url, rest)) = rest.split_once("\">")
                && let Some((label, tail)) = rest.split_once("</a>")
                && url.starts_with("https://")
                && !url.chars().any(char::is_whitespace)
            {
                changelog_link(ui, label, url);
                line = tail;
                continue;
            }
            if let Some(rest) = line.strip_prefix('\\')
                && let Some(c) = rest.chars().next()
                && c.is_ascii_punctuation()
            {
                ui.label(c.to_string());
                line = &rest[c.len_utf8()..];
                continue;
            }
            if let Some(rest) = line.strip_prefix('[')
                && let Some((label, target)) = rest.split_once("](")
                && let Some((url, tail)) = target.split_once(')')
                && url.starts_with("https://")
                && !url.chars().any(char::is_whitespace)
            {
                changelog_link(ui, label, url);
                line = tail;
                continue;
            }
            let mut consumed = false;
            for marker in ["***", "___", "**", "__", "~~", "`", "*", "_"] {
                if let Some(rest) = line.strip_prefix(marker)
                    && let Some((text, tail)) = rest.split_once(marker)
                    && !text.is_empty()
                {
                    let rich = RichText::new(text).color(ui.visuals().text_color());
                    let rich = match marker {
                        "***" | "___" => rich.strong().italics(),
                        "**" | "__" => rich.strong(),
                        "~~" => rich.strikethrough(),
                        "`" => rich.monospace(),
                        _ => rich.italics(),
                    };
                    ui.label(rich);
                    line = tail;
                    consumed = true;
                    break;
                }
            }
            if !consumed {
                let first = line.chars().next().unwrap().len_utf8();
                let end = line[first..]
                    .find(['*', '_', '~', '`', '[', '<', '\\'])
                    .map_or(line.len(), |i| first + i);
                ui.label(&line[..end]);
                line = &line[end..];
            }
        }
    });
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

fn note_line(ui: &mut Ui, line: &str) {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        ui.add_space(5.);
    } else if let Some((level, title)) = markdown_heading(trimmed) {
        ui.add_space(4.);
        ui.scope(|ui| {
            ui.style_mut().override_text_style = Some(eframe::egui::TextStyle::Heading);
            ui.style_mut().override_font_id =
                Some(eframe::egui::FontId::proportional(match level {
                    1 => 20.,
                    2 => 17.,
                    _ => 15.,
                }));
            inline_note(ui, title);
        });
    } else if ['-', '*', '_'].iter().any(|&mark| {
        let chars: Vec<_> = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
        chars.len() >= 3 && chars.iter().all(|&c| c == mark)
    }) {
        ui.separator();
    } else if let Some(text) = trimmed.strip_prefix('>') {
        ui.horizontal(|ui| {
            ui.colored_label(Color32::GRAY, "│");
            inline_note(ui, text.trim_start());
        });
    } else if let Some(text) = trimmed
        .strip_prefix("- ")
        .or_else(|| trimmed.strip_prefix("* "))
        .or_else(|| trimmed.strip_prefix("+ "))
    {
        ui.horizontal(|ui| {
            ui.add_space(((line.len() - line.trim_start().len()) as f32 * 4.).min(48.));
            ui.label("•");
            inline_note(ui, text);
        });
    } else if let Some((number, text)) = trimmed.split_once(". ")
        && !number.is_empty()
        && number.bytes().all(|b| b.is_ascii_digit())
    {
        ui.horizontal(|ui| {
            ui.add_space(((line.len() - line.trim_start().len()) as f32 * 4.).min(48.));
            ui.label(format!("{number}."));
            inline_note(ui, text);
        });
    } else {
        inline_note(ui, line);
    }
}

fn username(value: &str) -> Option<&str> {
    let value = value.trim_matches(|c: char| matches!(c, ' ' | '@' | '*' | '`' | ',' | '.'));
    let value = value.strip_prefix("https://github.com/").unwrap_or(value);
    (!value.is_empty()
        && value.len() <= 39
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        && !value.starts_with('-')
        && !value.ends_with('-')
        && !value.contains("--"))
    .then_some(value)
}

// Only recognize explicit acknowledgements, not arbitrary mentions in release notes.
fn contributor_names(body: &str) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for line in body.lines() {
        let line = line.trim_start_matches([' ', '-', '*', '#']);
        let lower = line.to_ascii_lowercase();
        let Some(rest) = lower.strip_prefix("thanks to ") else {
            continue;
        };
        let rest = &line[line.len() - rest.len()..];
        for part in rest.split(',') {
            let part = part.trim().trim_start_matches("and ");
            let Some((candidate, _)) = part.split_once(" for ") else {
                continue;
            };
            let candidate = candidate.trim();
            let candidate = if let Some((_, url)) = candidate.split_once("](https://github.com/") {
                url.strip_suffix(')').unwrap_or("")
            } else {
                candidate
            };
            if candidate.eq_ignore_ascii_case("everyone") || candidate.eq_ignore_ascii_case("all") {
                continue;
            }
            if let Some(name) = username(candidate)
                && !names.iter().any(|old| old.eq_ignore_ascii_case(name))
                && names.len() < 24
            {
                names.push(name.to_owned());
            }
        }
    }
    names
}

fn release_contributors(ui: &mut Ui, notes: &Changelog) {
    let mut names = Vec::<String>::new();
    if let Some(doc) = structured_notes(notes) {
        for candidate in doc.contributors {
            if let Some(name) = username(&candidate)
                && !names.iter().any(|old| old.eq_ignore_ascii_case(name))
                && names.len() < 24
            {
                names.push(name.to_owned());
            }
        }
    }
    for name in contributor_names(&notes.body) {
        if names.len() < 24 && !names.iter().any(|old| old.eq_ignore_ascii_case(&name)) {
            names.push(name);
        }
    }
    if names.is_empty() {
        return;
    }
    ui.add_space(4.);
    ui.horizontal(|ui| {
        ui.colored_label(GREEN, RichText::new("♡").size(19.));
        ui.label(
            RichText::new(tr("Thanks to our contributors"))
                .strong()
                .color(ui.visuals().text_color()),
        );
    });
    ui.horizontal_wrapped(|ui| {
        for name in names {
            changelog_link(
                ui,
                format!("@{name}"),
                &format!("https://github.com/{name}"),
            );
        }
    });
    ui.separator();
}

fn release_title(ui: &mut Ui, notes: &Changelog, artwork: &art::Artwork) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(44.), eframe::egui::Sense::hover());
        artwork.draw(ui, "home", rect);
        ui.vertical(|ui| {
            ui.label(
                RichText::new(format!(
                    "UnSynapsed {}",
                    notes.version.trim_start_matches(['v', 'V'])
                ))
                .strong()
                .size(22.),
            );
            if let Some(date) = &notes.published_at {
                caption(ui, date.split('T').next().unwrap_or(date));
            }
        });
    });
    release_contributors(ui, notes);
}

// Convert a limited, inert HTML subset to the existing Markdown renderer.
fn normalize_note(line: &str) -> String {
    let mut out = line.to_owned();
    for (from, to) in [
        ("<strong>", "**"),
        ("</strong>", "**"),
        ("<b>", "**"),
        ("</b>", "**"),
        ("<em>", "*"),
        ("</em>", "*"),
        ("<i>", "*"),
        ("</i>", "*"),
        ("<del>", "~~"),
        ("</del>", "~~"),
        ("<s>", "~~"),
        ("</s>", "~~"),
        ("<code>", "`"),
        ("</code>", "`"),
        ("<br>", "\n"),
        ("<br/>", "\n"),
        ("<br />", "\n"),
        ("<hr>", "\n---\n"),
        ("<hr/>", "\n---\n"),
        ("<hr />", "\n---\n"),
        ("<p>", ""),
        ("</p>", "\n"),
        ("<ul>", ""),
        ("</ul>", ""),
        ("<ol>", ""),
        ("</ol>", ""),
        ("<li>", "- "),
        ("</li>", "\n"),
        ("&nbsp;", " "),
        ("&quot;", "\""),
        ("&#39;", "'"),
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&amp;", "&"),
    ] {
        out = out.replace(from, to);
    }
    out
}

fn note_names(line: &str, devices: &[&crate::catalog::Product]) -> Vec<&'static str> {
    let (tags, text) = note_tags(line);
    let mut names: Vec<_> = devices
        .iter()
        .filter(|p| tagged_match(p, &tags, text))
        .map(|p| p.name)
        .collect();
    names.sort_unstable();
    names.dedup();
    names
}

fn render_note_blocks(
    ui: &mut Ui,
    lines: &[&str],
    devices: &[&crate::catalog::Product],
    depth: usize,
) {
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();
        i += 1;
        if trimmed.contains('|')
            && i < lines.len()
            && table_rule(lines[i])
            && table_cells(trimmed).len() == table_cells(lines[i]).len()
        {
            let header = table_cells(trimmed);
            i += 1;
            ui.push_id(("release-table", depth, i), |ui| {
                let width = (ui.available_width() / header.len().max(1) as f32 - 12.).max(80.);
                ScrollArea::horizontal().show(ui, |ui| {
                    eframe::egui::Grid::new("cells")
                        .striped(true)
                        .show(ui, |ui| {
                            for cell in &header {
                                ui.vertical(|ui| {
                                    ui.set_width(width);
                                    ui.label(RichText::new(cell.as_str()).strong());
                                });
                            }
                            ui.end_row();
                            while i < lines.len()
                                && lines[i].contains('|')
                                && !lines[i].trim().is_empty()
                            {
                                let cells = table_cells(lines[i]);
                                if cells.len() != header.len() {
                                    break;
                                }
                                for cell in &cells {
                                    ui.vertical(|ui| {
                                        ui.set_width(width);
                                        inline_note(ui, &normalize_note(cell));
                                    });
                                }
                                ui.end_row();
                                i += 1;
                            }
                        });
                });
            });
        } else if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            let fence = &trimmed[..3];
            let begin = i;
            while i < lines.len() && !lines[i].trim_start().starts_with(fence) {
                i += 1;
            }
            ui.label(RichText::new(lines[begin..i].join("\n")).monospace());
            if i < lines.len() {
                i += 1;
            }
        } else if trimmed == "<details>" || trimmed == "<details open>" {
            let mut title = String::from("Details");
            while i < lines.len() && lines[i].trim().is_empty() {
                i += 1;
            }
            if i < lines.len()
                && let Some(summary) = lines[i]
                    .trim()
                    .strip_prefix("<summary>")
                    .and_then(|s| s.strip_suffix("</summary>"))
            {
                title = normalize_note(summary).replace("**", "");
                i += 1;
            }
            let begin = i;
            let mut nesting = 1usize;
            while i < lines.len() {
                match lines[i].trim() {
                    "<details>" | "<details open>" => nesting += 1,
                    "</details>" => {
                        nesting -= 1;
                        if nesting == 0 {
                            break;
                        }
                    }
                    _ => (),
                }
                i += 1;
            }
            let body = &lines[begin..i];
            let relevant = body
                .iter()
                .any(|line| !note_names(line, devices).is_empty());
            if depth < 8 {
                ui.push_id((depth, begin), |ui| {
                    eframe::egui::CollapsingHeader::new(title)
                        .default_open(relevant || trimmed == "<details open>")
                        .show(ui, |ui| {
                            render_note_blocks(ui, body, devices, depth + 1);
                        });
                });
            } else {
                ui.label(title);
                ui.label(body.join("\n"));
            }
            if i < lines.len() {
                i += 1;
            }
        } else if trimmed == "</details>" {
            continue;
        } else {
            let normalized = normalize_note(line);
            let names = note_names(&normalized, devices);
            if !names.is_empty() && markdown_heading(&normalized).is_none() {
                Frame::new()
                    .fill(Color32::from_rgb(34, 43, 32))
                    .corner_radius(5)
                    .inner_margin(10)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.colored_label(GREEN, names.join(" · "));
                        for part in normalized.lines() {
                            tagged_note(ui, part);
                        }
                    });
            } else if normalized.is_empty() {
                ui.add_space(5.);
            } else {
                for part in normalized.lines() {
                    tagged_note(ui, part);
                }
            }
        }
    }
}

// Extract visible notes even from collapsed sections, but never from code or headings.
fn relevant_notes(lines: &[&str], devices: &[&crate::catalog::Product]) -> Vec<String> {
    let mut relevant = Vec::new();
    let mut fence: Option<&str> = None;
    for line in lines {
        let t = line.trim();
        if t.starts_with("```") || t.starts_with("~~~") {
            let marker = &t[..3];
            if fence == Some(marker) {
                fence = None;
            } else if fence.is_none() {
                fence = Some(marker);
            }
            continue;
        }
        if fence.is_some()
            || t.is_empty()
            || t.starts_with('|')
            || t.starts_with("<details")
            || t.starts_with("</details")
            || t.starts_with("<summary")
            || t.starts_with("</summary")
            || markdown_heading(t).is_some()
            || t.to_ascii_lowercase().starts_with("thanks to ")
        {
            continue;
        }
        let normalized = normalize_note(t);
        for part in normalized.lines() {
            let part = part.trim();
            if !part.is_empty()
                && markdown_heading(part).is_none()
                && !note_names(part, devices).is_empty()
                && !relevant.iter().any(|previous: &String| {
                    note_tags(previous).1.trim_start_matches("- ").trim()
                        == note_tags(part).1.trim_start_matches("- ").trim()
                })
            {
                relevant.push(part.to_owned());
            }
        }
    }
    relevant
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

// Prefer validated release assets; retain bundled notes for known versions.
fn structured_notes(notes: &Changelog) -> Option<update::changelog::Document> {
    notes
        .structured
        .clone()
        .or_else(|| update::bundled_changelog(&notes.version))
}

fn structured_matches(p: &crate::catalog::Product, t: &update::changelog::Targets) -> bool {
    if t.categories.is_empty()
        && t.capabilities.is_empty()
        && t.connections.is_empty()
        && t.models.is_empty()
    {
        return false;
    }
    [&t.categories, &t.capabilities, &t.connections, &t.platforms]
        .iter()
        .all(|group| group.is_empty() || group.iter().any(|tag| tag_matches(p, tag)))
        && (t.models.is_empty() || t.models.iter().any(|model| matches_device(p.name, model)))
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
        ui.label(
            RichText::new(title)
                .strong()
                .size(17.)
                .color(ui.visuals().text_color()),
        );
    });
}

fn structured_change(ui: &mut Ui, change: &update::changelog::Change) {
    let lines: Vec<_> = change.text.lines().collect();
    if lines.len() >= 2 && lines[0].contains('|') && table_rule(lines[1]) {
        render_note_blocks(ui, &lines, &[], 0);
    } else {
        note_line(ui, &format!("- {}", change.text));
    }
}

fn structured_feature<'a>(
    section: &'a update::changelog::Section,
    change: &update::changelog::Change,
) -> (&'a str, &'a str) {
    let has = |tag: &str| change.targets.capabilities.iter().any(|v| v == tag);
    if has("smart-polling") {
        ("Smart Polling", "polling")
    } else if has("polling-rate") {
        ("Polling Rate", "polling")
    } else if has("smart-reel") {
        ("Smart-Reel", "polling")
    } else if section.id == "polling-and-wireless"
        && change.targets.connections.iter().any(|v| v == "wireless")
    {
        ("Wireless", "polling")
    } else {
        (&section.title, &section.icon)
    }
}

fn structured_release(
    ui: &mut Ui,
    doc: &update::changelog::Document,
    devices: &[&crate::catalog::Product],
    expanded: &mut bool,
) {
    use update::changelog::{Change, Section};
    type DeviceChangeGroup<'a> = (Vec<&'a str>, Vec<(&'a Section, &'a Change)>);
    let mut groups: Vec<DeviceChangeGroup<'_>> = Vec::new();
    for section in &doc.sections {
        for change in &section.changes {
            let mut names: Vec<_> = devices
                .iter()
                .filter(|p| structured_matches(p, &change.targets))
                .map(|p| p.name)
                .collect();
            names.sort_unstable();
            names.dedup();
            if names.is_empty() {
                continue;
            }
            if let Some(group) = groups.iter_mut().find(|g| g.0 == names) {
                group.1.push((section, change));
            } else {
                groups.push((names, vec![(section, change)]));
            }
        }
    }
    let count: usize = groups.iter().map(|g| g.1.len()).sum();
    if count > 0 {
        let response = ui.horizontal(|ui| {
            let (rect, response) =
                ui.allocate_exact_size(Vec2::splat(14.), eframe::egui::Sense::click());
            let c = rect.center();
            let points = if *expanded {
                [Vec2::new(-4., -2.), Vec2::new(0., 2.), Vec2::new(4., -2.)]
            } else {
                [Vec2::new(-2., -4.), Vec2::new(2., 0.), Vec2::new(-2., 4.)]
            };
            let stroke = eframe::egui::Stroke::new(1.5, GREEN);
            ui.painter()
                .line_segment([c + points[0], c + points[1]], stroke);
            ui.painter()
                .line_segment([c + points[1], c + points[2]], stroke);
            let label = ui.add(
                eframe::egui::Button::new(
                    RichText::new(format!("{} ({count})", tr("Relevant to your devices")))
                        .color(GREEN),
                )
                .frame(false),
            );
            response.clicked() || label.clicked()
        });
        if response.inner {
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
                        let mut features: Vec<((&str, &str), Vec<&Change>)> = Vec::new();
                        for (section, change) in entries {
                            let feature = structured_feature(section, change);
                            if let Some(group) = features.iter_mut().find(|g| g.0 == feature) {
                                group.1.push(change);
                            } else {
                                features.push((feature, vec![change]));
                            }
                        }
                        for (index, ((title, icon), changes)) in features.into_iter().enumerate() {
                            if index > 0 {
                                ui.separator();
                            }
                            structured_heading(ui, title, icon);
                            for change in changes {
                                structured_change(ui, change);
                            }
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

fn release_notes(
    ui: &mut Ui,
    notes: &Changelog,
    devices: &[&crate::catalog::Product],
    height: f32,
    expanded: &mut bool,
) {
    ScrollArea::vertical().max_height(height).show(ui, |ui| {
        if let Some(doc) = structured_notes(notes) {
            structured_release(ui, &doc, devices, expanded);
            return;
        }
        if notes.body.trim().is_empty() {
            caption(ui, tr("No release notes provided."));
            return;
        }
        let title = format!(
            "UnSynapsed {}",
            notes.version.trim_start_matches(['v', 'V'])
        );
        let adapted = &notes.body;
        let lines: Vec<_> = adapted
            .lines()
            .filter(|line| markdown_heading(line).is_none_or(|(_, text)| text != title))
            .collect();
        let relevant = relevant_notes(&lines, devices);
        if !relevant.is_empty() {
            let arrow = if *expanded { "-" } else { "+" };
            if ui
                .add(
                    eframe::egui::Button::new(
                        RichText::new(format!(
                            "{}  {} ({})",
                            arrow,
                            tr("Relevant to your devices"),
                            relevant.len()
                        ))
                        .color(GREEN),
                    )
                    .frame(false),
                )
                .clicked()
            {
                *expanded = !*expanded;
            }
            if *expanded {
                let mut groups: Vec<(Vec<&str>, Vec<&str>)> = Vec::new();
                for line in &relevant {
                    let names = note_names(line, devices);
                    if let Some(group) = groups.iter_mut().find(|group| group.0 == names) {
                        group.1.push(line.as_str());
                    } else {
                        groups.push((names, vec![line.as_str()]));
                    }
                }
                for (names, entries) in groups {
                    Frame::new()
                        .fill(Color32::from_rgb(34, 43, 32))
                        .corner_radius(5)
                        .inner_margin(10)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.colored_label(GREEN, names.join(" · "));
                            let mut previous_tags = Vec::new();
                            for (index, line) in entries.iter().enumerate() {
                                if index > 0 {
                                    ui.separator();
                                }
                                let (tags, text) = note_tags(line);
                                if tags != previous_tags {
                                    if !tags.is_empty() {
                                        ui.horizontal_wrapped(|ui| {
                                            for tag in &tags {
                                                tag_chip(ui, tag);
                                            }
                                        });
                                    }
                                    previous_tags = tags;
                                }
                                note_line(ui, text);
                            }
                        });
                }
            }
            ui.separator();
            heading(ui, tr("Full changelog"));
        }
        let original: Vec<_> = adapted
            .lines()
            .filter(|line| markdown_heading(line).is_none_or(|(_, text)| text != title))
            .collect();
        render_note_blocks(ui, &original, &[], 0);
    });
}

fn release_link(ui: &mut Ui, notes: &Changelog) {
    if let Some(repo) = update::repository_url()
        && semver::Version::parse(notes.version.trim_start_matches(['v', 'V'])).is_ok()
    {
        changelog_link(
            ui,
            tr("View release on GitHub"),
            &format!("{repo}/releases/tag/{}", notes.version),
        );
    }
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
        if !self.updates.startup_checked
            && self.welcome.is_none()
            && !self.closing
            && self.confirmation.is_none()
            && !self.import_modal()
            && !self.updates.modal()
            && self.updates.incoming.is_none()
            && !ctx.input(|i| i.viewport().minimized == Some(true))
        {
            self.updates.startup_checked = true;
            if update::enabled() && self.changelog_startup() {
                self.updates.notes = None;
                self.updates.showing_new = false;
                self.updates.show_notes = true;
                self.updates.automatic_notes = true;
                self.updates
                    .run(ctx, |_| update::cached_changelog().map(Event::Notes));
            }
        }
        if (self.page != Screen::Settings && !self.updates.automatic_notes) || self.closing {
            if self.updates.incoming.is_some() || self.updates.modal() {
                self.updates.cancel();
            }
            return;
        }
        if let Some(staged) = self.updates.poll() {
            if let Some(reason) = self.restart_blocker() {
                self.updates.status = reason.into();
            } else if let Some(install) = self.updates.install.clone() {
                // A downloaded executable must not remain queued if an
                // exit confirmation is canceled. Keep it local until exit
                // is actually committed, including Hybrid cleanup.
                #[cfg(windows)]
                if !self.stop_hybrid() || self.hybrid_exit_needs_check() {
                    self.updates.status =
                        "Advanced Shortcut Control restoration unconfirmed. Reconnect the device."
                            .into();
                    return;
                }
                self.request_exit(ctx);
                if self.closing {
                    if install.send(staged).is_err() {
                        self.updates.status = "Could not schedule a restart.".into();
                    }
                } else {
                    // The download is discarded; an ordinary later exit
                    // must never install a previously canceled update.
                    self.exit_after_io = false;
                    self.updates.status = "Could not schedule a restart.".into();
                }
            } else {
                self.updates.status = "Could not schedule a restart.".into();
            }
        }
    }

    pub(super) fn update_dialog(&mut self, ctx: &Context) {
        let devices = connected_names(self);
        let mut expanded = self.changelog_devices_expanded();
        if self.updates.show_notes {
            let mut close = false;
            let mut refresh = false;
            let busy = self.updates.incoming.is_some();
            let showing_new = self.updates.showing_new;
            let displayed = if showing_new {
                &self.updates.new_notes
            } else {
                &self.updates.notes
            };
            let modal = Modal::new(Id::new("release-notes")).show(ctx, |ui| {
                ui.set_width((ctx.content_rect().width() - 48.).clamp(120., 660.));
                heading(
                    ui,
                    if showing_new || self.updates.automatic_notes {
                        tr("What's New")
                    } else {
                        tr("Changelog")
                    },
                );
                if let Some(notes) = displayed {
                    release_title(ui, notes, &self.artwork);
                    release_notes(
                        ui,
                        notes,
                        &devices,
                        (ctx.content_rect().height() - 240.).clamp(80., 460.),
                        &mut expanded,
                    );
                }
                if busy {
                    ui.spinner();
                    caption(ui, tr("Checking GitHub…"));
                }
                if !self.updates.notes_error.is_empty() {
                    caption(ui, notice(&self.updates.notes_error));
                }
                ui.horizontal(|ui| {
                    if let Some(notes) = displayed {
                        release_link(ui, notes);
                    }
                    ui.with_layout(
                        eframe::egui::Layout::right_to_left(eframe::egui::Align::Center),
                        |ui| {
                            close = primary(ui, tr("Close"), true);
                            refresh = command(ui, tr("Refresh")).clicked() && !busy;
                        },
                    );
                });
            });
            if let Some(error) = take_changelog_browser_error(ctx) {
                self.info(error);
            }
            self.set_changelog_devices_expanded(expanded);
            if close || modal.should_close() {
                if self.updates.automatic_notes
                    && self
                        .updates
                        .notes
                        .as_ref()
                        .is_some_and(Changelog::is_current)
                {
                    self.changelog_seen();
                }
                self.updates.cancel();
            } else if refresh {
                self.updates.notes_error.clear();
                let version = if showing_new {
                    self.updates
                        .new_notes
                        .as_ref()
                        .map(|notes| notes.version.clone())
                } else {
                    None
                };
                self.updates.run(ctx, move |_| {
                    if let Some(version) = version {
                        update::changelog_for(&version).map(Event::NewNotes)
                    } else {
                        update::changelog().map(Event::Notes)
                    }
                });
            }
            return;
        }
        let Some(offer) = self.updates.offer.clone() else {
            return;
        };
        let downloading = self.updates.incoming.is_some();
        let blocker = self.restart_blocker();
        let mut yes = false;
        let mut cancel = false;
        let modal = Modal::new(Id::new("install-release")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 48.).clamp(120., 660.));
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
                if let Some(notes) = &self.updates.new_notes {
                    release_title(ui, notes, &self.artwork);
                    release_notes(
                        ui,
                        notes,
                        &devices,
                        (ctx.content_rect().height() - 330.).clamp(60., 360.),
                        &mut expanded,
                    );
                }
                ui.add_space(6.);
                ui.label(tr(
                    "UnSynapsed will restart. Unsaved device edits will be lost.",
                ));
                if let Some(reason) = blocker {
                    caption(ui, notice(reason));
                }
                ui.add_space(10.);
                ui.horizontal(|ui| {
                    cancel = command(ui, tr("Not now")).clicked();
                    yes = primary(ui, tr("Yes, install and restart"), blocker.is_none());
                });
            }
        });
        if let Some(error) = take_changelog_browser_error(ctx) {
            self.info(error);
        }
        self.set_changelog_devices_expanded(expanded);
        if cancel || modal.should_close() {
            self.updates.cancel();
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
    fn release_acknowledgements() {
        assert_eq!(
            contributor_names(
                "Thanks to dudedagger42 for the workspace refactor and catalog work, Firely0 for Smart Polling and device controls, OOOytun for Naga V3 Pro profile switching, MChirodea for Linux sleep and shutdown lighting, and everyone who tested hardware, shared captures and reported issues."
            ),
            vec!["dudedagger42", "Firely0", "OOOytun", "MChirodea"]
        );
        assert_eq!(
            contributor_names(
                "Thanks to [Alice](https://github.com/Alice) for fixes, @alice for tests, and Bob for docs."
            ),
            vec!["Alice", "Bob"]
        );
        assert!(
            contributor_names("Fixed @Alice's device.\nThanks to everyone for testing.").is_empty()
        );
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
    fn device_note_matches_full_name_case_insensitively() {
        assert!(matches_device(
            "- Fixed Razer Basilisk V3 Pro 35K polling",
            "Basilisk V3 Pro 35K"
        ));
        assert!(!matches_device(
            "- Fixed Basilisk V3",
            "Basilisk V3 Pro 35K"
        ));
        assert!(!matches_device("Basilisk V30", "Basilisk V3"));
    }

    #[test]
    fn restart_waits_for_pairing_and_queued_device_edits() {
        let mut app = App::workspace(&Context::default());
        assert!(app.restart_blocker().is_none());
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
