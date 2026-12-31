//! Local keymap switches need a matching numbered bank, never HID encoding.
use super::*;
use crate::{model::default_route, product::Assignment as Button};

fn button(action: Action) -> Button {
    Button {
        binding: action.binding(),
        name: None,
    }
}

fn bank(pid: u16) -> Result<Library> {
    let mut lib = Library::default();
    let set = lib.products.entry(pid).or_default();
    for (id, name) in [(1, "Default"), (4, "Builder"), (8, "Map")] {
        set.entries.entry(name.into()).or_default();
        maps::attach(
            set,
            name,
            Some(Member {
                bank: "Keys".into(),
                id,
            }),
        )?;
    }
    let first = &mut set.entries.get_mut("Default").unwrap()[0];
    let [hold, step, select] = if maps::desktop(pid) {
        ["KEY_Q", "KEY_W", "KEY_E"]
    } else if pid == 0x2eb {
        ["KEY_UP_DPAD", "KEY_LEFT_DPAD", "KEY_RIGHT_DPAD"]
    } else {
        ["KEY_1", "ScrollUp", "KEY_2"]
    };
    first.insert(hold.into(), button(Action::Hold(4)));
    first.insert(step.into(), button(Action::Next));
    let next = &mut set.entries.get_mut("Builder").unwrap()[0];
    next.insert(select.into(), button(Action::Select(1)));
    assert!(next[select].binding.encode().is_err());
    lib.validate(default_route().model)?;
    Ok(lib)
}

#[test]
fn complete_numbered_banks_preserve_cycles_and_never_claim_a_local_bank() -> Result<()> {
    for pid in [0x111, 0x113, 0x201, 0x207, 0x208, 0x22b, 0x244, 0x2eb] {
        let dir = tempfile::tempdir()?;
        let source = bank(pid)?;
        let mut share = File::library(&source, pid)?;
        for row in &mut share.options.rows {
            row.select(row.name == "Default");
        }
        assert!(share.check_keymaps().is_err());
        share.options.include_bank("Keys");
        share.check_keymaps()?;
        let path = share.export(dir.path())?;
        let import =
            |lib: &Library| File::open(&path, Some(pid))?.merge(lib, default_route().model);
        let (same, _) = import(&source)?;
        assert_eq!(same, source);
        let (new, _) = import(&Library::default())?;
        let stored = &new.products[&pid];
        assert_eq!(
            maps::members(stored, "Keys")?,
            [
                (1, "Default (2)".into()),
                (4, "Builder".into()),
                (8, "Map".into())
            ]
            .into()
        );
        assert_eq!(
            stored.entries["Default (2)"],
            source.products[&pid].entries["Default"]
        );
        assert_eq!(stored.selected, "Default");
        assert!(stored.keymaps.is_empty() && stored.onboard.is_empty());
        assert_eq!(import(&new)?.0, new);

        let mut changed = bank(pid)?;
        let edited = changed.products.get_mut(&pid).unwrap();
        edited.entries.get_mut("Builder").unwrap()[0].clear();
        let (merged, report) = import(&changed)?;
        assert!(report.contains("Keys (2)"));
        assert_eq!(
            maps::members(&merged.products[&pid], "Keys")?,
            maps::members(&changed.products[&pid], "Keys")?
        );
        assert_eq!(
            maps::members(&merged.products[&pid], "Keys (2)")?,
            [
                (1, "Default (2)".into()),
                (4, "Builder (2)".into()),
                (8, "Map (2)".into())
            ]
            .into()
        );
        assert_eq!(import(&merged)?.0, merged);
    }
    Ok(())
}

#[test]
fn a_partial_bank_needs_every_relative_destination_and_all_fixed_targets_or_an_explicit_omission()
-> Result<()> {
    for pid in [0x22b, 0x244] {
        let dir = tempfile::tempdir()?;
        let original = bank(pid)?;
        let path = File::library(&original, pid)?.export(dir.path())?;
        let mut load = File::open(&path, Some(pid))?;
        for row in &mut load.options.rows {
            row.select(row.name != "Map");
        }
        assert!(
            load.merge_selected(&original, default_route().model, &Default::default())
                .is_err()
        );
        let row = load
            .options
            .rows
            .iter_mut()
            .find(|c| c.name == "Default")
            .unwrap();
        row.switches
            .iter_mut()
            .find(|s| s.action == Action::Next)
            .unwrap()
            .enabled = false;
        load.check_keymaps()?;
        let (two, _) =
            load.merge_selected(&original, default_route().model, &Default::default())?;
        let set = &two.products[&pid];
        assert_eq!(maps::members(set, "Keys (2)")?.len(), 2);
        assert_eq!(set.entries["Default (2)"][0].len(), 1);
        assert!(set.entries["Default (2)"][0].contains_key("KEY_1"));
        for row in &mut load.options.rows {
            if row.name == "Builder" {
                row.select(false);
            }
        }
        assert!(load.check_keymaps().is_err());
        for row in &mut load.options.rows {
            for action in &mut row.switches {
                action.enabled = false;
            }
        }
        let (one, _) = load.merge(&original, default_route().model)?;
        assert!(one.products[&pid].entries["Default (2)"][0].is_empty());
        assert_eq!(
            one.products[&pid].entries["Default"],
            original.products[&pid].entries["Default"]
        );
    }
    Ok(())
}

#[test]
fn missing_duplicate_wrong_layer_and_pulse_hold_switches_never_survive_transfer() -> Result<()> {
    for pid in [0x22b, 0x244] {
        let dir = tempfile::tempdir()?;
        let mut source = bank(pid)?;
        let set = source.products.get_mut(&pid).unwrap();
        set.entries.remove("Builder");
        let mut picker = File::library(&source, pid)?;
        assert!(picker.check_keymaps().is_err());
        for row in &mut picker.options.rows {
            for key in &mut row.switches {
                if key.action == Action::Hold(4) {
                    key.enabled = false;
                }
            }
        }
        let path = picker.export(dir.path())?;
        let (restored, _) =
            File::open(&path, None)?.merge(&Library::default(), default_route().model)?;
        assert_eq!(restored.products[&pid].entries["Default (2)"][0].len(), 1);
        for (layer, input) in [(0, "ScrollUp"), (1, "KEY_1")] {
            let mut source = bank(pid)?;
            source
                .products
                .get_mut(&pid)
                .unwrap()
                .entries
                .get_mut("Default")
                .unwrap()[layer]
                .insert(input.into(), button(Action::Hold(4)));
            assert!(File::library(&source, pid)?.export(dir.path()).is_err());
        }
        let mut source = bank(pid)?;
        let set = source.products.get_mut(&pid).unwrap();
        set.preferences.get_mut("Builder").unwrap().insert(
            maps::FIELD.into(),
            Preference::Keymap(Member {
                bank: "Keys".into(),
                id: 1,
            }),
        );
        assert!(File::library(&source, pid)?.check_keymaps().is_err());
    }
    Ok(())
}
