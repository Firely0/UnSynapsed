//! Optional desktop key priority, limited to the selected foreground game.
//! The low-level callback runs on the owner thread. It rejects injected
//! events and all unrelated switches before consulting the state machine.
use super::blocking::Held;
use super::*;
use crate::catalog::onboard::output::Output;
use crate::game_keys::pointer::Button;
use crate::keycodes::code;
#[cfg(test)]
use crate::product::Preferences;
use anyhow::{Context, bail};
use std::{
    cell::RefCell,
    ptr::null_mut,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{LPARAM, LRESULT, WPARAM},
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, VK_APPS, VK_F4, VK_LWIN, VK_RWIN, VK_SPACE, VK_TAB,
        },
        WindowsAndMessaging::*,
    },
};
mod mouse_buttons;

/// All Windows filter entry points use the same refusal path. Keep the
/// desktop query lazy so a test build never touches the real desktop.
fn on_desktop<T>(
    test_build: bool,
    interactive: impl FnOnce() -> bool,
    begin: impl FnOnce() -> Result<T>,
) -> Result<T> {
    ensure!(
        !test_build,
        "Windows did not enable the selected shortcuts."
    );
    ensure!(interactive(), "The active desktop changed.");
    begin()
}

pub(super) fn on_user_desktop<T>(begin: impl FnOnce() -> Result<T>) -> Result<T> {
    on_desktop(
        unsynapsed_engine::TEST_SUPPORT,
        crate::foreground::interactive,
        begin,
    )
}

pub(super) fn down(vk: u16) -> bool {
    // SAFETY: only the current state of a selected physical control is needed.
    unsafe { GetAsyncKeyState(i32::from(vk)) < 0 }
}

