//! Reviewed additions protect existing and missing references alike.
use super::*;
use crate::product::keymaps;

fn destination<'a>(
    library: &'a Library,
    scenes: &'a BTreeMap<String, Light>,
    studio: &'a BTreeMap<String, Timeline>,
) -> Destination<'a> {
    Destination {
        library,
        scenes,
        studio,
        macro_links: ["Tap (2)".into()].into(),
        profile_linked: &|id, name| id == KEYBOARD && name == "Default (2)",
        scene_linked: &|name| name == "Night",
    }
}

#[test]
fn dormant_names_are_reserved_only_in_the_referenced_naga_editor() -> Result<()> {
    let mut library = Library::default();
    library.profiles.push(Profile {
        name: "Work".into(),
        ..Default::default()
    });
    library.products.insert(
        WIRED,
        Profiles {
            selected: "Work".into(),
            entries: [("Work".into(), Default::default())].into(),
            ..Default::default()
        },
    );
    let archive = prepare(library, BTreeMap::new(), BTreeMap::new())?;
    let prior = Library::default();
    let scenes = BTreeMap::new();
    let studio = BTreeMap::new();
    for owner in [WIRED, 0x00e9] {
        let incoming = archive::decode(&archive.bytes)?.stage(&Names::default())?;
        let mut d = destination(&prior, &scenes, &studio);
        let reserved = |pid, name: &str| pid == owner && name == "Work";
        d.profile_linked = &reserved;
        let out = incoming.merge(d, || false)?.library;
        let expected = |pid| if pid == owner { "Work (2)" } else { "Work" };
        assert_eq!(out.profiles[0].name, expected(WIRED));
        assert_eq!(out.products[&WIRED].selected, expected(0x00e9));
    }
    Ok(())
}

#[test]
fn backup_omits_private_switches_and_respects_bluetooth_drafts_on_merge() -> Result<()> {
    use crate::model::switches::{Button, Hint, Local, Reference};
    const BLE: u16 = 0x00e9;
    let mut local = Library::default();
    local.profiles.push(Profile {
        name: "Desk".into(),
        ..Default::default()
    });
    local.products.insert(
        WIRED,
        Profiles {
            selected: "Desk".into(),
            entries: [("Desk".into(), Default::default())].into(),
            ..Default::default()
        },
    );
    local.pending_switches.push(Hint {
        source: Local {
            model: BLE,
            name: "Desk".into(),
        },
        source_id: Some("private-guid".into()),
        button: Button::Catalog {
            input: "ScrollButton".into(),
            shift: false,
        },
        target: Reference {
            model: WIRED,
            id: "target".into(),
            lighting: None,
        },
        suggestion: Some(Local {
            model: WIRED,
            name: "Desk".into(),
        }),
    });
    let archive = prepare(local.clone(), Default::default(), Default::default())?;
    let apply = |old: &Library| {
        let incoming = archive::decode(&archive.bytes)?.stage(&Names::default())?;
        assert!(incoming.library.pending_switches.is_empty());
        incoming.merge(destination(old, &BTreeMap::new(), &BTreeMap::new()), || {
            false
        })
    };
    let copy = apply(&local)?;
    assert_eq!(copy.library.pending_switches, local.pending_switches);
    assert_eq!(copy.library.profiles, local.profiles);
    assert!(
        copy.library.products[&WIRED]
            .entries
            .contains_key("Desk (2)")
    );
    assert!(
        copy.report
            .rows
            .iter()
            .any(|r| r.kind == Kind::Profile(BLE) && r.status == Status::AddAs("Desk (2)".into()))
    );
    assert_eq!(apply(&copy.library)?.library, copy.library);
    Ok(())
}

