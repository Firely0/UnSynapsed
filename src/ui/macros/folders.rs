use super::*;
use crate::model::folders::{Folder, Folders};
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct Organization {
    pub(super) dialog: Option<Dialog>,
    pub(super) destination: Folder,
    collapsed: BTreeSet<Folder>,
    pub(super) sort_open: bool,
}
pub(super) enum Dialog {
    New(Folder, String),
    Rename(Folder, String),
    Remove(Folder, bool),
}
impl Dialog {
    fn apply(&self, f: &mut Folders) -> Result<()> {
        match self {
            Self::New(parent, name) => {
                f.add(parent, name.trim())?;
            }
            Self::Rename(src, name) => f.relocate(src, &src[..src.len() - 1], Some(name.trim()))?,
            Self::Remove(src, true) => f.delete_tree(src)?,
            Self::Remove(src, false) => f.relocate(src, &src[..src.len() - 1], None)?,
        }
        Ok(())
    }
}
#[derive(Clone)]
enum Item {
    Folder(Folder),
    File(String),
}
impl Item {
    fn can_move(&self, into: &Folder, f: &Folders) -> bool {
        match self {
            Self::Folder(p) => !into.starts_with(p) && p[..p.len() - 1] != into[..],
            Self::File(name) => f.entries.get(name).map_or(!into.is_empty(), |p| p != into),
        }
    }
    fn place(&self, dest: &Folder, f: &mut Folders) -> Result<()> {
        match self {
            Self::Folder(src) => f.relocate(src, dest, src.last().map(String::as_str)),
            Self::File(name) => f.place(name, dest),
        }
    }
}
#[derive(Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) enum Sort {
    #[default]
    Asc,
    Desc,
    Latest,
    Oldest,
}
impl Sort {
    fn label(self) -> &'static str {
        match self {
            Self::Asc => tr("Alphabetical (A to Z)"),
            Self::Desc => tr("Alphabetical (Z to A)"),
            Self::Latest => tr("Latest"),
            Self::Oldest => tr("Oldest"),
        }
    }
}

#[derive(Clone, Copy)]
enum Entry<'a> {
    Folder(&'a String, &'a Tree),
    Macro(usize),
}

