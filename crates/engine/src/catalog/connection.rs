//! Capabilities of this connection, as distinct from the model's shared layout.
//! Counts refer to inputs, not writable actions or keys enabled on a live unit.
use super::{Control, PRODUCTS, Product, buttons, headset, onboard};
use crate::game_keys::{assignments, depth, mouse_ports, pad::Port};
use std::collections::BTreeMap;
use std::sync::{LazyLock, OnceLock};

/// A key can run in more than one way. Only the offline group is exclusive.
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct AssignmentSupport {
    pub inputs: usize,
    pub device: usize,
    pub local: usize,
    pub linked: usize,
    pub offline: usize,
    // Inputs requiring a per-mouse session. A dock wheel can also be
    // disabled in the focused program on X11.
    mouse_session: usize,
}

impl Product {
    /// Profile collections use the model as their storage key. References to
    /// one of those collections need an editor ID as well. In particular, a
    /// Bluetooth model can share a name and model number with a dedicated USB
    /// editor while storing an entirely different set of local profiles.
    pub fn catalog_editor(model: u16) -> Option<&'static Self> {
        let main = PRODUCTS.get(&model).filter(|p| p.model == model)?;
        if !main.dedicated() {
            return Some(main);
        }
        let mut alternatives = PRODUCTS
            .values()
            .filter(|p| p.model == model && !p.dedicated());
        let editor = alternatives.next()?;
        alternatives.next().is_none().then_some(editor)
    }

    /// Inverse lookup for a stored link. A receiver, unrelated variant or
    /// dedicated editor cannot silently take the place of a catalog editor.
    pub fn catalog_model(editor: u16) -> Option<u16> {
        let model = PRODUCTS.get(&editor)?.model;
        (Self::catalog_editor(model)?.pid == editor).then_some(model)
    }

    /// Generic assignment editor only. Dedicated editors have their own controls.
    /// Cache each connection on first use, never a connected unit or its settings.
    pub fn assignment_support(&self) -> AssignmentSupport {
        static INDEX: LazyLock<BTreeMap<u16, OnceLock<AssignmentSupport>>> =
            LazyLock::new(|| PRODUCTS.keys().map(|&p| (p, OnceLock::new())).collect());
        INDEX
            .get(&self.pid)
            .map_or_else(AssignmentSupport::default, |cell| {
                *cell.get_or_init(|| AssignmentSupport::for_connection(&PRODUCTS[&self.pid]))
            })
    }

    /// Exact sibling IDs suitable for changing settings in PC mode. No
    /// Bluetooth, console, display input or ambiguous receiver is a substitute.
    pub fn pc_routes(&self) -> impl Iterator<Item = &'static Self> + '_ {
        let alternate = self.bluetooth || matches!(self.variant, "PS" | "Xbox" | "Monitor");
        alternate
            .then(|| PRODUCTS.values())
            .into_iter()
            .flatten()
            .filter(|alt| {
                alt.model == self.model
                    && alt.pid != self.pid
                    && !alt.bluetooth_address()
                    && matches!(alt.variant, "Main" | "USB" | "Receiver")
                    && alt.can_write()
            })
    }
}

impl AssignmentSupport {
    pub fn for_desktop(mut self, wayland: bool) -> Self {
        if cfg!(target_os = "linux") && !wayland {
            self.local -= self.mouse_session;
            self.offline += self.mouse_session;
            self.mouse_session = 0;
        }
        self
    }

