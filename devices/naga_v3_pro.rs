//! RZ01-0566. IDs are protocol button numbers, not Windows virtual keys.
use super::{Connection, Model, Route};
pub const DOCK: u16 = 0x00f1;
pub const WIRED: u16 = 0x00e7;
pub const DONGLE: u16 = 0x00e8;

// The physical ring-finger switch defaults to HyperShift. Its ID stays
// the same when the user assigns a different action.
pub const RING_FINGER: u8 = 0x39;
pub const PROFILE_SWITCH: u8 = 14;
pub static NAGA: Model = Model {
    key: "naga-v3-pro",
    name: "Naga V3 Pro",
    max_dpi: 50000,
    buttons: &[
        (1, "Left click"),
        (2, "Right click"),
        (RING_FINGER, "Ring finger click"),
        (3, "Middle click"),
        (9, "Wheel up"),
        (10, "Wheel down"),
        (52, "Tilt left"),
        (53, "Tilt right"),
        (11, "Index front"),
        (12, "Index rear"),
        (106, "Wheel mode"),
        (128, "Top button"),
        (PROFILE_SWITCH, "Profile switch (underside)"),
    ],
    zones: &[(4, "Logo"), (1, "Wheel"), (5, "Thumb grid")],
    plates: &[(64, 12), (80, 6), (4, 2)],
    wheel: true,
    wireless: true,
    macros: true,
};
pub const DOCK_ROUTE: Route = Route {
    id: DOCK,
    pid: DOCK,
    interface: 3,
    usage: (12, 1),
    name: "Mouse Dock V2 Pro",
    rates: &[125, 250, 500, 1000, 2000, 4000, 8000],
    connection: Connection::Dock { mouse: DONGLE },
    model: &NAGA,
};
// Both direct connections advertise the 90-byte HID feature report on
// interface 3 (Generic Desktop, usage 3). Interface 0 is pointer input.
pub const CABLE_ROUTE: Route = Route {
    id: WIRED,
    pid: WIRED,
    interface: 3,
    usage: (1, 3),
    name: "USB cable",
    rates: &[125, 500, 1000],
    connection: Connection::Cable,
    model: &NAGA,
};
pub const RADIO_ROUTE: Route = Route {
    id: DONGLE,
    pid: DONGLE,
    interface: 3,
    usage: (1, 3),
    name: "HyperSpeed receiver",
    rates: &[125, 500, 1000],
    connection: Connection::Receiver,
    model: &NAGA,
};
