//! Product-specific 1 kHz polling, profile polling and high-speed switching.
//! All updates use the same verified handle and, where applicable, onboard slot.
use super::{Control, Link, PRODUCTS, Product, Session, Value, onboard, settled_value};
use crate::model::{DOCK, MOUSE};
use crate::pairing::HYPERPOLLING;
use anyhow::{Context, Result, bail, ensure};
use std::time::{Duration, Instant};

#[cfg(windows)]
pub mod delivery;
pub mod diagnostic;

/// Keep the verified GET form with the reading. Changing a setting must
/// never switch to a different selector if a reply is missing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Query {
    Standard,
    ShortLive,
    LongLive,
    Both {
        slot: u8,
        saved: u16,
        receiver: Option<(u16, bool)>,
        live_size: u8,
    },
    Profile {
        slot: u8,
        receiver: Option<(u16, bool)>,
    },
}

impl Query {
    fn wire(self, link: &Link) -> Result<Self> {
        let Self::Both {
            receiver,
            live_size,
            ..
        } = self
        else {
            return Ok(self);
        };
        ensure!(
            receiver == link.io.paired_receiver(),
            "Polling receiver changed. Read controls again"
        );
        [Self::Standard, Self::LongLive, Self::ShortLive]
            .into_iter()
            .find(|q| q.size(link, 0).ok() == Some(live_size))
            .context("Polling query changed. Read controls again")
    }

    pub(super) fn size(self, link: &Link, slot: u8) -> Result<u8> {
        let receiver = link.io.paired_receiver();
        match self {
            Self::Both { .. } => self.wire(link)?.size(link, slot),
            Self::Standard if slot == 0 && receiver.is_none() => Ok(request_size(link.pid)),
            Self::Standard => Ok(2),
            Self::ShortLive if receiver == Some((HYPERPOLLING, false)) => {
                Ok(if slot == 0 { 1 } else { 2 })
            }
            Self::LongLive
                if receiver.is_none()
                    && direct_profile(link.pid)
                    && request_size(link.pid) == 1 =>
            {
                Ok(2)
            }
            Self::Profile {
                receiver: bound, ..
            } if receiver == bound => {
                ensure!(slot != 0, "No live polling reading for this mouse");
                Ok(2)
            }
            _ => bail!("Polling receiver changed. Read controls again"),
        }
    }
}

impl Control {
    // Keep the independent profile read with this discovery. A temporary
    // fullscreen rate must never masquerade as the desktop preference.
    pub fn saved_polling(self) -> Option<(u8, u16)> {
        match self {
            Self::FastPolling {
                query: Query::Both { slot, saved, .. },
                ..
            } => Some((slot, saved)),
            _ => None,
        }
    }

    /// Update an existing dual reading only after confirmation of a desktop
    /// edit. A focus change never changes the saved selector.
    pub fn confirmed_desktop(mut self, hz: u16) -> Self {
        if let Self::FastPolling {
            query: Query::Both { saved, .. },
            ..
        } = &mut self
        {
            *saved = hz;
        }
        self
    }

    pub(super) fn observe_polling(self, link: &mut Link) -> Result<Self> {
        let Self::FastPolling {
            tx,
            max,
            store_tx: Some(store),
            query,
        } = self
        else {
            return Ok(self);
        };
        if self.profile_polling_slot().is_some() || self.saved_polling().is_some() {
            return Ok(self);
        }
        let receiver = link.io.paired_receiver();
        let live_size = query.size(link, 0)?;
        let slot = self.edit_slot(link)?;
        let Value::Polling(saved) = self.read_at(link, slot)? else {
            bail!("Invalid stored rate");
        };
        ensure!(
            slot != 0 && self.edit_slot(link)? == slot && link.io.paired_receiver() == receiver,
            "Polling profile changed. Read controls again"
        );
        Ok(Self::FastPolling {
            tx,
            max,
            store_tx: Some(store),
            query: Query::Both {
                slot,
                saved,
                receiver,
                live_size,
            },
        })
    }

    // Discovery can fall back to a stored GET even after a live selector
    // fails. Any observed, variable bank must agree with the enclosing read.
    // Fixed polling addresses are independent of the active profile.
    pub(super) fn observed_polling_bank(self) -> Option<u8> {
        match self {
            Self::ProfilePolling(Profile {
                fixed: false, slot, ..
            }) => slot,
            Self::FastPolling {
                query: Query::Profile { slot, .. } | Query::Both { slot, .. },
                ..
            } => Some(slot),
            _ => None,
        }
    }

    pub fn profile_polling_slot(self) -> Option<u8> {
        match self {
            Self::FastPolling {
                query: Query::Profile { slot, .. },
                ..
            } => Some(slot),
            _ => None,
        }
    }

    pub(super) fn set_fast(self, link: &mut Link, slot: u8, hz: u16) -> Result<()> {
        let Self::FastPolling {
            tx,
            max,
            store_tx,
            query,
        } = self
        else {
            bail!("Expected a high-speed polling control")
        };
        query.size(link, slot)?;
        if hz == 2000 && store_tx == Some(MOUSE) {
            ensure!(
                (max == 2000) == (link.io.paired_receiver() == Some((DOCK, true))),
                "Polling receiver changed. Read controls again"
            );
        }
        ensure!(
            self.rates_for(link.pid).contains(&hz) && fits_link(link, hz),
            "This receiver cannot use {hz} Hz"
        );
        let tx = if slot == 0 {
            tx
        } else {
            store_tx.unwrap_or(tx)
        };
        let ack = link.request(tx, 0, 0x40, 2, &[slot, (8000 / hz) as u8]);
        check_ack(ack, slot, || self.read_at(link, slot))
    }
}

/// A lost acknowledgement may follow a successful SET. Observe that
/// same selector once and stop. Never continue to storage or rollback.
pub(super) fn check_ack(
    ack: Result<Vec<u8>>,
    slot: u8,
    read: impl FnOnce() -> Result<Value>,
) -> Result<()> {
    if let Err(error) = ack {
        let source = if slot == 0 {
            "live rate".to_owned()
        } else {
            format!("rate in profile {slot}")
        };
        return Err(error.context(match read() {
            Ok(Value::Polling(actual)) => {
                format!("Polling change unconfirmed. The {source} now reads {actual} Hz")
            }
            _ => format!("Polling change unconfirmed. Could not read the {source}"),
        }));
    }
    Ok(())
}

// Synapse's highSpeedPollingRate feature is conditional on the *master*
// receiver. Its UMA, ZIA and ZIA_REFRESH routes use 00:C0/40. HyperFlux
// is a dual-link master but uses the ordinary mouse polling commands.
// Keys here are the dongle IDs in the pairing inventory. Values come from
// each mouse's POLLING_RATE_8K_FW_VERSION and HYPER_POLLING_RATE tables.
fn mouse_rates(pid: u16) -> Option<(u16, [u8; 4])> {
    Some(match pid {
        0xa6 | 0xab | 0xb0 | 0xb7 => (4000, [2, 0, 2, 0]),
        0xb8 => (4000, [2, 0, 1, 0]),
        0xc1 => (4000, [1, 10, 5, 0]),
        0xcd | 0xd7 => (4000, [1, 0, 4, 0]),
        0xc5 | 0xdb | 0xb00b => (4000, [1, 0, 0, 0]),
        0xdf => (1000, [0, 0, 0, 0]),
        0xbf | 0xe3 | 0xea | 0xb005 | 0xb007 => (8000, [0; 4]),
        _ => return None,
    })
}

// Synapse DeviceInfo.sharedDockPolling.minimumFirmwareFor2K, keyed by
// dongleId. Product 226 main.69d16be6.js and 9439.fa700c5f.chunk.js
// compare currentFWVersion (the mouse, not the dock) on a shared 00F1.
// The Naga V3 Pro uses its own route and can reject 00:C0 when shared.
pub(super) fn shared_minimum(pid: u16) -> Option<[u8; 4]> {
    Some(match pid {
        0xab | 0xcd | 0xd7 | 0xdb => [3, 0, 1, 0], // 170, 204, 214, 218
        0xb0 => [3, 0, 2, 0],                      // 175
        0xe3 => [1, 0, 12, 0],                     // 226
        0xea => [1, 0, 16, 0],                     // 235
        0xb00b => [1, 0, 5, 0],                    // 45066
        _ => return None,
    })
}

// These mouse receivers have isDongleHyperpollingDevice enabled in
// products 158, 192 and 194. Their high-speed list starts at a 4 kHz cap.
// 00C3 is the factory HyperPolling edition, distinct from 00B7 via 00B3.
pub(crate) fn shared_2k_firmware(pid: u16, firmware: Option<[u8; 4]>) -> bool {
    let minimum = match pid {
        crate::model::DONGLE => [1, 2, 0, 0], // Naga V3 Pro uses the dedicated mouse editor.
        _ => match shared_minimum(pid) {
            Some(v) => v,
            None => return false,
        },
    };
    firmware.is_some_and(|v| v[0] != 0 && !v.contains(&255) && v >= minimum)
}

fn bundled_threshold(pid: u16) -> Option<[u8; 4]> {
    match pid {
        0x9f => Some([1, 3, 1, 0]),
        0xc1 => Some([1, 10, 5, 0]),
        0xc3 => Some([2, 0, 0, 0]),
        _ => None,
    }
}

/// The mouse firmware floor for a specific polling route. A zero floor
/// means there is no version to advertise. Eligibility still depends on
/// a live read, pairing and the available rate selectors.
pub fn mouse_requirement(
    pid: u16,
    via: Option<u16>,
    shared_dock: bool,
) -> Option<(u16, super::firmware::Version)> {
    let (hz, raw) = match via {
        None => (8000, bundled_threshold(pid)?),
        Some(receiver) => {
            let shared = receiver == DOCK && shared_dock;
            paired_mouse(pid, receiver, shared, None)?;
            if shared {
                (2000, shared_minimum(pid)?)
            } else {
                (8000, mouse_rates(pid)?.1)
            }
        }
    };
    Some((hz, super::firmware::Version::reported(raw)?))
}

pub(crate) fn mouse_firmware(link: &mut Link) -> Option<[u8; 4]> {
    let version: [u8; 4] = link.request(MOUSE, 0, 0x87, 4, &[]).ok()?.try_into().ok()?;
    (version != [0; 4] && version != [255; 4]).then_some(version)
}

pub fn paired_mouse(
    pid: u16,
    receiver: u16,
    shared: bool,
    firmware: Option<[u8; 4]>,
) -> Option<Control> {
    if !matches!(
        receiver,
        crate::pairing::DOCK_PRO | crate::pairing::HYPERPOLLING | DOCK
    ) || !crate::pairing::supports(receiver, pid)
    {
        return None;
    }
    let (base, required) = mouse_rates(pid)?;
    let max = if shared {
        if receiver == DOCK && shared_2k_firmware(pid, firmware) {
            2000
        } else {
            1000
        }
    } else if firmware.is_some_and(|v| v != [255; 4] && v != [0; 4] && v >= required) {
        8000
    } else {
        base
    };
    Some(Control::FastPolling {
        tx: MOUSE,
        max,
        store_tx: Some(MOUSE),
        query: Query::Standard,
    })
}

// Synapse 182/mw/6259.ec5b9efcd6f165af8d73.js uses 00:C0 with two
// bytes. Its profile query defaults to slot 1 and also addresses OBM
// slots individually. OpenRazer uses a one-byte live GET on 00B3
// (razermouse_driver.c, razer_chroma_misc_get_polling_rate2).
// Both GET forms must still return the selector and a valid divisor.
fn probe_mouse(link: &mut Link, fast: Control) -> Option<Control> {
    let Control::FastPolling {
        tx, max, store_tx, ..
    } = fast
    else {
        return None;
    };
    let with = |query| Control::FastPolling {
        tx,
        max,
        store_tx,
        query,
    };
    if let Ok(Value::Polling(hz)) = fast.read_at(link, 0) {
        // Only a live selector can unlock shared 2 kHz. A saved rate
        // may belong to another receiver, even on this same mouse.
        let pid = link.pid;
        if max == 1000
            && hz <= 2000
            && link.io.paired_receiver() == Some((DOCK, true))
            && shared_minimum(pid).is_some()
        {
            let firmware = mouse_firmware(link);
            if link.io.paired_receiver() == Some((DOCK, true)) {
                return paired_mouse(pid, DOCK, true, firmware);
            }
        }
        return Some(fast);
    }
    if link.io.paired_receiver() == Some((HYPERPOLLING, false)) {
        let short = with(Query::ShortLive);
        if short.read_at(link, 0).is_ok() {
            return Some(short);
        }
    }
    profile_reading(link, fast).map(|(control, _)| control)
}

fn profile_reading(link: &mut Link, mut fast: Control) -> Option<(Control, Value)> {
    let receiver = link.io.paired_receiver();
    let slot = onboard::active(link).ok()?;
    let value = fast.read_at(link, slot).ok()?;
    if onboard::active(link).ok()? != slot || link.io.paired_receiver() != receiver {
        return None;
    }
    let Control::FastPolling { query, .. } = &mut fast else {
        return None;
    };
    *query = Query::Profile { slot, receiver };
    Some((fast, value))
}

/// Only during discovery, after a failed direct live reading. A separate
/// successful stored GET authorizes editing that profile alone. Never
/// reinterpret a truncated response or switch selectors during a change.
pub(super) fn direct_fallback(link: &mut Link, mut control: Control) -> Option<(Control, Value)> {
    let Control::FastPolling {
        store_tx: Some(_),
        query,
        ..
    } = &mut control
    else {
        return None;
    };
    if *query != Query::Standard || link.io.paired_receiver().is_some() || !direct_profile(link.pid)
    {
        return None;
    }
    if request_size(link.pid) == 1 {
        *query = Query::LongLive;
        if let Ok(value) = control.read_at(link, 0) {
            return Some((control, value));
        }
    }
    profile_reading(link, control)
}

// Resolve on the already verified link, never by the child PID alone. The
// catalog entry still describes what the bundled receiver can do.
pub(super) fn for_link(link: &mut Link, mut control: Control) -> Control {
    if !matches!(
        control,
        Control::Polling(_) | Control::ProfilePolling(_) | Control::FastPolling { .. }
    ) {
        return control;
    }
    let Some((receiver, shared)) = link.io.paired_receiver() else {
        if let Control::FastPolling { max, .. } = &mut control
            && let Some(required) = bundled_threshold(link.pid)
            && mouse_firmware(link).is_none_or(|v| v < required)
        {
            *max = 4000;
        }
        return control;
    };
    let pid = link.pid;
    if let Some(fast) = paired_mouse(pid, receiver, shared, None) {
        let candidate = if shared || fast.rates_for(pid).contains(&8000) {
            fast
        } else {
            paired_mouse(pid, receiver, shared, mouse_firmware(link)).unwrap_or(fast)
        };
        // Some firmware only answers the ordinary query (see product
        // 45066). Keep that path only if neither high-speed selector works.
        let fallback = if matches!(control, Control::FastPolling { .. }) {
            candidate
        } else {
            control
        };
        return probe_mouse(link, candidate).unwrap_or(fallback);
    }
    // Models whose own receiver already supports high-speed polling use
    // isObm.yes.pollingRate when paired to a non-HyperPolling master.
    if receiver == 0xcf && matches!(pid, 0xbf | 0xc1 | 0xe3 | 0xb005 | 0xb007) {
        return Control::ProfilePolling(Profile {
            tx: MOUSE,
            fixed: pid != 0xe3,
            slot: None,
        });
    }
    control
}

/// A saved profile may have been created with a different receiver. This
/// check permits keeping its rate offline, never applying it to a live link.
pub fn saved_rate(pid: u16, hz: u16) -> bool {
    (mouse_rates(pid).is_some() || bundled_threshold(pid).is_some())
        && matches!(hz, 2000 | 4000 | 8000)
}

pub fn paired_diagnostic(pid: u16, control: Control) -> Option<String> {
    let source = match control {
        Control::FastPolling {
            query: Query::Both { slot, saved, .. },
            ..
        } => format!("high-speed live, profile {slot} saved rate {saved} Hz"),
        Control::FastPolling {
            query: Query::Profile { slot, .. },
            ..
        } => format!("high-speed profile {slot}, live rate unavailable"),
        Control::FastPolling {
            query: Query::ShortLive,
            ..
        } => "high-speed live, one-byte query".into(),
        Control::FastPolling { .. } => "high-speed live".into(),
        Control::ProfilePolling(p) => format!("standard profile {}", p.slot?),
        Control::Polling(_) => "standard live".into(),
        _ => return None,
    };
    let rates = control
        .rates_for(pid)
        .iter()
        .map(u16::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    Some(format!(
        "Polling source  {source}\nPolling choices  {rates} Hz"
    ))
}

/// Describe the verified mouse connection. Keep a profile-only reading
/// visibly distinct from a live polling measurement.
pub fn mouse_hint(
    pid: u16,
    via: Option<u16>,
    shared_dock: bool,
    control: Control,
) -> Option<String> {
    let reason = mouse_limit_hint(pid, via, shared_dock, control);
    if let Some((slot, saved)) = control.saved_polling() {
        let mut hint = format!("Slot {slot} saved rate {saved} Hz.");
        if let Some(reason) = reason {
            hint.push(' ');
            hint.push_str(&reason);
        }
        return Some(hint);
    }
    let Some(slot) = control.profile_polling_slot() else {
        return reason;
    };
    let mut hint = format!("Editing onboard profile {slot} only. Live polling rate unavailable.");
    if let Some(reason) = reason {
        hint.push(' ');
        hint.push_str(&reason);
    }
    Some(hint)
}

fn mouse_limit_hint(
    pid: u16,
    via: Option<u16>,
    shared_dock: bool,
    control: Control,
) -> Option<String> {
    if via == Some(DOCK) && shared_dock && mouse_rates(pid).is_some() {
        if control_limit(pid, via, shared_dock, Some(control)) == 2000 {
            return Some("Up to 2,000 Hz while two devices are paired to the dock.".into());
        }
        if let Some((2000, required)) = mouse_requirement(pid, via, shared_dock) {
            return Some(format!(
                "With two devices paired, 2,000 Hz requires a live rate reading and mouse firmware {required} or later."
            ));
        }
        return Some("Up to 1,000 Hz while two devices are paired to the dock.".into());
    }
    if !matches!(control, Control::FastPolling { .. }) {
        mouse_rates(pid)?;
        let note = match via {
            Some(receiver) if paired_mouse(pid, receiver, false, None).is_some() => {
                "The receiver only confirmed standard polling. Wake the mouse and read the controls again."
            }
            Some(0xcf) => "HyperFlux supports up to 1,000 Hz on this connection.",
            None => {
                "The bundled receiver supports up to 1,000 Hz. Use HyperPolling for higher rates."
            }
            _ => return None,
        };
        return Some(note.into());
    }
    if control.rates_for(pid).contains(&8000) {
        return None;
    }
    let [a, b, c, d] = if via.is_some() {
        let (base, required) = mouse_rates(pid)?;
        if base == 1000 {
            return Some("Read the mouse firmware to check for higher polling rates.".into());
        }
        required
    } else {
        bundled_threshold(pid)?
    };
    Some(format!(
        "8,000 Hz requires mouse firmware {a}.{b}.{c}.{d} or later. Refresh after updating."
    ))
}

/// On these wireless keyboards the bundled radio has a different cap
/// from a keyboard paired by itself to an 8 kHz multi-device dock.
pub fn limit(pid: u16, via: Option<u16>, shared_dock: bool) -> u16 {
    if via.is_some_and(crate::pairing::original::host)
        || shared_dock && (pid == DOCK || via == Some(DOCK))
        || matches!(pid, 0x2c9 | 0x2d2 | 0x2d5)
            && !matches!(via, Some(DOCK | crate::pairing::HYPERPOLLING))
        || via == Some(0xcf) && mouse_rates(pid).is_some()
    {
        1000
    } else {
        u16::MAX
    }
}

/// The static cap remains conservative until a live read on this
/// connection has confirmed the mouse and firmware. A solo 8 kHz
/// reading carried over from a previous scan never raises the cap.
pub fn control_limit(
    pid: u16,
    via: Option<u16>,
    shared_dock: bool,
    control: Option<Control>,
) -> u16 {
    if shared_dock
        && via == Some(DOCK)
        && shared_minimum(pid).is_some()
        && matches!(
            control,
            Some(Control::FastPolling {
                tx: MOUSE,
                max: 2000,
                store_tx: Some(MOUSE),
                query: Query::Standard
                    | Query::Both {
                        receiver: Some((DOCK, true)),
                        live_size: 2,
                        ..
                    },
            })
        )
    {
        2000
    } else {
        limit(pid, via, shared_dock)
    }
}

// Used both for preflight on the logical child and for the final guard
// on the physical receiver. Never issue a SET as a capability probe.
pub(crate) fn verify_shared_2k(link: &mut Link, pid: u16) -> Option<Control> {
    shared_minimum(pid)?;
    let control = paired_mouse(pid, DOCK, true, mouse_firmware(link))?;
    (control.rates_for(pid).contains(&2000)
        && matches!(
            control.read_at(link, 0),
            Ok(Value::Polling(125 | 500 | 1000 | 2000))
        ))
    .then_some(control)
}

pub(super) fn fits_link(l: &mut Link, rate: u16) -> bool {
    let radio = l.io.paired_receiver();
    if radio == Some((DOCK, true)) && rate == 2000 {
        return verify_shared_2k(l, l.pid).is_some() && l.io.paired_receiver() == radio;
    }
    if rate == 8000
        && radio.is_none()
        && let Some(required) = bundled_threshold(l.pid)
    {
        return mouse_firmware(l).is_some_and(|v| v >= required);
    }
    rate <= limit(l.pid, radio.map(|s| s.0), radio.is_some_and(|s| s.1))
}

pub(crate) fn request_size(pid: u16) -> u8 {
    // OpenRazer razermouse_driver.c uses get_polling_rate2 (one byte)
    // for live GETs on these exact mouse IDs. Synapse's two-byte query
    // applies to all stored selectors and newer direct connections.
    match pid {
        0x91 | 0x9e | 0x9f | 0xb2 | 0xbe | 0xbf | 0xc1 | 0xc3 | 0xe5 | 0xe6 => 1,
        _ => 2,
    }
}

// Synapse mouse modules 158/mw/6259, 192 and 194/mw/6120,
// 226/mw/7846.ae8d7fabde5fd1d432b8.js (Basilisk V4 Pro) and peers use
// getUSBHighSpeedPollingRate(profileId) with [2, 00, C0]. Synapse Web
// products/226/static/js/main.037e737e.js also reads and sets the current
// profile ID independently of live selector zero. Only allow
// profile discovery where highSpeedPollingRate is enabled on this link.
// 009E enables it on wireless 009F only. Keep its wired 1 kHz live path.
fn direct_profile(pid: u16) -> bool {
    matches!(
        pid,
        0x91 | 0x9f
            | 0xb2
            | 0xbe
            | 0xbf
            | 0xc1
            | 0xc3
            | 0xdd
            | 0xe2
            | 0xe3
            | 0xe5
            | 0xe6
            | 0xeb
            | 0xef
            | 0xf0
            | 0xb005
            | 0xb007
    )
}
pub(super) fn profile_keyboard(pid: u16) -> bool {
    // Products/739/mw/6737.fe9240b08e955150d996.js uses selector 1
    // even though the keyboard has no general profile memory.
    (onboard::actuation::fixed(pid)
        || onboard::spec(pid).is_some_and(|s| s.feature("highSpeedPollingRate")))
        && PRODUCTS
            .get(&pid)
            .is_some_and(|p| matches!(p.family, "Keyboard" | "Keypad"))
}

/// Synapse checks isObm.yes.pollingRate after checking HyperPolling. It
/// addresses profile polling via 00:8e / 00:0e with a one-byte slot and
/// 1 kHz divisor. The captured mouse protocols have either one fixed profile
/// or a hardware profile switch. Bind the latter to the slot read at discovery.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Profile {
    tx: u8,
    fixed: bool,
    slot: Option<u8>,
}