    fn for_connection(p: &Product) -> Self {
        let mut result = Self::default();
        if p.dedicated() || p.variant == "Shared" {
            return result;
        }
        let playback = onboard::local::supported(p.pid);
        let dial = onboard::knob::model(p.pid);
        let can_link = matches!(p.family, "Mouse" | "Keyboard" | "Keypad" | "Laptop");
        for b in p.layout().buttons.iter().filter(|b| b.editable(p)) {
            let route = onboard::inputs::route(p, b);
            if matches!(
                route,
                Some(onboard::inputs::Route::Fixed | onboard::inputs::Route::StickGroup)
            ) {
                continue;
            }
            // Some headsets keep a button in the layout which is actually a
            // hardware setting on their receiver, with no offline editor.
            let headset = headset::input(p, &b.id);
            if headset.is_some_and(|s| !p.controls.contains(&Control::Headset(s))) {
                continue;
            }
            let device = headset.is_some()
                || buttons::stored_address(p, b).is_some()
                || dial.is_some_and(|m| m.inputs.contains(&b.id.as_str()))
                || (route.is_none() && buttons::physical(p, &b.input, &b.view).is_some());
            let linked = can_link && assignments::linkable_input(p, b);
            let wheel = mouse_ports::dock_wheel(p.pid, &b.id) && assignments::available(p, b);
            let scoped = !wheel
                && mouse_ports::physical_only(p, b)
                && (cfg!(windows) || (cfg!(target_os = "linux") && mouse_ports::wayland(p.pid)))
                && assignments::available(p, b);
            let local = scoped
                || wheel
                || (playback && route.is_some_and(|r| r.local()))
                || (linked && assignments::supported(p))
                || depth::editable(p, b)
                || [Port::Controller, Port::Joystick]
                    .iter()
                    .any(|port| port.editable(p, b));
            if !device && !linked && !local {
                if !b.assignment_allowed(p)
                    || !b.layer_editable(p, false)
                    || (assignments::board(p) && assignments::protected(p, b))
                {
                    continue;
                }
                result.offline += 1;
            }
            result.inputs += 1;
            result.mouse_session += usize::from(scoped);
            result.device += usize::from(device);
            result.local += usize::from(local);
            result.linked += usize::from(linked);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_profile_ids_round_trip_without_taking_a_dedicated_editor() {
        for p in PRODUCTS.values() {
            let group = Product::catalog_editor(p.model);
            if p.dedicated() {
                assert_eq!(Product::catalog_model(p.pid), None);
            } else if p.variant != "Shared" {
                let editor = group.unwrap();
                assert!(!editor.dedicated());
                assert_eq!(Product::catalog_model(editor.pid), Some(p.model));
                if p.pid != editor.pid {
                    assert_eq!(Product::catalog_model(p.pid), None);
                }
            }
        }
        assert_eq!(Product::catalog_model(0x00e9), Some(crate::model::WIRED));
        assert_eq!(Product::catalog_model(0x00e8), None);
        assert_eq!(Product::catalog_model(0x00a9), None);
        assert_eq!(Product::catalog_model(0x00a7), Some(0x00a7));
    }

    #[test]
    fn numbered_mouse_buttons_only_offer_links_on_addressable_connections() {
        for pid in [0x00a9, 0x00e9] {
            let p = &PRODUCTS[&pid];
            let number = p
                .layout()
                .buttons
                .iter()
                .find(|b| b.id == "side-3-KEY_1")
                .unwrap();
            assert!(!assignments::linkable_input(p, number));
            let a = p.assignment_support();
            assert!(a.linked > 0 && a.offline >= 12, "{pid:04X} {a:?}");
        }
        let wired = &PRODUCTS[&0x00a7];
        let number = wired
            .layout()
            .buttons
            .iter()
            .find(|b| b.id == "side-3-KEY_1")
            .unwrap();
        assert!(assignments::linkable_input(wired, number));
    }

    #[test]
    fn scoped_buttons_count_as_local_only_where_they_can_run() {
        for (pid, ordinary, scoped, wayland) in [
            (0x003e, 6, 14, true),
            (0x003f, 0, 20, true),
            (0x0040, 6, 14, true),
            (0x0025, 0, 6, true),
            (0x002e, 6, 12, false),
            (0x0036, 6, 6, false),
            (0x0044, 6, 2, true),
            (0x0045, 0, 8, true),
        ] {
            let a = PRODUCTS[&pid].assignment_support();
            for active in [false, true] {
                let can_run = cfg!(windows) || cfg!(target_os = "linux") && active && wayland;
                let available = if can_run {
                    scoped
                } else if matches!(pid, 0x0025 | 0x003f | 0x0045) {
                    2 // Scroll up and down can still be disabled in one program.
                } else {
                    0
                };
                let session = a.for_desktop(active);
                assert_eq!(session.linked, ordinary, "{pid:04X}");
                assert_eq!(session.device, 0, "{pid:04X}");
                assert_eq!(session.local, ordinary + available, "{pid:04X}");
                assert_eq!(session.offline, scoped - available, "{pid:04X}");
            }
        }
    }
    #[test]
    fn an_alternate_layout_cannot_supply_physical_writes() {
        let mut console = 0;
        for p in PRODUCTS.values() {
            let a = p.assignment_support();
            assert!(a.inputs <= p.layout().buttons.len());
            assert!(a.device.max(a.linked).max(a.local) + a.offline <= a.inputs);
            if p.bluetooth || matches!(p.variant, "PS" | "Xbox" | "Shared") {
                assert_eq!(a.device, 0, "{:04X}", p.pid);
            }
            if matches!(p.variant, "PS" | "Xbox") {
                console += 1;
                assert!(!p.can_write() && !p.has_hardware());
                assert_eq!(a.local + a.linked, 0);
                assert!(p.pc_routes().next().is_some(), "{:04X}", p.pid);
            }
        }
        assert!(console >= 14);
        // The Xbox alias can show the PC routes, but it can't edit a copy
        // of the PC button map or report it as available offline.
        let gamepad = &PRODUCTS[&0xa72];
        assert!(gamepad.controller_mode_only());
        assert_eq!(gamepad.assignment_support(), AssignmentSupport::default());
        assert!(
            gamepad
                .pc_routes()
                .any(|p| p.pid == 0xa74 && p.assignment_support().device > 0)
        );
        assert!(PRODUCTS[&0x272].assignment_support().linked > 0);
        assert_eq!(
            PRODUCTS[&0x575].assignment_support(),
            AssignmentSupport::default()
        );
        assert_eq!(PRODUCTS[&0x2a8].support(), "Identification only");
        assert!(PRODUCTS[&0x2a8].pc_routes().next().is_none());
    }
}
