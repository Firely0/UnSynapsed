#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
mod audit;
mod i18n;
mod instance;
mod local_api;
mod recorder;
mod tray;
mod ui;
mod update;
use eframe::egui;
use storage::APP_NAME;
use unsynapsed_base::{controls, daytime, foreground, launcher, pointer, programs, storage, wake};
#[cfg(target_os = "macos")]
use unsynapsed_engine::mac;
use unsynapsed_engine::{
    bindings, brightness, catalog, chroma, device, equalizer, game_keys, games, hotkeys, link,
    matching, meter, model, pairing, panels, product, routes, studio, wheel,
};
use unsynapsed_import::{profile_file, synapse};
use unsynapsed_runtime::{game_input, worker};
use unsynapsed_wifi::wifi;

#[test]
fn app_name_matches_the_executable() {
    assert_eq!(APP_NAME, env!("CARGO_BIN_NAME"));
}

// The UI and worker must see the same hardware guards as the engine.
#[cfg(test)]
const _: () = assert!(unsynapsed_engine::TEST_SUPPORT && storage::ISOLATED);
// A release that skips hardware settle times and safety reads must not build.
#[cfg(not(any(test, debug_assertions)))]
const _: () = assert!(
    !unsynapsed_engine::TEST_SUPPORT && !storage::ISOLATED,
    "test-support disables hardware checks and must stay in dev-dependencies"
);

// Wayland groups the editor and recording indicator by desktop-file ID.
// Keep the visible title and the app's storage directory independent of it.
fn native_viewport() -> egui::ViewportBuilder {
    let viewport = egui::ViewportBuilder::default();
    #[cfg(target_os = "linux")]
    if foreground::LINUX_SESSION.wayland {
        return viewport.with_app_id(hotkeys::wayland::APP_ID);
    }
    viewport
}

// Official push builds get a public source revision from CI. Keep ordinary
// local builds reproducible and never read a checkout or a remote at runtime.
fn build_label(revision: Option<&str>) -> String {
    let version = crate::update::CURRENT;
    match revision {
        Some(sha) if sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit()) => {
            format!("UnSynapsed {version} ({})", &sha[..12])
        }
        _ => format!("UnSynapsed {version}"),
    }
}

