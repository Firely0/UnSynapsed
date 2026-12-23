//! Exporting an unsaved draft must not modify the library. Reuse Save's
//! in-memory rename rules, then verify the files with the real importer.
use super::*;
use std::path::Path;

impl App {
    pub(super) fn export_macros(&self, current: bool, xml: bool) -> Result<String> {
        let dir = crate::storage::exports()?;
        std::fs::create_dir_all(&dir)?;
        self.export_in(&dir, current, xml).map(|(path, warning)| {
            let mut text = trf!("Exported to {0}", path.display());
            if !warning.is_empty() {
                text.push('\n');
                text.push_str(tr(warning));
            }
            text
        })
    }

    fn export_in(&self, dir: &Path, current: bool, xml: bool) -> Result<(PathBuf, &'static str)> {
        let group;
        let (macros, folders) = if current {
            let next = self.staged_macro()?;
            group = Sequence::dependency_order([&self.seq], &next.macros)?
                .into_iter()
                .cloned()
                .collect::<Vec<_>>();
            (&group, next.folders.subset(&group))
        } else {
            (&self.library.macros, self.library.folders.clone())
        };
        if xml {
            let out = synapse::export_xml(dir, macros, &folders)?;
            return Ok((out, xml_warning(macros)));
        }
        let prefix = if current { "macro" } else { "macros" };
        let out = dir.join(format!(
            "{prefix}-{}.json",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_millis()
        ));
        let mut temp = tempfile::NamedTempFile::new_in(dir)?;
        editing::write_organized_backup(&mut temp, macros, folders.clone())?;
        temp.as_file().sync_all()?;
        ensure!(
            temp.as_file().metadata()?.len() <= 32 * 1024 * 1024,
            "Backup exceeds the 32 MiB import limit. Export individual macros instead."
        );
        synapse::verify_backup(temp.path(), macros, &folders)?;
        temp.persist_noclobber(&out)?;
        Ok((out, ""))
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
        let (path, note) = app.export_in(dir.path(), true, false)?;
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
        let (path, _) = app.export_in(dir.path(), false, false)?;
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
        let (path, _) = app.export_in(dir.path(), true, false)?;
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