impl Profile {
    pub(super) fn new(model: u16, tx: u8) -> Result<Self> {
        let fixed = match (model, tx) {
            (0x75, 0) | (0x2b3, 0x1f) => false,
            (0x70 | 0x73 | 0x7c | 0x84, 0x3f) => false,
            (
                0x85 | 0x8d | 0x8f | 0x99 | 0xa7 | 0xaa | 0xaf | 0xcb | 0xcc | 0xd6 | 0xda | 0xb00a,
                0x1f,
            ) => false,
            (0x9a | 0xb4 | 0xb6 | 0xb8 | 0xc0 | 0xc2 | 0xc4 | 0xeb, 0x1f) => true,
            _ => bail!("Unknown profile polling address"),
        };
        Ok(Self {
            tx,
            fixed,
            slot: fixed.then_some(1),
        })
    }

    fn active(self, link: &mut Link) -> Result<u8> {
        if self.fixed {
            return Ok(1);
        }
        match link.request(self.tx, 5, 0x84, 1, &[])?.as_slice() {
            &[slot @ 1..=5] => Ok(slot),
            _ => bail!("Invalid active profile"),
        }
    }

    pub(super) fn bind(self, link: &mut Link) -> Result<Self> {
        Ok(Self {
            slot: Some(self.active(link)?),
            ..self
        })
    }

    fn verified_slot(self, link: &mut Link) -> Result<u8> {
        let slot = self.slot.context("Read the active polling profile first")?;
        ensure!(
            slot == self.active(link)?,
            "Active profile changed. Read controls again"
        );
        Ok(slot)
    }

    pub(super) fn read(self, link: &mut Link) -> Result<Value> {
        let slot = self.verified_slot(link)?;
        self.read_slot(link, slot)
    }

    pub(super) fn read_slot(self, link: &mut Link, slot: u8) -> Result<Value> {
        ensure!(
            (1..=5).contains(&slot) && (!self.fixed || slot == 1),
            "Invalid polling profile"
        );
        let [echo, divisor] = link.request(self.tx, 0, 0x8e, 2, &[slot])?[..] else {
            bail!("Invalid profile polling response");
        };
        ensure!(echo == slot, "Unexpected polling profile");
        decode(link.pid, Control::ProfilePolling(self), divisor)
    }

    pub(super) fn write(self, link: &mut Link, hz: u16) -> Result<()> {
        let slot = self.verified_slot(link)?;
        self.write_slot(link, slot, hz)
    }

    pub(super) fn write_slot(self, link: &mut Link, slot: u8, hz: u16) -> Result<()> {
        ensure!(
            (1..=5).contains(&slot) && (!self.fixed || slot == 1),
            "Invalid polling profile"
        );
        ensure!(
            Control::ProfilePolling(self)
                .rates_for(link.pid)
                .contains(&hz),
            "Unsupported polling rate"
        );
        let ack = link.request(self.tx, 0, 0x0e, 2, &[slot, (1000 / hz) as u8]);
        check_ack(ack, slot, || self.read_slot(link, slot))
    }
}

pub(super) fn verify_key(link: &mut Link, reviewed: Option<&crate::model::Slot>) -> Result<()> {
    if let Some(key) = reviewed {
        ensure!(
            onboard::polling_key(link, key.id)? == *key,
            "The profile in this slot has changed"
        );
    }
    Ok(())
}

// High-speed mice expose a temporary rate
// (selector zero) and a stored rate per slot. Check both independently.
pub(super) fn change_live_and_stored(
    l: &mut Link,
    control: Control,
    slot: u8,
    old: Value,
    hz: u16,
    reviewed: Option<&crate::model::Slot>,
) -> Result<()> {
    let new = Value::Polling(hz);
    let saved = control
        .read_at(l, slot)
        .context("Cannot verify the saved polling rate")?;
    // A stored selector can take long enough for a separate live edit.
    // Recheck both the live rate and its active bank after each slot GET.
    ensure!(
        control.read(l)? == old,
        "Receiver rate changed. Read controls again"
    );
    ensure!(
        control.edit_slot(l)? == slot,
        "Profile changed. Read controls again"
    );
    if let Some((id, previous)) = control.saved_polling() {
        ensure!(
            slot == id && saved == Value::Polling(previous),
            "Saved polling rate changed. Read controls again"
        );
    }
    if old != new {
        verify_key(l, reviewed)?;
        control.set_fast(l, 0, hz)?;
        ensure!(
            settled_value(old, || control.read(l))? == new,
            "Live rate did not change. Storage was skipped"
        );
    }
    let current = control.read_at(l, slot)?;
    ensure!(
        control.read(l)? == new,
        "Receiver rate changed. Read controls again"
    );
    ensure!(
        control.edit_slot(l)? == slot,
        "Profile changed. Polling rate was not stored"
    );
    if current == new {
        return Ok(());
    }
    ensure!(
        current == saved,
        "Live rate changed. The saved rate changed separately and was left alone"
    );
    verify_key(l, reviewed)?;
    control
        .set_fast(l, slot, hz)
        .context("Live rate changed. Could not confirm the saved rate")?;
    let confirmed = settled_value(saved, || control.read_at(l, slot))?;
    ensure!(
        control.edit_slot(l)? == slot,
        "Profile changed. Read controls again"
    );
    if confirmed == new {
        return Ok(());
    }
    // Restore only our own live change on a confirmed ignored save.
    // Never retry an ambiguous write.
    if old != new
        && confirmed == saved
        && let Value::Polling(original) = old
        && control.rates_for(l.pid).contains(&original)
        && fits_link(l, original)
        && control.read(l)? == new
        && control.edit_slot(l)? == slot
    {
        verify_key(l, reviewed)?;
        control.set_fast(l, 0, original)?;
        ensure!(
            settled_value(new, || control.read(l))? == old,
            "Could not verify the restored polling rate"
        );
        bail!("The mouse did not save the polling rate. The previous live rate was restored");
    }
    bail!("Live rate changed. The saved polling rate was not confirmed")
}

pub(super) fn decode(pid: u16, control: Control, divisor: u8) -> Result<Value> {
    ensure!(matches!(divisor, 1 | 2 | 4 | 8), "Invalid polling divisor");
    let rate = 1000 / u16::from(divisor);
    ensure!(
        control.rates_for(pid).contains(&rate),
        "Unsupported polling rate"
    );
    Ok(Value::Polling(rate))
}

impl Control {
    /// Only the registered HID polling paths can participate in this rule.
    /// Controller polling uses its existing profile/peer-bound read/write route.
    pub fn polling_control(self) -> bool {
        matches!(
            self,
            Self::Polling(_) | Self::ProfilePolling(_) | Self::FastPolling { .. }
        ) || matches!(self, Self::Gamepad(s) if s.is_polling())
    }

    /// Whether the editor read the live rate, independently of saved defaults.
    pub fn reads_live_polling(self, pid: u16) -> bool {
        self.live_polling_selector(pid, false)
    }

    fn live_polling_selector(self, pid: u16, switching: bool) -> bool {
        match self {
            Self::Polling(_) => true,
            // The keyboard editor reads the active slot. Switcher::live
            // independently verifies selector zero during an override.
            Self::FastPolling { .. } => {
                self.profile_polling_slot().is_none() && (switching || !profile_keyboard(pid))
            }
            // Kitsune has no controller profile selector.
            Self::Gamepad(s) => pid == 0x1013 && s.is_polling(),
            _ => false,
        }
    }

    pub fn editor_rate(self, rule: Rule, live: u16) -> u16 {
        if matches!(self, Self::FastPolling { .. }) && profile_keyboard(rule.pid) {
            rule.desktop
        } else {
            live
        }
    }

    pub fn switchable_polling(self, pid: u16) -> bool {
        self.polling_control()
            && self.profile_polling_slot().is_none()
            && self.rates_for(pid).len() >= 2
    }
}

/// Distinguish a possibly applied SET from a read-only preflight failure.
/// The former must retire the previous automatic desktop restore.
#[derive(Debug)]
pub struct UnconfirmedRate;
impl std::fmt::Display for UnconfirmedRate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("The polling rate or onboard profile changed or could not be verified.")
    }
}

struct PollingTransport {
    inner: Box<dyn crate::link::Transport>,
    written: std::rc::Rc<std::cell::Cell<bool>>,
}
impl crate::link::Transport for PollingTransport {
    fn mixer_effect(
        &mut self,
        effect: crate::catalog::mixer::Effect,
        dial: Option<(bool, bool)>,
    ) -> Result<bool> {
        self.inner.mixer_effect(effect, dial)
    }
    fn paired_receiver(&self) -> Option<(u16, bool)> {
        self.inner.paired_receiver()
    }
    fn send(&mut self, data: &[u8; 90]) -> Result<()> {
        self.inner.send_observed(data, &self.written)
    }
    fn send_observed(&mut self, data: &[u8; 90], written: &std::cell::Cell<bool>) -> Result<()> {
        // A later manual edit on this editor needs its own write receipt.
        self.inner.send_observed(data, written)
    }
    fn recv(&mut self) -> Result<[u8; 90]> {
        self.inner.recv()
    }
}

impl Session {
    // Wrap a freshly read editor or a one-shot manual edit. Receiver
    // preflight can still reject a SET before sending it to the device.
    fn observe_polling_writes(&mut self) -> Result<std::rc::Rc<std::cell::Cell<bool>>> {
        let (mut link, allowed) = self.0.take().context("Read controls first")?;
        let written = std::rc::Rc::new(std::cell::Cell::new(false));
        link.io = Box::new(PollingTransport {
            inner: link.io,
            written: written.clone(),
        });
        self.0 = Some((link, allowed));
        Ok(written)
    }

    /// The polling editor can outlive the profile it displayed. A slot
    /// number and a matching divisor do not identify a replacement bank.
    fn check_polling_profile(
        &mut self,
        pid: u16,
        reviewed: Option<&crate::model::Slot>,
    ) -> Result<()> {
        let (link, _) = self.0.as_mut().context("Read controls first")?;
        ensure!(
            link.pid == pid
                && super::restore::multi_slot(pid) == reviewed.is_some()
                && self.2 == reviewed.map(|key| key.id),
            "Polling profile changed. Read controls again"
        );
        verify_key(link, reviewed)
    }

    pub fn apply_manual_rate(
        &mut self,
        change: super::Change,
        reviewed: Option<&crate::model::Slot>,
    ) -> Result<()> {
        ensure!(
            change.control.polling_control()
                && matches!(change.previous, Value::Polling(_))
                && matches!(change.next, Value::Polling(_)),
            "Invalid device polling request"
        );
        self.check_polling_profile(change.pid, reviewed)?;
        // apply consumes this one-shot authorization. Observe actual SETs,
        // including partial live/stored changes, without resending any report.
        let written = self.observe_polling_writes()?;
        let result = self.apply_pinned(change, &mut None, reviewed);
        if written.get() {
            result.context(UnconfirmedRate)
        } else {
            result
        }
    }

    pub fn confirm_manual_rate(
        &mut self,
        change: super::Change,
        reviewed: Option<&crate::model::Slot>,
    ) -> Result<()> {
        self.check_polling_profile(change.pid, reviewed)?;
        let Value::Polling(hz) = change.next else {
            bail!("Invalid device polling request")
        };
        let (_, rows) = self.0.as_ref().context("Read controls first")?;
        ensure!(
            rows.contains(&(change.control.confirmed_desktop(hz), change.next)),
            "The polling rate or onboard profile changed or could not be verified."
        );
        Ok(())
    }
}

impl Product {
    /// Native switching requires the captured vendor Smart Polling feature.
    /// A high-speed manual polling control alone does not establish support.
    pub fn native_switching(&self) -> bool {
        self.controls.iter().any(|c| {
            matches!(
                c,
                Control::Polling(_) | Control::ProfilePolling(_) | Control::FastPolling { .. }
            )
        }) && crate::panels::for_tab(self.model, "Performance")
            .iter()
            .flat_map(|panel| &panel.fields)
            .any(|f| f.label == "Smart Polling Rate Switcher")
    }

    pub fn switching(&self) -> bool {
        self.native_switching() || self.software_switching()
    }

    pub fn software_switching(&self) -> bool {
        !self.native_switching()
            && !self.dedicated()
            && self.variant != "Shared"
            && self.interface.is_some()
            && self.polling_tab().is_some()
    }

    pub fn polling_tab(&self) -> Option<&'static str> {
        self.controls
            .iter()
            .copied()
            .find(|c| c.switchable_polling(self.pid))
            .map(|c| c.tab_for(self.pid))
    }
}

pub fn preference(pid: u16) -> String {
    crate::product::preference_key(
        "Performance",
        "Polling Rate",
        &format!("Full-Screen Polling Rate ({pid:04X})"),
    )
}

