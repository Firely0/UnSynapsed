//! Exporting an unsaved draft must not modify the library. Reuse Save's
//! in-memory rename rules, then verify the files with the real importer.
use super::*;
use crate::model::folders::Folders;
use std::{path::Path, sync::Arc};

struct Selection {
    macros: Vec<Sequence>,
    folders: Folders,
    current: Option<String>,
}

pub(super) struct Review {
    selection: Arc<Selection>,
    warning: &'static str,
    pending: Option<imports::Pending<Vec<Sequence>>>,
    preview: Option<Result<Vec<Sequence>>>,
    selected: usize,
}

enum Choice {
    Back,
    Json,
    Linked,
    Standalone,
}

impl App {
    pub(super) fn export_macros(&mut self, current: bool, xml: bool) -> Result<String> {
        let selection = self.macro_selection(current)?;
        if xml && selection.has_calls() {
            self.editor.xml_review = Some(Box::new(Review::new(selection)));
            return Ok(String::new());
        }
        selection.save(xml, None)
    }

    fn macro_selection(&self, current: bool) -> Result<Selection> {
        let (macros, folders) = if current {
            let next = self.staged_macro()?;
            let group = Sequence::dependency_order([&self.seq], &next.macros)?
                .into_iter()
                .cloned()
                .collect::<Vec<_>>();
            let folders = next.folders.subset(&group);
            (group, folders)
        } else {
            (self.library.macros.clone(), self.library.folders.clone())
        };
        Ok(Selection {
            macros,
            folders,
            current: current.then(|| self.seq.name.clone()),
        })
    }

    pub(super) fn xml_confirmation(&mut self, ui: &mut Ui) {
        let Some(review) = &mut self.editor.xml_review else {
            return;
        };
        let Some(choice) = review.show(ui) else {
            return;
        };
        self.editor.report = review
            .finish(choice)
            .unwrap_or_else(|e| format!("Export failed · {e:#}"));
        self.editor.xml_review = None;
    }
}

impl Selection {
    fn has_calls(&self) -> bool {
        self.macros
            .iter()
            .flat_map(|m| &m.steps)
            .any(|s| matches!(s, Step::Macro(_)))
    }

    fn preview(&self) -> Result<Vec<Sequence>> {
        synapse::standalone_xml(&self.macros, &self.folders, self.current.as_deref())
    }

    fn save(&self, xml: bool, standalone: Option<&[Sequence]>) -> Result<String> {
        let dir = crate::storage::exports()?;
        std::fs::create_dir_all(&dir)?;
        let (path, warning) = self.export_in(&dir, xml, standalone)?;
        let mut text = trf!("Exported to {0}", path.display());
        if !warning.is_empty() {
            text.push('\n');
            text.push_str(tr(warning));
        }
        Ok(text)
    }

    fn export_in(
        &self,
        dir: &Path,
        xml: bool,
        standalone: Option<&[Sequence]>,
    ) -> Result<(PathBuf, &'static str)> {
        let folders = &self.folders;
        let macros = standalone.unwrap_or(&self.macros);
        if xml {
            let out = synapse::export_xml(dir, macros, folders)?;
            return Ok((out, xml_warning(macros)));
        }
        let prefix = if self.current.is_some() {
            "macro"
        } else {
            "macros"
        };
        let out = dir.join(format!(
            "{prefix}-{}.json",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_millis()
        ));
        let mut temp = tempfile::NamedTempFile::new_in(dir)?;
        let mut copies = macros.to_vec();
        let warning = if crate::bindings::switch::clear_local_approvals(&mut copies) {
            crate::bindings::switch::REVIEW_LOCAL
        } else {
            ""
        };
        let macros = copies.as_slice();
        editing::write_organized_backup(&mut temp, macros, folders.clone())?;
        temp.as_file().sync_all()?;
        ensure!(
            temp.as_file().metadata()?.len() <= 32 * 1024 * 1024,
            "Backup exceeds the 32 MiB import limit. Export individual macros instead."
        );
        synapse::verify_backup(temp.path(), macros, folders)?;
        temp.persist_noclobber(&out)?;
        Ok((out, warning))
    }
}

