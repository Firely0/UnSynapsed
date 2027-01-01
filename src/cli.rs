//! Command-line diagnostics and explicitly requested imports. A failed command
//! must reach main as an error so callers can rely on the process exit status.
use crate::{
    APP_NAME, audit, build_label, catalog, device, instance, link, model, pairing, synapse, wheel,
    worker,
};
use anyhow::{Context, Result};

fn usage() -> String {
    format!(
        "{APP_NAME} [OPTION]
  --help
  --opengl (Windows)
  --inventory | --status | --probe
  --check-device PID | --read-controls PID [--via RECEIVER]
  --test-polling PID (Windows)
  --catalog [FILTER] | --check-catalog [FILE] | --audit-catalog
  --check-drafts FILE
  --check-buttons PID [DB] | --import-buttons PID [DB]
  --check-profiles [DB] | --import-profiles [DB]
  --check-macros [PATH...] | --import-macros [PATH...]
  --export-wayland-focus NEW_DIR [--pointer] (Linux)"
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Import {
    Preview,
    Save,
}

pub(super) fn run(args: &[String]) -> Result<()> {
    let Some((command, values)) = args.split_first() else {
        anyhow::bail!("{}", usage());
    };
    let flag = command.as_str();
    if matches!(flag, "--read-controls" | "--check-device") {
        println!("{}", build_label(option_env!("UNSYNAPSED_BUILD_SHA")));
    }
    let _hardware = instance::diagnostic(flag).context("Device check stopped")?;
    match (flag, values) {
        ("--help" | "-h", []) => println!("{}", usage()),
        #[cfg(target_os = "linux")]
        ("--export-wayland-focus", [dir, options @ ..])
            if options.is_empty() || options == ["--pointer"] =>
        {
            crate::games::wayland::export(std::path::Path::new(dir), !options.is_empty())
                .context("Could not export the Wayland helpers")?;
        }
        ("--check-macros", paths) => {
            import_macros(Import::Preview, paths).context("Macro import stopped")?
        }
        ("--import-macros", paths) => {
            import_macros(Import::Save, paths).context("Macro import stopped")?
        }
        ("--check-profiles", paths) => {
            import_profiles(Import::Preview, None, paths).context("Profile import stopped")?
        }
        ("--import-profiles", paths) => {
            import_profiles(Import::Save, None, paths).context("Profile import stopped")?
        }
        ("--check-buttons", [id, paths @ ..]) => {
            import_profiles(Import::Preview, Some(id), paths).context("Profile import stopped")?
        }
        ("--import-buttons", [id, paths @ ..]) => {
            import_profiles(Import::Save, Some(id), paths).context("Profile import stopped")?
        }
        ("--audit-catalog", []) => println!("{}", audit::report()),
        ("--check-catalog", files) if files.len() <= 1 => {
            let summary = synapse::catalog::check(files.first().map(String::as_str))
                .context("Catalog check failed")?;
            println!("{summary}");
        }
        ("--catalog", filters) if filters.len() <= 1 => {
            list_catalog(filters.first().map_or("", String::as_str))
        }
        #[cfg(windows)]
        ("--test-polling", [id]) => {
            let pid = connection_id(id).context("Expected a hexadecimal USB connection ID")?;
            catalog::polling::delivery::run(pid).context("Polling test stopped")?;
        }
        ("--test-polling", _) => anyhow::bail!(
            "Use --test-polling PID on Windows with the hexadecimal USB connection ID"
        ),
        ("--read-controls", target) => read_controls(target)?,
        ("--status", []) => status()?,
        ("--inventory", []) => print!("{}", link::inventory()?),
        ("--check-drafts", [path]) => {
            let seq = model::Library::drafts(std::path::Path::new(path))?;
            println!(
                "Valid drafts: {}. Timeline rows: {}",
                seq.len(),
                seq.iter().map(|m| m.steps.len()).sum::<usize>()
            );
        }
        ("--check-device", target) => check_device(target).context("Device check stopped")?,
        ("--probe", []) => probe(),
        _ => anyhow::bail!("{}", usage()),
    }
    Ok(())
}

#[test]
fn invalid_commands_and_excess_arguments_do_not_succeed() {
    for args in [
        vec!["--unknown"],
        vec!["--check-drafts"],
        vec!["--check-catalog", "one", "two"],
        vec!["--audit-catalog", "extra"],
        vec!["--inventory", "extra"],
        vec!["--import-buttons"],
        vec!["--import-profiles", "one", "two"],
    ] {
        let args = args.into_iter().map(str::to_owned).collect::<Vec<_>>();
        assert!(run(&args).is_err(), "{args:?}");
    }
    assert!(run(&["--help".into()]).is_ok());
}

fn list_catalog(filter: &str) {
    let term = filter.to_lowercase();
    let component = catalog::components::search(&term);
    if let Some((pid, key)) = component {
        println!(
            "USB 1532:{pid:04X} identifies a component. Controls require a separate connection (1532:{key:04X})."
        );
    }
    for p in catalog::PRODUCTS.values() {
        let row = format!(
            "{:26}  {:04X}  {:10} {:12} {:44} {}",
            p.connection_id(),
            p.model,
            p.variant,
            p.family,
            p.name,
            format_args!("{} · {} inputs", p.support(), audit::catalog_input_count(p))
        );
        if component.map_or_else(
            || row.to_lowercase().contains(&term),
            |(_, key)| p.pid == key,
        ) {
            println!("{row}");
        }
    }
}

fn status() -> Result<()> {
    let scan = worker::Inventory::read().context("Could not scan devices")?;
    for pid in scan.usb {
        if let Some(p) = catalog::PRODUCTS.get(&pid) {
            print!("{}  {}", p.connection_id(), p.name);
        } else {
            print!("1532:{pid:04X}  Unknown");
        }
        if !scan.paired_routes.contains(&pid)
            && let Some(&(level, charging)) = scan.battery.get(&pid)
        {
            print!(
                "  {}",
                crate::catalog::Value::Battery(level, charging).display()
            );
        }
        println!();
    }
    for (id, via) in scan.radios {
        print!(
            "{} via {}",
            catalog::PRODUCTS[&id].name,
            catalog::PRODUCTS[&via].name
        );
        if let Some(&(level, charging)) = scan.battery.get(&id) {
            print!(
                "  {}",
                crate::catalog::Value::Battery(level, charging).display()
            );
        }
        println!();
    }
    for id in scan.paired_routes {
        let r = model::route(id);
        print!("{} via {}", r.model.name, r.name);
        if let Some(&(level, charging)) = scan.battery.get(&id) {
            print!(
                "  {}",
                crate::catalog::Value::Battery(level, charging).display()
            );
        }
        println!();
    }
    Ok(())
}

// Both dedicated diagnostics are read-only, even if a future snapshot
// starts using a command that can change the device.
fn diagnostic_link(pid: u16) -> Result<link::Link> {
    let mut link = link::Link::connect(pid)?;
    link.io = Box::new(link::ReadOnly(link.io));
    Ok(link)
}

fn probe() {
    for r in model::ROUTES {
        if let Ok(mut link) = diagnostic_link(r.id) {
            match link.snapshot(true) {
                Ok(s) => println!(
                    "{} via {} | DPI {:?}, Hz {:?}, charging {}, keys {}, assignments {}, macros {}, zones {}, onboard slot {}, Smart Dimming {:?}, side plate {:?}, unavailable {:?}",
                    r.model.name,
                    r.name,
                    s.dpi,
                    s.hz,
                    s.charging,
                    s.keys.len(),
                    s.bindings.len(),
                    s.ids.len(),
                    s.profile.lights.len(),
                    s.slot,
                    s.native_dim.map(|(on, mode)| (on, [0, 25, 50][mode])),
                    wheel::plate(&mut link).ok(),
                    s.unavailable
                ),
                Err(e) => eprintln!("{}: {e:#}", r.name),
            }
        }
    }
}

fn connection_id(id: &str) -> Result<u16> {
    let hex = id
        .strip_prefix("0x")
        .or_else(|| id.strip_prefix("0X"))
        .unwrap_or(id);
    Ok(u16::from_str_radix(hex, 16)?)
}

fn control_target(args: &[String]) -> Result<(u16, Option<u16>)> {
    match args {
        [pid] => Ok((connection_id(pid)?, None)),
        [pid, flag, receiver] if flag == "--via" => {
            Ok((connection_id(pid)?, Some(connection_id(receiver)?)))
        }
        _ => anyhow::bail!("Use --read-controls PID [--via RECEIVER] with hexadecimal IDs"),
    }
}

#[test]
fn polling_diagnostic_requires_an_explicit_receiver() {
    let target =
        |parts: &[&str]| control_target(&parts.iter().map(|s| s.to_string()).collect::<Vec<_>>());
    assert_eq!(target(&["00B7"]).unwrap(), (0xb7, None));
    assert_eq!(target(&["0X00B7"]).unwrap(), (0xb7, None));
    assert!(target(&["0x0x00B7"]).is_err());
    assert_eq!(
        target(&["00B7", "--via", "0xb3"]).unwrap(),
        (0xb7, Some(0xb3))
    );
    assert!(target(&["00B7", "00B3"]).is_err());
    assert!(target(&["00B7", "--via"]).is_err());
    assert!(target(&["00B7", "--via", "unknown"]).is_err());
}

fn read_controls(args: &[String]) -> Result<()> {
    let (pid, receiver) = control_target(args)?;
    if let Some(p) = catalog::PRODUCTS.get(&pid) {
        println!("{}  {}", p.connection_id(), p.name);
        if p.dedicated() {
            let link = match receiver {
                None => link::Link::connect(pid)?,
                Some(rx) if p.mouse_receiver() && pairing::supports(rx, pid) => {
                    println!("Paired mouse {pid:04X} via receiver {rx:04X}");
                    let (link, info) = pairing::radio::diagnostic(pid, rx)?;
                    println!("{info}");
                    link
                }
                Some(rx) => anyhow::bail!("No mouse route for {pid:04X} via {rx:04X}"),
            };
            println!("{}", link.mouse_diagnostic()?);
            return Ok(());
        }
        if p.bluetooth && p.controls.is_empty() {
            anyhow::bail!(
                "No Bluetooth control reader for {}. Use a supported USB connection from --inventory.",
                p.name
            );
        }
    }
    if receiver.is_none() && catalog::switchblade::supported(pid) {
        return catalog::switchblade::check(pid);
    }
    if receiver.is_none()
        && let Some(summary) = catalog::onboard::local::special_input_diagnostic(pid)
    {
        println!("{summary}");
    }
    let mut session = catalog::Session::default();
    #[cfg(windows)]
    if receiver.is_none()
        && let Some(controller) = catalog::dynamic_lighting::diagnostic(pid)
    {
        println!("Lighting controller: {controller}");
    }
    let direct = catalog::polling::diagnostic::direct(pid);
    let rows = if let Some(rx) = receiver {
        if pairing::fixed_children(rx).is_some() {
            let (rows, info) = catalog::read_fixed_child(pid, rx)?;
            println!("{info}");
            rows
        } else {
            let (rows, info) = catalog::read_paired_mouse(pid, rx)?;
            println!("Paired mouse {pid:04X} via receiver {rx:04X}\n{info}");
            rows
        }
    } else if let Some(p) = direct {
        let (rows, info) = catalog::polling::diagnostic::read(p, p.open_controls()?)?;
        println!("Direct mouse connection {pid:04X}\n{info}");
        rows
    } else {
        if catalog::PRODUCTS
            .get(&pid)
            .is_some_and(|p| p.bluetooth && !p.controls.is_empty())
        {
            catalog::ble::scan_for(Some(pid))?;
        }
        session.read(pid)?
    };
    let mut read = 0;
    for (ctrl, v) in rows {
        if matches!(ctrl, catalog::Control::StreamBrightness) {
            continue;
        }
        if v.is_ok() {
            read += 1;
            if catalog::PRODUCTS
                .get(&pid)
                .is_some_and(|p| p.family == "Mouse")
                && let Some(info) = catalog::polling::paired_diagnostic(pid, ctrl)
            {
                println!("{info}");
            }
        }
        let name = catalog::PRODUCTS
            .get(&pid)
            .and_then(|product| product.diagnostic_label(ctrl))
            .unwrap_or_else(|| ctrl.label());
        let value = match v {
            Ok(catalog::Value::Optimizer(s)) if s.missing_override(pid) => {
                format!(
                    "{} (read only, one-time charge status unavailable)",
                    s.display()
                )
            }
            Ok(n) => n.display_for(pid),
            Err(e) => e,
        };
        println!("{name}  {value}");
    }
    if let Some(summary) = session.input_diagnostic() {
        println!("{summary}");
    }
    anyhow::ensure!(read > 0, "No controls returned valid values");
    Ok(())
}

// Unlike the short discovery probe this targets one specific route, checks
// all assignments and returns a failure status for an incomplete result.
// Reject non-GET reports at the transport boundary as well as by design.
fn check_device(args: &[String]) -> Result<()> {
    use anyhow::ensure;
    let [pid] = args else {
        anyhow::bail!("Provide one hexadecimal connection ID")
    };
    let pid = connection_id(pid)?;
    if let Some(p) = catalog::PRODUCTS.get(&pid).filter(|p| !p.dedicated()) {
        ensure!(
            !p.controls.is_empty(),
            "{} has no registered USB controls",
            p.name
        );
        anyhow::bail!("For {} use --read-controls {pid:04X}", p.name);
    }
    let mut l = diagnostic_link(pid)?;
    let r = model::route(pid);
    let s = l.snapshot(true)?;
    println!(
        "{} via {} | DPI {:?}, Hz {:?}, battery {:?}, charging {}, assignments {}/{}, macros {}, zones {}, profile {}",
        r.model.name,
        r.name,
        s.dpi,
        s.hz,
        s.battery,
        s.charging,
        s.bindings.len(),
        s.keys.len() * 2,
        s.ids.len(),
        s.profile.lights.len(),
        s.slot
    );
    ensure!(
        s.complete(device::Area::All),
        "Unavailable controls: {}",
        s.missing_text()
    );
    ensure!(
        s.slot != 0 && s.bindings.len() == s.keys.len() * 2,
        "Incomplete assignment or profile read"
    );
    let start = std::time::Instant::now();
    let check = l
        .prepare_apply(device::Area::All, &s.profile)
        .context("Cannot validate the active profile")?;
    if r.model.macros {
        let ids = l.reserved_macro_ids()?;
        println!(
            "Active and five saved profiles, both layers: {} referenced macro IDs, {} absent from onboard library",
            ids.len(),
            ids.iter().filter(|id| !s.ids.contains(id)).count()
        );
        ensure!(
            l.macro_ids()? == s.ids,
            "Macro inventory changed during scan"
        );
    }
    check.verify(&mut l)?;
    ensure!(l.slot()? == s.slot, "Profile changed during scan");
    println!(
        "Read-only profile and assignment checks passed in {:.1}s",
        start.elapsed().as_secs_f64()
    );
    Ok(())
}

fn import_profiles(mode: Import, target: Option<&str>, paths: &[String]) -> Result<()> {
    let pid = target.map(connection_id).transpose()?;
    let path = match paths {
        [] => synapse::default_store()?,
        [path] => std::path::PathBuf::from(path),
        _ => anyhow::bail!("Expected a single Razer database directory"),
    };
    let product = pid
        .map(|pid| catalog::PRODUCTS.get(&pid).context("Unknown device"))
        .transpose()?;
    import_library(mode, |old, choices| {
        synapse::profiles::import_selected(&path, product, old, choices)
    })
}

fn import_library(
    mode: Import,
    stage: impl FnOnce(&model::Library, &model::reuse::Choices) -> Result<(model::Library, String)>,
) -> Result<()> {
    let model = model::default_route().model;
    let old = model::Library::load(model)?;
    let target = crate::ui::ImportTarget::current()?;
    // Profile-only changes and exact reimports cannot revive a shortcut.
    // Stage once, then require readable desktop links if a new name was added.
    let choices = target.macro_links().map(model::reuse::Choices::protecting);
    let (mut next, report) = stage(&old, choices.as_ref().unwrap_or(&Default::default()))?;
    if next.macros.len() > old.macros.len() {
        choices.context("Could not read desktop settings for import")?;
    }
    if mode == Import::Save && old != next {
        next.folders.record_new(&old, &next.macros);
        target.save(model, &old, &next)?;
        anyhow::ensure!(
            model::Library::load(model)? == next,
            "Import verification failed"
        );
    }
    println!("{report}");
    Ok(())
}

fn import_macros(mode: Import, args: &[String]) -> Result<()> {
    let paths = if args.is_empty() {
        vec![synapse::default_store()?]
    } else {
        args.iter().map(std::path::PathBuf::from).collect()
    };
    let drafts = synapse::read_group(&paths)?;

    if mode == Import::Preview {
        for note in &drafts.warnings {
            eprintln!("{note}");
        }
        anyhow::ensure!(
            drafts.skipped == 0,
            "Macro verification incomplete. Skipped {} macros.",
            drafts.skipped
        );
        let drafts = drafts.drafts;
        for macro_ in &drafts {
            macro_.encode_in(&drafts).with_context(|| {
                format!(
                    "Imported “{}” but its onboard encoding check failed",
                    macro_.name
                )
            })?;
        }
        println!(
            "Verified {} named macros with {} events. No files written.",
            drafts.len(),
            drafts.iter().map(|s| s.steps.len()).sum::<usize>()
        );
    } else {
        import_library(Import::Save, |old, choices| {
            synapse::merge_complete(old, drafts, choices)
        })?;
    }
    Ok(())
}

#[test]
fn profile_only_import_does_not_require_a_working_shortcut_file() -> Result<()> {
    let root = tempfile::tempdir()?;
    unsynapsed_engine::simulation::with_library_root(root.path(), || {
        let model = model::default_route().model;
        let desktop = root.path().join("desktop.json");
        std::fs::write(&desktop, b"{")?;
        let profile = model::Profile {
            name: "Imported".into(),
            ..Default::default()
        };
        for mode in [Import::Preview, Import::Save] {
            import_library(mode, |before, _| {
                let mut next = before.clone();
                next.profiles.push(profile.clone());
                Ok((next, String::new()))
            })?;
            let saved = model::Library::load(model)?;
            if mode == Import::Preview {
                assert!(!model::Library::path(model)?.exists());
            } else {
                assert_eq!(saved.profiles, std::slice::from_ref(&profile));
            }
            assert!(saved.macros.is_empty());
            assert_eq!(std::fs::read(&desktop)?, b"{");
        }
        Ok(())
    })
}

#[test]
fn cli_import_rechecks_missing_shortcut_targets_without_modifying_desktop_settings() -> Result<()> {
    use crate::bindings::{Sequence, Step};
    use std::fs;
    let root = tempfile::tempdir()?;
    unsynapsed_engine::simulation::with_library_root(root.path(), || {
        let model = model::default_route().model;
        let library = model::Library::path(model)?;
        let desktop = root.path().join("desktop.json");
        let source = root.path().join("sample.json");
        let draft = Sequence {
            name: "Tap".into(),
            steps: vec![Step::Down(4), Step::Up(4)],
        };
        let seqs = [draft];
        let revision = crate::catalog::onboard::local::desktop::revision("Tap", &seqs)?;
        fs::write(&source, serde_json::to_vec(&seqs)?)?;
        let command = |flag: &str| run(&[flag.into(), source.display().to_string()]);
        let stage = |old: &model::Library, choices: &model::reuse::Choices| {
            synapse::merge_complete(
                old,
                synapse::read_group(std::slice::from_ref(&source))?,
                choices,
            )
        };

        // A missing desktop file is a new workspace, never a reason to create it.
        import_library(Import::Preview, |old, choices| {
            let change = stage(old, choices)?;
            assert_eq!(change.0.macros, seqs);
            Ok(change)
        })?;
        assert_eq!(fs::read_dir(root.path())?.count(), 1);
        fs::write(&desktop, b"{")?;
        // Encoding checks only need the source. A save needs the destination.
        command("--check-macros")?;
        let error = command("--import-macros").unwrap_err();
        assert!(format!("{error:#}").contains("Could not read desktop settings"));
        assert_eq!(fs::read(&desktop)?, b"{");
        assert_eq!(fs::read_dir(root.path())?.count(), 2);

        let links = |count: usize| {
            let global: Vec<_> = ["Tap", "Tap (2)"]
                .iter()
                .take(count)
                .enumerate()
                .map(|(i, name)| {
                    serde_json::json!({"enabled":true, "chord":{"usage":65+i,"mods":0},
                    "action":{"Macro":{"name":name,"revision":revision}}})
                })
                .collect();
            serde_json::to_vec(&serde_json::json!({"global":global}))
        };
        fs::write(&desktop, links(1)?)?;
        import_library(Import::Preview, |old, choices| {
            let change = stage(old, choices)?;
            assert_eq!(change.0.macros[0].name, "Tap (2)");
            Ok(change)
        })?;
        assert!(!library.exists());
        assert_eq!(fs::read(&desktop)?, links(1)?);
        let error = import_library(Import::Save, |old, choices| {
            let change = stage(old, choices)?;
            fs::write(&desktop, links(2)?)?;
            Ok(change)
        })
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("library or desktop settings changed")
        );
        assert!(!library.exists());
        let mut existing = model::Library::default();
        existing.macros.push(Sequence {
            name: "Earlier".into(),
            steps: vec![Step::Delay(23)],
        });
        existing.folders.created.insert("Earlier".into(), 1);
        existing.save(model, &model::Library::default())?;
        let before = fs::read(&library)?;
        import_library(Import::Preview, stage)?;
        assert_eq!(fs::read(&library)?, before);

        command("--import-macros")?;
        let saved = model::Library::load(model)?;
        assert_eq!(saved.macros.len(), 2);
        assert_eq!(saved.macros[1].name, "Tap (3)");
        assert_eq!(saved.folders.created["Earlier"], 1);
        assert!(saved.folders.created["Tap (3)"] > 1);
        assert_eq!(fs::read(&desktop)?, links(2)?);
        command("--import-macros")?;
        assert_eq!(model::Library::load(model)?, saved);
        assert_eq!(fs::read(&desktop)?, links(2)?);

        // Without the links, "Tap" could add a new name. Only a literal
        // match to the previously saved name is safe to reuse here.
        fs::write(&desktop, b"{")?;
        let before = fs::read(&library)?;
        assert!(command("--import-macros").is_err());
        fs::write(&source, serde_json::to_vec(&saved.macros[1..])?)?;
        command("--import-macros")?;
        assert_eq!(fs::read(&library)?, before);
        assert_eq!(fs::read(&desktop)?, b"{");
        Ok(())
    })
}

#[test]
fn verification_fails_if_one_macro_was_skipped() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("independent.xml");
    std::fs::write(
        &path,
        "<Macros><Macro><Name>Keep</Name><MacroEvents><MacroEvent><Type>0</Type><Number>0.1</Number></MacroEvent></MacroEvents></Macro><Macro><Name>Broken</Name></Macro></Macros>",
    )?;
    unsynapsed_engine::simulation::with_library_root(dir.path(), || {
        let model = model::default_route().model;
        let file = model::Library::path(model)?;
        let mut existing = model::Library::default();
        existing.macros.push(crate::bindings::Sequence {
            name: "Earlier".into(),
            steps: vec![crate::bindings::Step::Delay(23)],
        });
        existing.save(model, &model::Library::default())?;
        let before = std::fs::read(&file)?;
        let commands = [
            ("--check-macros", "Skipped 1"),
            ("--import-macros", "Some macros could not be imported"),
        ];
        for (flag, reason) in commands {
            let err = run(&[flag.into(), path.display().to_string()]).unwrap_err();
            assert!(format!("{err:#}").contains(reason), "{err:#}");
            assert_eq!(std::fs::read(&file)?, before);
        }
        Ok(())
    })
}