/// Informational source state shared by the two rates in a Synapse
/// profile. This key is deliberately separate from runtime rule approval.
pub fn imported_switch() -> String {
    crate::product::preference_key("Performance", "Polling Rate", "Imported in-game switching")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Rule {
    pub pid: u16,
    pub desktop: u16,
    pub fullscreen: u16,
}

impl Rule {
    /// A temporary switch must not grant permission to overwrite a different
    /// desktop value in a saved profile. Missing values use the live reading.
    pub fn matches_desktop(self, profiles: &crate::product::Profiles) -> bool {
        let Some(p) = PRODUCTS.get(&self.pid) else {
            return false;
        };
        let Some(settings) = profiles
            .settings
            .get(&profiles.selected)
            .and_then(|v| v.get(&self.pid))
        else {
            return true;
        };
        p.controls.iter().all(|c| {
            c.rates_for(self.pid).is_empty()
                || settings
                    .get(&super::saved::setting_key(*c))
                    .is_none_or(|v| *v == Value::Polling(self.desktop))
        })
    }
}

pub struct Switcher {
    pub rule: Rule,
    control: Control,
    receiver: Option<(u16, bool)>,
    current: u16,
    slot: Option<u8>,
}

impl Switcher {
    fn check_link(&self, link: &Link) -> Result<()> {
        ensure!(
            link.pid == self.rule.pid && link.io.paired_receiver() == self.receiver,
            "Polling connection changed. Read controls again"
        );
        Ok(())
    }

    fn live(&self, link: &mut Link) -> Result<Value> {
        // On a keyboard the editor reads a stored selector. Smart Polling
        // only overrides selector zero, including when a slot resumes.
        let value = if matches!(self.control, Control::FastPolling { .. }) {
            self.control.read_at(link, 0)?
        } else {
            self.control.read(link)?
        };
        self.check_link(link)?;
        Ok(value)
    }

    fn check_saved(&self, link: &mut Link) -> Result<()> {
        if let Some((slot, saved)) = self.control.saved_polling() {
            ensure!(
                self.control.edit_slot(link)? == slot
                    && self.control.read_at(link, slot)? == Value::Polling(saved),
                "The polling rate or onboard profile changed or could not be verified."
            );
        } else if matches!(self.control, Control::FastPolling { .. }) && profile_keyboard(link.pid)
        {
            ensure!(
                self.control.read_checked(link, self.slot)? == Value::Polling(self.rule.desktop),
                "Saved polling rate changed. Read controls again"
            );
        }
        Ok(())
    }

    pub fn start(session: &mut Session, rule: Rule) -> Result<Self> {
        Self::prepare(session, rule, false)
    }

    // Activation may start at a different live rate. The baseline must be
    // freshly read, not inferred from the incoming profile's desktop value.
    fn prepare(session: &mut Session, rule: Rule, activation: bool) -> Result<Self> {
        let (link, readings) = session.0.as_mut().context("Read controls first")?;
        let model = PRODUCTS.get(&rule.pid).context("Unknown product")?;
        let initial = Value::Polling(rule.desktop);
        ensure!(
            !model.dedicated() && link.pid == rule.pid && model.switching(),
            "Automatic polling is unavailable"
        );
        let mut candidates = readings.iter().filter_map(|&(control, value)| {
            (matches!(value, Value::Polling(_))
                && (activation || value == initial)
                && control.switchable_polling(rule.pid)
                && control.rates_for(rule.pid).contains(&rule.desktop))
            .then_some((control, value))
        });
        let (control, observed) = candidates
            .next()
            .context("Read this device's polling rate first")?;
        ensure!(candidates.next().is_none(), "Ambiguous polling control");
        // Direct discovery can verify a two-byte GET in place of the
        // catalog's one-byte GET. Compare the catalog form only here.
        // All live checks and transitions must keep the verified length.
        let mut catalog_form = control;
        if let Control::FastPolling { query, .. } = &mut catalog_form {
            *query = query.wire(link)?;
        }
        if let Control::FastPolling { query, .. } = &mut catalog_form
            && *query == Query::LongLive
        {
            query.size(link, 0)?;
            *query = Query::Standard;
        }
        ensure!(
            model.controls.iter().any(|&c| {
                let expected = for_link(link, c);
                expected == catalog_form
                    // Discovery binds controller polling to the active slot and peer.
                    // Keep that live binding; read() below verifies it before arming.
                    || matches!((expected, control), (Control::Gamepad(a), Control::Gamepad(b))
                        if a.is_polling() && b.is_polling())
                    || matches!((expected, control),
                        (Control::ProfilePolling(a), Control::ProfilePolling(b))
                        if a.tx == b.tx && a.fixed == b.fixed)
            }),
            "Read this device's polling rate first"
        );
        ensure!(
            control.rates_for(rule.pid).contains(&rule.fullscreen)
                && fits_link(link, rule.fullscreen)
                && fits_link(link, rule.desktop)
                && control.rates_for(rule.pid).contains(&rule.desktop)
                && (activation || rule.fullscreen != rule.desktop),
            "Unsupported polling rate on this connection"
        );
        ensure!(
            control.read_checked(link, session.2)? == observed,
            "Rate changed. Read controls again"
        );
        let live = if matches!(control, Control::FastPolling { .. }) && profile_keyboard(link.pid) {
            control.read_at(link, 0)?
        } else {
            observed
        };
        ensure!(
            activation || live == initial,
            "The live polling rate differs from the selected profile"
        );
        let Value::Polling(current) = live else {
            bail!("Polling rate not reported");
        };
        ensure!(
            control.rates_for(rule.pid).contains(&current),
            "Invalid polling rate"
        );
        onboard::guard(link, session.2)?;
        Ok(Self {
            rule,
            control,
            receiver: link.io.paired_receiver(),
            current,
            slot: session.2,
        })
    }

    /// Returns a rate only if we changed it. On any mismatch the caller
    /// disarms the rule instead of overwriting an outside change or retrying.
    pub fn update(
        &mut self,
        session: &mut Session,
        fullscreen: Option<bool>,
    ) -> Result<Option<u16>> {
        self.update_reviewed(session, fullscreen, None)
    }

    fn update_reviewed(
        &mut self,
        session: &mut Session,
        fullscreen: Option<bool>,
        reviewed: Option<&crate::model::Slot>,
    ) -> Result<Option<u16>> {
        // Focus can briefly disappear during Alt+Tab or on the desktop.
        // Fall back to the desktop rate and keep the rule armed.
        let target = if fullscreen == Some(true) {
            self.rule.fullscreen
        } else {
            self.rule.desktop
        };
        let (link, _) = session.0.as_mut().context("Device no longer open")?;
        self.check_link(link)?;
        ensure!(self.slot == session.2, "Polling profile changed");
        if target == self.current {
            return Ok(None);
        }
        let software = PRODUCTS
            .get(&self.rule.pid)
            .is_some_and(|p| p.software_switching());
        if matches!(self.control, Control::FastPolling { .. }) {
            // Smart Polling availability in Synapse doesn't determine the
            // wire protocol. All confirmed high-speed overrides use zero.
            self.check_saved(link)?;
            let previous = Value::Polling(self.current);
            let actual = self.live(link)?;
            // Some profile keyboards reload their stored desktop rate when
            // the device mode changes. On the return to desktop, an already
            // restored live selector needs no SET and is not a lost owner.
            // Keep strict checks for all other rates, slots and connections.
            let already_restored = profile_keyboard(link.pid)
                && target == self.rule.desktop
                && self.current == self.rule.fullscreen
                && actual == Value::Polling(target)
                && self
                    .control
                    .saved_polling()
                    .is_none_or(|(_, saved)| saved == target);
            ensure!(
                actual == previous || already_restored,
                "Polling rate was changed by another controller"
            );
            onboard::guard(link, self.slot)?;
            verify_key(link, reviewed)?;
            self.check_link(link)?;
            if !already_restored {
                self.control.set_fast(link, 0, target)?;
                ensure!(
                    settled_value(previous, || self.live(link))? == Value::Polling(target),
                    "Temporary polling change was not confirmed"
                );
            }
        } else {
            onboard::guard(link, self.slot)?;
            self.check_link(link)?;
            if software {
                ensure!(
                    self.control.rates_for(link.pid).contains(&target) && fits_link(link, target),
                    "Unsupported polling rate on this connection"
                );
            }
            // Ordinary/profile polling can persist to the device. Keep the
            // reviewed bank across the control's own final rate read.
            if let Err(error) = self.control.change_from(
                link,
                Value::Polling(self.current),
                Value::Polling(target),
                self.slot,
                reviewed.map(super::EditReview::Polling),
                &mut None,
            ) {
                if !software {
                    return Err(error);
                }
                return Err(error.context(
                    match self
                        .check_link(link)
                        .and_then(|_| onboard::guard(link, self.slot))
                        .and_then(|_| self.live(link))
                    {
                        Ok(Value::Polling(actual)) => {
                            format!("Polling change unconfirmed. The rate now reads {actual} Hz")
                        }
                        _ => "Polling change unconfirmed. Could not read the live rate".into(),
                    },
                ));
            }
        }
        onboard::guard(link, self.slot)?;
        self.check_link(link)?;
        self.current = target;
        // Keep the editor's read authorization aligned with the verified rate.
        // Profile keyboards expose the saved selector in the editor.
        let editor = self.control.editor_rate(self.rule, self.current);
        if let Some((_, rows)) = session.0.as_mut() {
            for (control, value) in rows {
                if *control == self.control {
                    *value = Value::Polling(editor);
                }
            }
        }
        Ok(Some(target))
    }
}

/// A rule is approved for one connection and its current physical slot.
/// Pending rules on other slots may resume only after a fresh identity and
/// rate check. A changed profile with the same number is a different rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Status {
    pub rule: Rule,
    pub slot: u8,
    pub rate: Option<u16>,
    /// A verified active profile setting can still differ from the live rate.
    pub live_selector: bool,
}
// Require a stable foreground state on ordinary/profile polling paths.
// Some devices save these changes, so short Alt+Tab/focus interruptions
// must not generate a pair of unnecessary hardware writes. Native
// switching keeps its immediate behavior.
const STORED_FOCUS_DELAY: Duration = Duration::from_secs(2);

#[derive(Default)]
struct FocusGate(Option<(bool, Instant)>);
impl FocusGate {
    fn ready(&mut self, full: bool, now: Instant) -> bool {
        match self.0 {
            Some((prior, since)) if full == prior => {
                now.saturating_duration_since(since) >= STORED_FOCUS_DELAY
            }
            _ => {
                self.0 = Some((full, now));
                false
            }
        }
    }
}

pub struct Guarded {
    policy: Switcher,
    key: Option<(crate::model::Slot, Option<bool>)>,
    paused: bool,
    focus: FocusGate,
    fullscreen: bool,
}
impl Guarded {
    /// Verify the full key read at arm time, including replacement of the
    /// profile at the same slot number since review. Start itself only reads.
    pub fn start_reviewed(
        session: &mut Session,
        rule: Rule,
        expected: Option<&crate::model::Slot>,
    ) -> Result<Self> {
        let guarded = Self::start(session, rule)?;
        ensure!(
            guarded.key.as_ref().map(|(key, _)| key) == expected,
            "Active polling profile changed. Read controls again"
        );
        Ok(guarded)
    }
    pub fn start(session: &mut Session, rule: Rule) -> Result<Self> {
        let policy = Switcher::start(session, rule)?;
        Self::guard(session, policy)
    }

    fn guard(session: &mut Session, policy: Switcher) -> Result<Self> {
        let key = Self::identity(session, policy.slot, policy.rule.pid)?;
        ensure!(
            key.as_ref().is_none_or(|(slot, _)| slot.identifies_bank()),
            "The active profile changed or could not be verified"
        );
        Ok(Self {
            policy,
            key,
            paused: false,
            focus: FocusGate::default(),
            fullscreen: false,
        })
    }
    /// Replace an automatic rule on a freshly read editor. A failure leaves
    /// the old owner in `previous` only while both the editor and the live
    /// device still confirm it and no incoming write could have started.
    pub fn handover(
        session: &mut Session,
        rule: Rule,
        full: bool,
        restore_saved: bool,
        expected: Option<&crate::model::Slot>,
        previous: &mut Option<Self>,
    ) -> Result<Self> {
        let Some(old) = previous.take() else {
            return Self::activate(session, rule, full, restore_saved, expected);
        };
        old.verify_handover(session)?;
        let written = session.observe_polling_writes()?;
        let result = Self::activate(session, rule, full, restore_saved, expected);
        // A lost SET reply can precede a delayed change. Even a fresh
        // read of the old rate cannot reauthorize that writer in this case.
        if result.is_err() && !written.get() && old.verify_handover(session).is_ok() {
            *previous = Some(old);
        }
        result
    }

    /// Explicit, approved profile activation. Never first restore the old
    /// desktop rate: the initial target follows the current foreground.
    /// Equal targets represent a one-shot ordinary polling selection.
    pub fn activate(
        session: &mut Session,
        rule: Rule,
        full: bool,
        restore_saved: bool,
        expected: Option<&crate::model::Slot>,
    ) -> Result<Self> {
        let policy = Switcher::prepare(session, rule, true)?;
        let mut guarded = Self::guard(session, policy)?;
        ensure!(
            guarded.key.as_ref().map(|(slot, _)| slot) == expected,
            "Active polling profile changed. Read controls again"
        );
        // A fullscreen rule cannot authorize a new saved rate. Only restore
        // a stored selector when a separate desktop edit was confirmed for
        // this unit and bank. A handover never bounces through live desktop.
        let p = &mut guarded.policy;
        let prior_control = p.control;
        if restore_saved
            && let Control::FastPolling { store_tx, .. } = p.control
            && (store_tx.is_some() || profile_keyboard(rule.pid))
        {
            let (link, _) = session.0.as_mut().context("Device no longer open")?;
            let c = p.control.observe_polling(link)?;
            let slot = c.checked_edit_slot(link, p.slot)?;
            let saved = c.read_at(link, slot)?;
            if let Some((id, hz)) = c.saved_polling() {
                ensure!(
                    slot == id && saved == Value::Polling(hz),
                    "Saved polling rate changed. Read controls again"
                );
            }
            let desired = Value::Polling(rule.desktop);
            ensure!(
                p.live(link)? == Value::Polling(p.current),
                "Rate changed. Read controls again"
            );
            if saved != desired {
                ensure!(slot != 0, "The stored polling selector is unavailable");
                onboard::guard(link, p.slot)?;
                ensure!(c.edit_slot(link)? == slot, "Polling profile changed");
                verify_key(link, expected)?;
                p.check_link(link)?;
                c.set_fast(link, slot, rule.desktop)?;
                ensure!(
                    settled_value(saved, || c.read_at(link, slot))? == desired,
                    "Cannot verify the saved polling rate"
                );
                onboard::guard(link, p.slot)?;
                let Value::Polling(actual) = p.live(link)? else {
                    bail!("Polling rate not reported");
                };
                ensure!(
                    actual == p.current || actual == rule.desktop,
                    "The device reported a different polling rate"
                );
                p.current = actual;
            }
            p.control = c.confirmed_desktop(rule.desktop);
        }
        ensure!(
            Self::identity(session, guarded.policy.slot, rule.pid)? == guarded.key,
            "Active polling profile changed. Read controls again"
        );
        guarded.step(session, Some(full))?;
        // step skips a write when already at target; verify ownership even
        // in that case, without manufacturing a new device read baseline.
        guarded.verify_live(session)?;
        let p = &mut guarded.policy;
        if let Some((_, rows)) = session.0.as_mut() {
            for (c, value) in rows {
                if *c == prior_control {
                    *c = p.control;
                    *value = Value::Polling(c.editor_rate(rule, p.current));
                }
            }
        }
        Ok(guarded)
    }

    // An old rule may be replaced only while its exact device/profile and
    // last written rate still match. This never writes or restores anything.
    pub fn verify_handover(&self, session: &mut Session) -> Result<()> {
        // read_via can succeed with a partial panel. A direct probe through
        // the old selector alone cannot authorize a missing or changed row.
        self.check_readings(session)?;
        self.verify_live(session)
    }

    fn verify_live(&self, session: &mut Session) -> Result<()> {
        let p = &self.policy;
        ensure!(session.2 == p.slot, "Polling profile changed");
        ensure!(
            Self::identity(session, p.slot, p.rule.pid)? == self.key,
            "The profile in this slot has changed"
        );
        let (link, _) = session.0.as_mut().context("Device no longer open")?;
        onboard::guard(link, p.slot)?;
        let actual = p.live(link)?;
        p.check_saved(link)?;
        ensure!(
            actual == Value::Polling(p.current)
                || self.paused && actual == Value::Polling(p.rule.desktop),
            "Another controller changed the polling rate"
        );
        Ok(())
    }

    fn identity(
        session: &mut Session,
        slot: Option<u8>,
        pid: u16,
    ) -> Result<Option<(crate::model::Slot, Option<bool>)>> {
        let Some(slot) = slot else { return Ok(None) };
        let (link, _) = session.0.as_mut().context("Read controls again")?;
        if PRODUCTS.get(&pid).is_some_and(|p| p.software_switching()) {
            // Ordinary polling does not depend on driver/device mode. Keep
            // the full slot/peer identity check without querying 00:84.
            Ok(Some((onboard::polling_key(link, slot)?, None)))
        } else {
            let (key, mode) = onboard::active_key(link, slot)?;
            Ok(Some((key, Some(mode))))
        }
    }
    pub fn status(&self) -> Status {
        Status {
            rule: self.policy.rule,
            slot: self.policy.slot.unwrap_or(0),
            rate: (!self.paused).then_some(self.policy.current),
            live_selector: self
                .policy
                .control
                .live_polling_selector(self.policy.rule.pid, true),
        }
    }

    /// Check only the snapshot just obtained by Inspect. Never probe or restore
    /// the device here, even if its rate now disagrees with our last write.
    pub fn check_inspection(
        &self,
        session: &Session,
        key: Option<&crate::model::Slot>,
    ) -> Result<()> {
        if session.2 == self.policy.slot {
            ensure!(
                self.key.as_ref().map(|(slot, _)| slot) == key,
                "The active profile changed or could not be verified"
            );
        }
        self.check_readings(session)
    }

    /// Ordinary panel refreshes already have fresh values. Checking them
    /// must not require additional mode or bank identity requests.
    pub fn check_readings(&self, session: &Session) -> Result<()> {
        let p = &self.policy;
        if session.2 != p.slot {
            return Ok(());
        }
        let (link, rows) = session.0.as_ref().context("Device no longer open")?;
        p.check_link(link)?;
        // Match the complete verified selector. A saved-only reply cannot
        // confirm a live override, even when the numerical rate is identical.
        let (_, rate) = rows
            .iter()
            .find(|(control, _)| *control == p.control)
            .context("The polling control changed or could not be read")?;
        ensure!(
            *rate == Value::Polling(p.control.editor_rate(p.rule, p.current))
                || (self.paused && *rate == Value::Polling(p.rule.desktop)),
            "The device reported a different polling rate"
        );
        Ok(())
    }
    // Only automatic foreground ticks are delayed. Explicit stop, shutdown
    // and profile changes keep the immediate restore path.
    pub fn tick(
        &mut self,
        session: &mut Session,
        full: Option<bool>,
        now: Instant,
    ) -> Result<bool> {
        {
            let (link, _) = session.0.as_ref().context("Device no longer open")?;
            self.policy.check_link(link)?;
            let radio = link.io.paired_receiver();
            let cap = control_limit(
                link.pid,
                radio.map(|s| s.0),
                radio.is_some_and(|s| s.1),
                Some(self.policy.control),
            );
            ensure!(
                self.policy.rule.desktop <= cap && self.policy.rule.fullscreen <= cap,
                "Polling limit changed. Read controls again"
            );
        }
        if session.2 != self.policy.slot {
            self.focus = FocusGate::default();
        } else if full.is_none() {
            // Unknown foreground is not desktop. Keep the confirmed live
            // rate and restart the focus debounce on the next valid sample.
            self.focus = FocusGate::default();
            return Ok(false);
        } else if PRODUCTS
            .get(&self.policy.rule.pid)
            .is_some_and(|p| p.software_switching())
            && !self.focus.ready(full == Some(true), now)
        {
            return Ok(false);
        }
        self.step_now(session, full)
    }

    pub fn step(&mut self, session: &mut Session, full: Option<bool>) -> Result<bool> {
        self.focus = FocusGate::default();
        self.step_now(session, full)
    }

    fn step_now(&mut self, session: &mut Session, full: Option<bool>) -> Result<bool> {
        let before = self.status();
        let policy = &mut self.policy;
        let (link, _) = session.0.as_mut().context("Device no longer open")?;
        policy.check_link(link)?;
        if session.2 != policy.slot {
            self.paused = true;
            return Ok(before != self.status());
        }
        let target = if full == Some(true) {
            policy.rule.fullscreen
        } else {
            policy.rule.desktop
        };
        if self.paused || target != policy.current {
            ensure!(
                Self::identity(session, policy.slot, policy.rule.pid)? == self.key,
                "The profile in this slot has changed"
            );
            if self.paused {
                let (link, _) = session.0.as_mut().context("Device no longer open")?;
                let Value::Polling(now) = policy.live(link)? else {
                    bail!("Polling rate not reported")
                };
                // A device may reload its saved desktop rate on return.
                ensure!(
                    now == policy.current || now == policy.rule.desktop,
                    "Another controller changed the polling rate"
                );
                policy.current = now;
                self.paused = false;
            }
            let changed =
                policy.update_reviewed(session, full, self.key.as_ref().map(|(key, _)| key))?;
            if changed.is_some() {
                ensure!(
                    Self::identity(session, policy.slot, policy.rule.pid)? == self.key,
                    "Polling profile changed. Read controls again"
                );
                let (link, _) = session.0.as_mut().context("Device no longer open")?;
                policy.check_link(link)?;
            }
        }
        self.fullscreen = full == Some(true);
        Ok(before != self.status())
    }
    /// Keep the same verified rule and change only the relevant target.
    /// High-speed controls retain their separate stored and live selectors.
    /// Only a deliberate desktop edit can write their saved rate.
    pub fn revise(&mut self, session: &mut Session, rule: Rule, full: bool) -> Result<()> {
        let mut saved_at = None;
        let result = self.revise_checked(session, rule, full, &mut saved_at);
        if let Some(slot) = saved_at {
            result.with_context(|| format!(
                "Confirmed {} Hz in slot {slot}, but live switching could not be verified. Read controls again",
                rule.desktop
            ))
        } else {
            result
        }
    }

