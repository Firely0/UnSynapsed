#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
mod audit;
mod cli;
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

        if let Err(e) = cli::run(&args) {
            eprintln!("{e:#}");
            std::process::exit(1);
        }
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
