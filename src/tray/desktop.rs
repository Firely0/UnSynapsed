//! Menu callbacks only queue a choice. Resolve the device, slot identity
//! and app state again on the eframe thread before dispatch.
use super::Item;
#[cfg(target_os = "linux")]
use super::linux::Platform;
#[cfg(target_os = "macos")]
use super::macos::Platform;
use crate::i18n::Language;
use eframe::egui::{Context, ViewportCommand, ViewportId};
use std::sync::{Arc, Mutex};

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
    pub(crate) fn show(self, ctx: &Context) {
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

#[derive(Default)]
struct Actions {
    available: bool,
    hidden: bool,
    exit: bool,
    chosen: super::Selection,
}
impl Actions {
    fn can_hide(&self) -> bool {
        self.available && !self.exit
    }
}
pub(super) struct Signals {
    ctx: Context,
    window: WindowMode,
    state: Mutex<Actions>,
}
impl Signals {
    fn new(ctx: &Context, window: WindowMode) -> Arc<Self> {
        Arc::new(Self {
            ctx: ctx.clone(),
            window,
            state: Mutex::default(),
        })
    }
    fn state(&self) -> std::sync::MutexGuard<'_, Actions> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn available(&self, yes: bool) {
        let mut state = self.state();
        state.available = yes;
        let reveal = !yes && state.hidden;
        drop(state);
        if reveal {
            self.show();
        }
    }
    pub fn show(&self) {
        self.state().hidden = false;
        self.window.show(&self.ctx);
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
    pub(crate) fn hide(&self) -> bool {
        let mut state = self.actions.state();
        if !state.can_hide() {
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
    #[test]
    fn losing_the_tray_reveals_the_hidden_window() {
        let ctx = Context::default();
        let tray = Tray::mock(&ctx, true, false);
        let _ = ctx.run_logic(&Default::default(), |_| assert!(tray.hide()));
        let out = ctx.run_logic(&Default::default(), |_| tray.actions.available(false));
        assert!(out.viewport_commands[&ViewportId::ROOT].contains(&ViewportCommand::Visible(true)));
        assert!(!tray.hide());
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn wayland_show_and_exit_reopen_even_during_the_native_close() {
        use super::super::wayland;
        let ctx = Context::default();
        let tray = Tray::mock_window(&ctx, true, false, WindowMode::Wayland);
        for action in ["show", "exit", "second launch", "lost host"] {
            let out = ctx.run_logic(&Default::default(), |_| assert!(tray.hide()));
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
        }
        assert!(!tray.hide());
    }
}