    fn revise_checked(
        &mut self,
        session: &mut Session,
        rule: Rule,
        full: bool,
        saved_at: &mut Option<u8>,
    ) -> Result<()> {
        ensure!(
            rule.pid == self.policy.rule.pid,
            "Polling connection changed. Read controls again"
        );
        ensure!(
            !self.paused && session.2 == self.policy.slot,
            "Polling profile changed"
        );
        ensure!(
            Self::identity(session, self.policy.slot, rule.pid)? == self.key,
            "The profile in this slot has changed"
        );
        let policy = &mut self.policy;
        let (link, _) = session.0.as_mut().context("Device no longer open")?;
        policy.check_link(link)?;
        onboard::guard(link, policy.slot)?;
        ensure!(
            [rule.desktop, rule.fullscreen].into_iter().all(|hz| policy
                .control
                .rates_for(rule.pid)
                .contains(&hz)
                && fits_link(link, hz)),
            "Unsupported polling rate on this connection"
        );
        ensure!(
            policy.live(link)? == Value::Polling(policy.current),
            "Another controller changed the polling rate"
        );

        let prior = policy.control;
        if (rule.desktop != policy.rule.desktop
            || (rule == policy.rule
                && prior
                    .saved_polling()
                    .is_some_and(|(_, saved)| saved != rule.desktop)))
            && let Control::FastPolling { store_tx, .. } = prior
            && (store_tx.is_some() || profile_keyboard(rule.pid))
        {
            // During a full-screen override the active rate, last desktop
            // choice and stored slot can all be different. Verify the exact
            // slot that was read, and leave selector zero to step_now.
            let slot = prior.checked_edit_slot(link, policy.slot)?;
            let (expected_slot, saved) =
                prior.saved_polling().unwrap_or((slot, policy.rule.desktop));
            let old = Value::Polling(saved);
            ensure!(
                slot == expected_slot && prior.read_at(link, slot)? == old,
                "Another controller changed the saved polling rate"
            );
            if saved != rule.desktop {
                ensure!(
                    policy.live(link)? == Value::Polling(policy.current),
                    "Another controller changed the polling rate"
                );
                ensure!(prior.edit_slot(link)? == slot, "Polling profile changed");
                verify_key(link, self.key.as_ref().map(|(key, _)| key))?;
                policy.check_link(link)?;
                prior.set_fast(link, slot, rule.desktop)?;
                ensure!(
                    settled_value(old, || prior.read_at(link, slot))?
                        == Value::Polling(rule.desktop),
                    "Cannot verify the saved polling rate"
                );
                *saved_at = Some(slot);
            }
            ensure!(prior.edit_slot(link)? == slot, "Polling profile changed");
            let Value::Polling(actual) = policy.live(link)? else {
                bail!("Polling rate not reported")
            };
            ensure!(
                actual == policy.current || actual == rule.desktop,
                "The device reported a different polling rate"
            );
            policy.current = actual;
            policy.control = prior.confirmed_desktop(rule.desktop);
            onboard::guard(link, policy.slot)?;
            policy.check_link(link)?;
        }
        policy.rule = rule;
        let full = if PRODUCTS[&rule.pid].software_switching() {
            self.fullscreen
        } else {
            full
        };
        self.step_now(session, Some(full))?;
        ensure!(
            Self::identity(session, self.policy.slot, rule.pid)? == self.key,
            "Polling profile changed. Read controls again"
        );
        if let Some((link, _)) = session.0.as_mut() {
            self.policy.check_link(link)?;
        }
        if let Some((_, rows)) = session.0.as_mut() {
            let editor = self.policy.control.editor_rate(rule, self.policy.current);
            for (c, value) in rows {
                if *c == prior {
                    *c = self.policy.control;
                    *value = Value::Polling(editor);
                }
            }
        }
        Ok(())
    }
    pub fn finish(mut self, session: &mut Session) -> Result<()> {
        self.step(session, Some(false))?;
        if self.paused {
            // In-app switching restores the old slot before moving on.
            // An external switch can instead have left a temporary override.
            // Never query or change the replacement bank for either case.
            ensure!(
                self.policy.current == self.policy.rule.desktop,
                "That slot is inactive. Check its rate when you return to it."
            );
            return Ok(());
        }
        let (link, _) = session.0.as_mut().context("Device no longer open")?;
        ensure!(
            session.2 == self.policy.slot
                && self.policy.live(link)? == Value::Polling(self.policy.rule.desktop),
            "Desktop rate could not be verified"
        );
        Ok(())
    }
}

impl Status {
    pub fn idle(&self) -> bool {
        self.rate.is_some() && self.rule.desktop == self.rule.fullscreen
    }

