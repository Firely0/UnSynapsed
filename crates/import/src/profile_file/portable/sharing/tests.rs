//! File exchange is passive, including private references to this computer.
use super::*;
use crate::{
    catalog::{
        emote,
        levels::{
            outputs,
            surround::broadcast::{Feed, console},
        },
    },
    model::{NAGA_V2, route},
    profile_file::tests::sample,
    wheel,
};

fn product(model: u16, preferences: Preferences) -> Library {
    let mut lib = Library::default();
    let set = lib.products.entry(model).or_default();
    set.entries.entry("Window".into()).or_default();
    set.preferences.insert("Window".into(), preferences);
    lib
}

fn exchange(lib: &Library, model: u16, export: Sharing, import: Sharing) -> Result<Preferences> {
    let dir = tempfile::tempdir()?;
    let mut file = File::library(lib, model)?;
    file.options.sharing = export;
    let path = file.export(dir.path())?;
    let mut incoming = File::open(&path, Some(model))?;
    assert!(!incoming.options.sharing.app_lists && !incoming.options.sharing.audio_devices);
    incoming.options.sharing = import;
    let (after, _) = incoming.merge(&Library::default(), route(DOCK).model)?;
    assert!(after.products[&model].stored_slots.is_empty());
    Ok(after.products[&model]
        .preferences
        .get("Window")
        .cloned()
        .unwrap_or_default())
}

#[test]
fn nested_calls_and_sensitivity_match_the_checked_assignments_across_layers() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut lib = sample();
    let p = &mut lib.profiles[0];
    p.maps.insert(0x103, p.maps[&2].clone());
    p.macro_names.insert(0x103, "Intro".into());
    lib.macros[1].steps.extend([
        Step::Delay(16),
        Step::RandomDelay(41, 72),
        Step::Text("Do not type".into()),
        Step::Launch {
            website: false,
            target: "offline-example".into(),
        },
        Step::RunCommand("Never run this".into()),
    ]);
    let mut file = File::library(&lib, WIRED)?;
    let contents = file.contents().unwrap()?;
    assert_eq!(contents.assignments, [2, 1]);
    assert_eq!(contents.macros.len(), 2);
    let nested = &contents.macros[0];
    assert_eq!(nested.name, "Tap");
    assert_eq!(nested.folder, ["Favorites"]);
    assert!(!nested.direct && nested.text && nested.launch && nested.command);
    assert_eq!((nested.steps, nested.delays), (7, 2));
    assert!(contents.macros[1].direct);
    file.options.rows[0].assignments[0].enabled = false;
    let filtered = file.contents().unwrap()?;
    assert!(filtered.macros.is_empty());
    assert_eq!((filtered.assignments, filtered.omitted), ([1, 0], 2));
    file.options.rows[0].select(true);
    let path = file.export(dir.path())?;
    let incoming = File::open(&path, None)?;
    let (after, _) = incoming.merge(&Library::default(), route(DOCK).model)?;
    assert_eq!(after.profiles[0].macro_names, lib.profiles[0].macro_names);
    assert_eq!(
        after.macros.iter().find(|m| m.name == "Tap"),
        Some(&lib.macros[1])
    );
    assert!(after.macros.iter().all(|m| m.name != "Private"));
    Ok(())
}

#[test]
fn polling_filters_require_both_choices_and_omission_never_broadens_the_rule() -> Result<()> {
    let mut lib = sample();
    let game = "private.exe, private-two.exe";
    lib.profiles[0].games = game.into();
    lib.profiles[0].smart = true;
    for export in [false, true] {
        let dir = tempfile::tempdir()?;
        let mut file = File::library(&lib, WIRED)?;
        assert!(!file.options.sharing.app_lists);
        assert!(file.contents().unwrap()?.polling.contains(game));
        file.options.rows[0].select(false);
        assert!(file.contents().unwrap()?.polling.is_empty());
        file.options.rows[0].select(true);
        file.options.sharing.app_lists = export;
        let path = file.export(dir.path())?;
        assert_eq!(fs::read_to_string(&path)?.contains(game), export);
        for import in [false, true] {
            let mut incoming = File::open(&path, None)?;
            assert!(!incoming.options.sharing.app_lists);
            incoming.options.sharing.app_lists = import;
            let (copy, _) = incoming.merge(&Library::default(), route(DOCK).model)?;
            let p = &copy.profiles[0];
            assert_eq!(p.smart, export && import);
            assert_eq!(p.games, if p.smart { game } else { "" });
            assert_eq!(
                p.desired(
                    None,
                    crate::catalog::Charge::Known(false),
                    true,
                    "UNRELATED.EXE"
                ),
                Some(p.hz)
            );
        }
    }
    Ok(())
}

