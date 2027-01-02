//! Show source names verbatim and unsupported sections before any merge.
use super::*;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Group {
    #[default]
    Profiles,
    Macros,
    Scenes,
    Links,
}

#[derive(Default)]
pub(super) struct List {
    group: Group,
    page: usize,
    filter: String,
}

pub(super) fn chosen(source: &Source) -> bool {
    source.profiles.iter().any(|p| p.supported && p.selected)
        || source.macros.iter().any(|m| m.selected)
        || source.scenes.iter().any(|s| s.selected && s.data.is_some())
}

pub(super) fn page(ui: &mut Ui, count: usize, index: &mut usize) -> std::ops::Range<usize> {
    const SIZE: usize = 6;
    let pages = count.div_ceil(SIZE);
    *index = (*index).min(pages.saturating_sub(1));
    if pages > 1 {
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(*index > 0, Button::new(tr("Previous")))
                .clicked()
            {
                *index -= 1;
            }
            caption(ui, trf!("{0} of {1}", *index + 1, pages));
            if ui
                .add_enabled(*index + 1 < pages, Button::new(tr("Next")))
                .clicked()
            {
                *index += 1;
            }
        });
    }
    *index * SIZE..((*index + 1) * SIZE).min(count)
}

pub(super) fn skipped(ui: &mut Ui, n: usize) {
    if n > 0 {
        ui.colored_label(
            ui.visuals().warn_fg_color,
            format!("{} ({n})", tr("Skipped")),
        );
    }
}

// Keep unknown source feature names verbatim for diagnostics.
fn section_label(section: &str) -> &str {
    match section {
        "Mappings" => tr("Button assignments"),
        "KeymapItem" => tr("Inactive keymaps"),
        "DKMPages" => tr("Inactive key pages"),
        _ => section,
    }
}

fn sections(names: &[String]) -> String {
    names
        .iter()
        .map(|name| section_label(name))
        .collect::<Vec<_>>()
        .join(", ")
}

impl Group {
    fn label(self) -> &'static str {
        match self {
            Self::Profiles => tr("Profiles"),
            Self::Macros => tr("Macros"),
            Self::Scenes => tr("Lighting scenes"),
            Self::Links => tr("Linked Games"),
        }
    }
    fn len(self, s: &Source) -> usize {
        match self {
            Self::Profiles => s.profiles.len(),
            Self::Macros => s.macros.len(),
            Self::Scenes => s.scenes.len(),
            Self::Links => s.games.len(),
        }
    }
    fn matches(self, s: &Source, i: usize, filter: &str) -> bool {
        let has = |text: &str| text.to_lowercase().contains(filter);
        match self {
            Self::Profiles => {
                let row = &s.profiles[i];
                has(&row.name)
                    || has(&device_name(row.pid))
                    || has(&format!("{:04X}", row.pid))
                    || row
                        .features
                        .iter()
                        .chain(&row.omitted)
                        .any(|name| has(name) || has(section_label(name)))
            }
            Self::Macros => has(&s.macros[i].sequence.name),
            Self::Scenes => has(&s.scenes[i].title),
            Self::Links => s.games[i].filename.as_deref().is_some_and(has),
        }
    }
    fn set(self, s: &mut Source, i: usize, selected: bool) {
        match self {
            Self::Profiles => s.profiles[i].selected = selected && s.profiles[i].supported,
            Self::Macros => s.macros[i].selected = selected,
            Self::Scenes => s.scenes[i].selected = selected && s.scenes[i].data.is_some(),
            Self::Links => {}
        }
    }
    fn row(self, ui: &mut Ui, s: &mut Source, i: usize) {
        match self {
            Self::Profiles => {
                let item = &mut s.profiles[i];
                let name = format!(
                    "{} · {:04X} · {}",
                    device_name(item.pid),
                    item.pid,
                    item.name
                );
                ui.add_enabled(item.supported, Checkbox::new(&mut item.selected, name));
                if !item.supported {
                    ui.label(tr("Unsupported"));
                }
                if !item.features.is_empty() {
                    ui.add(Label::new(sections(&item.features)).wrap());
                }
                if !item.omitted.is_empty() {
                    ui.add(
                        Label::new(
                            RichText::new(format!(
                                "{} · {}",
                                tr("Skipped"),
                                sections(&item.omitted)
                            ))
                            .color(ui.visuals().warn_fg_color),
                        )
                        .wrap(),
                    );
                }
                skipped(ui, item.skipped);
            }
            Self::Macros => {
                let item = &mut s.macros[i];
                ui.checkbox(&mut item.selected, &item.sequence.name);
            }
            Self::Scenes => {
                let item = &mut s.scenes[i];
                ui.add_enabled(
                    item.data.is_some(),
                    Checkbox::new(&mut item.selected, &item.title),
                );
                for note in item.review_notes() {
                    ui.add(Label::new(notice(note)).wrap());
                }
            }
            Self::Links => {
                let item = &s.games[i];
                ui.strong(item.filename.as_deref().unwrap_or_else(|| tr("Unknown")));
                for &id in &item.profiles {
                    let p = &s.profiles[id];
                    ui.add(Label::new(format!("{} · {}", device_name(p.pid), p.name)).wrap());
                }
                for &id in &item.scenes {
                    ui.label(trf!("Scene · {0}", &s.scenes[id].title));
                }
                skipped(ui, item.skipped);
            }
        }
    }
}

impl List {
    pub(super) fn show(&mut self, ui: &mut Ui, source: &mut Source) {
        let groups = [Group::Profiles, Group::Macros, Group::Scenes, Group::Links];
        if self.group.len(source) == 0
            && let Some(g) = groups.into_iter().find(|g| g.len(source) > 0)
        {
            self.group = g;
        }
        skipped(ui, source.skipped);
        ui.horizontal_wrapped(|ui| {
            for g in groups {
                let n = g.len(source);
                if n > 0
                    && ui
                        .selectable_value(&mut self.group, g, format!("{} ({n})", g.label()))
                        .changed()
                {
                    self.page = 0;
                    self.filter.clear();
                }
            }
        });
        let group = self.group;
        let n = group.len(source);
        if n > 6
            && ui
                .add(
                    TextEdit::singleline(&mut self.filter)
                        .hint_text(tr("Search"))
                        .desired_width(f32::INFINITY),
                )
                .changed()
        {
            self.page = 0;
        }
        let term = self.filter.trim().to_lowercase();
        let rows = (0..n)
            .filter(|i| term.is_empty() || group.matches(source, *i, &term))
            .collect::<Vec<_>>();
        if rows.is_empty() {
            caption(ui, tr("No matches"));
            return;
        }
        match group {
            Group::Links => caption(
                ui,
                tr(
                    "Choose each local program by file name. Suggestions stay off until you save a link in Linked Games.",
                ),
            ),
            _ => {
                ui.horizontal_wrapped(|ui| {
                    for (selected, title) in [(true, tr("Select all")), (false, tr("Deselect all"))]
                    {
                        if command(ui, title).clicked() {
                            for &i in &rows {
                                group.set(source, i, selected);
                            }
                        }
                    }
                });
            }
        }
        let range = page(ui, rows.len(), &mut self.page);
        for &i in &rows[range] {
            ui.push_id(i, |ui| group.row(ui, source, i));
        }
    }
}