impl Review {
    fn new(selection: Selection) -> Self {
        let selection = Arc::new(selection);
        let source = Arc::clone(&selection);
        let (pending, preview) = match imports::Pending::spawn(move || source.preview()) {
            Ok(task) => (Some(task), None),
            Err(e) => (None, Some(Err(e))),
        };
        Self {
            warning: xml_warning(&selection.macros),
            selection,
            pending,
            preview,
            selected: 0,
        }
    }

    fn finish(&self, choice: Choice) -> Result<String> {
        match choice {
            Choice::Back => Ok(String::new()),
            Choice::Json => self.selection.save(false, None),
            Choice::Linked => self.selection.save(true, None),
            Choice::Standalone => {
                let Some(Ok(checked)) = &self.preview else {
                    anyhow::bail!("Preparing preview…")
                };
                self.selection.save(true, Some(checked))
            }
        }
    }

    fn show(&mut self, ui: &mut Ui) -> Option<Choice> {
        if let Some(task) = &self.pending
            && let Some(preview) = task.poll(ui.ctx())
        {
            if let Ok(macros) = &preview
                && let Some(caller) = self
                    .selection
                    .macros
                    .iter()
                    .find(|m| m.steps.iter().any(|s| matches!(s, Step::Macro(_))))
            {
                self.selected = macros
                    .iter()
                    .position(|m| m.name == caller.name)
                    .unwrap_or_default();
            }
            self.preview = Some(preview);
            self.pending = None;
        }
        ui.label(tr("Synapse can change macro IDs when importing individual XML files. Linked macros may stop working. Keep a JSON backup."));
        caption(
            ui,
            tr(
                "Standalone XML replaces calls with a copy of each action. Check the rows again in the receiving editor.",
            ),
        );
        caption(
            ui,
            tr(
                "Files can include keystrokes and commands. Keep them private and review actions before using another player.",
            ),
        );
        if !self.warning.is_empty() {
            caption(ui, tr(self.warning));
        }
        if let Some(result) = &self.preview {
            match result {
                Ok(group) => {
                    if group.len() > 1 {
                        ComboBox::from_id_salt("standalone-files")
                            .width(ui.available_width())
                            .truncate()
                            .selected_text(format!(
                                "{} / {} · {}",
                                self.selected + 1,
                                group.len(),
                                group[self.selected].name
                            ))
                            .show_ui(ui, |ui| {
                                for (i, m) in group.iter().enumerate() {
                                    ui.selectable_value(&mut self.selected, i, &m.name);
                                }
                            });
                    }
                    self.rows(ui, group);
                }
                Err(e) => {
                    ui.label(notice(format!("Export failed · {e:#}")));
                }
            }
        } else {
            ui.spinner();
            caption(ui, tr("Preparing preview…"));
        }
        ui.horizontal_wrapped(|ui| {
            let json = if self.selection.current.is_some() {
                tr("Export current JSON")
            } else {
                tr("Export saved library JSON")
            };
            if command(ui, json).clicked() {
                return Some(Choice::Json);
            }
            if ui
                .add_enabled(
                    matches!(self.preview, Some(Ok(_))),
                    Raised(Button::new(tr("Export standalone XML")), false),
                )
                .clicked()
            {
                return Some(Choice::Standalone);
            }
            if small(ui, tr("Export linked XML")).clicked() {
                return Some(Choice::Linked);
            }
            if small(ui, tr("Back")).clicked() {
                return Some(Choice::Back);
            }
            None
        })
        .inner
    }