#[test]
fn wheel_profiles_preserve_stages_and_omit_browser_detection_with_the_app_list() -> Result<()> {
    let w = wheel::Wheel {
        active: 2,
        apps: vec!["private-browser.exe".into()],
        ..Default::default()
    };
    let fields: Preferences = [
        (wheel::key(), Preference::Wheel(Box::new(w.clone()))),
        (wheel::option("Browser Detection"), Preference::Toggle(true)),
        (
            wheel::option("Browser Detection").to_ascii_uppercase(),
            Preference::Toggle(true),
        ),
        (wheel::option("Acceleration"), Preference::Toggle(true)),
    ]
    .into();
    let lib = product(NAGA_V2, fields.clone());
    let review = File::library(&lib, NAGA_V2)?.contents().unwrap()?;
    assert!(review.wheel.contains("private-browser.exe"));
    let off = Sharing::default();
    let on = Sharing {
        app_lists: true,
        ..off
    };
    for (export, import) in [(on, off), (off, on), (on, on)] {
        let copy = exchange(&lib, NAGA_V2, export, import)?;
        if export.app_lists && import.app_lists {
            assert_eq!(copy, fields);
        } else {
            let Preference::Wheel(wheel) = &copy[&wheel::key()] else {
                panic!()
            };
            assert_eq!(wheel.active, 2);
            assert!(wheel.apps.is_empty());
            assert!(!copy.contains_key(&wheel::option("Browser Detection")));
            assert!(!copy.contains_key(&wheel::option("Browser Detection").to_ascii_uppercase()));
            assert_eq!(
                copy[&wheel::option("Acceleration")],
                Preference::Toggle(true)
            );
        }
    }
    Ok(())
}

#[test]
fn endpoint_keys_are_optional_independently_of_mixer_levels_and_routes() -> Result<()> {
    let mut console = console::Console::default();
    console.destinations[0] = Some([7; 32]);
    console.sources[0] = Some(Feed::Input([5; 32]));
    console.inputs[0].value = 63;
    console.routing[0][0] = true;
    let pair = outputs::Pair {
        pid: 0x532,
        first: [1; 32],
        second: [2; 32],
    };
    let off = Sharing::default();
    let on = Sharing {
        audio_devices: true,
        ..off
    };
    for (model, key, value) in [
        (pair.pid, outputs::ROUTE, Preference::SpeakerPair(pair)),
        (
            console::PID,
            console::KEY,
            Preference::AudioMixer(Box::new(console)),
        ),
    ] {
        let fields: Preferences = [(key.to_owned(), value)].into();
        let lib = product(model, fields.clone());
        assert!(
            File::library(&lib, model)?
                .contents()
                .unwrap()?
                .audio_devices
        );
        assert_eq!(exchange(&lib, model, on, on)?, fields);
        for (export, import) in [(on, off), (off, on)] {
            let copy = exchange(&lib, model, export, import)?;
            if model == console::PID {
                let Preference::AudioMixer(c) = &copy[key] else {
                    panic!()
                };
                assert_eq!(c.inputs[0].value, 63);
                assert!(c.routing[0][0]);
                assert!(c.destinations.iter().all(Option::is_none));
                assert!(c.sources.iter().all(Option::is_none));
            } else {
                assert!(!copy.contains_key(key));
            }
        }
    }
    Ok(())
}

#[test]
fn custom_image_review_preserves_existing_round_trips_and_can_omit_the_pixels() -> Result<()> {
    let fields: Preferences = [(
        emote::KEY.into(),
        Preference::Emote(emote::Animation::default()),
    )]
    .into();
    let lib = product(emote::PID, fields.clone());
    let file = File::library(&lib, emote::PID)?;
    assert!(file.contents().unwrap()?.artwork);
    let on = Sharing::default();
    let off = Sharing {
        artwork: false,
        ..on
    };
    assert_eq!(exchange(&lib, emote::PID, on, on)?, fields);
    assert!(exchange(&lib, emote::PID, off, on)?.is_empty());
    assert!(exchange(&lib, emote::PID, on, off)?.is_empty());
    Ok(())
}