#[derive(Default)]
struct Tree {
    created: u64,
    folders: BTreeMap<String, Tree>,
    files: Vec<usize>,
}
impl Tree {
    fn at(&mut self, p: &[String]) -> &mut Tree {
        p.iter().fold(self, |tree, name| {
            tree.folders.entry(name.clone()).or_default()
        })
    }
    fn build(lib: &Library, q: &str) -> Self {
        let mut root = Self::default();
        for p in &lib.folders.paths {
            if p.iter().any(|n| n.to_lowercase().contains(q)) {
                root.at(p);
            }
        }
        for (index, m) in lib.macros.iter().enumerate() {
            let p = lib
                .folders
                .entries
                .get(&m.name)
                .map_or(&[][..], Vec::as_slice);
            if m.name.to_lowercase().contains(q) || p.iter().any(|n| n.to_lowercase().contains(q)) {
                root.at(p).files.push(index);
            }
        }
        for (p, date) in &lib.folders.folder_dates {
            if let Some(node) = p
                .iter()
                .try_fold(&mut root, |node, k| node.folders.get_mut(k))
            {
                node.created = *date;
            }
        }
        root
    }
    fn ordered<'a>(&'a self, lib: &Library, by: Sort) -> Vec<Entry<'a>> {
        // The picker reorders references only. Stored indices identify
        // assignments, including files with a name shared by a folder.
        let mut rows = self
            .folders
            .iter()
            .map(|(n, f)| Entry::Folder(n, f))
            .chain(self.files.iter().copied().map(Entry::Macro))
            .collect::<Vec<_>>();
        match by {
            Sort::Asc | Sort::Desc => {
                rows.sort_by_cached_key(|row| {
                    let name = match row {
                        Entry::Folder(n, _) => n.as_str(),
                        Entry::Macro(i) => lib.macros[*i].name.as_str(),
                    };
                    (
                        !name.starts_with(|c: char| c.is_ascii_punctuation()),
                        name.to_lowercase(),
                    )
                });
            }
            Sort::Latest | Sort::Oldest => {
                rows.sort_by_key(|row| match row {
                    Entry::Folder(_, f) => f.created,
                    Entry::Macro(i) => lib
                        .folders
                        .created
                        .get(&lib.macros[*i].name)
                        .copied()
                        .unwrap_or(0),
                });
            }
        }
        if matches!(by, Sort::Desc | Sort::Latest) {
            rows.reverse();
        }
        rows
    }
}
enum Choice {
    Action(Intent),
    Edit(Dialog),
    Move(Item, Folder),
}
fn move_menu(ui: &mut Ui, f: &Folders, item: &Item, choose: &mut Option<Choice>) {
    if f.paths.is_empty() {
        return;
    }
    ui.menu_button(tr("Move to"), |ui| {
        ScrollArea::vertical().max_height(236.).show(ui, |ui| {
            for dest in std::iter::once(&vec![]).chain(&f.paths) {
                if !item.can_move(dest, f) {
                    continue;
                }
                let name = if dest.is_empty() {
                    tr("My Macros").into()
                } else {
                    dest.join("  /  ")
                };
                if ui
                    .add(Button::new(&name).truncate())
                    .on_hover_text(&name)
                    .clicked()
                {
                    *choose = Some(Choice::Move(item.clone(), dest.clone()));
                    ui.close();
                }
            }
        });
    });
}
impl App {
    pub(super) fn add_folder(&mut self, parent: Folder) {
        self.editor.organization.dialog = Some(Dialog::New(parent, String::new()));
    }
    fn save_folders(&mut self, folders: Folders) {
        if folders == self.library.folders {
            return;
        }
        let mut library = self.library.clone();
        library.folders = folders;
        if let Err(e) = self.commit_library(library) {
            self.info(e.to_string());
            return;
        }
        self.reconcile_folders();
    }
    fn reconcile_folders(&mut self) {
        let org = &mut self.editor.organization;
        if !self.library.folders.paths.contains(&org.destination) {
            org.destination.clear();
        }
        org.collapsed
            .retain(|p| self.library.folders.paths.contains(p));
    }
    fn prepare_folder_delete(&self, path: &[String]) -> Result<Library> {
        let removing = self.library.folders.contents(path);
        ensure!(
            !self.dirty(),
            "Save or discard the current macro edits first."
        );
        if let Some(reason) = self.deletion_blocker(&removing) {
            anyhow::bail!(reason);
        }
        let mut next = self.library.clone();
        next.folders.delete_tree(path)?;
        next.macros.retain(|m| !removing.contains(m.name.as_str()));
        Ok(next)
    }
    fn delete_folder(&mut self, path: &[String]) -> Result<()> {
        let next = self.prepare_folder_delete(path)?;
        let removed = self.library.macros.len() - next.macros.len();
        self.commit_library(next)?;
        let missing = |name: &String| !self.library.macros.iter().any(|m| m.name == *name);
        if self.local_macro.as_ref().is_some_and(missing) {
            self.local_macro = None;
        }
        if self.editor.saved.as_ref().is_some_and(missing) {
            self.open_sequence(Sequence::default(), false);
            self.first_macro();
        }
        self.reconcile_folders();
        self.msg = format!(
            "Deleted local folder. Removed {removed} macros. Device settings are unchanged."
        );
        Ok(())
    }
    pub(super) fn folder_dialog(&mut self, ctx: &Context) -> bool {
        let Some(mut dialog) = self.editor.organization.dialog.take() else {
            return false;
        };
        let mut done = false;
        let mut saved = None;
        let result = Modal::new(Id::new("macro-folder")).show(ctx, |ui| {
            ui.set_width(350.);
            let title = match dialog {
                Dialog::New(..) => tr("Add folder"),
                Dialog::Rename(..) => tr("Rename folder"),
                Dialog::Remove(..) => tr("Remove folder"),
            };
            heading(ui, title);
            let mut accept = false;
            match &mut dialog {
                Dialog::New(_, n) | Dialog::Rename(_, n) => {
                    let r = ui.add(TextEdit::singleline(n).desired_width(344.).hint_text(tr("Folder name")));
                    r.request_focus();
                    accept = ui.input(|i| i.key_pressed(Key::Enter));
                }
                Dialog::Remove(path, contents) => {
                    ui.label(trf!("Remove “{0}”?", path.join(" / ")));
                    let names = self.library.folders.contents(path);
                    if !names.is_empty() || self.library.folders.paths.iter().any(|p| p.len() > path.len() && p.starts_with(path)) {
                        ui.checkbox(contents, tr("Also delete all macros and subfolders"));
                        if *contents {
                            caption(
                                ui,
                                trf!("{0} local macros will be deleted. This cannot be undone. Onboard copies stay on the device.", names.len()),
                            );
                            ScrollArea::vertical().max_height(148.).show(ui, |ui| {
                                for n in &names {
                                    ui.label(*n);
                                }
                            });
                        } else {
                            caption(ui, tr("Keep all contents and move them up one level."));
                        }
                    }
                }
            }
            let mut f = self.library.folders.clone();
            let check = dialog.apply(&mut f);
            if let Err(e) = &check {
                caption(ui, notice(e.to_string()));
            }
            let button = match dialog {
                Dialog::Remove(_, true) => tr("Delete folder and contents"),
                Dialog::Remove(_, false) => tr("Remove"),
                _ => tr("Save"),
            };
            ui.horizontal_wrapped(|ui| {
                done = command(ui, tr("Cancel")).clicked();
                if (primary(ui, button, check.is_ok()) || accept) && check.is_ok() {
                    saved = Some(f);
                }
            });
        });
        if let Some(f) = saved {
            if let Dialog::Remove(path, true) = &dialog {
                if let Err(e) = self.delete_folder(path) {
                    self.info(format!("Nothing was deleted. {e:#}"));
                }
            } else {
                self.save_folders(f);
            }
        } else if !done && !result.should_close() {
            self.editor.organization.dialog = Some(dialog);
        }
        true
    }
    fn drop_folder(&self, entry: &Response, dest: &Folder, choice: &mut Option<Choice>, ui: &Ui) {
        if entry
            .dnd_hover_payload::<Item>()
            .is_some_and(|v| v.can_move(dest, &self.library.folders))
        {
            ui.painter()
                .rect_stroke(entry.rect, 2., Stroke::new(1., GREEN), StrokeKind::Inside);
            if let Some(item) = entry.dnd_release_payload::<Item>() {
                *choice = Some(Choice::Move((*item).clone(), dest.clone()));
            }
        }
    }
    fn folder_tree(&mut self, ui: &mut Ui, tree: &Tree, at: &Folder, choice: &mut Option<Choice>) {
        for row in tree.ordered(&self.library, self.editor.record.sort) {
            match row {
                Entry::Folder(name, node) => {
                    let mut p = at.clone();
                    p.push(name.clone());
                    ui.push_id(&p, |ui| {
                        let expanded = !self.editor.search.is_empty()
                            || !self.editor.organization.collapsed.contains(&p);
                        let item = Item::Folder(p.clone());
                        let text = format!("{}  {name}", if expanded { "▼" } else { "▶" });
                        let r = ui
                            .add(
                                Button::selectable(false, RichText::new(text).color(GREEN))
                                    .truncate()
                                    .sense(Sense::click_and_drag())
                                    .min_size(vec2(ui.available_width(), 25.)),
                            )
                            .on_hover_text(p.join(" / "));
                        if r.clicked() {
                            if expanded {
                                self.editor.organization.collapsed.insert(p.clone());
                            } else {
                                self.editor.organization.collapsed.remove(&p);
                            }
                        }
                        r.dnd_set_drag_payload(item.clone());
                        self.drop_folder(&r, &p, choice, ui);
                        r.context_menu(|ui| {
                            if ui.button(tr("New Macro")).clicked() {
                                *choice = Some(Choice::Action(Intent::InFolder(p.clone())));
                            }
                            if ui.button(tr("Add folder")).clicked() {
                                *choice = Some(Choice::Edit(Dialog::New(p.clone(), String::new())));
                            }
                            if ui.button(tr("Rename")).clicked() {
                                *choice =
                                    Some(Choice::Edit(Dialog::Rename(p.clone(), name.clone())));
                            }
                            move_menu(ui, &self.library.folders, &item, choice);
                            if ui.button(tr("Remove folder")).clicked() {
                                *choice = Some(Choice::Edit(Dialog::Remove(p.clone(), false)));
                            }
                        });
                        if expanded {
                            if at.len() < 6 {
                                ui.indent("folder", |ui| self.folder_tree(ui, node, &p, choice));
                            } else {
                                self.folder_tree(ui, node, &p, choice);
                            }
                        }
                    });
                }
                Entry::Macro(i) => {
                    let name = &self.library.macros[i].name;
                    let item = Item::File(name.clone());
                    let r = ui
                        .add(
                            Button::selectable(self.editor.saved.as_ref() == Some(name), name)
                                .truncate()
                                .sense(Sense::click_and_drag())
                                .min_size(vec2(ui.available_width(), 25.)),
                        )
                        .on_hover_text(name);
                    r.dnd_set_drag_payload(item.clone());
                    if r.clicked() {
                        *choice = Some(Choice::Action(Intent::Load(i)));
                    }
                    r.context_menu(|ui| {
                        for (label, op) in [
                            (tr("Duplicate"), LibraryAction::Duplicate),
                            (tr("Rename"), LibraryAction::Rename),
                            (tr("Delete"), LibraryAction::Remove),
                        ] {
                            if ui.button(label).clicked() {
                                *choice = Some(Choice::Action(Intent::Library(i, op)));
                            }
                        }
                        move_menu(ui, &self.library.folders, &item, choice);
                    });
                }
            }
        }
    }
    pub(super) fn library_picker(&mut self, ui: &mut Ui) -> Option<Intent> {
        ui.set_width(290.);
        ui.add(
            TextEdit::singleline(&mut self.editor.search)
                .hint_text(tr("Search macros"))
                .desired_width(286.),
        );
        let q = self.editor.search.to_lowercase();
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr("SORT BY")).color(SOFT));
            let org = &mut self.editor.organization;
            let sort = &mut self.editor.record.sort;
            let b = ui.add(
                Button::new(sort.label())
                    .right_text("▼")
                    .min_size(vec2(205., 26.)),
            );
            if b.clicked() {
                org.sort_open = !org.sort_open;
            }
        });
        let org = &mut self.editor.organization;
        if org.sort_open {
            // An independent egui ComboBox here would dismiss the picker.
            ui.indent("macro-sort", |ui| {
                for order in [Sort::Asc, Sort::Desc, Sort::Latest, Sort::Oldest] {
                    if ui
                        .selectable_value(&mut self.editor.record.sort, order, order.label())
                        .clicked()
                    {
                        org.sort_open = false;
                        self.editor.store_record = true;
                    }
                }
            });
        }
        let tree = Tree::build(&self.library, &q);
        let mut choice = None;
        ui.horizontal(|ui| {
            let root = ui.add(Button::selectable(false, tr("My Macros")).min_size(vec2(158., 25.)));
            self.drop_folder(&root, &vec![], &mut choice, ui);
            if ui.button(tr("+ Folder")).clicked() {
                choice = Some(Choice::Edit(Dialog::New(vec![], String::new())));
            }
        });
        if tree.files.is_empty() && tree.folders.is_empty() {
            caption(
                ui,
                if q.is_empty() {
                    tr("No saved macros")
                } else {
                    tr("No matches")
                },
            );
        }
        self.folder_tree(ui, &tree, &vec![], &mut choice);
        ui.separator();
        if ui.button(tr("Import or export…")).clicked() {
            self.open_files();
            ui.close();
        }
        match choice? {
            Choice::Action(action) => return Some(action),
            Choice::Edit(dialog) => {
                self.editor.organization.dialog = Some(dialog);
                Popup::close_all(ui.ctx());
            }
            Choice::Move(item, dest) => {
                let mut f = self.library.folders.clone();
                match item.place(&dest, &mut f) {
                    Ok(()) => {
                        self.editor.organization.collapsed.remove(&dest);
                        self.save_folders(f);
                    }
                    Err(e) => self.info(e.to_string()),
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn deleting_a_folder_is_atomic_and_protects_outside_callers() -> Result<()> {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        app.library = Library::default();
        for name in ["Parent", "Child", "Other"] {
            let steps = if name == "Child" {
                vec![Step::Wheel(true)]
            } else {
                vec![Step::Macro("Child".into())]
            };
            app.library.macros.push(Sequence {
                name: name.into(),
                steps,
            });
        }
        let f = &mut app.library.folders;
        let root = f.add(&[], "Keep")?;
        let parent = f.add(&root, "Drop")?;
        let sub = f.add(&parent, "Sub")?;
        f.place("Parent", &parent)?;
        f.place("Child", &sub)?;
        f.place("Other", &root)?;
        f.folder_dates.push((sub.clone(), 1));
        f.created.insert("Child".into(), 2);
        assert!(
            app.prepare_folder_delete(&parent)
                .err()
                .unwrap()
                .to_string()
                .contains("Other")
        );
        assert_eq!(app.library.macros.len(), 3);
        app.library.macros[2].steps = vec![Step::Wheel(false)];
        let next = app.prepare_folder_delete(&parent)?;
        assert_eq!(next.macros.len(), 1);
        assert_eq!(next.macros[0].name, "Other");
        assert_eq!(next.folders.paths, [root].into());
        assert!(next.folders.created.is_empty() && next.folders.folder_dates.is_empty());
        next.folders.validate(&next.macros)?;
        assert!(app.prepare_folder_delete(&[]).is_err());
        assert_eq!(app.library.macros.len(), 3);
        Ok(())
    }
    #[test]
    fn sort_mixes_folders_and_macros_without_reordering_bindings() -> Result<()> {
        let mut lib = Library::default();
        for n in ["Zeta", "abc", "!Dance", "jump", "Run"] {
            lib.macros.push(Sequence {
                name: n.into(),
                ..Default::default()
            });
        }
        let f = lib.folders.add(&[], "Games")?;
        lib.folders.place("jump", &f)?;
        lib.folders
            .created
            .extend([("Zeta".into(), 22), ("!Dance".into(), 10)]);
        lib.folders.folder_dates.push((f, 14));
        let tree = Tree::build(&lib, "");
        let indices = |by| {
            tree.ordered(&lib, by)
                .iter()
                .map(|row| match row {
                    Entry::Folder(..) => 5,
                    Entry::Macro(i) => *i,
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(indices(Sort::Asc), [2, 1, 5, 4, 0]);
        assert_eq!(indices(Sort::Desc), [0, 4, 5, 1, 2]);
        assert_eq!(indices(Sort::Latest), [0, 5, 2, 4, 1]);
        assert_eq!(indices(Sort::Oldest), [1, 4, 2, 5, 0]);
        assert_eq!(lib.macros[0].name, "Zeta");
        assert_eq!(Tree::build(&lib, "jum").folders["Games"].files, [3]);
        Ok(())
    }
    #[test]
    fn names_are_stable_through_picker_actions_rename_backup_and_reimport() -> Result<()> {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let a = app.library.folders.add(&[], "Games")?;
        let b = app.library.folders.add(&a, "Movement")?;
        app.execute(Intent::InFolder(b.clone()));
        app.seq = Sequence {
            name: "Jump".into(),
            steps: vec![Step::Down(4), Step::Up(4)],
        };
        app.library = app.staged_macro()?;
        assert_eq!(app.library.folders.entries["Jump"], b);
        app.execute(Intent::Library(0, LibraryAction::Duplicate));
        assert_eq!(app.editor.organization.destination, b);
        app.execute(Intent::Load(0));
        app.seq.name = "Leap".into();
        let lib = app.staged_macro()?;
        assert_eq!(lib.folders.entries["Leap"], b);
        assert!(!lib.folders.entries.contains_key("Jump"));
        let tree = Tree::build(&lib, "leap");
        assert_eq!(tree.folders["Games"].folders["Movement"].files, [0]);
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("group.json");
        editing::write_organized_backup(
            std::fs::File::create(&path)?,
            &lib.macros,
            lib.folders.clone(),
        )?;
        let read = || synapse::read_group(std::slice::from_ref(&path));
        let (mut copy, _) = synapse::merge_preview(&Library::default(), read()?)?;
        assert_eq!(copy, lib);
        copy.folders.place("Leap", &a)?;
        assert_eq!(synapse::merge_preview(&copy, read()?)?.0, copy);
        Ok(())
    }
}
