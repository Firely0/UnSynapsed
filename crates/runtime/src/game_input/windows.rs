//! Optional desktop key priority, limited to the selected foreground game.
//! The low-level callback runs on the owner thread. It rejects injected
//! events and all unrelated switches before consulting the state machine.
use super::blocking::Held;
use super::*;
use crate::catalog::onboard::output::Output;
use crate::game_keys::pointer::Button;
use crate::keycodes::code;
use crate::product::Preferences;
use anyhow::{Context, bail};
use std::{
    cell::RefCell,
    ptr::null_mut,
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{LPARAM, LRESULT, WPARAM},
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Input::KeyboardAndMouse::{VK_APPS, VK_F4, VK_LWIN, VK_RWIN, VK_SPACE, VK_TAB},
        WindowsAndMessaging::*,
    },
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub(super) struct Block(u8);
impl Block {
    fn field(prefs: &Preferences, name: &str) -> Option<bool> {
        ["Gaming Mode", "Gaming mode"]
            .into_iter()
            .find_map(
                |title| match prefs.get(&preference_key("Customize", title, name)) {
                    Some(Preference::Toggle(b)) => Some(*b),
                    _ => None,
                },
            )
    }
    pub(super) fn saved(prefs: &Preferences, enabled: Option<&crate::catalog::Value>) -> Self {
        if matches!(enabled, Some(crate::catalog::Value::Toggle(false)))
            || enabled.is_none() && Self::field(prefs, "Enabled") == Some(false)
        {
            return Self::default();
        }
        let mut mask = 0;
        for (label, bits) in [
            ("Disable Windows Key", 3),
            ("Disable Menu Key", 4),
            ("Disable Alt + Tab", 8),
            ("Disable Alt + F4", 16),
            ("Disable Alt + Space", 32),
        ] {
            if Self::field(prefs, label) == Some(true) {
                mask |= bits;
            }
        }
        Self(mask)
    }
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
struct Filter {
    target: Target,
    process: u32,
    codes: Vec<(u16, u8)>,
    keys: State,
    block: Block,
    stopped: Held,
    failed: bool,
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
    fn focused(&self) -> bool {
        self.target.focused() && owner(self.target.window) == self.process
    }
    fn handle(&mut self, event: &KBDLLHOOKSTRUCT) -> Change {
        if self.failed || !self.focused() {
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
                            f.failed = true;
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
                    (!f.failed && f.focused())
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

pub(super) struct Guard {
    ping: Option<mpsc::SyncSender<()>>,
    join: Option<thread::JoinHandle<Result<()>>>,
}

// Foreground filters can run in another device workspace. Reserve only
// their overlapping shortcut sources, for exactly the filter's lifetime.
// This is independent of which Windows hook was installed most recently.
static SHORTCUT_USERS: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
struct ShortcutClaims([bool; 2]);
impl ShortcutClaims {
    fn acquire(config: &Config) -> Self {
        let alt = config.uses(0xe2) || config.uses(0xe6);
        let claims = [
            alt || config.uses(0x2b) || config.block.0 & 8 != 0,
            alt || config.uses(0x3d) || config.block.0 & 16 != 0,
        ];
        for (count, claimed) in SHORTCUT_USERS.iter().zip(claims) {
            if claimed {
                count.fetch_add(1, Ordering::AcqRel);
            }
        }
        Self(claims)
    }
}
impl Drop for ShortcutClaims {
    fn drop(&mut self) {
        for (count, claimed) in SHORTCUT_USERS.iter().zip(self.0) {
            if claimed {
                count.fetch_sub(1, Ordering::AcqRel);
            }
        }
    }
}
pub(super) fn hybrid_conflict(keys: blocking::Keys) -> bool {
    (keys.tab && SHORTCUT_USERS[0].load(Ordering::Acquire) != 0)
        || (keys.close && SHORTCUT_USERS[1].load(Ordering::Acquire) != 0)
}

fn finish_keys(keys: &mut State, mut release: impl FnMut(u8) -> Result<()>) -> Result<()> {
    // One declined release must not skip the other pairs or the playback worker.
    let mut result = Ok(());
    for key in keys.held() {
        let up = release(key).or_else(|_| release(key));
        result = result.and(up);
    }
    result.and(keys.routing.finish())
}
#[cfg(test)]
pub(super) fn declining_guard() -> Guard {
    // Exercise the real release and join path without installing a hook.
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
        let filter = Filter {
            target: target.clone(),
            process,
            codes,
            keys: State::open(config, target)?,
            block: config.block,
            stopped: Held::default(),
            failed: false,
        };
        let (start, wait) = mpsc::sync_channel(1);
        let (tx, rx) = mpsc::sync_channel(1);
        let claims = ShortcutClaims::acquire(config);
        let thread = thread::Builder::new().name("game-keys".into()).spawn(
            crate::catalog::units::scoped(move || {
                if !filter.focused() {
                    return Ok(());
                }
                let _claims = claims;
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
                        for h in hooks {
                            // SAFETY: each handle was installed on this same thread.
                            unsafe {
                                UnhookWindowsHookEx(h);
                            }
                        }
                        return Err(e.into());
                    }
                    hooks.push(hook);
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
                        s.borrow()
                            .as_ref()
                            .is_some_and(|f| !f.failed && f.focused() && f.keys.routing.healthy())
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
                // SAFETY: this handle belongs to the current thread.
                for h in hooks {
                    unsafe {
                        UnhookWindowsHookEx(h);
                    }
                }
                if let Some(mut f) = FILTER.with(|s| s.take()) {
                    let mut out = Output::open(false, false)?;
                    finish_keys(&mut f.keys, |key| out.key(key, false))?;
                    if f.failed {
                        bail!("Windows declined the key change. Local key playback stopped.");
                    }
                }
                Ok(())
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
    pub(super) fn finish(&mut self) -> Result<()> {
        self.ping.take();
        if let Some(thread) = self.join.take() {
            thread
                .join()
                .map_err(|_| anyhow::anyhow!("Game input thread stopped"))??;
        }
        Ok(())
    }
    pub(super) fn running(&mut self) -> Result<bool> {
        if self.join.as_ref().is_some_and(|j| !j.is_finished()) {
            if let Some(heartbeat) = self.ping.as_ref() {
                let _ = heartbeat.try_send(());
            }
            return Ok(true);
        }
        self.finish()?;
        Ok(false)
    }
}
impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.finish();
    }
}

impl Config {
    pub fn blocked_labels(&self) -> Option<String> {
        let blocked = [
            ("Windows", 3),
            ("Menu", 4),
            ("Alt + Tab", 8),
            ("Alt + F4", 16),
            ("Alt + Space", 32),
        ]
        .into_iter()
        .filter_map(|(name, flag)| (self.block.0 & flag != 0).then_some(name))
        .collect::<Vec<_>>();
        (!blocked.is_empty()).then(|| blocked.join("    ·    "))
    }
}

#[cfg(test)]
mod tests {
    use crate::game_keys::{PANEL, field, section};
    #[test]
    fn foreground_sources_take_priority_over_hybrid_but_unrelated_pairs_do_not() {
        let tab = blocking::Keys::hybrid(true, false);
        let f4 = blocking::Keys::hybrid(false, true);
        let claim = |first, second| {
            ShortcutClaims::acquire(&Config {
                pairs: vec![[first, second]],
                ..Default::default()
            })
        };
        let _movement = claim(4, 7);
        assert!(!hybrid_conflict(tab) && !hybrid_conflict(f4));
        let physical_tab = claim(0x2b, 7);
        assert!(hybrid_conflict(tab) && !hybrid_conflict(f4));
        let blocked_tab = ShortcutClaims::acquire(&Config {
            block: Block(8),
            ..Default::default()
        });
        drop(physical_tab);
        assert!(hybrid_conflict(tab) && !hybrid_conflict(f4));
        drop(blocked_tab);
        let physical_f4 = claim(0x3d, 7);
        assert!(!hybrid_conflict(tab) && hybrid_conflict(f4));
        drop(physical_f4);
        for modifier in [0xe2, 0xe6] {
            let _alt = claim(modifier, 7);
            assert!(hybrid_conflict(tab) && hybrid_conflict(f4));
        }
        assert!(!hybrid_conflict(tab) && !hybrid_conflict(f4));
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
    #[test]
    fn gate_changes_and_manual_stop_propagate_filter_cleanup_errors() {
        for gate in [Some(false), Some(true), None] {
            let mut session = super::super::tests::leased_session();
            session.config.gaming_only = Some(session.pid);
            session.activation.pairs = gate != Some(true);
            let guard = declining_guard();
            session.active = Some((
                Target {
                    app: "Example".into(),
                    window: 1,
                },
                Some(guard),
            ));
            let result = match gate {
                Some(active) => session.poll(active),
                None => session.stop(),
            };
            assert_eq!(result.unwrap_err().to_string(), "declined release");
            assert!(session.active.is_none());
            assert!(session.dpi_lease.is_none() && session.button_lease.is_none());
            assert_eq!(session.activation.pairs, gate != Some(true));
            assert!(session.stop().is_ok());
        }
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
    fn gaming_pairs_cannot_reactivate_disabled_shortcuts() -> Result<()> {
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
            off.effective(off.activation(true, true)).block,
            Block::default()
        );
        set.preferences
            .get_mut(&name)
            .unwrap()
            .insert(enabled, Preference::Toggle(true));
        let on = Config::saved(p, Some(&set))?;
        assert_eq!(on.block, Block(8));
        let idle = on.effective(on.activation(false, false));
        assert_eq!(idle.block, Block(8));
        assert!(idle.pairs.is_empty());
        assert_ne!(off.approval(&game)?, on.approval(&game)?);
        set.preferences
            .get_mut(&name)
            .unwrap()
            .insert(shortcut, Preference::Toggle(false));
        let changed = Config::saved(p, Some(&set))?;
        assert_ne!(on.approval(&game)?, changed.approval(&game)?);
        Ok(())
    }
    #[test]
    fn chroma_never_consumes_strategy_game_modifier_clicks() {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
            VK_LCONTROL, VK_LSHIFT, VK_RCONTROL, VK_RSHIFT,
        };
        // Run the real foreground decision path, including an unrelated
        // active A/D rule and all Gaming Mode shortcut blocks. No OS hooks.
        let mut filter = Filter {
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
            failed: false,
        };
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
    fn cleanup_attempts_every_active_pair_after_a_declined_release() {
        let mut keys = State::new(&Config {
            pairs: vec![[4, 7], [26, 22]],
            ..Default::default()
        });
        keys.change(4, true);
        keys.change(7, true);
        keys.change(26, true);
        let mut attempts = Vec::new();
        let result = finish_keys(&mut keys, |key| {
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