    pub fn label(&self) -> String {
        let slot = if self.slot == 0 {
            String::new()
        } else {
            format!("Slot {} · ", self.slot)
        };
        let state = if self.idle() {
            "Idle · select two different rates to resume switching".into()
        } else if let Some(rate) = self.rate {
            format!("{rate} Hz now")
        } else {
            "Paused".into()
        };
        format!(
            "{slot}{} / {} Hz · {state}",
            self.rule.desktop, self.rule.fullscreen
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::link::Transport;
    use std::{cell::RefCell, rc::Rc};

    const BUNDLES: [(u16, [u8; 4], u8); 3] = [
        (0x9f, [1, 3, 1, 0], MOUSE),
        (0xc1, [1, 10, 5, 0], MOUSE),
        (0xc3, [2, 0, 0, 0], 0xff),
    ];

    #[derive(Default)]
    struct Device {
        slot: u8,
        active_replies: std::collections::VecDeque<u8>,
        identity: u8,
        divisor: u8,
        receiver: Option<(u16, bool)>,
        firmware: [u8; 4],
        firmware_len: Option<u8>,
        firmware_on_live_write: Option<[u8; 4]>,
        bundled_store_tx: Option<u8>,
        fast: [u8; 6],
        short_live_only: bool,
        long_live_only: bool,
        wrong_selector: bool,
        truncated: bool,
        corrupt_profile_only: bool,
        missing_ack: Option<u8>,
        queries: Vec<(u8, u8)>,
        external_rate_on_live_write: Option<u8>,
        external_live_on_saved_read: Option<(usize, u8)>,
        replace_on_rate_read: Option<(u8, usize)>,
        skip_rate_reads: usize,
        ignore_slot_write: bool,
        lag: bool,
        stale: Option<u8>,
        writes: Vec<(u8, u8)>,
        standard_writes: Vec<(u8, u8)>,
        ignore_standard_write: bool,
        mode_queries: usize,
        short_mode: bool,
    }
    struct Wire(Rc<RefCell<Device>>, [u8; 90]);
    impl Transport for Wire {
        fn paired_receiver(&self) -> Option<(u16, bool)> {
            self.0.borrow().receiver
        }
        fn send(&mut self, b: &[u8; 90]) -> Result<()> {
            let mut d = self.0.borrow_mut();
            self.1 = *b;
            let r = &mut self.1;
            r[0] = 2;
            match (r[6], r[7]) {
                (5, 0x84) => r[8] = d.active_replies.pop_front().unwrap_or(d.slot),
                (0, 0x84) => {
                    d.mode_queries += 1;
                    r[8..10].fill(0);
                    if d.short_mode {
                        r[5] = 1;
                    }
                }
                (15, 0x80) => r[0] = 5, // Some mice also query lighting zones during discovery.
                (5, 0x88) => {
                    assert_eq!(r[8], d.slot);
                    if r[10] == 0 {
                        r[13] = d.identity;
                        r[29] = b'A';
                    }
                }
                (0, 0x85) => r[8] = d.stale.take().unwrap_or(d.divisor),
                (0, 0x8e) => r[9] = d.stale.take().unwrap_or(d.divisor),
                (0, 0x87) => {
                    assert_eq!((r[1], r[5]), (MOUSE, 4));
                    r[8..12].copy_from_slice(&d.firmware);
                    if let Some(len) = d.firmware_len {
                        r[5] = len;
                    }
                }
                (0, 0xc0 | 0x40) => {
                    let slot = usize::from(r[8]);
                    if r[7] == 0xc0 {
                        assert_eq!(r[1], MOUSE);
                        assert_eq!(r[9], 0);
                        assert!(matches!(r[5], 1 | 2));
                        d.queries.push((r[5], r[8]));
                        r[9] = d.stale.take().unwrap_or(d.fast[slot]);
                        if slot != 0
                            && let Some((after, rate)) = d.external_live_on_saved_read
                            && after == d.writes.len()
                        {
                            d.external_live_on_saved_read = None;
                            d.fast[0] = rate;
                        }
                        if slot == 0 && d.short_live_only && r[5] != 1 {
                            r[0] = 5;
                        }
                        let corrupt = slot != 0 || !d.corrupt_profile_only;
                        if corrupt && d.wrong_selector {
                            r[8] ^= 1;
                        }
                        r[5] = if corrupt && d.truncated
                            || slot == 0 && d.long_live_only && r[5] == 1
                        {
                            1
                        } else {
                            2
                        };
                    } else {
                        let tx = if slot == 0 {
                            MOUSE
                        } else {
                            d.bundled_store_tx.unwrap_or(MOUSE)
                        };
                        assert_eq!(r[1], tx);
                        assert_eq!(r[5], 2);
                        d.writes.push((r[8], r[9]));
                        d.stale = d.lag.then_some(d.fast[slot]);
                        if slot == 0 || !d.ignore_slot_write {
                            d.fast[slot] = r[9];
                        }
                        if slot == 0
                            && let Some(other) = d.external_rate_on_live_write.take()
                        {
                            let selected = usize::from(d.slot);
                            d.fast[selected] = other;
                        }
                        if slot == 0
                            && let Some(firmware) = d.firmware_on_live_write.take()
                        {
                            d.firmware = firmware;
                        }
                    }
                }
                (0, 5) => {
                    assert_eq!(r[5], 1);
                    d.stale = d.lag.then_some(d.divisor);
                    d.standard_writes.push((r[1], r[8]));
                    if !d.ignore_standard_write {
                        d.divisor = r[8];
                    }
                    d.writes.push((0, r[8]));
                }
                (0, 14) => {
                    assert_eq!(r[8], d.slot);
                    d.stale = d.lag.then_some(d.divisor);
                    d.divisor = r[9];
                    d.writes.push((r[8], r[9]));
                }
                other => panic!("unexpected operation {other:?}"),
            }
            if matches!((r[6], r[7]), (0, 0x8e | 0xc0))
                && d.replace_on_rate_read == Some((r[8], d.writes.len()))
            {
                if d.skip_rate_reads == 0 {
                    d.replace_on_rate_read = None;
                    d.identity += 1;
                } else {
                    d.skip_rate_reads -= 1;
                }
            }
            r[88] = r[2..88].iter().fold(0, |a, x| a ^ x);
            Ok(())
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            let slot = if self.1[7] == 5 { 0 } else { self.1[8] };
            if matches!(self.1[7], 5 | 14 | 0x40) && self.0.borrow().missing_ack == Some(slot) {
                bail!("Lost polling acknowledgment");
            }
            Ok(self.1)
        }
    }
    fn control(pid: u16) -> Control {
        PRODUCTS[&pid]
            .controls
            .iter()
            .copied()
            .find(|c| !c.rates_for(pid).is_empty())
            .unwrap()
    }

    fn fixture(pid: u16, device: Device) -> (Link, Rc<RefCell<Device>>) {
        let d = Rc::new(RefCell::new(device));
        let link = Link {
            pid,
            io: Box::new(Wire(d.clone(), [0; 90])),
        };
        (link, d)
    }

    #[test]
    fn polling_cannot_follow_another_bank_between_matching_outer_reads() {
        // Ordinary profile polling and both receiver selectors sample
        // their own banks. Even a failed fallback GET can expose drift.
        for (pid, receiver, live) in [
            (0xcc, None, 8),
            (0xab, Some((DOCK, false)), 8),
            (0xab, Some((DOCK, false)), 0),
        ] {
            let original = &PRODUCTS[&pid];
            let polling = Product {
                pid,
                model: original.model,
                variant: original.variant,
                family: original.family,
                name: original.name,
                bluetooth: false,
                interface: original.interface,
                controls: vec![control(pid)],
            };
            for inner in [1, 2] {
                let mut fast = [8; 6];
                fast[0] = live;
                let (mut link, trace) = fixture(
                    pid,
                    Device {
                        slot: 1,
                        active_replies: [1, inner, inner, 1].into(),
                        divisor: 1,
                        receiver,
                        firmware: [2, 0, 2, 0],
                        fast,
                        ..Default::default()
                    },
                );
                let data = super::super::verified_controls(&polling, &mut link);
                if inner == 1 {
                    let (_, readings, _) = data.unwrap();
                    assert!(
                        matches!(readings.as_slice(), [(_, Ok(Value::Polling(1000)))]),
                        "{pid:04X} live={live}: {readings:?}"
                    );
                } else {
                    assert!(data.is_err(), "{pid:04X} live={live}");
                }
                let d = trace.borrow();
                assert!(d.writes.is_empty() && d.standard_writes.is_empty());
            }
        }
    }

    #[test]
    fn standard_live_and_wired_profile_polling_do_not_resend_on_lag_or_lost_ack() -> Result<()> {
        // 00AA is the wired Basilisk V3 Pro from #15. Its rate is on
        // the selected profile, not the wireless receiver's live selector.
        for (pid, slot) in [(0xa5, 0), (0xaa, 3)] {
            for lost in [false, true] {
                let (mut link, d) = fixture(
                    pid,
                    Device {
                        slot,
                        divisor: 1,
                        lag: !lost,
                        missing_ack: lost.then_some(slot),
                        ..Device::default()
                    },
                );
                let (control, old) = read_mouse(&mut link).unwrap();
                let source = paired_diagnostic(pid, control).unwrap();
                assert!(source.contains(if slot == 0 {
                    "standard live"
                } else {
                    "standard profile 3"
                }));
                let result = control.change(&mut link, old, Value::Polling(500));
                if lost {
                    assert!(result.unwrap_err().to_string().contains("now reads 500 Hz"));
                } else {
                    result?;
                }
                assert_eq!(d.borrow().writes, [(slot, 2)]);
                assert_eq!(control.read(&mut link)?, Value::Polling(500));
            }
        }
        Ok(())
    }

    #[test]
    fn polling_waits_only_for_valid_old_reports_without_stepping_the_rate() -> Result<()> {
        let pid = 0xb7;
        let (mut link, d) = fixture(
            pid,
            Device {
                slot: 1,
                receiver: Some((HYPERPOLLING, false)),
                firmware: [2, 0, 2, 0],
                fast: [64; 6],
                lag: true,
                ..Device::default()
            },
        );
        let fast = for_link(&mut link, control(pid));
        let old = fast.read(&mut link)?;
        assert_eq!(old, Value::Polling(125));
        fast.change(&mut link, old, Value::Polling(8000))?;
        assert_eq!(d.borrow().writes, [(0, 1), (1, 1)]);
        assert_eq!(d.borrow().fast[..2], [1, 1]);

        for second in [
            Ok(Value::Polling(500)),
            Err(anyhow::anyhow!("bad selector")),
        ] {
            let mut replies = [Ok(old), second, Ok(Value::Polling(8000))].into_iter();
            let result = settled_value(old, || replies.next().unwrap());
            assert!(!matches!(result, Ok(Value::Polling(8000))));
            assert_eq!(replies.len(), 1);
        }
        Ok(())
    }

    #[test]
    fn high_speed_manual_polling_does_not_imply_native_switching() {
        for p in PRODUCTS.values() {
            let vendor_feature = crate::panels::for_tab(p.model, "Performance")
                .iter()
                .flat_map(|panel| &panel.fields)
                .any(|f| f.label == "Smart Polling Rate Switcher");
            if !vendor_feature
                && p.controls
                    .iter()
                    .any(|c| matches!(c, Control::FastPolling { .. }))
            {
                assert!(!p.native_switching(), "{:04x}", p.pid);
                if !p.dedicated()
                    && p.variant != "Shared"
                    && p.interface.is_some()
                    && p.polling_tab().is_some()
                {
                    assert!(p.software_switching(), "{:04x}", p.pid);
                }
            }
        }
        assert!(PRODUCTS[&0xc1].native_switching());
        assert!(PRODUCTS[&0x2b4].software_switching());
    }

    #[test]
    fn switching_follows_the_polling_route_not_the_vendor_panel() {
        for pid in [0x62, 0x6e, 0x94, 0x99, 0x2b3, 0x2b4, 0x2eb] {
            let p = &PRODUCTS[&pid];
            assert!(p.switching(), "{pid:04x}");
            let control = control(pid);
            assert!(control.switchable_polling(pid));
            assert_eq!(p.polling_tab(), Some(control.tab_for(pid)));
        }
        for pid in [0xe7, 0xe8, 0xf1, super::super::strips::USB] {
            assert!(!PRODUCTS[&pid].switching(), "{pid:04x}");
        }
        for p in PRODUCTS.values().filter(|p| p.software_switching()) {
            assert!(!p.dedicated());
            assert_ne!(p.variant, "Shared");
            assert!(p.controls.iter().any(|c| c.switchable_polling(p.pid)));
        }
    }

    fn ordinary_switcher() -> Result<(Session, Guarded, Rc<RefCell<Device>>)> {
        let pid = 0x6e; // DeathAdder Essential: the catalog offers 500 / 1000 Hz.
        let (link, device) = fixture(
            pid,
            Device {
                divisor: 1,
                ..Default::default()
            },
        );
        let mut session =
            Session::from_controls(link, vec![(control(pid), Value::Polling(1000))], None);
        let rule = Rule {
            pid,
            desktop: 1000,
            fullscreen: 500,
        };
        let policy = Guarded::start(&mut session, rule)?;
        Ok((session, policy, device))
    }

    #[test]
    fn inspection_checks_only_the_active_bank_and_does_no_io() -> Result<()> {
        let (mut session, policy, device) = ordinary_switcher()?;
        // The mock transport needs a mutable borrow for every GET or SET.
        let _no_io = device.borrow();
        assert!(policy.status().live_selector);
        assert!(
            policy
                .policy
                .control
                .reads_live_polling(policy.status().rule.pid)
        );
        policy.check_inspection(&session, None)?;
        policy.check_readings(&session)?;
        session.0.as_mut().unwrap().1[0].1 = Value::Polling(500);
        assert!(policy.check_readings(&session).is_err());
        assert!(policy.check_inspection(&session, None).is_err());
        assert_eq!(session.0.as_ref().unwrap().1[0].1, Value::Polling(500));
        session.0.as_mut().unwrap().1.clear();
        assert!(policy.check_inspection(&session, None).is_err());

        let (mut session, policy, device) = setup()?;
        let mut key = session.observed_key().unwrap();
        let _no_io = device.borrow();
        policy.check_inspection(&session, Some(&key))?;
        policy.check_readings(&session)?;
        key.identity = Some([7; 16]);
        assert!(policy.check_inspection(&session, Some(&key)).is_err());
        assert!(policy.check_inspection(&session, None).is_err());
        session.2 = Some(3);
        policy.check_inspection(&session, None)?;
        Ok(())
    }

    #[test]
    fn handover_preserves_ownership_only_after_verified_read_only_failure() -> Result<()> {
        let (mut session, policy, device) = ordinary_switcher()?;
        let original = policy.status().rule;
        let mut previous = Some(policy);
        // Unsupported incoming settings fail without a SET. The outgoing
        // selector and rate are still confirmed by an independent read.
        let invalid = Rule {
            fullscreen: 123,
            ..original
        };
        assert!(
            Guarded::handover(&mut session, invalid, true, false, None, &mut previous).is_err()
        );
        assert_eq!(previous.as_ref().unwrap().status().rule, original);
        assert!(device.borrow().writes.is_empty());

        // An editor can successfully return other controls after losing its
        // polling row, even when probing the old selector would still work.
        session.0.as_mut().unwrap().1.clear();
        assert!(
            Guarded::handover(&mut session, original, true, false, None, &mut previous).is_err()
        );
        assert!(previous.is_none() && device.borrow().writes.is_empty());
        Ok(())
    }

    #[test]
    fn handover_does_not_rearm_after_a_possible_live_write() -> Result<()> {
        let (mut session, policy, device) = ordinary_switcher()?;
        let rule = policy.status().rule;
        let mut previous = Some(policy);
        // The first read after an uncertain SET still returns 1000 Hz.
        // A delayed change could arrive after recovery of the old writer.
        device.borrow_mut().ignore_standard_write = true;
        device.borrow_mut().missing_ack = Some(0);
        assert!(Guarded::handover(&mut session, rule, true, false, None, &mut previous).is_err());
        let d = device.borrow();
        assert_eq!(d.divisor, 1);
        assert_eq!(d.writes, [(0, 2)]);
        assert!(previous.is_none());
        Ok(())
    }

    #[test]
    fn handover_does_not_rearm_after_a_possible_saved_write() -> Result<()> {
        let pid = 0xc1;
        let (mut link, device) = fixture(pid, bundle([1, 10, 5, 0], MOUSE));
        let reading = read_mouse(&mut link).context("Missing polling reading")?;
        let mut session = Session::from_controls(link, vec![reading], None);
        let original = Rule {
            pid,
            desktop: 1000,
            fullscreen: 4000,
        };
        let mut previous = Some(Guarded::start(&mut session, original)?);
        device.borrow_mut().ignore_slot_write = true;
        device.borrow_mut().missing_ack = Some(1);
        let incoming = Rule {
            desktop: 4000,
            fullscreen: 2000,
            ..original
        };
        assert!(
            Guarded::handover(&mut session, incoming, true, true, None, &mut previous).is_err()
        );
        let d = device.borrow();
        assert_eq!(&d.fast[..2], &[8, 8]);
        assert_eq!(d.writes, [(1, 2)]);
        assert!(previous.is_none());
        Ok(())
    }

    #[test]
    fn ordinary_polling_live_edit_keeps_rule_and_only_writes_current_target() -> Result<()> {
        let (mut session, mut policy, device) = ordinary_switcher()?;
        let original = policy.status().rule;
        let revised = Rule {
            fullscreen: 1000,
            ..original
        };
        policy.revise(&mut session, revised, false)?;
        assert!(policy.status().label().contains("Idle"));
        assert!(device.borrow().standard_writes.is_empty());
        let revised = Rule {
            desktop: 500,
            ..revised
        };
        policy.revise(&mut session, revised, false)?;
        assert_eq!(policy.status().rate, Some(500));
        assert_eq!(device.borrow().standard_writes, [(0xff, 2)]);
        policy.step(&mut session, Some(true))?;
        assert_eq!(policy.status().rate, Some(1000));
        policy.finish(&mut session)?;
        assert_eq!(
            device.borrow().standard_writes,
            [(0xff, 2), (0xff, 1), (0xff, 2)]
        );
        Ok(())
    }

    #[test]
    fn stopping_an_inactive_rule_never_touches_the_new_bank() -> Result<()> {
        for restored in [false, true] {
            let (mut session, mut policy, device) = setup()?;
            assert!(policy.step(&mut session, Some(true))?);
            if restored {
                assert!(policy.step(&mut session, Some(false))?);
            }
            let writes = device.borrow().writes.clone();
            session.2 = Some(3);
            device.borrow_mut().slot = 3;
            let result = policy.finish(&mut session);
            if restored {
                result?;
            } else {
                assert!(result.unwrap_err().to_string().contains("inactive"));
            }
            assert_eq!(device.borrow().writes, writes);
        }
        Ok(())
    }

    #[test]
    fn preparing_a_profile_switch_publishes_the_desktop_rate_once() -> Result<()> {
        let (mut session, mut policy, device) = setup()?;
        let before = policy.status();
        assert!(!before.live_selector);
        assert!(!policy.policy.control.reads_live_polling(before.rule.pid));
        assert!(policy.step(&mut session, Some(true))?);
        assert!(!policy.status().live_selector);
        assert_ne!(policy.status().rate, before.rate);
        assert!(policy.step(&mut session, Some(false))?);
        assert_eq!(policy.status(), before);
        assert!(!policy.step(&mut session, Some(false))?);
        policy.finish(&mut session)?;
        assert_eq!(device.borrow().writes.len(), 2);
        Ok(())
    }

    #[test]
    fn native_profile_rate_can_be_revised_while_active() -> Result<()> {
        let (mut session, mut policy, device) = setup()?;
        assert!(policy.step(&mut session, Some(true))?);
        let next = Rule {
            desktop: 500,
            fullscreen: 1000,
            ..policy.status().rule
        };
        policy.revise(&mut session, next, true)?;
        assert_eq!(policy.status().rate, Some(1000));
        assert_eq!(session.0.as_ref().unwrap().1[0].1, Value::Polling(1000));
        policy.finish(&mut session)?;
        assert_eq!(device.borrow().writes, [(2, 2), (2, 1), (2, 2)]);
        assert_eq!(session.0.as_ref().unwrap().1[0].1, Value::Polling(500));
        Ok(())
    }

    #[test]
    fn native_fast_desktop_edit_preserves_temporary_override_and_updates_storage() -> Result<()> {
        let pid = 0xc1;
        let (mut link, device) = fixture(pid, bundle([1, 10, 5, 0], MOUSE));
        let reading = read_mouse(&mut link).unwrap();
        let mut session = Session::from_controls(link, vec![reading], None);
        let original = Rule {
            pid,
            desktop: 1000,
            fullscreen: 4000,
        };
        let mut policy = Guarded::start(&mut session, original)?;
        policy.step(&mut session, Some(true))?;
        // New desktop equals the current live override. Only the stored
        // selector is written, then the new full-screen override is applied.
        let revised = Rule {
            desktop: 4000,
            fullscreen: 2000,
            ..original
        };
        policy.revise(&mut session, revised, true)?;
        assert_eq!(policy.status().rate, Some(2000));
        assert_eq!(device.borrow().fast[..2], [4, 2]);
        policy.finish(&mut session)?;
        assert_eq!(device.borrow().writes, [(0, 2), (1, 2), (0, 4), (0, 2)]);
        assert_eq!(device.borrow().fast[..2], [2, 2]);
        Ok(())
    }

    #[test]
    fn partial_revision_reports_the_confirmed_bank_without_retrying_the_live_write() -> Result<()> {
        let pid = 0xc1;
        let (mut link, device) = fixture(pid, bundle([1, 10, 5, 0], MOUSE));
        let reading = read_mouse(&mut link).unwrap();
        let mut session = Session::from_controls(link, vec![reading], None);
        let rule = Rule {
            pid,
            desktop: 1000,
            fullscreen: 4000,
        };
        let mut policy = Guarded::start(&mut session, rule)?;
        device.borrow_mut().missing_ack = Some(0);
        let err = policy
            .revise(
                &mut session,
                Rule {
                    desktop: 2000,
                    ..rule
                },
                false,
            )
            .unwrap_err();
        assert!(
            err.to_string().contains("Confirmed 2000 Hz in slot 1"),
            "{err:#}"
        );
        assert_eq!(device.borrow().writes, [(1, 4), (0, 4)]);
        Ok(())
    }

    #[test]
    fn software_revision_does_not_bypass_the_foreground_gate() -> Result<()> {
        let (mut session, mut policy, device) = ordinary_switcher()?;
        let start = Instant::now();
        assert!(!policy.tick(&mut session, Some(true), start)?);
        let revised = Rule {
            desktop: 500,
            fullscreen: 1000,
            ..policy.status().rule
        };
        // A focus candidate is not yet an active full-screen session.
        policy.revise(&mut session, revised, true)?;
        assert_eq!(policy.status().rate, Some(500));
        assert_eq!(device.borrow().standard_writes, [(0xff, 2)]);
        assert!(!policy.tick(
            &mut session,
            Some(true),
            start + Duration::from_millis(1999)
        )?);
        assert!(policy.tick(
            &mut session,
            Some(true),
            start + Duration::from_millis(2000)
        )?);
        assert_eq!(device.borrow().standard_writes, [(0xff, 2), (0xff, 1)]);
        Ok(())
    }

    #[test]
    fn ordinary_polling_waits_for_stable_focus_and_stops_immediately() -> Result<()> {
        let (mut session, mut policy, device) = ordinary_switcher()?;
        let t = Instant::now();
        let ms = |n| t + Duration::from_millis(n);
        assert!(!policy.tick(&mut session, Some(true), ms(0))?);
        assert!(!policy.tick(&mut session, Some(false), ms(500))?);
        assert!(!policy.tick(&mut session, Some(true), ms(900))?);
        assert!(!policy.tick(&mut session, Some(true), ms(2800))?);
        assert!(device.borrow().standard_writes.is_empty());
        assert!(policy.tick(&mut session, Some(true), ms(2900))?);
        assert_eq!(device.borrow().standard_writes, [(0xff, 2)]);
        assert!(!policy.tick(&mut session, Some(true), ms(4000))?);
        assert!(!policy.tick(&mut session, Some(false), ms(4100))?);
        assert!(!policy.tick(&mut session, Some(true), ms(4500))?);
        assert_eq!(device.borrow().standard_writes, [(0xff, 2)]);
        assert!(!policy.tick(&mut session, Some(false), ms(5000))?);
        assert!(!policy.tick(&mut session, Some(false), ms(6999))?);
        assert!(policy.tick(&mut session, Some(false), ms(7000))?);
        assert_eq!(device.borrow().standard_writes, [(0xff, 2), (0xff, 1)]);
        assert!(!policy.tick(&mut session, Some(true), ms(7100))?);
        assert!(policy.tick(&mut session, Some(true), ms(9100))?);
        // Explicit stop ignores the foreground debounce.
        policy.finish(&mut session)?;
        assert_eq!(
            device.borrow().standard_writes,
            [(0xff, 2), (0xff, 1), (0xff, 2), (0xff, 1)]
        );
        assert_eq!(device.borrow().divisor, 1);
        Ok(())
    }

    #[test]
    fn unknown_foreground_keeps_live_rate_and_restarts_debounce() -> Result<()> {
        let (mut session, mut policy, device) = ordinary_switcher()?;
        let t = Instant::now();
        let ms = |n| t + Duration::from_millis(n);
        assert!(!policy.tick(&mut session, Some(true), ms(0))?);
        assert!(policy.tick(&mut session, Some(true), ms(2000))?);
        assert!(!policy.tick(&mut session, None, ms(3000))?);
        assert!(!policy.tick(&mut session, None, ms(6000))?);
        assert_eq!(device.borrow().standard_writes, [(0xff, 2)]);
        assert!(!policy.tick(&mut session, Some(false), ms(6100))?);
        assert!(policy.tick(&mut session, Some(false), ms(8100))?);
        assert_eq!(device.borrow().standard_writes, [(0xff, 2), (0xff, 1)]);
        Ok(())
    }

    #[test]
    fn ordinary_polling_rejects_unverified_rates_and_changed_connections() -> Result<()> {
        let (mut session, mut policy, device) = ordinary_switcher()?;
        let bad = Rule {
            fullscreen: 125,
            ..policy.status().rule
        };
        assert!(Switcher::start(&mut session, bad).is_err());
        device.borrow_mut().divisor = 2;
        assert!(policy.step(&mut session, Some(true)).is_err());
        assert!(device.borrow().standard_writes.is_empty());
        device.borrow_mut().divisor = 1;
        device.borrow_mut().receiver = Some((HYPERPOLLING, false));
        assert!(policy.step(&mut session, Some(true)).is_err());
        assert!(device.borrow().standard_writes.is_empty());
        Ok(())
    }

    #[test]
    fn ordinary_polling_does_not_repeat_an_unconfirmed_write() -> Result<()> {
        let (mut session, mut policy, device) = ordinary_switcher()?;
        device.borrow_mut().ignore_standard_write = true;
        assert!(policy.step(&mut session, Some(true)).is_err());
        assert_eq!(device.borrow().standard_writes, [(0xff, 2)]);
        assert_eq!(device.borrow().divisor, 1);
        Ok(())
    }

    #[test]
    fn deathadder_v3_pro_follows_the_verified_receiver_and_live_get_length() -> Result<()> {
        let pid = 0xb7;
        let ordinary = control(pid);
        for short in [false, true] {
            let (mut link, device) = fixture(
                pid,
                Device {
                    slot: 1,
                    receiver: Some((HYPERPOLLING, false)),
                    firmware: [2, 0, 2, 0],
                    short_live_only: short,
                    fast: [8; 6],
                    divisor: 1,
                    ..Default::default()
                },
            );
            let rows = super::super::read_controls_with(&PRODUCTS[&pid], &mut link, |c, l| {
                if c.rates_for(pid).is_empty() {
                    bail!("No simulated reading")
                }
                c.read(l)
            });
            let (fast, old) = rows
                .into_iter()
                .find(|(c, _)| c.label() == "Polling")
                .unwrap();
            let old = old.unwrap();
            assert_eq!(old, Value::Polling(1000));
            assert_eq!(fast.rates_for(pid), [125, 500, 1000, 2000, 4000, 8000]);
            assert_eq!(fast.profile_polling_slot(), None);
            assert_eq!(
                device.borrow().queries.last(),
                Some(&(if short { 1 } else { 2 }, 0))
            );
            assert!(device.borrow().writes.is_empty());
            fast.change(&mut link, old, Value::Polling(8000))?;
            assert_eq!(device.borrow().writes, [(0, 1), (1, 1)]);
            assert_eq!(device.borrow().fast[..2], [1, 1]);

            device.borrow_mut().firmware = [2, 0, 1, 255];
            let limited = for_link(&mut link, ordinary);
            assert_eq!(limited.rates_for(pid), [125, 500, 1000, 2000, 4000]);
            assert!(
                mouse_hint(pid, Some(HYPERPOLLING), false, limited)
                    .unwrap()
                    .contains("2.0.2.0")
            );
            device.borrow_mut().receiver = None;
            assert_eq!(for_link(&mut link, ordinary), ordinary);
            assert_eq!(ordinary.rates_for(pid), [125, 500, 1000]);
            assert_eq!(control(0xb6).rates_for(0xb6), [125, 500, 1000]);
            assert_eq!(ordinary.read(&mut link)?, old);
            assert!(
                ordinary
                    .change(&mut link, old, Value::Polling(2000))
                    .is_err()
            );
            assert_eq!(device.borrow().writes.len(), 2);
        }
        Ok(())
    }

    #[test]
    fn malformed_high_speed_replies_cannot_authorize_a_polling_write() -> Result<()> {
        let pid = 0xb7;
        let ordinary = control(pid);
        for (truncated, wrong_selector, code) in [
            (true, false, 8),
            (false, true, 8),
            (false, false, 3),
            (false, false, 32),
        ] {
            let (mut link, device) = fixture(
                pid,
                Device {
                    slot: 1,
                    receiver: Some((HYPERPOLLING, false)),
                    firmware: [2, 0, 2, 0],
                    fast: [8; 6],
                    ..Default::default()
                },
            );
            let fast = for_link(&mut link, ordinary);
            let old = fast.read(&mut link)?;
            {
                let mut d = device.borrow_mut();
                d.truncated = truncated;
                d.wrong_selector = wrong_selector;
                d.fast.fill(code);
            }
            assert!(fast.change(&mut link, old, Value::Polling(2000)).is_err());
            // No permission to use even the ordinary protocol without its own fresh GET.
            assert_eq!(for_link(&mut link, ordinary), ordinary);
            assert!(ordinary.read(&mut link).is_err());
            assert!(device.borrow().writes.is_empty());
        }
        Ok(())
    }

    #[test]
    fn paired_profile_only_replies_bind_the_slot_and_never_write_selector_zero() -> Result<()> {
        for (pid, slot, version) in [(0xb7, 1, [2, 0, 2, 0]), (0xcd, 4, [1, 0, 4, 0])] {
            let (mut link, device) = fixture(
                pid,
                Device {
                    slot,
                    receiver: Some((HYPERPOLLING, false)),
                    firmware: version,
                    fast: [0, 8, 8, 8, 8, 8],
                    ..Default::default()
                },
            );
            let fast = for_link(&mut link, control(pid));
            assert_eq!(fast.profile_polling_slot(), Some(slot));
            assert!(!fast.reads_live_polling(pid));
            assert_eq!(fast.rates_for(pid).last(), Some(&8000));
            assert!(fast.read_at(&mut link, 0).is_err());
            assert!(
                mouse_hint(pid, Some(HYPERPOLLING), false, fast)
                    .unwrap()
                    .contains("onboard profile")
            );
            let old = fast.read(&mut link)?;
            assert!(device.borrow().writes.is_empty());
            let mut session =
                Session::from_controls(link, vec![(fast, old)], (slot > 1).then_some(slot));
            assert!(
                Switcher::start(
                    &mut session,
                    Rule {
                        pid,
                        desktop: 1000,
                        fullscreen: 8000
                    }
                )
                .is_err()
            );
            let link = &mut session.0.as_mut().unwrap().0;
            if slot > 1 {
                device.borrow_mut().slot = 2;
                assert!(fast.change(link, old, Value::Polling(4000)).is_err());
                assert!(device.borrow().writes.is_empty());
                device.borrow_mut().slot = slot;
            }
            fast.change(link, old, Value::Polling(4000))?;
            assert_eq!(device.borrow().writes, [(slot, 2)]);
            assert_eq!(fast.read(link)?, Value::Polling(4000));
            device.borrow_mut().missing_ack = Some(slot);
            let error = fast.change(link, Value::Polling(4000), old).unwrap_err();
            assert!(error.to_string().contains("now reads 1000 Hz"));
            assert_eq!(device.borrow().writes, [(slot, 2), (slot, 8)]);
            assert_eq!(fast.read(link)?, old);
            device.borrow_mut().receiver = None;
            assert!(fast.change(link, old, Value::Polling(2000)).is_err());
            assert_eq!(device.borrow().writes.len(), 2);
        }
        Ok(())
    }

    #[test]
    fn lost_polling_ack_reads_the_same_selector_then_stops() -> Result<()> {
        for lost in [0, 1] {
            let pid = 0xb7;
            let (mut link, device) = fixture(
                pid,
                Device {
                    slot: 1,
                    receiver: Some((HYPERPOLLING, false)),
                    firmware: [2, 0, 2, 0],
                    fast: [8; 6],
                    missing_ack: Some(lost),
                    ..Default::default()
                },
            );
            let fast = for_link(&mut link, control(pid));
            let old = fast.read(&mut link)?;
            let error = fast
                .change(&mut link, old, Value::Polling(4000))
                .unwrap_err();
            assert!(format!("{error:#}").contains("now reads 4000 Hz"));
            let d = device.borrow();
            assert_eq!(d.queries.last(), Some(&(2, lost)));
            assert_eq!(d.writes, [(0, 2), (1, 2)][..=usize::from(lost)]);
        }
        Ok(())
    }

    fn bundle(firmware: [u8; 4], tx: u8) -> Device {
        Device {
            slot: 1,
            firmware,
            bundled_store_tx: Some(tx),
            fast: [8; 6],
            ..Default::default()
        }
    }

    fn read_mouse(link: &mut Link) -> Option<(Control, Value)> {
        let pid = link.pid;
        super::super::read_controls_with(&PRODUCTS[&pid], link, |c, l| {
            ensure!(!c.rates_for(pid).is_empty(), "Not a polling control");
            c.read(l)
        })
        .into_iter()
        .filter(|(c, _)| !c.rates_for(pid).is_empty())
        .find_map(|(c, v)| Some((c, v.ok()?)))
    }

    #[test]
    fn all_direct_fast_mice_check_the_saved_selector_before_changing_live() -> Result<()> {
        let short = [0x91, 0x9e, 0x9f, 0xb2, 0xbe, 0xbf, 0xc1, 0xc3, 0xe5, 0xe6];
        let long = [0xdd, 0xe2, 0xe3, 0xeb, 0xef, 0xf0, 0xb005, 0xb007];
        for &pid in PRODUCTS.keys() {
            let supported = short.contains(&pid) || long.contains(&pid);
            assert_eq!(diagnostic::direct(pid).is_some(), supported, "{pid:04X}");
            assert_eq!(direct_profile(pid), supported && pid != 0x9e);
        }
        for pid in short.into_iter().chain(long) {
            let slot = onboard::spec(pid).unwrap().slots;
            let live_len = if short.contains(&pid) { 1 } else { 2 };
            let (mut link, device) = fixture(
                pid,
                Device {
                    slot,
                    ..bundle(
                        [9; 4],
                        if matches!(pid, 0x91 | 0xc3) {
                            0xff
                        } else {
                            MOUSE
                        },
                    )
                },
            );
            let (fast, old) = read_mouse(&mut link).unwrap();
            assert_eq!(old, Value::Polling(1000), "{pid:04X}");
            assert_eq!(device.borrow().queries, [(live_len, 0)], "{pid:04X}");
            device.borrow_mut().corrupt_profile_only = true;
            device.borrow_mut().truncated = true;
            assert!(fast.change(&mut link, old, Value::Polling(500)).is_err());
            assert_eq!(device.borrow().queries.last(), Some(&(2, slot)));
            assert!(device.borrow().writes.is_empty());
            device.borrow_mut().truncated = false;
            device.borrow_mut().queries.clear();
            fast.change(&mut link, old, Value::Polling(500))?;
            let d = device.borrow();
            assert_eq!(
                d.queries,
                [
                    (live_len, 0),
                    (2, slot),
                    (live_len, 0),
                    (live_len, 0),
                    (2, slot),
                    (live_len, 0),
                    (2, slot),
                    (live_len, 0)
                ]
            );
            assert_eq!(d.writes, [(0, 16), (slot, 16)]);
        }
        Ok(())
    }

    #[test]
    fn direct_mouse_discovery_remembers_the_verified_live_length_or_profile() -> Result<()> {
        let (mut link, device) = fixture(
            0xc3,
            Device {
                long_live_only: true,
                ..bundle([9; 4], 0xff)
            },
        );
        let (fast, old) = read_mouse(&mut link).unwrap();
        assert_eq!(device.borrow().queries, [(1, 0), (2, 0)]);
        device.borrow_mut().receiver = Some((HYPERPOLLING, false));
        assert!(fast.change(&mut link, old, Value::Polling(2000)).is_err());
        assert!(device.borrow().writes.is_empty());
        device.borrow_mut().receiver = None;
        fast.change(&mut link, old, Value::Polling(2000))?;
        assert!(
            device.borrow().queries[1..]
                .iter()
                .all(|&(len, _)| len == 2)
        );
        assert_eq!(device.borrow().writes, [(0, 4), (1, 4)]);

        for &pid in PRODUCTS
            .keys()
            .filter(|&&pid| direct_profile(pid) || pid == 0x9e)
        {
            let slot = onboard::spec(pid).unwrap().slots;
            let (mut link, device) = fixture(
                pid,
                Device {
                    slot,
                    fast: [0, 8, 8, 8, 8, 8],
                    ..bundle(
                        [9; 4],
                        if matches!(pid, 0x91 | 0xc3) {
                            0xff
                        } else {
                            MOUSE
                        },
                    )
                },
            );
            if pid == 0x9e {
                assert!(read_mouse(&mut link).is_none());
                assert_eq!(device.borrow().queries, [(1, 0)]);
                continue;
            }
            let (fast, old) = read_mouse(&mut link).unwrap();
            assert_eq!(fast.profile_polling_slot(), Some(slot), "{pid:04X}");
            assert_eq!(device.borrow().queries.last(), Some(&(2, slot)));
            assert!(fast.read_at(&mut link, 0).is_err());
            if slot > 1 {
                device.borrow_mut().slot = 1;
                assert!(fast.change(&mut link, old, Value::Polling(4000)).is_err());
                device.borrow_mut().slot = slot;
            }
            device.borrow_mut().receiver = Some((DOCK, false));
            assert!(fast.change(&mut link, old, Value::Polling(4000)).is_err());
            device.borrow_mut().receiver = None;
            assert!(device.borrow().writes.is_empty());
            fast.change(&mut link, old, Value::Polling(4000))?;
            assert_eq!(device.borrow().writes, [(slot, 2)]);
        }
        Ok(())
    }

    #[test]
    fn direct_switcher_keeps_the_verified_two_byte_live_get_through_restore() -> Result<()> {
        for (pid, firmware, tx) in BUNDLES {
            let (mut link, device) = fixture(
                pid,
                Device {
                    long_live_only: true,
                    ..bundle(firmware, tx)
                },
            );
            let reading = read_mouse(&mut link).unwrap();
            assert_eq!(device.borrow().queries, [(1, 0), (2, 0)]);
            let mut session = Session::from_controls(link, vec![reading], None);
            let rule = Rule {
                pid,
                desktop: 1000,
                fullscreen: 4000,
            };

            device.borrow_mut().receiver = Some((HYPERPOLLING, false));
            assert!(Guarded::start(&mut session, rule).is_err());
            device.borrow_mut().receiver = None;
            device.borrow_mut().firmware = [0; 4];
            assert!(Guarded::start(&mut session, rule).is_err());
            device.borrow_mut().firmware = firmware;
            device.borrow_mut().truncated = true;
            assert!(Guarded::start(&mut session, rule).is_err());
            device.borrow_mut().truncated = false;
            assert!(device.borrow().writes.is_empty());

            let mut switcher = Guarded::start(&mut session, rule)?;
            assert!(switcher.step(&mut session, Some(true))?);
            switcher.finish(&mut session)?;
            let d = device.borrow();
            // A software gate changes the timing, never the destination.
            assert!(d.queries[1..].iter().all(|&q| q == (2, 0)));
            assert_eq!(d.writes, [(0, 2), (0, 8)]);
            assert_eq!(d.mode_queries, 0);
            assert_eq!(d.fast, [8; 6]);
        }
        Ok(())
    }

    #[test]
    fn inspection_rejects_profile_only_fallback_even_at_the_expected_rate() -> Result<()> {
        for (pid, firmware, tx) in BUNDLES {
            let (mut link, device) = fixture(pid, bundle(firmware, tx));
            let fast = for_link(&mut link, control(pid)).observe_polling(&mut link)?;
            let mut session =
                Session::from_controls(link, vec![(fast, Value::Polling(1000))], None);
            let policy = Guarded::start(
                &mut session,
                Rule {
                    pid,
                    desktop: 1000,
                    fullscreen: 4000,
                },
            )?;
            policy.check_inspection(&session, None)?;
            let (link, rows) = session.0.as_mut().unwrap();
            device.borrow_mut().fast[0] = 0;
            rows[0] = read_mouse(link).unwrap();
            assert_eq!(rows[0].0.profile_polling_slot(), Some(1));
            assert_eq!(rows[0].1, Value::Polling(1000));
            let no_io = device.borrow();
            assert!(policy.check_inspection(&session, None).is_err());
            // Even if the old live selector starts replying again, a saved-
            // only panel is insufficient to authorize its use on handover.
            assert!(policy.verify_handover(&mut session).is_err());
            assert!(no_io.writes.is_empty());
        }
        Ok(())
    }

    #[test]
    fn repeated_rule_edits_track_the_saved_slot_without_flipping_the_override() -> Result<()> {
        for (pid, required, tx) in BUNDLES {
            let (mut link, device) = fixture(pid, bundle(required, tx));
            // The verified desktop and installed profile can differ on reconnect.
            device.borrow_mut().fast[1] = 16;
            let fast = for_link(&mut link, control(pid)).observe_polling(&mut link)?;
            let mut session =
                Session::from_controls(link, vec![(fast, Value::Polling(1000))], None);
            let mut rule = Rule {
                pid,
                desktop: 1000,
                fullscreen: 4000,
            };
            let mut policy = Guarded::start(&mut session, rule)?;
            policy.step(&mut session, Some(true))?;
            for desktop in [2000, 500, 500] {
                rule.desktop = desktop;
                policy.revise(&mut session, rule, true)?;
                let (row, value) = session.0.as_ref().unwrap().1[0];
                assert_eq!(row.saved_polling(), Some((1, desktop)));
                assert_eq!(value, Value::Polling(4000));
                assert_eq!(device.borrow().fast[0], 2);
            }
            assert_eq!(device.borrow().writes, [(0, 2), (1, 4), (1, 16)]);
            policy.finish(&mut session)?;
            assert_eq!(device.borrow().writes, [(0, 2), (1, 4), (1, 16), (0, 16)]);
        }
        Ok(())
    }

    #[test]
    fn edited_slot_never_overwrites_replaced_or_unconfirmed_saved_rate() -> Result<()> {
        for scenario in 0..3 {
            let pid = 0xc1;
            let (mut link, device) = fixture(pid, bundle([1, 10, 5, 0], MOUSE));
            let fast = for_link(&mut link, control(pid)).observe_polling(&mut link)?;
            let mut session =
                Session::from_controls(link, vec![(fast, Value::Polling(1000))], None);
            let rule = Rule {
                pid,
                desktop: 1000,
                fullscreen: 4000,
            };
            let mut policy = Guarded::start(&mut session, rule)?;
            match scenario {
                0 => device.borrow_mut().fast[1] = 16,
                1 => device.borrow_mut().ignore_slot_write = true,
                _ => device.borrow_mut().missing_ack = Some(1),
            }
            let revised = Rule {
                desktop: 2000,
                ..rule
            };
            assert!(policy.revise(&mut session, revised, false).is_err());
            assert_eq!(
                device.borrow().writes,
                [(1, 4)][..usize::from(scenario != 0)]
            );
            assert_eq!(
                session.0.as_ref().unwrap().1[0].0.saved_polling(),
                Some((1, 1000))
            );
        }
        Ok(())
    }

    #[test]
    fn reselecting_live_speed_updates_only_the_displayed_bank() -> Result<()> {
        for (pid, required, tx) in BUNDLES {
            let (mut link, device) = fixture(pid, bundle(required, tx));
            device.borrow_mut().fast[0] = 1;
            let fast = for_link(&mut link, control(pid)).observe_polling(&mut link)?;
            assert_eq!(fast.saved_polling(), Some((1, 1000)));
            let value = fast.read(&mut link)?;
            assert_eq!(value, Value::Polling(8000));
            device.borrow_mut().fast[1] = 2;
            assert!(fast.change(&mut link, value, value).is_err());
            assert!(device.borrow().writes.is_empty());
            device.borrow_mut().fast[1] = 8;
            fast.change(&mut link, value, value)?;
            assert_eq!(device.borrow().writes, [(1, 1)]);
            let current = for_link(&mut link, control(pid)).observe_polling(&mut link)?;
            assert_eq!(current.saved_polling(), Some((1, 8000)));
            assert!(current.change(&mut link, value, value).is_err());
            assert_eq!(device.borrow().writes, [(1, 1)]);
        }
        Ok(())
    }

    #[test]
    fn bundled_polling_checks_both_selectors_and_the_exact_transaction() -> Result<()> {
        for &pid in PRODUCTS.keys() {
            assert_eq!(
                bundled_threshold(pid).is_some(),
                BUNDLES.iter().any(|b| b.0 == pid)
            );
        }
        for (pid, required, tx) in BUNDLES {
            let (mut link, device) = fixture(pid, bundle(required, tx));
            let fast = for_link(&mut link, control(pid));
            let old = fast.read(&mut link)?;
            fast.change(&mut link, old, Value::Polling(8000))?;
            let d = device.borrow();
            assert_eq!(d.writes, [(0, 1), (1, 1)]);
            assert_eq!(d.fast[..2], [1, 1]);
            // Read storage before changing live, before saving and after saving.
            assert_eq!(
                d.queries,
                [
                    (1, 0),
                    (1, 0),
                    (2, 1),
                    (1, 0),
                    (1, 0),
                    (2, 1),
                    (1, 0),
                    (2, 1),
                    (1, 0)
                ]
            );
        }
        Ok(())
    }

    #[test]
    fn bundled_polling_rejects_missing_or_changed_storage() -> Result<()> {
        for (pid, required, tx) in BUNDLES {
            for truncated in [false, true] {
                let (mut link, device) = fixture(
                    pid,
                    Device {
                        corrupt_profile_only: true,
                        wrong_selector: !truncated,
                        truncated,
                        ..bundle(required, tx)
                    },
                );
                let fast = for_link(&mut link, control(pid));
                let old = fast.read(&mut link)?;
                assert!(fast.change(&mut link, old, Value::Polling(4000)).is_err());
                assert_eq!(device.borrow().queries.last(), Some(&(2, 1)));
                assert!(device.borrow().writes.is_empty());
            }
            let (mut link, device) = fixture(pid, bundle(required, tx));
            let fast = for_link(&mut link, control(pid));
            let old = fast.read(&mut link)?;
            device.borrow_mut().ignore_slot_write = true;
            assert!(fast.change(&mut link, old, Value::Polling(4000)).is_err());
            assert_eq!(device.borrow().writes, [(0, 2), (1, 2), (0, 8)]);
            assert_eq!(device.borrow().fast[..2], [8, 8]);
            device.borrow_mut().external_rate_on_live_write = Some(4);
            assert!(fast.change(&mut link, old, Value::Polling(4000)).is_err());
            assert_eq!(device.borrow().writes[3..], [(0, 2)]);
            assert_eq!(device.borrow().fast[..2], [2, 4]);
        }
        Ok(())
    }

    #[test]
    fn a_live_change_during_storage_checks_stops_the_next_polling_write() -> Result<()> {
        for (pid, receiver, slot) in [(0xc3, None, 1), (0xcd, Some((0xa4, false)), 3)] {
            for after in [0, 1] {
                let (mut link, device) = fixture(
                    pid,
                    Device {
                        receiver,
                        slot,
                        ..bundle([9; 4], if receiver.is_some() { MOUSE } else { 0xff })
                    },
                );
                let fast = for_link(&mut link, control(pid)).observe_polling(&mut link)?;
                let old = fast.read(&mut link)?;
                device.borrow_mut().external_live_on_saved_read = Some((after, 4));
                assert!(fast.change(&mut link, old, Value::Polling(4000)).is_err());
                let d = device.borrow();
                assert_eq!(d.writes, [(0, 2)][..after]);
                assert_eq!(d.fast[0], 4);
                assert_eq!(d.fast[usize::from(slot)], 8);
            }
        }
        Ok(())
    }

    #[test]
    fn bundled_polling_lost_ack_checks_the_same_selector_without_retry() -> Result<()> {
        for (pid, required, tx) in BUNDLES {
            for lost in [0, 1] {
                let (mut link, device) = fixture(
                    pid,
                    Device {
                        missing_ack: Some(lost),
                        ..bundle(required, tx)
                    },
                );
                let fast = for_link(&mut link, control(pid));
                let old = fast.read(&mut link)?;
                let err = fast
                    .change(&mut link, old, Value::Polling(4000))
                    .unwrap_err();
                assert!(format!("{err:#}").contains("now reads 4000 Hz"));
                let d = device.borrow();
                assert_eq!(d.writes, [(0, 2), (1, 2)][..=usize::from(lost)]);
                assert_eq!(d.queries.last(), Some(&(1 + lost, lost)));
            }
        }
        Ok(())
    }

    #[test]
    fn high_speed_bundles_gate_eight_khz_on_mouse_firmware() -> Result<()> {
        for (pid, required, tx) in BUNDLES {
            let (mut link, device) = fixture(pid, bundle(required, tx));
            let fast = for_link(&mut link, control(pid));
            assert_eq!(fast.rates_for(pid).last(), Some(&8000));
            let old = fast.read(&mut link)?;
            for version in [[0; 4], [255; 4], [1, 0, 0, 0]] {
                device.borrow_mut().firmware = version;
                assert_eq!(
                    for_link(&mut link, control(pid)).rates_for(pid).last(),
                    Some(&4000)
                );
                assert!(fast.change(&mut link, old, Value::Polling(8000)).is_err());
                assert!(device.borrow().writes.is_empty());
            }
            // Permission to set 8 kHz live does not authorize a subsequent
            // stored SET if the firmware check fails between the two.
            device.borrow_mut().firmware = required;
            device.borrow_mut().firmware_on_live_write = Some([0; 4]);
            assert!(fast.change(&mut link, old, Value::Polling(8000)).is_err());
            assert_eq!(device.borrow().writes, [(0, 1)]);
            assert_eq!(device.borrow().fast[..2], [1, 8]);
        }
        Ok(())
    }
    #[test]
    fn every_paired_high_speed_mouse_can_use_a_confirmed_profile() {
        // DualDongleCompatibleDevices.json intersected with the mouse
        // highSpeedPollingRate feature. Naga V3 Pro has a dedicated route.
        let matrix: &[(u16, &[u16])] = &[
            (
                crate::pairing::DOCK_PRO,
                &[0xab, 0xb0, 0xcd, 0xd7, 0xdb, 0xdf, 0xe3, 0xea, 0xb00b],
            ),
            (
                HYPERPOLLING,
                &[
                    0xa6, 0xab, 0xb0, 0xb7, 0xb8, 0xbf, 0xc5, 0xcd, 0xd7, 0xdb, 0xdf, 0xe3, 0xea,
                    0xb005, 0xb007, 0xb00b,
                ],
            ),
            (
                DOCK,
                &[
                    0xa6, 0xab, 0xb0, 0xb7, 0xbf, 0xc1, 0xc5, 0xcd, 0xd7, 0xdb, 0xdf, 0xe3, 0xea,
                    0xb00b,
                ],
            ),
            (0xcf, &[]),
        ];
        for &(receiver, expected) in matrix {
            for &pid in PRODUCTS.keys() {
                assert_eq!(
                    paired_mouse(pid, receiver, false, Some([9; 4])).is_some(),
                    expected.contains(&pid),
                    "{pid:04X} via {receiver:04X}"
                );
            }
            for &pid in expected {
                let p = &PRODUCTS[&pid];
                assert!(p.mouse_receiver() && !p.dedicated());
                let slot = onboard::spec(pid).unwrap().slots;
                let (mut link, device) = fixture(
                    pid,
                    Device {
                        slot,
                        receiver: Some((receiver, false)),
                        firmware: [9; 4],
                        fast: [0, 8, 8, 8, 8, 8],
                        ..Default::default()
                    },
                );
                let fast = for_link(&mut link, control(pid));
                assert_eq!(fast.profile_polling_slot(), Some(slot));
                assert_eq!(fast.rates_for(pid), [125, 500, 1000, 2000, 4000, 8000]);
                assert_eq!(fast.read(&mut link).unwrap(), Value::Polling(1000));
                assert!(device.borrow().writes.is_empty());
                if receiver == DOCK {
                    device.borrow_mut().receiver = Some((receiver, true));
                    assert!(
                        fast.change(&mut link, Value::Polling(1000), Value::Polling(2000))
                            .is_err()
                    );
                    assert!(device.borrow().writes.is_empty());
                    let shared = for_link(&mut link, control(pid));
                    assert_eq!(shared.rates_for(pid), [125, 500, 1000]);
                    let note = mouse_hint(pid, Some(DOCK), true, shared).unwrap();
                    assert!(note.contains("onboard profile") && note.contains("two devices"));
                }
            }
        }
    }
    #[test]
    fn feature_minimum_is_specific_to_the_mouse_and_current_receiver() {
        use super::super::firmware::Version;
        let v = |raw| Version::reported(raw).unwrap();
        assert_eq!(mouse_requirement(0xa5, None, false), None);
        assert_eq!(mouse_requirement(0xa6, None, false), None);
        assert_eq!(mouse_requirement(0xa6, Some(0xcf), false), None);
        assert_eq!(mouse_requirement(0xa6, Some(0xa4), false), None);
        assert_eq!(
            mouse_requirement(0xa6, Some(0xb3), false),
            Some((8000, v([2, 0, 2, 0])))
        );
        assert_eq!(mouse_requirement(0xa6, Some(DOCK), true), None);
        assert_eq!(
            mouse_requirement(0xab, Some(DOCK), true),
            Some((2000, v([3, 0, 1, 0])))
        );
        assert_eq!(
            mouse_requirement(0xab, Some(DOCK), false),
            Some((8000, v([2, 0, 2, 0])))
        );
        assert_eq!(
            mouse_requirement(0xc3, None, false),
            Some((8000, v([2, 0, 0, 0])))
        );
        for &pid in PRODUCTS.keys() {
            for &(receiver, _) in crate::pairing::RECEIVERS {
                for shared in [false, true] {
                    if let Some((hz, _)) = mouse_requirement(pid, Some(receiver), shared) {
                        let control =
                            paired_mouse(pid, receiver, shared && receiver == DOCK, Some([9; 4]))
                                .unwrap();
                        assert!(control.rates_for(pid).contains(&hz));
                    }
                }
            }
        }
    }

    #[test]
    fn shared_dock_uses_only_the_reviewed_mouse_firmware_thresholds() -> Result<()> {
        let thresholds = [
            (0xab, [3, 0, 1, 0]),
            (0xb0, [3, 0, 2, 0]),
            (0xcd, [3, 0, 1, 0]),
            (0xd7, [3, 0, 1, 0]),
            (0xdb, [3, 0, 1, 0]),
            (0xe3, [1, 0, 12, 0]),
            (0xea, [1, 0, 16, 0]),
            (0xb00b, [1, 0, 5, 0]),
        ];
        for &pid in PRODUCTS.keys() {
            let eligible = thresholds.iter().any(|&(id, _)| id == pid);
            assert_eq!(shared_minimum(pid).is_some(), eligible, "{pid:04X}");
            for receiver in [DOCK, 0xa4, 0xb3, 0xcf] {
                let shared = paired_mouse(pid, receiver, true, Some([9; 4]));
                assert_eq!(
                    shared.is_some_and(|c| c.rates_for(pid).contains(&2000)),
                    eligible && receiver == DOCK,
                    "{pid:04X} via {receiver:04X}"
                );
            }
        }
        for (pid, required) in thresholds {
            let slot = onboard::spec(pid).unwrap().slots;
            let (mut link, d) = fixture(
                pid,
                Device {
                    slot,
                    receiver: Some((DOCK, true)),
                    fast: [8; 6],
                    firmware: required,
                    ..Default::default()
                },
            );
            let (fast, old) = read_mouse(&mut link).unwrap();
            let fast = fast.observe_polling(&mut link)?;
            assert_eq!(fast.rates_for(pid), [125, 500, 1000, 2000], "{pid:04X}");
            assert_eq!(control_limit(pid, Some(DOCK), true, Some(fast)), 2000);
            assert_eq!(limit(pid, Some(DOCK), true), 1000);
            assert_eq!(fast.saved_polling(), Some((slot, 1000)));
            assert!(
                mouse_hint(pid, Some(DOCK), true, fast)
                    .unwrap()
                    .contains("2,000 Hz")
            );
            let [a, b, c, _] = required;
            for firmware in [
                [a, b, c - 1, 254],
                [0; 4],
                [255; 4],
                [a, b, 255, 0],
                [9, 0, 0, 255],
            ] {
                d.borrow_mut().firmware = firmware;
                let slow = for_link(&mut link, control(pid));
                assert_eq!(slow.rates_for(pid), [125, 500, 1000]);
                let requirement = super::super::firmware::Version::reported(required).unwrap();
                assert!(
                    mouse_hint(pid, Some(DOCK), true, slow)
                        .is_some_and(|hint| hint.contains(&requirement.to_string()))
                );
                assert!(fast.change(&mut link, old, Value::Polling(2000)).is_err());
            }
            d.borrow_mut().firmware = required;
            for len in [0, 3, 5] {
                d.borrow_mut().firmware_len = Some(len);
                assert_eq!(
                    for_link(&mut link, control(pid)).rates_for(pid),
                    [125, 500, 1000]
                );
                assert!(fast.change(&mut link, old, Value::Polling(2000)).is_err());
            }
            d.borrow_mut().firmware_len = None;
            for rate in [4000, 8000] {
                assert!(fast.change(&mut link, old, Value::Polling(rate)).is_err());
            }
            assert!(d.borrow().writes.is_empty());
            fast.change(&mut link, old, Value::Polling(2000))?;
            assert_eq!(d.borrow().writes, [(0, 4), (slot, 4)]);
            assert_eq!(fast.read(&mut link)?, Value::Polling(2000));
        }
        Ok(())
    }

    #[test]
    fn shared_dock_rechecks_live_rate_and_firmware_before_each_write() -> Result<()> {
        let pid = 0xe3;
        let (mut link, d) = fixture(
            pid,
            Device {
                slot: 1,
                receiver: Some((DOCK, true)),
                fast: [8; 6],
                firmware: [1, 2, 0, 0],
                ..Default::default()
            },
        );
        let fast = for_link(&mut link, control(pid));
        assert_eq!(fast.rates_for(pid).last(), Some(&2000));
        for divisor in [0, 1, 2, 3, 32, 128] {
            d.borrow_mut().fast[0] = divisor;
            assert_eq!(
                for_link(&mut link, control(pid)).rates_for(pid).last(),
                Some(&1000)
            );
            assert!(fast.set_fast(&mut link, 0, 2000).is_err());
        }
        d.borrow_mut().fast[0] = 8;
        d.borrow_mut().short_live_only = true;
        let stored = for_link(&mut link, control(pid));
        assert_eq!(stored.profile_polling_slot(), Some(1));
        assert_eq!(stored.rates_for(pid).last(), Some(&1000));
        assert!(fast.set_fast(&mut link, 1, 2000).is_err());
        d.borrow_mut().short_live_only = false;
        d.borrow_mut().receiver = Some((DOCK, false));
        let solo = for_link(&mut link, control(pid));
        assert!(fast.set_fast(&mut link, 0, 2000).is_err());
        d.borrow_mut().receiver = Some((DOCK, true));
        assert!(solo.set_fast(&mut link, 0, 2000).is_err());
        assert!(d.borrow().writes.is_empty());
        d.borrow_mut().firmware_on_live_write = Some([1, 0, 11, 0]);
        assert!(
            fast.change(&mut link, Value::Polling(1000), Value::Polling(2000))
                .is_err()
        );
        assert_eq!(d.borrow().writes, [(0, 4)]);
        assert_eq!(d.borrow().fast[..2], [4, 8]);
        Ok(())
    }

    #[test]
    fn shared_dock_limits_profile_review_and_smart_polling_to_live_capabilities() -> Result<()> {
        let pid = 0xcd;
        let (mut link, d) = fixture(
            pid,
            Device {
                slot: 2,
                receiver: Some((DOCK, true)),
                fast: [8; 6],
                firmware: [3, 0, 1, 0],
                ..Default::default()
            },
        );
        let settings = std::collections::BTreeMap::from([("Polling".into(), Value::Polling(2000))]);
        let review = |l: &mut Link| super::super::onboard_settings::review(l, 2, &settings);
        assert_eq!(review(&mut link)?.len(), 1);
        let fast = for_link(&mut link, control(pid)).observe_polling(&mut link)?;
        let mut session = Session::from_controls(link, vec![(fast, Value::Polling(1000))], Some(2));
        let config = Rule {
            pid,
            desktop: 1000,
            fullscreen: 2000,
        };
        // The receiver and high-speed selector can both answer even
        // when the named bank still carries the empty UUID.
        assert!(Guarded::start(&mut session, config).is_err());
        d.borrow_mut().identity = 1;
        let mut rule = Guarded::start(&mut session, config)?;
        assert!(d.borrow().writes.is_empty());
        let now = Instant::now();
        rule.tick(&mut session, Some(true), now)?;
        rule.tick(&mut session, Some(true), now + Duration::from_secs(4))?;
        rule.step(&mut session, Some(false))?;
        assert_eq!(d.borrow().writes, [(0, 4), (0, 8)]);
        d.borrow_mut().firmware = [0; 4];
        assert!(rule.step(&mut session, Some(true)).is_err());
        let plan = review(&mut session.0.as_mut().unwrap().0)?;
        assert_eq!(plan.len(), 0);
        assert_eq!(plan.skipped.len(), 1);
        assert_eq!(d.borrow().writes, [(0, 4), (0, 8)]);
        Ok(())
    }

    #[test]
    fn high_speed_requires_a_supported_mouse_receiver_and_firmware() {
        for (pid, required) in [
            (0xab, [2, 0, 2, 0]),
            (0xcd, [1, 0, 4, 0]),
            (0xd7, [1, 0, 4, 0]),
            (0xb00b, [1, 0, 0, 0]),
        ] {
            let standard = &PRODUCTS[&pid].controls;
            assert!(standard.iter().all(|c| !c.rates_for(pid).contains(&2000)));
            assert!(super::super::saved::accepts(
                pid,
                "Polling",
                Value::Polling(8000)
            ));
            for receiver in [0xa4, 0xb3, DOCK] {
                for version in [None, Some([0; 4]), Some([255; 4]), Some([0, 9, 9, 9])] {
                    let slow = paired_mouse(pid, receiver, false, version).unwrap();
                    assert_eq!(slow.rates_for(pid), [125, 500, 1000, 2000, 4000]);
                }
                let fast = paired_mouse(pid, receiver, false, Some(required)).unwrap();
                assert_eq!(fast.rates_for(pid), [125, 500, 1000, 2000, 4000, 8000]);
            }
            let shared = paired_mouse(pid, DOCK, true, Some(required)).unwrap();
            assert_eq!(shared.rates_for(pid), [125, 500, 1000]);
        }
        for (pid, receiver) in [
            (0xa8, DOCK),
            (0x9c, DOCK),
            (0xcd, 0xcf),
            (0xc1, 0xa4),
            (0xaa, 0xa4),
        ] {
            assert_eq!(paired_mouse(pid, receiver, false, Some([9; 4])), None);
        }
        assert!(!super::super::saved::accepts(
            0xa8,
            "Polling",
            Value::Polling(2000)
        ));
    }
    #[test]
    fn paired_mouse_verifies_live_and_selected_slot_separately() -> Result<()> {
        let pid = 0xcd;
        let device = Rc::new(RefCell::new(Device {
            slot: 3,
            receiver: Some((0xa4, false)),
            firmware: [1, 0, 4, 0],
            fast: [8; 6],
            ..Default::default()
        }));
        let mut link = Link {
            pid,
            io: Box::new(Wire(device.clone(), [0; 90])),
        };
        let standard = PRODUCTS[&pid]
            .controls
            .iter()
            .copied()
            .find(|c| matches!(c, Control::ProfilePolling(_)))
            .unwrap();
        let polling = for_link(&mut link, standard);
        let old = polling.read(&mut link)?;
        assert_eq!(old, Value::Polling(1000));
        device.borrow_mut().fast[0] = 0;
        assert_eq!(
            for_link(&mut link, standard).profile_polling_slot(),
            Some(3)
        );
        device.borrow_mut().fast[3] = 3;
        assert_eq!(for_link(&mut link, standard), standard);
        device.borrow_mut().fast[3] = 8;
        device.borrow_mut().fast[0] = 8;
        assert!(device.borrow().writes.is_empty());
        polling.change(&mut link, old, Value::Polling(8000))?;
        assert_eq!(device.borrow().writes, [(0, 1), (3, 1)]);
        device.borrow_mut().ignore_slot_write = true;
        assert!(
            polling
                .change(&mut link, Value::Polling(8000), old)
                .is_err()
        );
        assert_eq!(device.borrow().fast[3], 1);
        assert_eq!(device.borrow().fast[0], 1);
        assert_eq!(device.borrow().writes.last(), Some(&(0, 1)));
        device.borrow_mut().external_rate_on_live_write = Some(4);
        assert!(
            polling
                .change(&mut link, Value::Polling(8000), old)
                .is_err()
        );
        assert_eq!(device.borrow().fast[3], 4);
        assert_eq!(device.borrow().writes.last(), Some(&(0, 8)));
        device.borrow_mut().receiver = Some((DOCK, true));
        assert!(
            polling
                .change(&mut link, old, Value::Polling(4000))
                .is_err()
        );
        assert_eq!(device.borrow().writes.len(), 6);
        device.borrow_mut().receiver = Some((0xcf, false));
        assert_eq!(for_link(&mut link, standard), standard);
        link.pid = 0xc1;
        let direct = PRODUCTS[&link.pid]
            .controls
            .iter()
            .copied()
            .find(|c| matches!(c, Control::FastPolling { .. }))
            .unwrap();
        assert!(matches!(
            for_link(&mut link, direct),
            Control::ProfilePolling(_)
        ));
        device.borrow_mut().receiver = None;
        device.borrow_mut().firmware = [1, 10, 5, 0];
        assert_eq!(for_link(&mut link, direct), direct);
        Ok(())
    }

    #[test]
    fn paired_mouse_switcher_only_changes_live_and_profile_review_respects_reconnection()
    -> Result<()> {
        let pid = 0xcd;
        let d = Rc::new(RefCell::new(Device {
            slot: 2,
            receiver: Some((0xb3, false)),
            firmware: [1, 0, 4, 0],
            fast: [8; 6],
            ..Default::default()
        }));
        let mut link = Link {
            pid,
            io: Box::new(Wire(d.clone(), [0; 90])),
        };
        let settings = std::collections::BTreeMap::from([("Polling".into(), Value::Polling(8000))]);
        let review = |l: &mut Link| super::super::onboard_settings::review(l, 2, &settings);
        assert_eq!(review(&mut link)?.len(), 1);
        assert!(d.borrow().writes.is_empty());
        let control = paired_mouse(pid, 0xb3, false, Some(d.borrow().firmware)).unwrap();
        let mut session =
            Session::from_controls(link, vec![(control, Value::Polling(1000))], Some(2));
        let mut switcher = Switcher::start(
            &mut session,
            Rule {
                pid,
                desktop: 1000,
                fullscreen: 8000,
            },
        )?;
        switcher.update(&mut session, Some(true))?;
        switcher.update(&mut session, Some(false))?;
        assert_eq!(d.borrow().writes, [(0, 1), (0, 8)]);
        // A refreshed session can point the same PID/slot at a different
        // master. The original rule must not follow it, even at equal Hz.
        for receiver in [Some((DOCK, false)), Some((HYPERPOLLING, true)), None] {
            d.borrow_mut().receiver = receiver;
            assert!(switcher.update(&mut session, Some(true)).is_err());
            assert_eq!(d.borrow().writes.len(), 2);
        }
        d.borrow_mut().receiver = None;
        let plan = review(&mut session.0.as_mut().unwrap().0)?;
        assert_eq!(plan.len(), 0);
        assert_eq!(plan.skipped.len(), 1);
        Ok(())
    }
    fn setup() -> Result<(Session, Guarded, Rc<RefCell<Device>>)> {
        let (mut s, device) = profile_fixture(0xcc, false)?;
        let p = Guarded::start(
            &mut s,
            Rule {
                pid: 0xcc,
                desktop: 1000,
                fullscreen: 500,
            },
        )?;
        Ok((s, p, device))
    }

    fn profile_fixture(pid: u16, short_mode: bool) -> Result<(Session, Rc<RefCell<Device>>)> {
        let device = Rc::new(RefCell::new(Device {
            slot: 2,
            identity: 1,
            divisor: 1,
            short_mode,
            ..Default::default()
        }));
        let mut l = Link {
            pid,
            io: Box::new(Wire(device.clone(), [0; 90])),
        };
        let profile = PRODUCTS[&pid]
            .controls
            .iter()
            .find_map(|c| match c {
                Control::ProfilePolling(p) => Some(*p),
                _ => None,
            })
            .unwrap();
        let control = Control::ProfilePolling(profile.bind(&mut l)?);
        let s = Session::from_controls(l, vec![(control, Value::Polling(1000))], Some(2));
        Ok((s, device))
    }

    #[test]
    fn an_empty_identifier_cannot_arm_a_named_automatic_rule() -> Result<()> {
        let (mut session, device) = profile_fixture(0xcc, false)?;
        device.borrow_mut().identity = 0;
        assert!(
            Guarded::start(
                &mut session,
                Rule {
                    pid: 0xcc,
                    desktop: 1000,
                    fullscreen: 500
                }
            )
            .is_err()
        );
        assert!(device.borrow().writes.is_empty());
        Ok(())
    }

    #[test]
    fn manual_rate_rejects_a_replaced_bank_at_the_same_index_and_rate() -> Result<()> {
        let pid = 0x02b3;
        let (mut session, device) = profile_fixture(pid, true)?;
        let key = session.observed_key().context("No reviewable slot")?;
        let change = super::super::Change {
            pid,
            control: session.0.as_ref().unwrap().1[0].0,
            previous: Value::Polling(1000),
            next: Value::Polling(500),
        };
        assert!(session.apply_manual_rate(change, None).is_err());
        device.borrow_mut().identity = 2;
        let stale = session.apply_manual_rate(change, Some(&key)).unwrap_err();
        assert!(!stale.is::<UnconfirmedRate>());
        assert!(device.borrow().writes.is_empty());
        let replacement = session.observed_key().context("No replacement slot")?;
        assert_ne!(replacement, key);
        // A matching new value on another bank cannot confirm the old edit.
        let already_set = super::super::Change {
            next: change.previous,
            ..change
        };
        assert!(
            session
                .confirm_manual_rate(already_set, Some(&key))
                .is_err()
        );
        assert!(
            session
                .confirm_manual_rate(change, Some(&replacement))
                .is_err()
        );
        session.confirm_manual_rate(already_set, Some(&replacement))?;
        session.apply_manual_rate(change, Some(&replacement))?;
        assert_eq!(device.borrow().writes, [(2, 2)]);
        Ok(())
    }

    #[test]
    fn manual_profile_rate_retains_the_reviewed_header_across_the_last_read() -> Result<()> {
        let pid = 0x02b3;
        let (mut session, device) = profile_fixture(pid, true)?;
        let (link, rows) = session.0.as_mut().unwrap();
        let key = onboard::polling_key(link, 2)?;
        let change = super::super::Change {
            pid,
            control: rows[0].0,
            previous: Value::Polling(1000),
            next: Value::Polling(500),
        };
        device.borrow_mut().replace_on_rate_read = Some((2, 0));
        let error = session.apply_manual_rate(change, Some(&key)).unwrap_err();
        assert!(!error.is::<UnconfirmedRate>());
        assert_eq!(device.borrow().identity, 2);
        assert!(device.borrow().writes.is_empty());
        assert_eq!(device.borrow().mode_queries, 0);
        Ok(())
    }

    #[test]
    fn a_replacement_during_manual_rate_storage_stops_the_next_set() -> Result<()> {
        let pid = 0xcd;
        for after in [0, 1, 2] {
            let (mut link, device) = fixture(
                pid,
                Device {
                    receiver: Some((0xa4, false)),
                    slot: 3,
                    identity: 1,
                    ignore_slot_write: after == 2,
                    ..bundle([9; 4], MOUSE)
                },
            );
            let control = for_link(&mut link, control(pid)).observe_polling(&mut link)?;
            let previous = control.read(&mut link)?;
            let key = onboard::polling_key(&mut link, 3)?;
            let mut session = Session::from_controls(link, vec![(control, previous)], Some(3));
            let change = super::super::Change {
                pid,
                control,
                previous,
                next: Value::Polling(4000),
            };
            device.borrow_mut().replace_on_rate_read = Some((3, after));
            let error = session.apply_manual_rate(change, Some(&key)).unwrap_err();
            assert_eq!(error.is::<UnconfirmedRate>(), after > 0);
            let d = device.borrow();
            assert_eq!(d.identity, 2);
            assert_eq!(d.writes, [(0, 2), (3, 2)][..after]);
            assert_eq!(d.mode_queries, 0);
        }
        Ok(())
    }

    #[test]
    fn manual_rate_distinguishes_a_lost_ack_from_an_external_change() -> Result<()> {
        for lost in [false, true] {
            let (mut session, device) = profile_fixture(0x02b3, true)?;
            let key = session.observed_key().unwrap();
            let change = super::super::Change {
                pid: 0x02b3,
                control: session.0.as_ref().unwrap().1[0].0,
                previous: Value::Polling(1000),
                next: Value::Polling(500),
            };
            if lost {
                device.borrow_mut().missing_ack = Some(key.id);
            } else {
                device.borrow_mut().divisor = 2;
            }
            let error = session.apply_manual_rate(change, Some(&key)).unwrap_err();
            assert_eq!(error.is::<UnconfirmedRate>(), lost);
            assert_eq!(device.borrow().writes.len(), usize::from(lost));
            assert_eq!(device.borrow().divisor, 2);
        }
        Ok(())
    }

    #[test]
    fn manual_rate_on_an_unbanked_mouse_keeps_the_ordinary_write() -> Result<()> {
        let (mut session, policy, device) = ordinary_switcher()?;
        let pid = policy.status().rule.pid;
        policy.finish(&mut session)?;
        let change = super::super::Change {
            pid,
            control: control(pid),
            previous: Value::Polling(1000),
            next: Value::Polling(500),
        };
        let unrelated = crate::model::Slot::named(1, "Other");
        assert!(session.apply_manual_rate(change, Some(&unrelated)).is_err());
        assert!(device.borrow().writes.is_empty());
        session.apply_manual_rate(change, None)?;
        assert_eq!(device.borrow().standard_writes, [(0xff, 2)]);
        Ok(())
    }

    #[test]
    fn smart_polling_rejects_a_replaced_bank_even_at_the_same_index_and_rate() -> Result<()> {
        let pid = 0x2b3;
        let (mut session, device) = profile_fixture(pid, true)?;
        let rule = Rule {
            pid,
            desktop: 1000,
            fullscreen: 500,
        };
        // Inspect delivers this exact key to the UI on a CatalogSlot event.
        let original = session.observed_key().context("No reviewable slot")?;
        assert_eq!(device.borrow().mode_queries, 1);
        Guarded::start_reviewed(&mut session, rule, Some(&original))?;
        device.borrow_mut().identity = 2;
        assert!(Guarded::start_reviewed(&mut session, rule, Some(&original)).is_err());
        assert!(Guarded::start_reviewed(&mut session, rule, None).is_err());
        assert!(device.borrow().writes.is_empty());
        assert_eq!(device.borrow().mode_queries, 1);
        Ok(())
    }

    fn wireless_keyboard() -> (Session, Rc<RefCell<Device>>) {
        let pid = 0x2b4;
        let (link, device) = fixture(
            pid,
            Device {
                slot: 2,
                identity: 1,
                fast: [8; 6],
                short_mode: true,
                ..Default::default()
            },
        );
        (
            Session::from_controls(link, vec![(control(pid), Value::Polling(1000))], Some(2)),
            device,
        )
    }

    #[test]
    fn automatic_rates_recheck_the_reviewed_bank_after_the_last_rate_read() -> Result<()> {
        for (pid, selector) in [(0xcc, 2), (0x2b3, 2), (0x2b4, 0)] {
            for restoring in [false, true] {
                let (mut session, device) = if pid == 0x2b4 {
                    wireless_keyboard()
                } else {
                    profile_fixture(pid, pid != 0xcc)?
                };
                let rule = Rule {
                    pid,
                    desktop: 1000,
                    fullscreen: if pid == 0x2b4 { 4000 } else { 500 },
                };
                let mut policy = Guarded::start(&mut session, rule)?;
                if restoring {
                    policy.step(&mut session, Some(true))?;
                }
                let baseline = device.borrow().writes.clone();
                device.borrow_mut().replace_on_rate_read = Some((selector, baseline.len()));
                if restoring {
                    assert!(policy.finish(&mut session).is_err());
                } else {
                    assert!(policy.step(&mut session, Some(true)).is_err());
                }
                let d = device.borrow();
                assert_eq!(d.identity, 2);
                assert_eq!(d.writes, baseline, "{pid:04X}, restoring={restoring}");
                assert_eq!(d.mode_queries != 0, pid == 0xcc);
            }
        }
        Ok(())
    }

    #[test]
    fn automatic_storage_rechecks_the_reviewed_bank_before_saving() -> Result<()> {
        for activating in [false, true] {
            let (mut session, device) = wireless_keyboard();
            let rule = Rule {
                pid: 0x2b4,
                desktop: 1000,
                fullscreen: 4000,
            };
            let desired = Rule {
                desktop: 2000,
                ..rule
            };
            let mut policy = Guarded::start(&mut session, rule)?;
            let key = onboard::polling_key(&mut session.0.as_mut().unwrap().0, 2)?;
            device.borrow_mut().replace_on_rate_read = Some((2, 0));
            if activating {
                // First verify the editor reading, then replace the bank
                // during the separate stored-selector preflight.
                device.borrow_mut().skip_rate_reads = 1;
                assert!(Guarded::activate(&mut session, desired, true, true, Some(&key)).is_err());
            } else {
                assert!(policy.revise(&mut session, desired, false).is_err());
            }
            let d = device.borrow();
            assert_eq!(d.identity, 2);
            assert!(
                d.writes.is_empty(),
                "activating={activating}: {:?}",
                d.writes
            );
            assert_eq!(d.mode_queries, 0);
        }
        Ok(())
    }

    #[test]
    fn revising_a_rule_keeps_a_live_change_made_during_storage_checks() -> Result<()> {
        let (mut session, device) = wireless_keyboard();
        let rule = Rule {
            pid: 0x2b4,
            desktop: 1000,
            fullscreen: 4000,
        };
        let mut policy = Guarded::start(&mut session, rule)?;
        device.borrow_mut().external_live_on_saved_read = Some((0, 2));
        assert!(
            policy
                .revise(
                    &mut session,
                    Rule {
                        desktop: 2000,
                        ..rule
                    },
                    false
                )
                .is_err()
        );
        let d = device.borrow();
        assert_eq!(d.fast[0], 2);
        assert!(d.writes.is_empty());
        Ok(())
    }

    #[test]
    fn software_profile_polling_uses_normal_control_without_mode_query() -> Result<()> {
        let pid = 0x02b3; // BlackWidow V4 Pro 75%, wired
        assert!(PRODUCTS[&pid].software_switching());
        let (mut session, device) = profile_fixture(pid, true)?;
        let rule = Rule {
            pid,
            desktop: 1000,
            fullscreen: 500,
        };
        assert!(
            Guarded::start(
                &mut session,
                Rule {
                    fullscreen: 2000,
                    ..rule
                }
            )
            .is_err()
        );
        assert!(device.borrow().writes.is_empty());
        let mut policy = Guarded::start(&mut session, rule)?;
        assert!(policy.step(&mut session, Some(true))?);
        policy.finish(&mut session)?;
        assert_eq!(device.borrow().writes, [(2, 2), (2, 1)]);
        assert_eq!(device.borrow().mode_queries, 0);

        // Compare to the actual manual control, not a second implementation.
        let (link, readings) = session.0.as_mut().unwrap();
        let control = readings[0].0;
        control.change(link, Value::Polling(1000), Value::Polling(500))?;
        control.change(link, Value::Polling(500), Value::Polling(1000))?;
        assert_eq!(device.borrow().writes, [(2, 2), (2, 1), (2, 2), (2, 1)]);
        assert_eq!(device.borrow().mode_queries, 0);
        Ok(())
    }

    #[test]
    fn wireless_blackwidow_overrides_only_the_verified_live_rate() -> Result<()> {
        let pid = 0x02b4;
        assert!(PRODUCTS[&pid].software_switching());
        for mismatch in 0..3 {
            let (mut session, device) = wireless_keyboard();
            let rule = Rule {
                pid,
                desktop: 1000,
                fullscreen: 4000,
            };
            assert!(
                Guarded::start(
                    &mut session,
                    Rule {
                        fullscreen: 8000,
                        ..rule
                    }
                )
                .is_err()
            );
            let mut policy = Guarded::start(&mut session, rule)?;
            assert!(device.borrow().writes.is_empty());
            if mismatch != 0 {
                if mismatch == 1 {
                    device.borrow_mut().fast[2] = 16;
                } else {
                    device.borrow_mut().identity = 2;
                }
                assert!(policy.step(&mut session, Some(true)).is_err());
                assert!(device.borrow().writes.is_empty());
            } else {
                assert!(policy.step(&mut session, Some(true))?);
                policy.finish(&mut session)?;
                assert_eq!(device.borrow().writes, [(0, 2), (0, 8)]);
                assert_eq!(device.borrow().fast[2], 8);
            }
            assert_eq!(device.borrow().mode_queries, 0);
        }
        Ok(())
    }

    #[test]
    fn keyboard_already_at_desktop_keeps_smart_polling_armed() -> Result<()> {
        let (mut session, device) = wireless_keyboard();
        let rule = Rule {
            pid: 0x2b4,
            desktop: 1000,
            fullscreen: 4000,
        };
        let mut policy = Guarded::start(&mut session, rule)?;
        assert!(policy.step(&mut session, Some(true))?);
        // Firmware reloads the saved rate before the software restore.
        device.borrow_mut().fast[0] = 8;
        let now = Instant::now();
        assert!(!policy.tick(&mut session, Some(false), now)?);
        assert!(policy.tick(&mut session, Some(false), now + STORED_FOCUS_DELAY)?);
        assert_eq!(policy.status().rate, Some(1000));
        assert_eq!(device.borrow().writes, [(0, 2)]);
        let now = now + STORED_FOCUS_DELAY;
        assert!(!policy.tick(&mut session, Some(true), now)?);
        assert!(policy.tick(&mut session, Some(true), now + STORED_FOCUS_DELAY)?);
        assert_eq!(policy.status().rate, Some(4000));
        assert!(policy.step(&mut session, Some(false))?);
        assert_eq!(policy.status().rate, Some(1000));
        assert_eq!(device.borrow().writes, [(0, 2), (0, 2), (0, 8)]);
        assert_eq!(device.borrow().fast[2], 8);
        Ok(())
    }

    #[test]
    fn keyboard_desktop_return_does_not_accept_unrelated_device_changes() -> Result<()> {
        for changed in 0..3 {
            let (mut session, device) = wireless_keyboard();
            let rule = Rule {
                pid: 0x2b4,
                desktop: 1000,
                fullscreen: 4000,
            };
            let mut policy = Guarded::start(&mut session, rule)?;
            policy.step(&mut session, Some(true))?;
            {
                let mut d = device.borrow_mut();
                d.fast[0] = 8;
                match changed {
                    0 => d.fast[0] = 4,  // Unexpected live rate.
                    1 => d.fast[2] = 4,  // Changed saved rate.
                    _ => d.identity = 2, // Replacement profile.
                }
            }
            assert!(policy.step(&mut session, Some(false)).is_err());
            assert_eq!(device.borrow().writes, [(0, 2)]);
        }
        Ok(())
    }

    #[test]
    fn inspection_of_a_keyboard_override_expects_the_stored_desktop_rate() -> Result<()> {
        let pid = 0x2b4;
        let (link, device) = fixture(
            pid,
            Device {
                slot: 2,
                identity: 1,
                fast: [8; 6],
                ..Default::default()
            },
        );
        let mut session =
            Session::from_controls(link, vec![(control(pid), Value::Polling(1000))], Some(2));
        let mut policy = Guarded::start(
            &mut session,
            Rule {
                pid,
                desktop: 1000,
                fullscreen: 4000,
            },
        )?;
        policy.step(&mut session, Some(true))?;
        let key = session.observed_key().unwrap();
        let no_io = device.borrow();
        assert_eq!(policy.status().rate, Some(4000));
        assert!(policy.status().live_selector);
        assert!(!control(pid).reads_live_polling(pid));
        policy.check_inspection(&session, Some(&key))?;
        session.0.as_mut().unwrap().1[0].1 = Value::Polling(4000);
        assert!(policy.check_inspection(&session, Some(&key)).is_err());
        assert_eq!(no_io.writes, [(0, 2)]);
        Ok(())
    }

    #[test]
    fn wireless_blackwidow_desktop_edit_only_stores_the_explicit_choice() -> Result<()> {
        let pid = 0x2b4;
        let (mut session, device) = wireless_keyboard();
        let original = Rule {
            pid,
            desktop: 1000,
            fullscreen: 4000,
        };
        let mut policy = Guarded::start(&mut session, original)?;
        policy.step(&mut session, Some(true))?;
        let changed = Rule {
            desktop: 2000,
            ..original
        };
        policy.revise(&mut session, changed, true)?;
        assert_eq!(policy.status().rate, Some(4000));
        assert_eq!(device.borrow().writes, [(0, 2), (2, 4)]);
        policy.finish(&mut session)?;
        assert_eq!(device.borrow().writes, [(0, 2), (2, 4), (0, 4)]);
        assert_eq!(device.borrow().mode_queries, 0);
        assert_eq!(session.0.as_ref().unwrap().1[0].1, Value::Polling(2000));
        Ok(())
    }

    #[test]
    fn profile_activation_software_handover_uses_only_the_fullscreen_target() -> Result<()> {
        let pid = 0x2b4;
        let (mut session, device) = wireless_keyboard();
        let key = onboard::polling_key(&mut session.0.as_mut().unwrap().0, 2)?;
        let mut old = Guarded::start(
            &mut session,
            Rule {
                pid,
                desktop: 1000,
                fullscreen: 4000,
            },
        )?;
        old.step(&mut session, Some(true))?;
        old.verify_handover(&mut session)?;
        let next = Rule {
            pid,
            desktop: 500,
            fullscreen: 2000,
        };
        // The rule by itself does not approve a different saved selector.
        // Its last read-only check fails inside step, before the live SET.
        let mut previous = Some(old);
        assert!(
            Guarded::handover(&mut session, next, true, false, Some(&key), &mut previous).is_err()
        );
        assert_eq!(previous.as_ref().unwrap().status().rate, Some(4000));
        assert_eq!(device.borrow().writes, [(0, 2)]);
        let policy = Guarded::handover(&mut session, next, true, true, Some(&key), &mut previous)?;
        assert!(previous.is_none());
        assert_eq!(policy.status().rate, Some(2000));
        assert_eq!(device.borrow().writes, [(0, 2), (2, 16), (0, 4)]);
        policy.verify_handover(&mut session)?;
        let same = Guarded::activate(&mut session, next, true, true, Some(&key))?;
        assert_eq!(same.status().rate, Some(2000));
        assert_eq!(device.borrow().writes, [(0, 2), (2, 16), (0, 4)]);
        // Turning off Smart Polling via the next profile applies its
        // approved ordinary rate even while the game is foreground.
        let off = Rule {
            pid,
            desktop: 1000,
            fullscreen: 1000,
        };
        Guarded::activate(&mut session, off, true, true, Some(&key))?;
        assert_eq!(
            device.borrow().writes,
            [(0, 2), (2, 16), (0, 4), (2, 8), (0, 8)]
        );
        assert_eq!(device.borrow().mode_queries, 0);
        Ok(())
    }

    #[test]
    fn profile_activation_native_preserves_live_override_and_saves_only_needed_rate() -> Result<()>
    {
        let pid = 0xc1;
        let (mut link, device) = fixture(pid, bundle([1, 10, 5, 0], MOUSE));
        let reading = read_mouse(&mut link).context("Missing polling reading")?;
        let mut session = Session::from_controls(link, vec![reading], None);
        let original = Rule {
            pid,
            desktop: 1000,
            fullscreen: 4000,
        };
        let mut old = Guarded::start(&mut session, original)?;
        old.step(&mut session, Some(true))?;
        old.verify_handover(&mut session)?;
        let next = Rule {
            pid,
            desktop: 4000,
            fullscreen: 2000,
        };
        let policy = Guarded::activate(&mut session, next, true, true, None)?;
        assert_eq!(policy.status().rate, Some(2000));
        assert_eq!(device.borrow().writes, [(0, 2), (1, 2), (0, 4)]);
        assert_eq!(device.borrow().fast[..2], [4, 2]);
        let same = Guarded::activate(&mut session, next, true, true, None)?;
        assert_eq!(same.status().rate, Some(2000));
        assert_eq!(device.borrow().writes, [(0, 2), (1, 2), (0, 4)]);
        device.borrow_mut().fast[1] = 8; // External saved-rate edit.
        assert!(same.verify_handover(&mut session).is_err());
        assert_eq!(device.borrow().writes, [(0, 2), (1, 2), (0, 4)]);
        Ok(())
    }

    #[test]
    fn profile_activation_rejects_replaced_slot_before_writing() -> Result<()> {
        let pid = 0x2b4;
        let (mut session, device) = wireless_keyboard();
        let key = onboard::polling_key(&mut session.0.as_mut().unwrap().0, 2)?;
        device.borrow_mut().identity = 2;
        assert!(
            Guarded::activate(
                &mut session,
                Rule {
                    pid,
                    desktop: 1000,
                    fullscreen: 4000,
                },
                true,
                true,
                Some(&key)
            )
            .is_err()
        );
        assert!(device.borrow().writes.is_empty());
        Ok(())
    }

    #[test]
    fn software_profile_replacement_rejects_without_writing() -> Result<()> {
        let pid = 0x02b3;
        let (mut session, device) = profile_fixture(pid, true)?;
        let mut policy = Guarded::start(
            &mut session,
            Rule {
                pid,
                desktop: 1000,
                fullscreen: 500,
            },
        )?;
        device.borrow_mut().identity = 2;
        assert!(policy.step(&mut session, Some(true)).is_err());
        assert!(device.borrow().writes.is_empty());
        assert_eq!(device.borrow().mode_queries, 0);
        Ok(())
    }

    #[test]
    fn native_profile_polling_still_requires_device_mode() -> Result<()> {
        let pid = 0xcc;
        assert!(PRODUCTS[&pid].native_switching());
        let (mut session, device) = profile_fixture(pid, true)?;
        assert!(
            Guarded::start(
                &mut session,
                Rule {
                    pid,
                    desktop: 1000,
                    fullscreen: 500,
                }
            )
            .is_err()
        );
        assert!(device.borrow().mode_queries > 0);
        assert!(device.borrow().writes.is_empty());
        Ok(())
    }
    #[test]
    fn profile_switch_pauses_and_resumes_an_approved_rate() -> Result<()> {
        let (mut s, mut p, d) = setup()?;
        assert!(p.step(&mut s, Some(true))?);
        d.borrow_mut().slot = 1;
        assert_eq!(s.physical_switch(), Some((0xcc, 1)));
        assert!(p.step(&mut s, Some(false))?);
        assert_eq!(p.status().rate, None);
        assert!(!p.step(&mut s, Some(true))?);
        d.borrow_mut().slot = 2;
        assert_eq!(s.physical_switch(), Some((0xcc, 2)));
        assert!(p.step(&mut s, Some(false))?);
        assert_eq!(p.status().rate, Some(1000));
        assert!(p.step(&mut s, Some(true))?);
        p.finish(&mut s)?;
        assert_eq!(d.borrow().writes, [(2, 2), (2, 1), (2, 2), (2, 1)]);
        Ok(())
    }

    #[test]
    fn keyboard_resume_checks_live_rate_even_if_the_profile_reads_desktop() -> Result<()> {
        let pid = 0x26b;
        assert!(PRODUCTS[&pid].software_switching());
        let (link, d) = fixture(
            pid,
            Device {
                slot: 1,
                fast: [8; 6],
                lag: true,
                ..Device::default()
            },
        );
        let mut session =
            Session::from_controls(link, vec![(control(pid), Value::Polling(1000))], Some(1));
        let mut rule = Guarded::start(
            &mut session,
            Rule {
                pid,
                desktop: 1000,
                fullscreen: 8000,
            },
        )?;
        rule.step(&mut session, Some(true))?;
        assert_eq!(d.borrow().fast[..3], [1, 8, 8]);
        assert_eq!(d.borrow().writes, [(0, 1)]);
        d.borrow_mut().slot = 2;
        assert_eq!(session.physical_switch(), Some((pid, 2)));
        rule.step(&mut session, Some(false))?;
        assert_eq!(rule.status().rate, None);
        assert_eq!(d.borrow().writes, [(0, 1)]);
        assert_eq!(d.borrow().fast[..3], [1, 8, 8]);
        d.borrow_mut().slot = 1;
        assert_eq!(session.physical_switch(), Some((pid, 1)));
        rule.step(&mut session, Some(false))?;
        assert_eq!(rule.status().rate, Some(1000));
        assert_eq!(d.borrow().writes, [(0, 1), (0, 8)]);
        assert_eq!(d.borrow().fast[..3], [8, 8, 8]);
        assert_eq!(d.borrow().mode_queries, 0);
        Ok(())
    }
    #[test]
    fn replaced_profile_or_external_rate_does_not_inherit_a_rule() -> Result<()> {
        for identity in [false, true] {
            let (mut s, mut p, d) = setup()?;
            if identity {
                d.borrow_mut().identity = 2;
            } else {
                d.borrow_mut().divisor = 8;
            }
            assert!(p.step(&mut s, Some(true)).is_err());
            assert!(d.borrow().writes.is_empty());
        }
        Ok(())
    }
}
