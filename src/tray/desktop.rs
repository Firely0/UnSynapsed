//! Menu callbacks only queue a choice. Resolve the device, slot identity
//! and app state again on the eframe thread before dispatch.
#[cfg(target_os = "linux")]
use super::linux::Platform;
#[cfg(target_os = "macos")]
use super::macos::Platform;
use super::{HideReason, Item};
use crate::i18n::Language;
use eframe::egui::{Context, Id, ViewportCommand, ViewportId};
use std::sync::{Arc, Mutex, Weak};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum WindowMode {
    Hide,
    #[cfg(target_os = "linux")]
    Wayland,
}
impl WindowMode {
    pub(crate) fn for_window(_cc: &eframe::CreationContext<'_>) -> Self {
        #[cfg(target_os = "linux")]
        {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            // An XWayland window still supports ordinary X11 hide/show.
            if matches!(
                _cc.window_handle().map(|h| h.as_raw()),
                Ok(RawWindowHandle::Wayland(_))
            ) {
                return Self::Wayland;
            }
        }
        Self::Hide
    }
    // The instance listener can activate the window even if the desktop
    // has no tray. When there is a tray, order the native commands with
    // Hide and clear the same flag a lost host checks before restoring.
    pub(crate) fn show(self, ctx: &Context) {
        let tray = ctx.data(|d| d.get_temp::<Weak<Signals>>(Id::new(TRAY)));
        if let Some(signals) = tray.and_then(|t| t.upgrade()) {
            signals.show();
        } else {
            self.reveal(ctx);
        }
    }
    fn reveal(self, ctx: &Context) {
        super::request_show(ctx);
        match self {
            Self::Hide => {
                for command in [
                    ViewportCommand::Visible(true),
                    ViewportCommand::Minimized(false),
                    ViewportCommand::Focus,
                ] {
                    ctx.send_viewport_cmd_to(ViewportId::ROOT, command);
                }
            }
            #[cfg(target_os = "linux")]
            Self::Wayland => super::wayland::show(ctx),
        }
        ctx.request_repaint();
    }
}

// Signals owns a clone of the context. Keep the reverse link weak.
const TRAY: &str = "desktop-tray";

