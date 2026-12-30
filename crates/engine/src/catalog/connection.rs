//! Capabilities of this connection, as distinct from the model's shared layout.
//! Counts refer to inputs, not writable actions or keys enabled on a live unit.
use super::{Control, PRODUCTS, Product, buttons, headset, onboard};
use crate::game_keys::{assignments, depth, pad::Port};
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
}

impl Product {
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
            let linked = can_link && assignments::usage(p, b).is_some();
            let local = (playback && route.is_some_and(|r| r.local()))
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
