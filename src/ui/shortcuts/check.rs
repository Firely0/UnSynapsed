//! Explicit local receipt test for already enabled global shortcuts.
//! Leave registration and permissions untouched. The normal action
//! dispatcher stays paused while this page is receiving test presses.
use super::*;
use crate::hotkeys::Tester;

impl State {
    pub(super) fn stop_test(&mut self) {
        if self.tester.is_some() {
            self.discard_pending();
        }
    }

    pub(super) fn poll_test(&mut self, visible: bool) {
        if !visible
            || !self
                .tester
                .as_mut()
                .is_some_and(|t| t.poll(&mut self.registry))
        {
            self.stop_test();
        }
    }

    pub(super) fn show_test(&mut self, ui: &mut Ui, links: &[Link]) -> bool {
        #[cfg(target_os = "linux")]
        let usb = self.registry.wayland_source().is_some();
        #[cfg(not(target_os = "linux"))]
        let usb = false;
        if usb {
            caption(
                ui,
                tr(
                    "For this session, listen only for selected F13–F24 shortcuts on one Razer USB device. The key also reaches other apps. Choose an unused key.",
                ),
            );
        } else {
            caption(
                ui,
                tr(
                    "Any keyboard can trigger a desktop shortcut. The desktop may reserve the key before it reaches other apps.",
                ),
            );
        }
        if self.tester.is_none() {
            let enabled = || {
                links
                    .iter()
                    .filter(|link| link.enabled)
                    .map(|link| link.chord)
            };
            if self.editing.is_none()
                && self.playing.is_none()
                && self.button6.is_none()
                && self.fly.is_none()
                && self.stop_error.is_none()
                && self.waiting.is_empty()
                && !self.levels.running
                && enabled().any(|key| self.registry.registered(key))
                && command(ui, tr("Test shortcuts")).clicked()
            {
                self.tester = Tester::start(&mut self.registry, enabled());
                if self.tester.is_some() {
                    self.revoke_launches();
                    self.levels.clear();
                }
            }
        }
        let Some(test) = &self.tester else {
            return false;
        };
        caption(
            ui,
            tr(
                "Press a listed shortcut. Global shortcut actions pause until you stop the test or this page loses focus.",
            ),
        );
        ui.horizontal_wrapped(|ui| {
            for key in test.keys() {
                ui.monospace(key.label());
            }
        });
        if let Some(key) = test.received() {
            ui.colored_label(
                GREEN,
                trf!(
                    "UnSynapsed received {0}. A game may handle it differently.",
                    key.label()
                ),
            );
        }
        if command(ui, tr("Stop test")).clicked() {
            self.stop_test();
        }
        true
    }
}