#[test]
fn a_generated_alias_never_joins_two_source_profiles_or_their_switches() -> Result<()> {
    use crate::model::switches::{Button, Hint, Local, Reference};
    let mut source = Library::default();
    for name in ["Desk", "Desk (2)"] {
        source.profiles.push(Profile {
            name: name.into(),
            ..Default::default()
        });
    }
    source
        .products
        .entry(KEYBOARD)
        .or_default()
        .entries
        .insert("Default (3)".into(), Default::default());
    let archive = prepare(
        source,
        [
            ("Night".into(), Light::default()),
            ("Night (2)".into(), Light::default()),
        ]
        .into(),
        BTreeMap::new(),
    )?;
    let apply = |saved: &Library, scenes: &BTreeMap<_, _>| -> Result<Merged> {
        let mut incoming = archive::decode(&archive.bytes)?.stage(&Names::default())?;
        // Local migration, unlike a portable archive, also has pending switches.
        incoming.library.pending_switches.push(Hint {
            source: Local {
                model: KEYBOARD,
                name: "Default".into(),
            },
            source_id: Some("base".into()),
            button: Button::Catalog {
                input: "KEY_A".into(),
                shift: false,
            },
            target: Reference {
                model: WIRED,
                id: "mouse".into(),
                lighting: None,
            },
            suggestion: Some(Local {
                model: WIRED,
                name: "Desk".into(),
            }),
        });
        incoming.merge(destination(saved, scenes, &BTreeMap::new()), || false)
    };

    // The old profiles have different settings. "Default (2)" and "Night"
    // are also reserved by local links.
    let saved = sample()?;
    let result = apply(&saved, &BTreeMap::new())?;
    let next = &result.library;
    assert_eq!(&next.profiles[..saved.profiles.len()], &saved.profiles);
    let mouse = next
        .profiles
        .iter()
        .filter(|p| p.target == Target::Mouse)
        .map(|p| p.name.as_str())
        .collect::<BTreeSet<_>>();
    assert_eq!(mouse, ["Desk", "Desk (2)", "Desk (3)"].into());
    let keys = &next.products[&KEYBOARD];
    assert_eq!(keys.selected, saved.products[&KEYBOARD].selected);
    assert!(keys.entries.contains_key("Default (3)"));
    assert!(keys.entries.contains_key("Default (4)"));
    assert_eq!(next.pending_switches.len(), 1);
    let hint = &next.pending_switches[0];
    assert_eq!(hint.source.name, "Default (4)");
    assert_eq!(hint.suggestion.as_ref().unwrap().name, "Desk (3)");
    assert!(hint.vacant(next));
    assert!(result.new_scenes.contains_key("Night (2)"));
    assert!(result.new_scenes.contains_key("Night (3)"));
    let repeated = apply(next, &result.new_scenes)?;
    assert_eq!(&repeated.library, next);
    assert!(repeated.new_scenes.is_empty());
    Ok(())
}

#[test]
fn local_migration_keeps_switches_separate_and_resolves_both_renames() -> Result<()> {
    use crate::model::switches::{Button, Hint, Local, Reference};
    let archive = example()?;
    let apply = |old: &Library| -> Result<Merged> {
        let mut incoming = archive::decode(&archive.bytes)?.stage(&Names::default())?;
        incoming.library.pending_switches.push(Hint {
            source: Local {
                model: KEYBOARD,
                name: "Default".into(),
            },
            button: Button::Catalog {
                input: "KEY_A".into(),
                shift: false,
            },
            source_id: Some("base".into()),
            target: Reference {
                model: WIRED,
                id: "mouse".into(),
                lighting: None,
            },
            suggestion: Some(Local {
                model: WIRED,
                name: "Desk".into(),
            }),
        });
        incoming.merge(destination(old, &BTreeMap::new(), &BTreeMap::new()), || {
            false
        })
    };
    let mut old = sample()?;
    old.profiles[0].maps.insert(4, Binding::default());
    let restored = apply(&old)?.library;
    assert_eq!(restored.pending_switches.len(), 1);
    let hint = &restored.pending_switches[0];
    assert_eq!(hint.source.name, "Default (3)");
    assert_eq!(hint.suggestion.as_ref().unwrap().name, "Desk (2)");
    assert!(hint.vacant(&restored));
    assert_eq!(apply(&restored)?.library, restored);
    let mut changed = restored;
    changed.pending_switches[0].target.id = "different".into();
    let another = apply(&changed)?.library;
    assert_eq!(another.pending_switches.len(), 2);
    assert_eq!(another.pending_switches[0], changed.pending_switches[0]);
    assert_eq!(another.pending_switches[1].source.name, "Default (4)");
    Ok(())
}

#[test]
fn additive_merge_preserves_slots_and_orphans_and_reuses_rewritten_dependencies() -> Result<()> {
    let archive = prepare(
        sample()?,
        [("Night".into(), Light::default())].into(),
        [("Dawn".into(), Timeline::default())].into(),
    )?;
    let reviewed = || archive::decode(&archive.bytes)?.stage(&Names::default());
    let mut local = sample()?;
    let selected = local.products.get_mut(&KEYBOARD).unwrap();
    selected.link_slot(4, None, "Default".into());
    selected.stored_slots.insert(4, Slot::named(4, "Local"));
    local.macros[0].steps = vec![Step::Delay(99)];
    local.macros[2].steps = vec![Step::Macro("Unresolved".into())];
    local.selected.insert(Target::Mouse, "Desk".into());
    local.onboard.insert(2, "Desk".into());
    let scenes = [("Dawn".into(), Light::default())].into();
    let studio = [("Night (2)".into(), Timeline::default())].into();
    let here = || destination(&local, &scenes, &studio);
    assert!(reviewed()?.merge(here(), || true).is_err());
    let next = reviewed()?.merge(here(), || false)?;
    let out = &next.library;
    assert!(out.profiles.starts_with(&local.profiles));
    assert!(out.macros.starts_with(&local.macros));
    assert_eq!(out.onboard, local.onboard);
    assert_eq!(out.selected, local.selected);
    let keys = &out.products[&KEYBOARD];
    let previous = &local.products[&KEYBOARD];
    assert_eq!(keys.onboard, previous.onboard);
    assert_eq!(keys.stored_slots, previous.stored_slots);
    assert_eq!(keys.selected, previous.selected);
    assert_eq!(keys.entries["Default"], previous.entries["Default"]);
    assert!(!keys.entries.contains_key("Default (2)"));
    assert_eq!(
        keys.entries["Default (3)"][1]["KEY_2"].name.as_deref(),
        Some("Play (2)")
    );
    assert_eq!(out.profiles.last().unwrap().macro_names[&2], "Play (2)");
    let parent = out.macros.iter().find(|m| m.name == "Play (2)").unwrap();
    assert_eq!(parent.steps[1], Step::Macro("Tap (3)".into()));
    assert_eq!(out.folders.delay_mode("Tap (3)"), 2);
    assert_eq!(out.folders.entries["Play (2)"], ["Sequences"]);
    assert!(next.new_scenes.contains_key("Night (3)"));
    assert!(next.new_studio.contains_key("Dawn (2)"));
    assert!(
        next.report
            .rows
            .iter()
            .any(|r| r.name == "Tap" && r.status == Status::AddAs("Tap (3)".into()))
    );
    let mut scenes = scenes;
    scenes.extend(next.new_scenes);
    let mut studio = studio;
    studio.extend(next.new_studio);
    let again = reviewed()?.merge(destination(out, &scenes, &studio), || false)?;
    assert_eq!(&again.library, out);
    assert!(again.new_scenes.is_empty() && again.new_studio.is_empty());
    assert!(
        again
            .report
            .rows
            .iter()
            .all(|r| matches!(r.status, Status::Reuse(_)))
    );
    Ok(())
}