    fn rows(&self, ui: &mut Ui, group: &[Sequence]) {
        let after = &group[self.selected];
        let before = self
            .selection
            .macros
            .iter()
            .find(|m| m.name == after.name)
            .unwrap();
        ui.label(trf!(
            "{0} · {1} rows",
            after.name,
            format!("{} → {}", before.steps.len(), after.steps.len())
        ));
        ScrollArea::vertical()
            .id_salt(("standalone-rows", self.selected))
            .max_height(156.)
            .show_rows(ui, 21., after.steps.len(), |ui, range| {
                for i in range {
                    let step = &after.steps[i];
                    let label = match step {
                        Step::Text(s) => trf!("Text:  {0}", s),
                        Step::RunCommand(s) => trf!("Run Command:  {0}", s),
                        Step::Launch { target, .. } => {
                            format!("{} · {target}", notice(step.label()))
                        }
                        Step::LoopStart(n) => trf!("Start Loop     × {0}", n),
                        _ => notice(step.label()),
                    };
                    ui.add(Label::new(format!("{} · {label}", i + 1)).truncate())
                        .on_hover_text(label);
                }
            });
    }
}

fn xml_warning(macros: &[Sequence]) -> &'static str {
    // One Synapse 4 XML reader omits Type 9 even though its exporter
    // and the other reader understand MIndex. Keep the standard XML.
    if macros
        .iter()
        .flat_map(|m| &m.steps)
        .any(|s| matches!(s, Step::Audio(_) | Step::Media(_)))
    {
        "Some Synapse versions skip multimedia actions. Keep a JSON backup and check those rows after importing XML."
    } else {
        ""
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{bindings::switch::Action, catalog::levels::MicAction};

    #[test]
    fn current_xml_calls_require_confirmation_and_snapshot_draft_and_timing() -> Result<()> {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        app.library.macros = vec![
            Sequence {
                name: "A".into(),
                steps: vec![Step::Macro("B".into())],
            },
            Sequence {
                name: "B".into(),
                steps: vec![Step::Down(4), Step::Up(4)],
            },
            Sequence {
                name: "C".into(),
                steps: vec![Step::Wheel(true)],
            },
        ];
        app.open_sequence(app.library.macros[0].clone(), true);
        app.seq.name = "Draft".into();
        app.seq.steps.push(Step::Delay(45));
        app.editor.record.timing = 2;
        let before = app.library.clone();
        assert!(app.export_macros(true, true)?.is_empty());
        let review = app.editor.xml_review.take().unwrap();
        assert_eq!(
            review.selection.macros,
            [before.macros[1].clone(), app.seq.clone()]
        );
        assert_eq!(review.finish(Choice::Back)?, "");
        assert!(review.finish(Choice::Standalone).is_err());
        app.seq.steps.clear();
        let proposal = review.selection.preview()?;
        assert_eq!(
            proposal,
            [Sequence {
                name: "Draft".into(),
                steps: vec![Step::Down(4), Step::Up(4), Step::Delay(45)],
            }]
        );
        let dir = tempfile::tempdir()?;
        let (path, _) = review
            .selection
            .export_in(dir.path(), true, Some(&proposal))?;
        let (copy, _) = synapse::merge_preview(&Library::default(), synapse::read_group(&[path])?)?;
        assert_eq!(copy.macros, proposal);
        assert_eq!(copy.folders.delay_mode("Draft"), 2);
        assert_eq!(app.library, before);
        assert!(app.export_macros(false, true)?.is_empty());
        let saved = &app.editor.xml_review.as_ref().unwrap().selection;
        assert_eq!(saved.macros, app.library.macros);
        assert_eq!(saved.preview()?.len(), 3);
        app.open_files();
        assert!(app.editor.xml_review.is_none());
        Ok(())
    }

    #[test]
    fn json_exchange_keeps_the_profile_suggestion_and_forgets_approvals_in_both_directions()
    -> Result<()> {
        use crate::bindings::switch::{Local, REVIEW_LOCAL};
        let dir = tempfile::tempdir()?;
        let mut app = App::workspace(&Context::default());
        let action = Action::Local(Box::new(Local {
            model: WIRED,
            name: "Custom".into(),
            program: [6; 32],
            approval: [5; 32],
            scene: None,
        }));
        app.library.macros.push(Sequence {
            name: "Select".into(),
            steps: vec![Step::Switch(Box::new(action))],
        });
        let original = app.library.clone();
        let (path, note) = app
            .macro_selection(false)?
            .export_in(dir.path(), false, None)?;
        assert_eq!(note, REVIEW_LOCAL);
        let body = std::fs::read_to_string(&path)?;
        assert!(body.contains("Custom") && !body.contains("program") && !body.contains("approval"));
        let restored = synapse::read_group(std::slice::from_ref(&path))?;
        assert!(matches!(&restored.drafts[0].steps[0],
            Step::Switch(a) if matches!(a.as_ref(),Action::Choose{source,lighting:false} if source["localProfile"]=="Custom")));
        std::fs::write(&path, serde_json::to_vec(&original.macros)?)?;
        let forced = synapse::read_group(&[path])?;
        assert_eq!(forced.drafts, restored.drafts);
        assert_eq!(app.library, original);
        Ok(())
    }

    #[test]
    fn unsaved_rename_keeps_linked_media_and_folder_metadata() -> Result<()> {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let folder = app.library.folders.add(&[], "My music")?;
        let parent = Sequence {
            name: "Play".into(),
            steps: vec![Step::Macro("🎵".into())],
        };
        let child = Sequence {
            name: "🎵".into(),
            steps: vec![
                Step::Media(0xcd),
                Step::Media(0),
                Step::Audio(MicAction::Up),
            ],
        };
        app.library.macros = vec![parent.clone(), child.clone()];
        app.library.folders.place(&parent.name, &folder)?;
        app.library.folders.created.insert(parent.name.clone(), 42);
        app.library.folders.set_delay_mode(&child.name, 2);
        app.open_sequence(parent, true);
        app.editor.record.timing = 3;
        app.seq.name = "Lecteur • 演奏".into();
        app.seq.steps.push(Step::Switch(Box::new(Action::Choose {
            lighting: true,
            source: serde_json::json!({"LIndex": 3}),
        })));
        let before = app.library.clone();
        let dir = tempfile::tempdir()?;
        let (path, note) = app
            .macro_selection(true)?
            .export_in(dir.path(), false, None)?;
        assert!(note.is_empty());
        assert_eq!(before, app.library);
        let (copy, _) = synapse::merge_preview(&Library::default(), synapse::read_group(&[path])?)?;
        assert_eq!(copy.macros, [child.clone(), app.seq.clone()]);
        assert_eq!(copy.folders.entries[&app.seq.name], folder);
        assert_eq!(copy.folders.created[&app.seq.name], 42);
        assert_eq!(copy.folders.delay_mode(&child.name), 2);
        assert_eq!(copy.folders.delay_mode(&app.seq.name), 3);
        assert_eq!(xml_warning(std::slice::from_ref(&app.seq)), "");
        assert!(!xml_warning(&copy.macros).is_empty());
        let (path, _) = app
            .macro_selection(false)?
            .export_in(dir.path(), false, None)?;
        assert_eq!(synapse::read_group(&[path])?.drafts, before.macros);
        Ok(())
    }
    #[test]
    fn new_macro_exports_in_its_chosen_folder() -> Result<()> {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let folder = app.library.folders.add(&[], "Movement")?;
        app.execute(Intent::InFolder(folder.clone()));
        app.seq.name = "Jump".into();
        app.seq.steps = vec![Step::Down(4), Step::Up(4)];
        let dir = tempfile::tempdir()?;
        let (path, _) = app
            .macro_selection(true)?
            .export_in(dir.path(), false, None)?;
        let (copy, _) = synapse::merge_preview(
            &Library::default(),
            synapse::read_group(std::slice::from_ref(&path))?,
        )?;
        assert_eq!(copy.folders.entries["Jump"], folder);
        assert!(synapse::verify_backup(&path, &copy.macros, &Default::default()).is_err());
        assert!(app.library.macros.is_empty());
        Ok(())
    }
}