pub(super) fn profile_shortcuts() -> bool {
    true
}
impl Block {
    fn stops(self, held: &mut Held, vk: u16, down: bool, alt: bool) -> bool {
        let mask = match vk {
            VK_LWIN => 1,
            VK_RWIN => 2,
            VK_APPS => 4,
            VK_TAB => 8,
            VK_F4 => 16,
            VK_SPACE => 32,
            _ => return false,
        };
        self.0 & mask != 0 && held.stop(mask, down, mask < 8 || alt)
    }
}
#[derive(Debug, PartialEq, Eq)]
enum Exit {
    LostFocus,
    // A failed pair swap may have sent neither event. Remember the
    // previous active key as well as the new key tracked by State.
    OutputFailed(u8),
}
struct Filter {
    target: Target,
    process: u32,
    codes: Vec<(u16, u8)>,
    keys: State,
    block: Block,
    stopped: Held,
    exit: Option<Exit>,
}
fn owner(window: u64) -> u32 {
    let mut pid = 0;
    // SAFETY: the window is an opaque OS identifier. Only pid is written.
    unsafe {
        GetWindowThreadProcessId(window as usize as _, &mut pid);
    }
    pid
}
impl Filter {
    fn stop(&mut self, reason: Exit) {
        self.exit = Some(reason);
        self.keys.routing.cancel();
    }
    fn active(&mut self) -> bool {
        self.exit.is_none()
            && self.observe(
                crate::foreground::interactive()
                    && self.target.focused()
                    && owner(self.target.window) == self.process,
            )
    }
    fn observe(&mut self, focused: bool) -> bool {
        // A callback may pass a release to an overlay that is gone by
        // the next pump iteration. Only a new listener can resume safely.
        if self.exit.is_none() && !focused {
            self.stop(Exit::LostFocus);
        }
        self.exit.is_none()
    }
    fn handle(&mut self, event: &KBDLLHOOKSTRUCT) -> Change {
        if !self.active() {
            return Change::Pass;
        }
        self.handle_focused(event)
    }
    fn handle_focused(&mut self, event: &KBDLLHOOKSTRUCT) -> Change {
        let down = event.flags & LLKHF_UP == 0;
        if self.block.stops(
            &mut self.stopped,
            event.vkCode as u16,
            down,
            event.flags & LLKHF_ALTDOWN != 0,
        ) {
            return Change::Consume;
        }
        if event.scanCode > 255 {
            return Change::Pass;
        }
        let scan = event.scanCode as u16
            | if event.flags & LLKHF_EXTENDED != 0 {
                0xe000
            } else {
                0
            };
        match self.codes.iter().find(|(id, _)| *id == scan) {
            Some(&(_, usage)) => self.keys.change(usage, down),
            None => Change::Pass,
        }
    }
    fn inherit_pressed(&mut self, pressed: impl Fn(u8) -> bool) {
        self.keys.inherited.extend(
            self.codes
                .iter()
                .filter_map(|&(_, usage)| pressed(usage).then_some(usage)),
        );
    }
}
thread_local! {
    static FILTER:RefCell<Option<Filter>>=const {RefCell::new(None)};
}
unsafe extern "system" fn priority(n: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if n == HC_ACTION as i32 && l != 0 {
        // SAFETY: for HC_ACTION, Windows lends this structure for the
        // duration of the call. No pointer or input history is retained.
        let event = unsafe { &*(l as *const KBDLLHOOKSTRUCT) };
        if event.flags & LLKHF_INJECTED == 0 {
            let change = FILTER.with(|state| {
                state
                    .try_borrow_mut()
                    .ok()
                    .and_then(|mut slot| slot.as_mut().map(|f| f.handle(event)))
                    .unwrap_or(Change::Pass)
            });
            match change {
                Change::Pass => {}
                Change::Consume => return 1,
                Change::Swap { up, down } => {
                    if Output::swap(up, down).is_ok() {
                        return 1;
                    }
                    FILTER.with(|state| {
                        if let Some(f) = state.borrow_mut().as_mut() {
                            f.stop(Exit::OutputFailed(up));
                        }
                    });
                }
            }
        }
    }
    // SAFETY: pass through the original parameters unchanged.
    unsafe { CallNextHookEx(null_mut(), n, w, l) }
}
fn pointer_action(keys: &mut State, message: u32, data: u32) -> Change {
    let detail = (data >> 16) as u16;
    let button = match message {
        WM_RBUTTONDOWN | WM_RBUTTONUP => Button::Right,
        WM_MBUTTONDOWN | WM_MBUTTONUP => Button::Middle,
        WM_XBUTTONDOWN | WM_XBUTTONUP => match detail {
            1 => Button::Back,
            2 => Button::Forward,
            _ => return Change::Pass,
        },
        WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
            return keys.scroll(message == WM_MOUSEHWHEEL, i32::from(detail as i16), 120);
        }
        _ => return Change::Pass,
    };
    keys.change(
        button as u8,
        matches!(message, WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN),
    )
}
unsafe extern "system" fn pointer_event(n: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if n == HC_ACTION as i32
        && l != 0
        && matches!(
            w as u32,
            WM_RBUTTONDOWN
                | WM_RBUTTONUP
                | WM_MBUTTONDOWN
                | WM_MBUTTONUP
                | WM_XBUTTONDOWN
                | WM_XBUTTONUP
                | WM_MOUSEWHEEL
                | WM_MOUSEHWHEEL
        )
    {
        // SAFETY: the event is borrowed only during this HC_ACTION callback.
        // Movement and primary clicks are never read or retained.
        let event = unsafe { &*(l as *const MSLLHOOKSTRUCT) };
        if event.flags & LLMHF_INJECTED == 0
            && FILTER.with(|s| {
                s.try_borrow_mut().ok().and_then(|mut f| {
                    let f = f.as_mut()?;
                    f.active()
                        .then(|| pointer_action(&mut f.keys, w as u32, event.mouseData))
                }) == Some(Change::Consume)
            })
        {
            return 1;
        }
    }
    // SAFETY: pass the original unmodified event along the chain.
    unsafe { CallNextHookEx(null_mut(), n, w, l) }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Completion {
    Stopped,
    SourceLost,
}

pub(super) struct Guard {
    ping: Option<mpsc::SyncSender<()>>,
    join: Option<thread::JoinHandle<Result<Completion>>>,
}
fn finish_keys(filter: &mut Filter, release: impl FnMut(u8) -> Result<()>) -> Result<()> {
    let uncertain = match filter.exit {
        Some(Exit::OutputFailed(up)) => Some(up),
        _ => None,
    };
    filter.keys.finish_output(uncertain, release)
}

fn uninstall(hooks: Vec<HHOOK>) -> Result<()> {
    // Relinquish the policy first. Even a callback delivered during
    // uninstallation can no longer consume a new press.
    let filter = FILTER.with(|s| s.take());
    let mut unhooked = Ok(());
    for hook in hooks {
        // SAFETY: each handle was installed on this same thread.
        if unsafe { UnhookWindowsHookEx(hook) } == 0 {
            unhooked = unhooked.and(Err(std::io::Error::last_os_error()));
        }
    }
    if let Some(mut filter) = filter {
        finish_keys(&mut filter, |key| {
            Output::open(false, false)?.key(key, false)
        })?;
        if matches!(filter.exit, Some(Exit::OutputFailed(_))) {
            bail!("Windows declined the key change. Local key playback stopped.");
        }
    }
    unhooked?;
    Ok(())
}
#[cfg(test)]
pub(super) fn finished_guard() -> Guard {
    Guard {
        ping: None,
        join: None,
    }
}
#[cfg(test)]
pub(super) fn declining_guard() -> Guard {
    let (tx, rx) = mpsc::sync_channel(1);
    Guard {
        ping: Some(tx),
        join: Some(thread::spawn(move || {
            while rx.recv().is_ok() {}
            bail!("declined release")
        })),
    }
}
impl Guard {
    pub(super) fn start(target: &Target, config: &Config) -> Result<Self> {
        on_user_desktop(|| {
            if config.requires_physical_buttons() {
                return mouse_buttons::start(target, config);
            }
            Self::install(target, config)
        })
    }
    fn install(target: &Target, config: &Config) -> Result<Self> {
        ensure!(
            !config.requires_physical_buttons(),
            "Use a device-specific session in Customize."
        );
        let mouse = config.sources().any(|&k| Button::source(k));
        let codes = config
            .sources()
            .filter(|&&k| !Button::source(k))
            .map(|&k| Ok((code(k).context("Unsupported Windows key")?, k)))
            .collect::<Result<Vec<_>>>()?;
        let process = owner(target.window);
        ensure!(
            process != 0 && process != std::process::id() && target.focused(),
            "The game lost focus"
        );
        let keyboard = !codes.is_empty() || config.block != Block::default();
        let mut filter = Filter {
            target: target.clone(),
            process,
            codes,
            keys: State::open(config, target)?,
            block: config.block,
            stopped: Held::default(),
            exit: None,
        };
        let (start, wait) = mpsc::sync_channel(1);
        let (tx, rx) = mpsc::sync_channel(1);
        let thread = thread::Builder::new().name("game-keys".into()).spawn(
            crate::catalog::units::scoped(move || {
                if !filter.active() {
                    return filter.keys.routing.finish().map(|()| Completion::Stopped);
                }
                FILTER.with(|f| f.replace(Some(filter)));
                // SAFETY: current executable's module, callback and message pump
                // stay alive on this thread until the hook is removed below.
                let mut hooks = Vec::new();
                for (enabled, kind, callback) in [
                    (
                        keyboard,
                        WH_KEYBOARD_LL,
                        Some(priority as unsafe extern "system" fn(i32, WPARAM, LPARAM) -> LRESULT),
                    ),
                    (
                        mouse,
                        WH_MOUSE_LL,
                        Some(
                            pointer_event
                                as unsafe extern "system" fn(i32, WPARAM, LPARAM) -> LRESULT,
                        ),
                    ),
                ] {
                    if !enabled {
                        continue;
                    }
                    let hook = unsafe {
                        SetWindowsHookExW(kind, callback, GetModuleHandleW(null_mut()), 0)
                    };
                    if hook.is_null() {
                        let e = std::io::Error::last_os_error();
                        uninstall(hooks)?;
                        return Err(e.into());
                    }
                    hooks.push(hook);
                }
                // Seed only selected inputs, after installation and before
                // pumping messages. Do not acquire an already held press.
                if keyboard {
                    FILTER.with(|state| {
                        let mut state = state.borrow_mut();
                        let filter = state.as_mut().unwrap();
                        filter.inherit_pressed(|usage| {
                            crate::controls::virtual_key(usage)
                                .and_then(|vk| u16::try_from(vk).ok())
                                .is_some_and(down)
                        });
                        filter.stopped = blocking::pressed_shortcuts(filter.block.keys(), down);
                    });
                }
                let _ = start.send(());
                let mut heartbeat = Instant::now();
                let mut msg = MSG::default();
                loop {
                    // SAFETY: the owner pumps its own hook messages. PeekMessage
                    // also dispatches the sent notifications before returning.
                    unsafe {
                        PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE);
                    }
                    if !FILTER.with(|s| {
                        s.borrow_mut()
                            .as_mut()
                            .is_some_and(|f| f.active() && f.keys.routing.healthy())
                    }) {
                        break;
                    }
                    match rx.try_recv() {
                        Ok(()) => heartbeat = Instant::now(),
                        Err(mpsc::TryRecvError::Disconnected) => break,
                        Err(mpsc::TryRecvError::Empty)
                            if heartbeat.elapsed() > Duration::from_secs(4) =>
                        {
                            break;
                        }
                        _ => {}
                    }
                    // SAFETY: no wait handles. Queue input wakes us immediately.
                    unsafe {
                        MsgWaitForMultipleObjectsEx(
                            0,
                            std::ptr::null(),
                            12,
                            QS_ALLINPUT,
                            MWMO_INPUTAVAILABLE,
                        );
                    }
                }
                uninstall(hooks).map(|()| Completion::Stopped)
            }),
        )?;
        let mut guard = Self {
            ping: Some(tx),
            join: Some(thread),
        };
        if wait.recv_timeout(Duration::from_secs(1)).is_err() {
            guard.finish()?;
            bail!("Local key playback couldn't start in this game.");
        }
        Ok(guard)
    }
    fn join_worker(&mut self) -> Result<Completion> {
        self.ping.take();
        if let Some(thread) = self.join.take() {
            return thread
                .join()
                .map_err(|_| anyhow::anyhow!("Game input thread stopped"))?;
        }
        Ok(Completion::Stopped)
    }
    pub(super) fn finish(&mut self) -> Result<()> {
        // Explicit stops require a successful release, even when the
        // observer has already lost its sender.
        self.join_worker().map(drop)
    }
    #[cfg(test)]
    pub(super) fn failed_release() -> Self {
        Self {
            ping: None,
            join: Some(thread::spawn(|| bail!("Failed release"))),
        }
    }
    pub(super) fn running(&mut self) -> Result<bool> {
        if self.join.as_ref().is_some_and(|j| !j.is_finished()) {
            if let Some(heartbeat) = self.ping.as_ref() {
                let _ = heartbeat.try_send(());
            }
            return Ok(true);
        }
        match self.join_worker().map_err(ReleaseError)? {
            Completion::Stopped => Ok(false),
            // Returning false here would let the same focused program
            // re-open a failed observer in this very poll.
            Completion::SourceLost => bail!(mouse_buttons::CHANGED),
        }
    }
}
impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.finish();
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn no_installation_on_inactive_desktops_or_in_tests() {
        let mut installs = 0;
        for (test, active) in [(true, true), (true, false), (false, false)] {
            assert!(
                on_desktop(
                    test,
                    || active,
                    || {
                        installs += 1;
                        Ok(())
                    }
                )
                .is_err()
            );
        }
        assert_eq!(installs, 0);
        assert!(on_user_desktop(|| -> Result<()> { panic!("test filter installed") }).is_err());
        assert!(
            on_desktop(
                false,
                || true,
                || {
                    installs += 1;
                    Ok(())
                }
            )
            .is_ok()
        );
        assert_eq!(installs, 1);
    }
    #[test]
    fn a_saved_off_switch_disables_shortcuts_even_if_the_profile_has_older_flags() {
        let prefs = Preferences::from([(
            preference_key("Customize", "Gaming Mode", "Disable Alt + Tab"),
            Preference::Toggle(true),
        )]);
        assert_eq!(Block::saved(&prefs, None), Block(8));
        assert_eq!(
            Block::saved(&prefs, Some(&crate::catalog::Value::Toggle(false))),
            Block::default()
        );
    }
    use super::*;
    use crate::game_keys::{PANEL, field, section};
    #[test]
    fn reviewed_foreground_shortcuts_are_independent_of_hybrid_choices() -> Result<()> {
        for pid in [0x02b3, 0x02b4] {
            let p = &crate::catalog::PRODUCTS[&pid];
            let mut set = Profiles::default();
            let prefs = set.preferences.entry(set.selected.clone()).or_default();
            prefs.insert(
                preference_key("Customize", "Gaming Mode", "Enabled"),
                Preference::Toggle(true),
            );
            for label in ["Disable Alt + Tab", "Disable Alt + F4"] {
                prefs.insert(
                    preference_key("Customize", "Gaming Mode", label),
                    Preference::Toggle(true),
                );
            }
            let tab = section(p).expect("Local Snap Tap support");
            prefs.insert(
                preference_key(tab, PANEL, "Enabled"),
                Preference::Toggle(true),
            );
            let config = Config::saved(p, Some(&set))?;
            assert_eq!(config.block, Block(8 | 16));
            assert!(!config.pairs.is_empty());
            let prefs = set.preferences.get_mut(&set.selected).unwrap();
            for label in ["Disable Alt + Tab", "Disable Alt + F4"] {
                prefs.remove(&preference_key("Customize", "Gaming Mode", label));
            }
            for label in [
                crate::catalog::gaming::hybrid::opt_in_key(pid).unwrap(),
                crate::catalog::gaming::hybrid::ALT_TAB,
                crate::catalog::gaming::hybrid::ALT_F4,
            ] {
                prefs.insert(
                    preference_key("Customize", "Gaming Mode", label),
                    Preference::Toggle(true),
                );
            }
            assert_eq!(Config::saved(p, Some(&set))?.block, Block::default());
        }
        Ok(())
    }
    #[test]
    fn fallback_preserves_reviewed_shortcuts_and_only_gates_the_selected_actions() -> Result<()> {
        use crate::catalog::{PRODUCTS, Value, gaming};
        let p = PRODUCTS
            .values()
            .find(|p| gaming::software(p) && section(p).is_some())
            .unwrap();
        let tab = section(p).unwrap();
        let mut set = Profiles::default();
        let name = set.selected.clone();
        let prefs = set.preferences.entry(name.clone()).or_default();
        for label in ["Enabled", "Disable Alt + Tab"] {
            prefs.insert(
                preference_key("Customize", gaming::TITLE, label),
                Preference::Toggle(true),
            );
        }
        prefs.insert(field(tab), Preference::KeyPairs(Pairs(vec![[4, 7]])));
        prefs.insert(
            preference_key(tab, PANEL, "Enabled"),
            Preference::Toggle(true),
        );
        let old = Config::saved(p, Some(&set))?;
        assert_eq!(old.block, Block(8));
        assert!(old.activation(false, false).shortcuts);
        assert_eq!(old.local_gaming, None);
        let prefs = set.preferences.get_mut(&name).unwrap();
        for label in [gaming::ONLY, gaming::FULLSCREEN] {
            prefs.insert(
                preference_key("Customize", gaming::TITLE, label),
                Preference::Toggle(true),
            );
        }
        let full = Config::saved(p, Some(&set))?;
        assert!(full.fullscreen_shortcuts);
        assert_eq!(full.local_gaming, None);
        assert_eq!(full.block, Block(8));
        let inactive = full.effective(full.activation(false, false));
        assert_eq!(inactive.pairs, old.pairs);
        assert_eq!(inactive.block, Block::default());
        set.preferences.get_mut(&name).unwrap().insert(
            crate::game_keys::gaming_only_field(),
            Preference::Toggle(true),
        );
        let both = Config::saved(p, Some(&set))?;
        assert!(both.fullscreen_shortcuts);
        assert_eq!(both.local_gaming, Some(Value::FullscreenOnly));
        for (gaming, fullscreen) in [(false, false), (true, true), (false, true), (true, false)] {
            let current = both.effective(both.activation(gaming, fullscreen));
            assert_eq!(!current.pairs.is_empty(), gaming);
            assert_eq!(current.block != Block::default(), fullscreen);
        }
        Ok(())
    }

    #[test]
    fn gaming_gate_does_not_revive_disabled_shortcuts() -> Result<()> {
        use crate::catalog::PRODUCTS;
        use crate::games::{Game, LocalKeys};
        let p = &PRODUCTS[&0x0203];
        let tab = section(p).expect("Local Snap Tap support");
        let mut set = Profiles::default();
        let name = set.selected.clone();
        let enabled = preference_key("Customize", "Gaming Mode", "Enabled");
        let shortcut = preference_key("Customize", "Gaming Mode", "Disable Alt + Tab");
        let prefs = set.preferences.entry(name.clone()).or_default();
        prefs.insert(field(tab), Preference::KeyPairs(Pairs(vec![[4, 7]])));
        prefs.insert(
            preference_key(tab, PANEL, "Enabled"),
            Preference::Toggle(true),
        );
        prefs.insert(
            crate::game_keys::gaming_only_field(),
            Preference::Toggle(true),
        );
        prefs.insert(shortcut.clone(), Preference::Toggle(true));
        prefs.insert(enabled.clone(), Preference::Toggle(false));
        let game = Game {
            program: Some(std::env::temp_dir().join("example")),
            keyboard: Some(LocalKeys {
                model: p.model,
                profile: name.clone(),
            }),
            ..Default::default()
        };
        let off = Config::saved(p, Some(&set))?;
        assert_eq!(off.gaming_only, Some(p.pid));
        assert_eq!(off.block, Block::default());
        assert_eq!(
            off.effective(off.activation(false, false)).block,
            Block::default()
        );
        set.preferences
            .get_mut(&name)
            .unwrap()
            .insert(enabled, Preference::Toggle(true));
        let on = Config::saved(p, Some(&set))?;
        assert_eq!(on.block, Block(8));
        assert_ne!(off.approval(&game)?, on.approval(&game)?);
        set.preferences
            .get_mut(&name)
            .unwrap()
            .insert(shortcut, Preference::Toggle(false));
        let changed = Config::saved(p, Some(&set))?;
        assert_ne!(on.approval(&game)?, changed.approval(&game)?);
        Ok(())
    }
    fn listener() -> Filter {
        Filter {
            target: Target {
                app: "Strategy".into(),
                window: 0,
            },
            process: 0,
            codes: vec![(0x1e, 4), (0x20, 7)],
            keys: State::new(&Config {
                pairs: vec![[4, 7]],
                ..Default::default()
            }),
            block: Block(u8::MAX),
            stopped: Held::default(),
            exit: None,
        }
    }
    #[test]
    fn a_held_key_cannot_start_a_new_game_or_switch_on_a_repeat() {
        let mut f = listener();
        f.inherit_pressed(|usage| usage == 4);
        let event = |flags| KBDLLHOOKSTRUCT {
            vkCode: u32::from(b'A'),
            scanCode: 0x1e,
            flags,
            time: 0,
            dwExtraInfo: 0,
        };
        assert_eq!(f.handle_focused(&event(0)), Change::Pass);
        assert!(f.keys.held().next().is_none());
        assert_eq!(f.handle_focused(&event(LLKHF_UP)), Change::Pass);
        assert_eq!(f.handle_focused(&event(0)), Change::Pass);
        assert_eq!(f.keys.held().collect::<Vec<_>>(), [4]);
    }
    #[test]
    fn disabled_dock_wheel_only_filters_its_vertical_direction_until_focus_loss() -> Result<()> {
        use crate::{
            bindings::{ActionKind, Binding},
            catalog::PRODUCTS,
            game_keys::mouse_ports::EPIC_DOCK,
            product::Assignment,
        };
        let mut set = Profiles::default();
        set.entries.get_mut(&set.selected).unwrap()[0].insert(
            "ScrollDown".into(),
            Assignment {
                binding: Binding::new(ActionKind::Disabled),
                name: None,
            },
        );
        let config = Config::reviewed(&PRODUCTS[&EPIC_DOCK], Some(&set), &[])?;
        assert!(config.disabled_wheel_session());
        let mut filter = listener();
        filter.keys = State::open(&config, &filter.target)?;
        assert!(filter.observe(true));
        for delta in [-120i16, -1, -240, 120, 1, 0] {
            let data = u32::from(delta as u16) << 16;
            assert_eq!(
                pointer_action(&mut filter.keys, WM_MOUSEWHEEL, data),
                if delta < 0 {
                    Change::Consume
                } else {
                    Change::Pass
                }
            );
            assert_eq!(
                pointer_action(&mut filter.keys, WM_MOUSEHWHEEL, data),
                Change::Pass
            );
        }
        assert_eq!(
            pointer_action(&mut filter.keys, WM_MBUTTONDOWN, 0),
            Change::Pass
        );
        assert!(!filter.observe(false));
        assert!(!filter.observe(true)); // A fresh listener is required.
        finish_keys(&mut filter, |_| {
            panic!("a wheel mute cannot leave a held output")
        })
    }
    #[test]
    fn missed_release_during_a_brief_overlay_ends_the_listener() {
        let mut filter = listener();
        assert!(filter.observe(true));
        assert_eq!(filter.keys.change(4, true), Change::Pass);
        assert_eq!(filter.keys.change(7, true), Change::Swap { up: 4, down: 7 });
        // The release belongs to the overlay. PeekMessage can dispatch
        // several callbacks before the owner next checks the foreground.
        assert!(!filter.observe(false));
        assert!(
            !filter.observe(true),
            "listener resumed after missing the release"
        );
        assert_eq!(filter.exit, Some(Exit::LostFocus));
        let mut released = Vec::new();
        finish_keys(&mut filter, |key| {
            released.push(key);
            Ok(())
        })
        .unwrap();
        assert_eq!(released, [7]);
        let mut fresh = listener();
        assert!(fresh.observe(true));
        fresh.stop(Exit::OutputFailed(4));
        assert!(!fresh.observe(false));
        assert_eq!(fresh.exit, Some(Exit::OutputFailed(4)));
    }
    #[test]
    fn chroma_never_consumes_strategy_game_modifier_clicks() {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
            VK_LCONTROL, VK_LSHIFT, VK_RCONTROL, VK_RSHIFT,
        };
        // Run the real foreground decision path, including an unrelated
        // active A/D rule and all Gaming Mode shortcut blocks. No OS hooks.
        let mut filter = listener();
        let modifier = |vk: u16, up: bool| {
            let (scan, ext) = match vk {
                VK_LSHIFT => (0x2a, 0),
                VK_RSHIFT => (0x36, 0),
                VK_LCONTROL => (0x1d, 0),
                VK_RCONTROL => (0x1d, LLKHF_EXTENDED),
                _ => unreachable!(),
            };
            KBDLLHOOKSTRUCT {
                vkCode: u32::from(vk),
                scanCode: scan,
                flags: ext | if up { LLKHF_UP } else { 0 },
                time: 0,
                dwExtraInfo: 0,
            }
        };
        crate::chroma::testing::exercise_game(|feed, active| {
            assert_eq!(feed.snapshot().active(), active);
            for key in [VK_LCONTROL, VK_RCONTROL, VK_LSHIFT, VK_RSHIFT] {
                assert_eq!(filter.handle_focused(&modifier(key, false)), Change::Pass);
                for msg in [
                    WM_LBUTTONDOWN,
                    WM_MOUSEMOVE,
                    WM_LBUTTONUP,
                    WM_RBUTTONDOWN,
                    WM_RBUTTONUP,
                ] {
                    assert_eq!(pointer_action(&mut filter.keys, msg, 0), Change::Pass);
                }
                assert_eq!(filter.handle_focused(&modifier(key, true)), Change::Pass);
            }
            assert_eq!(filter.stopped, Held::default());
        });
        for key in [VK_LSHIFT, VK_RCONTROL] {
            assert_eq!(filter.handle_focused(&modifier(key, false)), Change::Pass);
        }
        crate::chroma::testing::exercise_game(|_, _| {
            for msg in [WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_LBUTTONUP] {
                assert_eq!(pointer_action(&mut filter.keys, msg, 0), Change::Pass);
            }
        });
        for key in [VK_RCONTROL, VK_LSHIFT] {
            assert_eq!(filter.handle_focused(&modifier(key, true)), Change::Pass);
        }
    }
    #[test]
    fn blocks_only_requested_combinations_and_their_matching_release() {
        let mut held = Held::default();
        let rule = Block(8 | 16);
        assert!(!rule.stops(&mut held, VK_TAB, true, false));
        assert!(rule.stops(&mut held, VK_F4, true, true));
        assert!(rule.stops(&mut held, VK_F4, false, false));
        assert!(!rule.stops(&mut held, VK_LWIN, true, false));
        assert!(!rule.stops(&mut held, VK_TAB, false, true));
        assert_eq!(held, Held::default());
    }
    #[test]
    fn alt_during_repeat_does_not_strand_a_game_key() {
        let rule = Block(8 | 16 | 32);
        let mut held = Held::default();
        for key in [VK_TAB, VK_F4, VK_SPACE] {
            assert!(!rule.stops(&mut held, key, true, false));
            assert!(rule.stops(&mut held, key, true, true));
            assert!(!rule.stops(&mut held, key, false, false));
            assert!(rule.stops(&mut held, key, true, true));
            assert!(rule.stops(&mut held, key, true, false));
            assert!(rule.stops(&mut held, key, false, false));
        }
        assert_eq!(held, Held::default());
    }
    #[test]
    fn an_unconfirmed_swap_releases_both_sides_even_on_a_declined_retry() {
        for direction in [true, false] {
            let mut f = listener();
            assert_eq!(f.keys.change(4, true), Change::Pass);
            let change = f.keys.change(7, true);
            let change = if direction {
                change
            } else {
                f.keys.change(7, false)
            };
            let Change::Swap { up, down } = change else {
                panic!("expected a pair swap")
            };
            // The OS may have declined the old release or accepted only
            // that event. Never replay a press to compensate for an error.
            f.stop(Exit::OutputFailed(up));
            assert!(!f.observe(true));
            let mut attempts = Vec::new();
            assert!(
                finish_keys(&mut f, |key| {
                    attempts.push(key);
                    ensure!(key != up, "declined release");
                    Ok(())
                })
                .is_err()
            );
            assert_eq!(attempts, [up, up, down]);
        }
    }

    #[test]
    fn cleanup_attempts_every_active_pair_after_a_declined_release() {
        let mut f = listener();
        f.keys = State::new(&Config {
            pairs: vec![[4, 7], [26, 22]],
            ..Default::default()
        });
        f.keys.change(4, true);
        f.keys.change(7, true);
        f.keys.change(26, true);
        let mut attempts = Vec::new();
        let result = finish_keys(&mut f, |key| {
            attempts.push(key);
            ensure!(key != 7, "declined release");
            Ok(())
        });
        assert!(result.is_err());
        assert_eq!(attempts, [7, 7, 26]);
    }
}

#[test]
fn unconfigured_buttons_and_motion_are_never_intercepted() {
    for id in [
        WM_LBUTTONDOWN,
        WM_LBUTTONUP,
        WM_MOUSEMOVE,
        WM_XBUTTONDOWN,
        WM_MBUTTONUP,
        WM_MOUSEWHEEL,
        WM_RBUTTONDOWN,
    ] {
        assert_eq!(
            pointer_action(&mut State::default(), id, 1 << 16),
            Change::Pass
        );
    }
}