#[test]
fn linked_keypad_members_move_together_and_keep_the_same_aliases_on_repeat() -> Result<()> {
    for id in [0x022b, 0x0244] {
        let make = |different: bool| -> Result<Library> {
            let mut lib = Library::default();
            let set = lib.products.entry(id).or_default();
            for (number, name) in [(1, "Default"), (4, "Other")] {
                set.entries.entry(name.into()).or_default();
                keymaps::attach(
                    set,
                    name,
                    Some(keymaps::Member {
                        bank: "Bank".into(),
                        id: number,
                    }),
                )?;
            }
            if different {
                set.entries.get_mut("Other").unwrap()[0]
                    .insert("KEY_1".into(), Assignment::default());
            }
            Ok(lib)
        };
        let local = make(false)?;
        let archive = prepare(make(true)?, Default::default(), Default::default())?;
        let apply = |lib: &Library| {
            archive::decode(&archive.bytes)?
                .stage(&Names::default())?
                .merge(destination(lib, &BTreeMap::new(), &BTreeMap::new()), || {
                    false
                })
        };
        let next = apply(&local)?;
        assert_eq!(next.banks, [(id, "Bank".into(), "Bank (2)".into())]);
        let saved = &next.library.products[&id];
        assert_eq!(keymaps::members(saved, "Bank")?.len(), 2);
        assert_eq!(keymaps::members(saved, "Bank (2)")?.len(), 2);
        assert_eq!(apply(&next.library)?.library, next.library);
        // A numbered copy can already be waiting on a manual decision
        // pointing to a different source ID. Never split its existing bank.
        let mut waiting = next.library;
        let source = keymaps::members(&waiting.products[&id], "Bank (2)")?[&4].clone();
        use crate::model::switches::{Button, Hint, Local, Reference};
        waiting.pending_switches.push(Hint {
            source: Local {
                model: id,
                name: source,
            },
            button: Button::Catalog {
                input: "KEY_2".into(),
                shift: false,
            },
            source_id: None,
            target: Reference {
                model: WIRED,
                id: "another".into(),
                lighting: None,
            },
            suggestion: None,
        });
        let added = apply(&waiting)?;
        assert_eq!(added.banks, [(id, "Bank".into(), "Bank (3)".into())]);
        assert_eq!(added.library.pending_switches, waiting.pending_switches);
        let saved = &added.library.products[&id];
        for name in ["Bank", "Bank (2)", "Bank (3)"] {
            assert_eq!(keymaps::members(saved, name)?.len(), 2);
        }
        assert_eq!(apply(&added.library)?.library, added.library);
    }
    Ok(())
}

#[test]
fn old_unresolved_macros_cannot_be_satisfied_by_a_portable_restore() -> Result<()> {
    let mut local = sample()?;
    local.macros.clear();
    local.folders = Folders::default();
    local.macros.push(Sequence {
        name: "Missing".into(),
        steps: vec![Step::Macro("Tap".into())],
    });
    let archive = example()?;
    let restored = archive::decode(&archive.bytes)?
        .stage(&Names::default())?
        .merge(
            destination(&local, &BTreeMap::new(), &BTreeMap::new()),
            || false,
        )?;
    let names = restored
        .library
        .macros
        .iter()
        .map(|m| m.name.as_str())
        .collect::<BTreeSet<_>>();
    assert!(!names.contains("Tap") && !names.contains("Play"));
    assert!(names.contains("Tap (3)") && names.contains("Play (2)"));
    assert_eq!(restored.library.profiles[0], local.profiles[0]);
    Ok(())
}