#[derive(Default)]
struct Actions {
    // Registration can finish after a callback has already reported that
    // the desktop has no tray. Only the initial state is unknown.
    available: Option<bool>,
    hidden: bool,
    exit: bool,
    chosen: super::Selection,
}
impl Actions {
    fn can_hide(&self) -> bool {
        self.available == Some(true) && !self.exit
    }
}
pub(super) struct Signals {
    ctx: Context,
    window: WindowMode,
    state: Mutex<Actions>,
}
impl Signals {
    fn new(ctx: &Context, window: WindowMode) -> Arc<Self> {
        let signals = Arc::new(Self {
            ctx: ctx.clone(),
            window,
            state: Mutex::default(),
        });
        ctx.data_mut(|d| d.insert_temp(Id::new(TRAY), Arc::downgrade(&signals)));
        signals
    }
    fn state(&self) -> std::sync::MutexGuard<'_, Actions> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
    #[cfg(target_os = "linux")]
    pub fn registered(&self) {
        self.state().available.get_or_insert(true);
    }
    pub fn available(&self, yes: bool) {
        let mut state = self.state();
        state.available = Some(yes);
        if !yes && state.hidden {
            self.reveal(&mut state);
        }
    }
    #[cfg(target_os = "linux")]
    pub fn hidden(&self) -> bool {
        self.state().hidden
    }
    pub fn show(&self) {
        self.reveal(&mut self.state());
    }
    fn reveal(&self, state: &mut Actions) {
        state.hidden = false;
        self.window.reveal(&self.ctx);
    }
    pub fn exit(&self) {
        self.state().exit = true;
        // A dirty editor may require the user's decision.
        self.show();
    }
    pub fn choose(&self, item: Item) {
        let open = item.action == super::Action::Open;
        self.state().chosen.choose(item);
        if open {
            self.show();
        } else {
            self.ctx.request_repaint();
        }
    }
}
pub(crate) struct Tray {
    actions: Arc<Signals>,
    platform: Option<Platform>,
    items: std::cell::RefCell<Vec<Item>>,
    language: std::cell::Cell<Language>,
}
impl Tray {
    pub(crate) fn new(cc: &eframe::CreationContext<'_>) -> Option<Self> {
        if cfg!(test) {
            return None;
        }
        let actions = Signals::new(&cc.egui_ctx, WindowMode::for_window(cc));
        let platform = Some(Platform::new(actions.clone())?);
        Some(Self {
            actions,
            platform,
            items: Default::default(),
            language: std::cell::Cell::new(Language::current()),
        })
    }
    pub(crate) fn can_hide(&self) -> bool {
        self.actions.state().can_hide()
    }
    pub(crate) fn hide(&self, reason: HideReason) -> bool {
        // A second launch can arrive after the UI checked startup. Test
        // again under the same lock that orders the window commands.
        let mut state = self.actions.state();
        if !state.can_hide()
            || (reason == HideReason::Startup && super::show_requested(&self.actions.ctx))
        {
            return false;
        }
        let ctx = &self.actions.ctx;
        match self.actions.window {
            WindowMode::Hide => {
                ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Visible(false));
            }
            #[cfg(target_os = "linux")]
            WindowMode::Wayland => super::wayland::hide(ctx),
        }
        state.hidden = true;
        true
    }
    pub(crate) fn notify(&self, title: &str, message: &str) {
        if let Some(p) = &self.platform {
            p.notify(title, message);
        }
    }
    #[cfg(target_os = "macos")]
    pub(crate) fn clear_notice(&self) {
        if let Some(p) = &self.platform {
            p.clear_notice();
        }
    }
    #[cfg(target_os = "macos")]
    pub(crate) fn set_temperatures(
        &self,
        t: crate::catalog::system::cooling::profile::Temperatures,
    ) {
        if let Some(p) = &self.platform {
            p.set_temperatures([t.cpu, t.gpu]);
        }
    }
    pub(crate) fn take_exit(&self) -> bool {
        std::mem::take(&mut self.actions.state().exit)
    }
    #[cfg(all(test, target_os = "linux"))]
    pub(crate) fn mock_exit(&self) {
        self.actions.exit();
    }
    pub(crate) fn take_item(&self) -> Option<Item> {
        self.actions.state().chosen.item.take()
    }
    pub(crate) fn capture_request(&self) -> Option<super::CaptureRequest> {
        let mut state = self.actions.state();
        let exit = state.exit;
        state.chosen.capture_request(exit)
    }
    #[cfg(test)]
    pub(crate) fn mock_choose(&self, item: Item) {
        self.actions.choose(item);
    }
    pub(crate) fn show(&self) {
        self.actions.show();
    }
    pub(crate) fn set_items(&self, items: Vec<Item>) {
        let language = Language::current();
        if self.language.replace(language) == language && *self.items.borrow() == items {
            return;
        }
        if let Some(p) = &self.platform {
            p.set_items(&items);
        }
        self.items.replace(items);
    }
    #[cfg(test)]
    pub(crate) fn mock(ctx: &Context, available: bool, exit: bool) -> Self {
        Self::mock_window(ctx, available, exit, WindowMode::Hide)
    }
    #[cfg(test)]
    pub(crate) fn mock_window(
        ctx: &Context,
        available: bool,
        exit: bool,
        window: WindowMode,
    ) -> Self {
        #[cfg(target_os = "linux")]
        if window == WindowMode::Wayland {
            super::wayland::install(ctx);
        }
        let actions = Signals::new(ctx, window);
        actions.available(available);
        actions.state().exit = exit;
        Self {
            actions,
            platform: None,
            items: Default::default(),
            language: std::cell::Cell::new(Language::current()),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(target_os = "linux")]
    #[test]
    fn registration_cannot_override_an_early_tray_host_change() {
        let ctx = Context::default();
        let actions = Signals::new(&ctx, WindowMode::Hide);
        assert!(!actions.state().can_hide());
        actions.registered();
        assert!(actions.state().can_hide());

        let late = Signals::new(&ctx, WindowMode::Hide);
        late.available(false);
        late.registered();
        assert!(!late.state().can_hide());
        late.available(true);
        assert!(late.state().can_hide());
        late.available(false);
        assert!(!late.state().can_hide());
    }

    #[test]
    fn second_launch_ends_the_hidden_state_before_host_loss() {
        let ctx = Context::default();
        let tray = Tray::mock(&ctx, true, false);
        let _ = ctx.run_logic(&Default::default(), |_| {
            assert!(tray.hide(HideReason::Close))
        });
        let _ = ctx.run_logic(&Default::default(), |_| WindowMode::Hide.show(&ctx));
        let out = ctx.run_logic(&Default::default(), |_| {
            assert!(!tray.hide(HideReason::Startup));
            tray.actions.available(false);
        });
        assert!(out.viewport_commands.is_empty());

        tray.actions.available(true);
        let _ = ctx.run_logic(&Default::default(), |_| {
            assert!(tray.hide(HideReason::Close))
        });
        let out = ctx.run_logic(&Default::default(), |_| tray.actions.available(false));
        assert!(out.viewport_commands[&ViewportId::ROOT].contains(&ViewportCommand::Visible(true)));

        let weak = Arc::downgrade(&tray.actions);
        drop(tray);
        assert!(weak.upgrade().is_none());
        let out = ctx.run_logic(&Default::default(), |_| WindowMode::Hide.show(&ctx));
        assert!(out.viewport_commands[&ViewportId::ROOT].contains(&ViewportCommand::Focus));
    }

    #[test]
    fn losing_the_tray_reveals_the_hidden_window() {
        let ctx = Context::default();
        let tray = Tray::mock(&ctx, true, false);
        let _ = ctx.run_logic(&Default::default(), |_| {
            assert!(tray.hide(HideReason::Close))
        });
        let out = ctx.run_logic(&Default::default(), |_| tray.actions.available(false));
        assert!(out.viewport_commands[&ViewportId::ROOT].contains(&ViewportCommand::Visible(true)));
        assert!(!tray.hide(HideReason::Close));
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn wayland_show_and_exit_reopen_even_during_the_native_close() {
        use super::super::wayland;
        let ctx = Context::default();
        let tray = Tray::mock_window(&ctx, true, false, WindowMode::Wayland);
        for action in ["show", "exit", "second launch", "lost host"] {
            let out = ctx.run_logic(&Default::default(), |_| {
                assert!(tray.hide(HideReason::Close))
            });
            assert_eq!(
                out.viewport_commands[&ViewportId::ROOT],
                [ViewportCommand::Close]
            );
            assert!(wayland::releasing_window(&ctx));
            let out = ctx.run_logic(&Default::default(), |_| match action {
                "show" => tray.actions.show(),
                "exit" => tray.actions.exit(),
                "second launch" => WindowMode::Wayland.show(&ctx),
                _ => tray.actions.available(false),
            });
            assert!(out.viewport_commands.is_empty());
            assert_eq!(tray.take_exit(), action == "exit");
            let mut ticks = 0;
            assert!(wayland::wait_for_show(&ctx, |ctx| {
                ticks += 1;
                assert_eq!(ticks, 1);
                ctx.request_repaint();
                false
            }));
            assert!(!wayland::releasing_window(&ctx));
            assert!(!tray.actions.hidden());
        }
        assert!(!tray.hide(HideReason::Close));
    }
}
