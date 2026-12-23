//! Shortcuts saved as native key assignments. The linked application is a
//! suggestion for the chooser, never an executable to start or a condition on
//! the button. The normal profile switching rules still apply.
use super::*;

struct Command {
    app: &'static str,
    label: &'static str,
    keys: Chord,
    families: &'static str,
    name: &'static str,
}
static COMMANDS: std::sync::LazyLock<Vec<Command>> = std::sync::LazyLock::new(|| {
    include_str!("../../../devices/app-commands.tsv")
        .lines()
        .filter(|s| !s.starts_with('#') && !s.is_empty())
        .map(|line| {
            let fields = line.split('\t').collect::<Vec<_>>();
            let [app, label, families, mods, usage, name] = fields[..] else {
                panic!("Invalid application command")
            };
            Command {
                app,
                label,
                families,
                keys: Chord {
                    mods: mods.parse().expect("modifiers"),
                    usage: usage.parse().expect("key"),
                },
                name,
            }
        })
        .collect()
});

fn app_id(name: &str) -> String {
    let name = name.trim().to_ascii_lowercase();
    let base = name.strip_suffix(".exe").unwrap_or(&name);
    match base {
        "ms-teams" | "teams" => "msteams".into(),
        "adobe premiere pro" => "adobepremierepro".into(),
        "davinci resolve" => "resolve".into(),
        other => other.into(),
    }
}

#[derive(Default)]
pub(super) struct Picker {
    app: Option<&'static str>,
    query: String,
}
pub(super) fn choices(keyboard: bool) -> impl Iterator<Item = OptionRow> {
    Picker::commands(keyboard).map(|c| OptionRow {
        label: format!("{} · {} · {}", c.label, tr(c.name), c.keys.label()),
        binding: c.keys.binding(),
    })
}
impl Picker {
    fn commands(keyboard: bool) -> impl Iterator<Item = &'static Command> {
        COMMANDS
            .iter()
            .filter(move |row| row.families.contains(if keyboard { 'K' } else { 'M' }))
    }
    fn initial(keyboard: bool, linked: &str) -> Option<&'static str> {
        let id = app_id(linked);
        Self::commands(keyboard)
            .find(|c| c.app == id || c.label.eq_ignore_ascii_case(linked))
            .map(|c| c.app)
    }
    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        keyboard: bool,
        linked: &str,
        current: &Binding,
    ) -> Option<Binding> {
        let mut selected = None;
        ui.vertical(|ui| {
            let mut programs = Self::commands(keyboard).map(|c| (c.app, c.label)).collect::<Vec<_>>();
            programs.dedup();
            if self.app.is_none() {
                self.app = Self::initial(keyboard, linked);
            }
            ui.horizontal_wrapped(|ui| {
                ComboBox::from_id_salt("program")
                    .selected_text(
                        programs
                            .iter()
                            .find(|p| Some(p.0) == self.app)
                            .map_or(tr("All applications"), |p| p.1),
                    )
                    .width(ui.available_width().min(192.))
                    .truncate()
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.app, Some(""), tr("All applications"));
                        for &(id, label) in &programs {
                            ui.selectable_value(&mut self.app, Some(id), label);
                        }
                    });
                if small(ui, tr("Clear")).clicked() {
                    self.query.clear();
                    self.app = Some("");
                }
            });
            ui.add(
                TextEdit::singleline(&mut self.query)
                    .hint_text(tr("Find an action or shortcut"))
                    .desired_width(f32::INFINITY),
            );
            let q = self.query.trim().to_lowercase();
            let filter = self.app.unwrap_or("");
            ScrollArea::vertical()
                .id_salt(("program-keys", filter, &q))
                .max_height(280.)
                .show(ui, |ui| {
                    let mut previous = "";
                    for c in Self::commands(keyboard).filter(|c| filter.is_empty() || filter == c.app) {
                        let key = c.keys.label();
                        if !q.is_empty() && ![c.name, tr(c.name), c.label, &key].iter().any(|v| v.to_lowercase().contains(&q)) {
                            continue;
                        }
                        if previous != c.app && filter.is_empty() {
                            overline(ui, c.label);
                        }
                        previous = c.app;
                        let binding = c.keys.binding();
                        if ui
                            .selectable_label(*current == binding, format!("{}   ·   {key}", tr(c.name)))
                            .clicked()
                        {
                            selected = Some(binding);
                        }
                    }
                    if previous.is_empty() {
                        caption(ui, tr("No matching commands"));
                    }
                });
            caption(
                ui,
                tr("Sends the shortcut to the focused app. Link the profile in Linked Games for automatic switching."),
            );
        });
        selected
    }
}

impl App {
    pub(super) fn preferred_application(&self, model: u16) -> String {
        let Some((profile, onboard)) = (if model == WIRED {
            Some((self.profile_label(Target::Mouse), &self.library.onboard))
        } else {
            self.library
                .products
                .get(&model)
                .map(|s| (s.selected.as_str(), &s.onboard))
        }) else {
            return String::new();
        };
        self.game_links()
            .iter()
            .find_map(|(name, g)| {
                if g.removed {
                    return None;
                }
                let slot = g.devices.get(&model)?;
                (onboard.get(&slot.id).unwrap_or(&slot.label) == profile)
                    .then(|| g.filename(name).to_owned())
            })
            .unwrap_or_else(|| profile.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_app_commands_round_trip_and_follow_input_family() {
        for (keyboard, count, programs) in [(false, 146, 10), (true, 178, 12)] {
            let mut keys = BTreeSet::new();
            let mut apps = BTreeSet::new();
            for c in Picker::commands(keyboard) {
                apps.insert(c.app);
                assert!(keys.insert((c.app, c.name)));
                let b = c.keys.binding();
                assert_eq!(Binding::from_report(&b.encode().unwrap()), Some(b));
                assert!(!c.keys.label().contains('?'));
            }
            assert_eq!(keys.len(), count);
            assert_eq!(apps.len(), programs);
        }
        assert_eq!(Picker::initial(false, "Photoshop.EXE"), Some("photoshop"));
        assert_eq!(Picker::initial(true, "ms-teams.exe"), Some("msteams"));
        assert_eq!(Picker::initial(true, "Resolve"), Some("resolve"));
        assert_eq!(Picker::initial(false, "Resolve"), None);
        assert_eq!(Picker::initial(false, ""), None);
        let tab = Picker::commands(false)
            .find(|c| c.name == "Navigate between fields")
            .unwrap();
        assert_eq!(tab.keys, Chord { mods: 2, usage: 43 });
    }
}