fn main() -> eframe::Result {
    // ShellExecuteW can inherit the process environment without going
    // through child_command. Take the session override before launching
    // any shell handler or worker. Unix uses per-child filtering only.
    #[cfg(windows)]
    {
        local_api::Config::initial();
        for key in launcher::API_ENV {
            // SAFETY: Windows permits process environment changes at any time.
            unsafe { std::env::remove_var(key) };
        }
    }
    // `cargo build --all-targets` builds a debug app with the test features on.
    #[cfg(not(test))]
    if unsynapsed_engine::TEST_SUPPORT || storage::ISOLATED {
        eprintln!("This build is for tests only. Use `cargo run` or `cargo build`.");
        std::process::exit(1);
    }
    // wayland-client removes WAYLAND_SOCKET when the event loop connects.
    #[cfg(target_os = "linux")]
    if foreground::LINUX_SESSION.wayland {
        games::wayland::install();
    }
    let args: Vec<_> = std::env::args().skip(1).collect();
    #[cfg(windows)]
    if let [flag, pid] = args.as_slice()
        && flag == "--wheel-input"
    {
        catalog::onboard::local::raw_wheel::helper(pid);
        return Ok(());
    }
    #[cfg(windows)]
    if args == ["--local-mouse-buttons"] {
        catalog::onboard::local::mouse_buttons::helper();
        return Ok(());
    }
    #[cfg(windows)]
    if args == ["--dpi-wheel-input"] {
        catalog::sensitivity::gesture::helper();
        return Ok(());
    }
    #[cfg(windows)]
    if matches!(args.as_slice(),[flag] if flag=="--compare-mice") {
        let _ = matching::windows::helper();
        return Ok(());
    }
    let restart = matches!(args.as_slice(), [flag, _] if flag == "--after-update");
    let rollback = args == ["--update-failed"];
    let opengl = cfg!(windows) && args == ["--opengl"];
    if restart && args[1] != update::CURRENT {
        return Ok(());
    }
    if !args.is_empty() && !restart && !rollback && !opengl {
        #[cfg(windows)]
        unsafe {
            windows_sys::Win32::System::Console::AttachConsole(u32::MAX);
        }
        if matches!(args[0].as_str(), "--read-controls" | "--check-device") {
            println!("{}", build_label(option_env!("UNSYNAPSED_BUILD_SHA")));
        }
        let _hardware = instance::diagnostic(&args[0]).unwrap_or_else(|e| {
            eprintln!("Device check stopped: {e:#}");
            std::process::exit(1)
        });
        #[cfg(target_os = "linux")]
        if let [flag, dir, options @ ..] = args.as_slice()
            && flag == "--export-wayland-focus"
            && (options.is_empty() || options == ["--pointer"])
        {
            if let Err(e) = games::wayland::export(std::path::Path::new(dir), !options.is_empty()) {
                eprintln!("Could not export the Wayland helpers: {e:#}");
                std::process::exit(1);
            }
            return Ok(());
        }
        if matches!(args[0].as_str(), "--check-macros" | "--import-macros") {
            if let Err(e) = import_macros(&args) {
                eprintln!("Macro import stopped: {e:#}");
                std::process::exit(1);
            }
            return Ok(());
        }
        let catalog_profile = matches!(args[0].as_str(), "--check-buttons" | "--import-buttons");
        if catalog_profile || matches!(args[0].as_str(), "--check-profiles" | "--import-profiles") {
            let result = (|| -> anyhow::Result<()> {
                let index = 1 + usize::from(catalog_profile);
                anyhow::ensure!(
                    args.len() <= index + 1,
                    "Expected a single Razer database directory"
                );
                let path = if let Some(path) = args.get(index) {
                    std::path::PathBuf::from(path)
                } else {
                    synapse::default_store()?
                };
                let model = model::default_route().model;
                let old = model::Library::load(model)?;
                let (next, report) = if catalog_profile {
                    let id = args
                        .get(1)
                        .ok_or_else(|| anyhow::anyhow!("Provide a hexadecimal connection ID"))?;
                    let pid = u16::from_str_radix(id.trim_start_matches("0x"), 16)?;
                    let p = catalog::PRODUCTS
                        .get(&pid)
                        .ok_or_else(|| anyhow::anyhow!("Unknown device"))?;
                    synapse::profiles::import_buttons(&path, p, &old)?
                } else {
                    synapse::profiles::import(&path, &old)?
                };
                if matches!(args[0].as_str(), "--import-profiles" | "--import-buttons")
                    && old != next
                {
                    anyhow::ensure!(model::Library::load(model)? == old, "Library changed");
                    next.save(model, &old)?;
                    anyhow::ensure!(
                        model::Library::load(model)? == next,
                        "Profile verification failed"
                    );
                }
                println!("{report}");
                Ok(())
            })();
            if let Err(e) = result {
                eprintln!("Profile import stopped: {e:#}");
                std::process::exit(1)
            }
            return Ok(());
        }
        if args[0] == "--audit-catalog" {
            println!("{}", audit::report());
            return Ok(());
        }
        if args[0] == "--check-catalog" {
            match synapse::catalog::check(args.get(1).map(String::as_str)) {
                Ok(summary) => println!("{summary}"),
                Err(e) => {
                    eprintln!("Catalog check failed: {e:#}");
                    std::process::exit(1)
                }
            }
            return Ok(());
        }
        if args[0] == "--catalog" {
            let term = args.get(1).map_or(String::new(), |s| s.to_lowercase());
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
            return Ok(());
        }
        if args[0] == "--test-polling" {
            #[cfg(windows)]
            if let [_, id] = args.as_slice()
                && let Ok(pid) = u16::from_str_radix(id.strip_prefix("0x").unwrap_or(id), 16)
            {
                if let Err(e) = catalog::polling::delivery::run(pid) {
                    eprintln!("Polling test stopped: {e:#}");
                    std::process::exit(1);
                }
                return Ok(());
            }
            eprintln!("Use --test-polling PID on Windows with the hexadecimal USB connection ID");
            std::process::exit(1);
        }
        if args[0] == "--read-controls" {
            let result = (|| -> anyhow::Result<()> {
                let (pid, receiver) = control_target(&args[1..])?;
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
            })();
            if let Err(e) = result {
                eprintln!("{e:#}");
                std::process::exit(1)
            }
            return Ok(());
        }
        if args[0] == "--status" {
            let scan = worker::Inventory::read().unwrap_or_else(|e| {
                eprintln!("Could not scan devices. {e:#}");
                std::process::exit(1)
            });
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
            return Ok(());
        }
        if args[0] == "--inventory" {
            match link::inventory() {
                Ok(t) => print!("{t}"),
                Err(e) => eprintln!("{e:#}"),
            }
            return Ok(());
        }
        if args[0] == "--check-drafts" && args.len() == 2 {
            match model::Library::drafts(std::path::Path::new(&args[1])) {
                Ok(seq) => println!(
                    "Valid drafts: {}. Timeline rows: {}",
                    seq.len(),
                    seq.iter().map(|m| m.steps.len()).sum::<usize>()
                ),
                Err(e) => {
                    eprintln!("{e:#}");
                    std::process::exit(1)
                }
            }
            return Ok(());
        }
        if args[0] == "--check-device" {
            if let Err(e) = check_device(&args[1..]) {
                eprintln!("Device check stopped. {e:#}");
                std::process::exit(1);
            }
            return Ok(());
        }
        if args[0] == "--probe" {
            for r in model::ROUTES {
                if let Ok(mut link) = link::Link::connect(r.id) {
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
            return Ok(());
        }
        eprintln!(
            "{APP_NAME} [--inventory | --status | --probe | --export-wayland-focus NEW_DIR [--pointer] (Linux) | --check-device PID | --catalog [FILTER] | --check-catalog [FILE] | --audit-catalog | --read-controls PID [--via RECEIVER] | --test-polling PID (Windows) | --check-buttons PID [DB] | --import-buttons PID [DB] | --check-profiles [DB] | --import-profiles [DB] | --check-drafts FILE | --check-macros [PATH...] | --import-macros [PATH...]]"
        );
        return Ok(());
    }
    let app_error = |e: anyhow::Error| eframe::Error::AppCreation(e.into());
    let Some(mut instance) = instance::Instance::start(restart).map_err(app_error)? else {
        return Ok(());
    };
    let desktop = ui::DesktopStartup::read();
    let options = eframe::NativeOptions {
        #[cfg(windows)]
        renderer: desktop.renderer(opengl || rollback),
        viewport: native_viewport()
            .with_title(APP_NAME)
            .with_inner_size([1280., 910.])
            .with_min_inner_size([920., 630.])
            .with_decorations(false)
            .with_icon(ui::icon()),
        ..Default::default()
    };
    let (install, staged) = std::sync::mpsc::channel();
    tray::run_native(APP_NAME, options, |cc| {
        let app = ui::Window::create(|| ui::App::new(cc, install, rollback, restart, desktop));
        instance.attach(cc)?;
        Ok(app)
    })?;
    // Drop the tray and join the device worker before reopening.
    if let Ok(update) = staged.try_recv() {
        let _handoff = instance.handoff().map_err(app_error)?;
        update.restart().map_err(app_error)?;
    }
    Ok(())
}

fn control_target(args: &[String]) -> anyhow::Result<(u16, Option<u16>)> {
    let parse = |id: &str| u16::from_str_radix(id.strip_prefix("0x").unwrap_or(id), 16);
    match args {
        [pid] => Ok((parse(pid)?, None)),
        [pid, flag, receiver] if flag == "--via" => Ok((parse(pid)?, Some(parse(receiver)?))),
        _ => anyhow::bail!("Use --read-controls PID [--via RECEIVER] with hexadecimal IDs"),
    }
}

#[test]
fn polling_diagnostic_requires_an_explicit_receiver() {
    let target =
        |parts: &[&str]| control_target(&parts.iter().map(|s| s.to_string()).collect::<Vec<_>>());
    assert_eq!(target(&["00B7"]).unwrap(), (0xb7, None));
    assert_eq!(
        target(&["00B7", "--via", "0xb3"]).unwrap(),
        (0xb7, Some(0xb3))
    );
    assert!(target(&["00B7", "00B3"]).is_err());
    assert!(target(&["00B7", "--via"]).is_err());
    assert!(target(&["00B7", "--via", "unknown"]).is_err());
}

fn import_macros(args: &[String]) -> anyhow::Result<()> {
    let paths = if args.len() == 1 {
        vec![synapse::default_store()?]
    } else {
        args[1..].iter().map(std::path::PathBuf::from).collect()
    };
    let drafts = synapse::read_group(&paths)?;
    if args[0] == "--check-macros" {
        use anyhow::Context as _;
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
        let model = model::default_route().model;
        let mut lib = model::Library::load(model)?;
        println!("{}", synapse::merge(&mut lib, model, drafts)?);
    }
    Ok(())
}

#[test]
fn verification_fails_if_one_macro_was_skipped() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("independent.xml");
    std::fs::write(
        &path,
        "<Macros><Macro><Name>Keep</Name><MacroEvents><MacroEvent><Type>0</Type><Number>0.1</Number></MacroEvent></MacroEvents></Macro><Macro><Name>Broken</Name></Macro></Macros>",
    )?;
    let err =
        import_macros(&["--check-macros".into(), path.to_string_lossy().into_owned()]).unwrap_err();
    assert!(err.to_string().contains("Skipped 1"), "{err:#}");
    Ok(())
}

// Unlike the short discovery probe this targets one specific route, checks
// all assignments and returns a failure status for an incomplete result.
// Reject non-GET reports at the transport boundary as well as by design.
fn check_device(args: &[String]) -> anyhow::Result<()> {
    use anyhow::{Context, ensure};
    let [pid] = args else {
        anyhow::bail!("Provide one hexadecimal connection ID")
    };
    let pid = u16::from_str_radix(pid.trim_start_matches("0x"), 16)?;
    if let Some(p) = catalog::PRODUCTS.get(&pid).filter(|p| !p.dedicated()) {
        ensure!(
            !p.controls.is_empty(),
            "{} has no registered USB controls",
            p.name
        );
        anyhow::bail!("For {} use --read-controls {pid:04X}", p.name);
    }
    let mut l = link::Link::connect(pid)?;
    l.io = Box::new(link::ReadOnly(l.io));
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
