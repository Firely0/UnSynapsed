//! Synthetic ready watcher for foreground shortcut tests. Never open a stand.
use super::*;
use anyhow::Result;

impl App {
    fn scripted_stand_event(&mut self, kind: Kind, action: Action) -> Result<Origin> {
        if !self.hardware.connected.contains(&PID) {
            self.hardware.connected.push(PID);
        }
        let mut item = config::Item::empty(kind);
        item.events[0] = Some(action.clone());
        let rules = Rules(vec![item]);
        let id = hash(&rules).unwrap();
        let mut book = self.stand_book().clone();
        book.0.insert(id.clone(), rules);
        assert!(self.save_stand_book(book));
        let profiles = self.library.products.entry(PID).or_default();
        profiles
            .preferences
            .entry(profiles.selected.clone())
            .or_default()
            .insert(BINDING.into(), Preference::Choice(id.clone()));
        let (_stop, _) = mpsc::channel();
        let (_, status) = mpsc::channel();
        self.shortcuts.stand = State {
            binding: Some(id),
            watcher: Some(Watch {
                _stop,
                status,
                ready: true,
                error: None,
            }),
            ..Default::default()
        };
        assert!(self.stand_origin(StandEvent::Return, &action).is_err());
        self.stand_origin(StandEvent::Lift, &action)
    }

    pub(in crate::ui) fn scripted_stand_shortcut(&mut self, link: &Link) -> Result<Initiator> {
        let action = Action::Shortcut(link.chord, hash(link).unwrap());
        let origin = self.scripted_stand_event(Kind::Shortcut, action)?;
        if let Destination::Macro {
            revision, method, ..
        } = link.action
        {
            self.shortcuts.stand.playback = Some(origin);
            let source = self.local_macro_origin(None, revision, method)?;
            // The local selection can outlive the macro's final step.
            self.shortcuts.stand.playback = None;
            Ok(source)
        } else {
            Ok(Initiator::Stand(origin))
        }
    }
}

#[test]
fn a_stand_macro_step_requires_its_original_watcher_name_and_revision() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut app = App::workspace(&Context::default());
    app.test_desktop(&dir);
    for name in ["Original", "Same steps"] {
        app.library.macros.push(Sequence {
            name: name.into(),
            steps: vec![Step::Down(4), Step::Up(4)],
        });
    }
    let revision = app.revisions()["Original"];
    assert_eq!(app.revisions()["Same steps"], revision);
    let action = Action::Macro("Original".into(), revision);
    let origin = app.scripted_stand_event(Kind::Macro, action.clone())?;
    assert!(
        app.local_macro_origin(None, revision, Playback::Once)
            .is_err()
    );
    app.shortcuts.stand.playback = Some(origin);
    let first = app.local_macro_origin(None, revision, Playback::Once)?;
    assert!(first.current(&app));
    assert!(
        app.local_macro_origin(None, [0; 32], Playback::Once)
            .is_err()
    );
    assert!(
        app.local_macro_origin(None, revision, Playback::Toggle)
            .is_err()
    );
    app.disconnect_catalog(PID);
    let next = app.scripted_stand_event(Kind::Macro, action)?;
    assert!(!first.current(&app));
    assert!(
        app.local_macro_origin(None, revision, Playback::Once)
            .is_err()
    );
    app.shortcuts.stand.playback = Some(next);
    let second = app.local_macro_origin(None, revision, Playback::Once)?;
    app.library.macros.remove(0);
    app.macro_library_changed();
    assert_eq!(app.revisions()["Same steps"], revision);
    assert!(!second.current(&app));
    // The missing name must stay reserved in both desktop and CLI imports.
    let links = app.import_macro_links();
    assert_eq!(links, BTreeSet::from(["Original".to_owned()]));
    let saved = unsynapsed_engine::simulation::with_library_root(dir.path(), || {
        crate::ui::ImportTarget::current()?.macro_links()
    })?;
    assert_eq!(saved, links);
    Ok(())
}

#[test]
fn saving_shortcuts_discards_earlier_stand_shortcuts_even_when_delivery_was_delayed() {
    let mut stand = State::default();
    let task = |time: Instant, kind| Task {
        time: time.into(),
        event: StandEvent::Lift,
        window: None,
        kind,
        action: if kind == Kind::Shortcut {
            Action::Shortcut(Chord { usage: 65, mods: 0 }, "a".repeat(64))
        } else {
            Action::Macro("Direct".into(), [1; 32])
        },
    };
    let old = Instant::now();
    stand.queue.push_back(task(old, Kind::Shortcut));
    stand.links_changed();
    let saved = stand.shortcut_edit_at.unwrap();
    let fresh = saved + Duration::from_millis(1);
    stand.queue.push_back(task(saved, Kind::Shortcut));
    stand.queue.push_back(task(old, Kind::Macro));
    stand.queue.push_back(task(fresh, Kind::Shortcut));
    stand.discard_old_shortcuts();
    assert_eq!(
        stand
            .queue
            .iter()
            .map(|t| (t.time.instant(), t.kind))
            .collect::<Vec<_>>(),
        [(old, Kind::Macro), (fresh, Kind::Shortcut)]
    );
}
