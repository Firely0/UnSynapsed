//! Device-wide low battery thresholds and sleep timers.
//! Synapse profile timeouts are minutes unless the product uses the short
//! discrete timer. The 07:03 hardware payload is always a big-endian second count.
use super::{Control, Link, PRODUCTS, Value};
use crate::model::{BASE, MOUSE};
use anyhow::{Context, Result, ensure};

/// A mouse can share lowPowerMode and powerSavingValue between its cable
/// and receiver. The desktop and wireless polling rates are independent.
pub fn shared_power(p: &super::Product, key: &str, v: Value) -> bool {
    p.family == "Mouse"
        && matches!(p.variant, "Main" | "Receiver")
        && p.controls.iter().copied().any(|c| {
            matches!(
                (c, v),
                (Control::Threshold(_), Value::Threshold(_)) | (Control::Sleep(_), Value::Sleep(_))
            ) && c.label() == key
                && super::saved::compatible(p.pid, v, v, c)
        })
}

/// Discharge compensation for a replaceable AA cell. The displayed
/// order is different from the firmware's curve indices.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[repr(u8)]
pub enum Chemistry {
    Alkaline = 0,
    NickelMetalHydride = 1,
    Lithium = 2,
}
impl Chemistry {
    pub const OPTIONS: [Self; 3] = [Self::Alkaline, Self::Lithium, Self::NickelMetalHydride];
    pub fn from_curve(n: u8) -> Option<Self> {
        Self::OPTIONS.into_iter().find(|kind| *kind as u8 == n)
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Alkaline => "Alkaline",
            Self::Lithium => "Lithium",
            Self::NickelMetalHydride => "Rechargeable NiMH",
        }
    }
}

pub const SHORT_TIMEOUTS: [u16; 6] = [15, 30, 60, 120, 300, 600];
pub const CLIO_X_TIMEOUTS: [u16; 5] = [1200, 1800, 2400, 3000, 3600];

pub fn clio(pid: u16) -> bool {
    matches!(pid, 0x570 | 0x5a2)
}

/// protocolAudio and MXIC store zero instead of a separate enable bit.
pub fn zero_disables(pid: u16) -> bool {
    matches!(
        pid,
        0x539
            | 0x53a
            | 0x53b
            | 0x53c
            | 0x555
            | 0x583
            | 0x584
            | 0x565
            | 0x567
            | 0x568
            | 0x56b
            | 0x56c
            | 0x56e
            | 0x574
            | 0x576
            | 0x577
            | 0x579
            | 0x57a
            | 0x587
            | 0x588
            | 0xa4e
            | 0xa51
            | 0xa55
            | 0xa58
            | 0x101b
            | 0x101c
            | 0x101e
    )
}
/// None means a continuous 15–60 minute slider.
pub fn silence_presets(pid: u16) -> Option<&'static [u16]> {
    Some(match pid {
        0x539..=0x53c | 0x555 | 0x583 | 0x584 | 0x565 | 0x56b | 0x56c | 0x56e | 0x570 => {
            return None;
        }
        0x548 | 0x54a | 0x55a | 0x55c | 0x55e | 0x5ab => &[900, 1800, 2700],
        0x567 | 0x568 => &[900, 1200, 1500, 1800, 2700, 3600],
        0x574 | 0xa61 | 0xa64 | 0xa68 | 0xa6c | 0xa81 => &[300, 900, 1800, 2700, 3600],
        0x5a2 | 0xf64 | 0xf66 | 0xf6d => &CLIO_X_TIMEOUTS,
        _ => &super::HEADSET_TIMEOUTS,
    })
}
pub fn valid_silence_timeout(pid: u16, seconds: u16) -> bool {
    if seconds == 0 {
        return zero_disables(pid);
    }
    if let Some(presets) = silence_presets(pid) {
        presets.contains(&seconds)
    } else {
        (900..=3600).contains(&seconds) && seconds.is_multiple_of(60)
    }
}

pub fn short_timeouts(pid: u16) -> bool {
    // Pro Click V2 Vertical and Pro Click V2 on cable, receiver and Bluetooth.
    matches!(pid, 0xc7..=0xc9 | 0xd0..=0xd2)
}

/// The product middleware's isBattery.yes.alwaysReadPowerSavingFromDevice
/// flag bypasses the local sleep timer at startup and when saving. Use the
/// model here, since a receiver and a cable can expose different USB IDs.
pub fn device_sleep_timer(model: u16) -> bool {
    matches!(
        model,
        0x0059
            | 0x0062
            | 0x0070
            | 0x0073
            | 0x0075
            | 0x007a
            | 0x007c
            | 0x0080
            | 0x0083
            | 0x0086
            | 0x008f
            | 0x0094
            | 0x009a
            | 0x009c
            | 0x009e
            | 0x00a5
            | 0x00a7
            | 0x00aa
            | 0x00af
            | 0x00b4
            | 0x00b6
            | 0x00b8
            | 0x00b9
            | 0x00be
            | 0x00c0
            | 0x00c2
            | 0x00c4
            | 0x00cc
            | 0x00d3
            | 0x00da
            | 0x00dd
            | 0x00de
            | 0x00e0
            | 0x00e2
            | 0x00e7
            | 0x00eb
            | 0x00ef
            | 0x0a22
            | 0xb005
            | 0xb007
            | 0xb00a
    )
}

pub fn valid_timeout(pid: u16, seconds: u16) -> bool {
    if short_timeouts(pid) {
        SHORT_TIMEOUTS.contains(&seconds)
    } else {
        (60..=900).contains(&seconds) && seconds.is_multiple_of(60)
    }
}

// Legacy FF devices (including both Naga Epic Chroma connections) expose
// a seconds counter. razer_chroma_misc_{get,set}_idle_time in OpenRazer's
// driver/razerchromacommon.c allows the entire 60..=900 range. The
// Synapse editor offers whole minutes. Keep that narrower SET grid.
pub(super) fn read_timeout(l: &mut Link, tx: u8) -> Result<Value> {
    let data = l.request(tx, 7, 0x83, 2, &[])?;
    let [hi, lo, padding @ ..] = data.as_slice() else {
        anyhow::bail!("Unsupported sleep timer (07/83 · {} B)", data.len())
    };
    let seconds = u16::from_be_bytes([*hi, *lo]);
    let legacy = tx == BASE
        && l.io.paired_receiver().is_none()
        && PRODUCTS
            .get(&l.pid)
            .is_some_and(|p| p.controls.contains(&Control::Sleep(BASE)));
    // A Naga Epic Chroma on its 003F dock returned 2A 30 (10,800 s).
    // Only display this out-of-range value after an identical second GET.
    // It is not a supported SET or an eligible profile value.
    let epic_idle = matches!(l.pid, 0x003e | 0x003f) && seconds == 10_800;
    let writable = valid_timeout(l.pid, seconds);
    ensure!(
        writable || (legacy && ((60..=900).contains(&seconds) || epic_idle)),
        "Unsupported sleep timer (07/83 · {seconds} s)"
    );
    if !padding.is_empty() || !writable {
        ensure!(
            legacy && padding.iter().all(|&b| b == 0) && l.request(tx, 7, 0x83, 2, &[])? == data,
            "Unsupported sleep timer (07/83 · {} B)",
            data.len()
        );
    }
    Ok(Value::Sleep(seconds))
}

pub fn sleep_seconds(pid: u16, n: u16) -> Option<u16> {
    let seconds = if short_timeouts(pid) {
        n
    } else {
        n.checked_mul(60)?
    };
    valid_timeout(pid, seconds).then_some(seconds)
}

/// GET and SET addresses for the device-wide critical battery level.
/// The direct USB addresses come from razermouse_driver.c. On a paired
/// master, Synapse's rzDevice25DualLinkMouse sends 07:81 and 07:01 to
/// the mouse endpoint. The high bits are reserved for other endpoints.
/// See apps.razer.com/synapse/products/{id}/mw/ for the mouse modules
/// 165/6120.58eea6c3e5ce30de94a2.js, 170/7846.831f7c185fc80f7085af.js,
/// 175/6259.186f1added26d01c782a.js, 204/7846.1f9981f0f85929024d1b.js
/// and 214/763.9b8932186d89b6a981bb.js.
pub(super) fn threshold_transactions(link: &Link, tx: u8) -> Result<(u8, u8)> {
    if let Some((receiver, _)) = link.io.paired_receiver() {
        if let Some([mouse, _]) = crate::pairing::fixed_children(receiver) {
            ensure!(link.pid == mouse && tx == 0, "Unsupported connection");
            return Ok((tx, tx));
        }
        if crate::pairing::original::host(receiver)
            && crate::pairing::supports(receiver, link.pid)
            && PRODUCTS
                .get(&link.pid)
                .is_some_and(|p| p.controls.contains(&Control::Threshold(tx)))
        {
            let tx = if crate::pairing::keyboard(link.pid) {
                0x9f
            } else {
                MOUSE
            };
            return Ok((tx, tx));
        }
        ensure!(
            crate::pairing::supports(receiver, link.pid)
                && PRODUCTS
                    .get(&link.pid)
                    .is_some_and(|p| p.controls.contains(&Control::Threshold(tx)))
                && (tx == MOUSE
                    || tx == BASE && matches!(link.pid, 0xa6 | 0xab | 0xb0 | 0xcd | 0xd7)),
            "Use the original receiver or cable for the battery threshold"
        );
        return Ok((MOUSE, MOUSE));
    }
    // Naga V2 HyperSpeed reads on 1F and writes on FF.
    Ok((tx, if link.pid == 0xb4 { BASE } else { tx }))
}

// These five rzDevice25 families (middleware listed above) send
// getCriticalLevel and setCriticalLevel through the *same* mouse endpoint
// with rotating low-five-bit transaction IDs, also on the original dongle.
// Some receivers time out on the older FF query (#15). Keep a working
// address and never switch paths between the preflight and verification.
#[derive(Clone, Copy)]
pub(super) enum ThresholdRoute {
    Registered(u8, u8),
    MouseCounter,
}

impl ThresholdRoute {
    pub(super) fn read(self, link: &mut Link) -> Result<Value> {
        let tx = match self {
            Self::Registered(get, _) => get,
            Self::MouseCounter => crate::link::fresh_transaction(),
        };
        match link.request(tx, 7, 0x81, 1, &[])?.as_slice() {
            &[v] if readable_threshold(link.pid, v) => Ok(Value::Threshold(v)),
            _ => anyhow::bail!("Unsupported battery threshold"),
        }
    }

    pub(super) fn write(self, link: &mut Link, level: u8) -> Result<()> {
        ensure!(
            writable_threshold(link.pid, level),
            "Unsupported battery threshold"
        );
        let tx = match self {
            Self::Registered(_, set) => set,
            Self::MouseCounter => crate::link::fresh_transaction(),
        };
        link.request(tx, 7, 1, 1, &[level])?;
        Ok(())
    }
}

pub(super) fn read_threshold(link: &mut Link, tx: u8) -> Result<(ThresholdRoute, Value)> {
    let (get, set) = threshold_transactions(link, tx)?;
    let route = ThresholdRoute::Registered(get, set);
    let error = match route.read(link) {
        Ok(value) => return Ok((route, value)),
        Err(e) => e,
    };
    let timed_out = error.is::<crate::link::NoMatchingReply>()
        || error
            .downcast_ref::<crate::link::DeviceStatus>()
            .and_then(|s| s.code_for(link.pid))
            == Some(4);
    if !timed_out
        || get != BASE
        || link.io.paired_receiver().is_some()
        || !PRODUCTS.get(&link.pid).is_some_and(|p| {
            matches!(p.model, 0xa5 | 0xaa | 0xaf | 0xcc | 0xd6)
                && p.controls.contains(&Control::Threshold(BASE))
                && p.controls.contains(&Control::Sleep(MOUSE))
        })
    {
        return Err(error);
    }
    let route = ThresholdRoute::MouseCounter;
    let value = route.read(link)?;
    ensure!(
        route.read(link)? == value && link.io.paired_receiver().is_none(),
        "Device setting changed. Read controls again"
    );
    Ok((route, value))
}

const RATE_WARNING: &str = "Low Power Mode requires a polling rate of 1,000 Hz or less.";
const RATE_UNKNOWN: &str =
    "Live polling rate unavailable. Wake the mouse and refresh before changing Low Power Mode.";

// The 5–100% mouse editor (e.g. 170/ui/static/js/main.6bc1822b.js)
// checks the current connection's polling rate. Determine whether the link
// can exceed 1 kHz independently of whether its polling GET succeeded.
pub fn threshold_polling<'a>(
    pid: u16,
    receiver: Option<(u16, bool)>,
    mut readings: impl Iterator<Item = (Control, &'a Value)>,
) -> Result<Option<Control>, &'static str> {
    let fast = match receiver {
        Some((rx, shared)) => {
            (super::polling::limit(pid, Some(rx), shared) > 1000
                || rx == crate::model::DOCK
                    && shared
                    && super::polling::shared_minimum(pid).is_some())
                && super::polling::paired_mouse(pid, rx, shared, None).is_some()
        }
        None => PRODUCTS.get(&pid).is_some_and(|p| {
            p.controls
                .iter()
                .any(|c| matches!(c, Control::FastPolling { max, .. } if *max > 1000))
        }),
    };
    if !fast || threshold_grid(pid) != Some((5, 100, 5)) {
        return Ok(None);
    }
    // Both 00:85 and live 00:C0 can establish this. Neither a stored
    // 00:C0 slot nor a fallback 00:8E profile GET establishes a live rate.
    match readings.find(|(c, _)| {
        matches!(c, Control::Polling(_) | Control::FastPolling { .. })
            && c.profile_polling_slot().is_none()
    }) {
        Some((control, Value::Polling(1..=1000))) => Ok(Some(control)),
        Some((_, Value::Polling(1001..))) => Err(RATE_WARNING),
        _ => Err(RATE_UNKNOWN),
    }
}

pub(super) fn check_threshold_rate(link: &mut Link, readings: &[(Control, Value)]) -> Result<()> {
    // A keyboard may have left the dock since the initial inventory. The
    // threshold GET rechecks the radio before we rely on its shared cap.
    if link.io.paired_receiver() == Some((crate::model::DOCK, true))
        && let Some((c, old)) = readings
            .iter()
            .find(|(c, _)| matches!(c, Control::Threshold(_)))
    {
        ensure!(
            c.read(link)? == *old,
            "Device setting changed. Read controls again"
        );
    }
    if let Some(control) = threshold_polling(
        link.pid,
        link.io.paired_receiver(),
        readings.iter().map(|(c, v)| (*c, v)),
    )
    .map_err(anyhow::Error::msg)?
    {
        ensure!(
            matches!(
                control.read(link).context(RATE_UNKNOWN)?,
                Value::Polling(1..=1000)
            ),
            RATE_WARNING
        );
    }
    Ok(())
}

// Synapse 2, Naga Epic Chroma, ManagePower.xml (SLIDER_POWER_FLASHSCROLL).
// This is a scroll-wheel warning, not a low-power operating mode.
pub fn wheel_warning(pid: u16) -> bool {
    matches!(pid, 0x003e | 0x003f)
}

/// Get the profile's percentage grid. A range in the settings registry does
/// not itself enable hardware access. Devices with no documented grid retain
/// the original limited raw-byte control.
pub fn threshold_grid(pid: u16) -> Option<(u8, u8, u8)> {
    if wheel_warning(pid) {
        return Some((5, 25, 5));
    }
    let model = PRODUCTS.get(&pid)?.model;
    let field = crate::panels::for_tab(model, "Power")
        .iter()
        .flat_map(|panel| &panel.fields)
        .find(|field| field.label == "Battery Threshold" && field.unit == "%")?;
    match (field.min, field.max, field.step) {
        (3, 10, 1) => Some((3, 10, 1)),
        (5, 100, 5) => Some((5, 100, 5)),
        _ => None,
    }
}

/// The middleware rounds up to a raw byte for SET and truncates on GET.
/// Rounding to nearest on SET turns a 25% threshold into 24% after a read.
pub fn threshold_raw(pid: u16, n: u16) -> Option<u8> {
    let (min, max, step) = threshold_grid(pid)?;
    let level = u8::try_from(n).ok()?;
    if !(min..=max).contains(&level) || !(level - min).is_multiple_of(step) {
        return None;
    }
    // Legacy counter endpoints are 0x0C (5%) and 0x3F (25%).
    // See razer_chroma_misc_set_low_battery_threshold in OpenRazer.
    let scaled = n * 255;
    Some(if wheel_warning(pid) {
        scaled / 100
    } else {
        scaled.div_ceil(100)
    } as u8)
}

pub fn threshold_percent(raw: u8) -> u8 {
    (u16::from(raw) * 100 / 255) as u8
}

pub fn threshold_percent_for(pid: u16, raw: u8) -> u8 {
    if wheel_warning(pid) {
        // A legacy byte is truncated on SET. Report the closest percent,
        // including values between the original five slider stops.
        ((u16::from(raw) * 100 + 127) / 255) as u8
    } else {
        threshold_percent(raw)
    }
}

pub fn readable_threshold(pid: u16, raw: u8) -> bool {
    match threshold_grid(pid) {
        Some((3, 10, 1)) => (7..=26).contains(&raw),
        Some((5, 25, 5)) | None => (12..=63).contains(&raw),
        // Accept pre-migration firmware values (5% was sometimes written as 12).
        Some(_) => raw >= 12,
    }
}

pub fn writable_threshold(pid: u16, raw: u8) -> bool {
    // Retain valid older profiles verbatim. Switching profiles must not
    // silently round an existing device value to a different slider stop.
    if wheel_warning(pid) || threshold_grid(pid).is_none() {
        return readable_threshold(pid, raw);
    }
    threshold_raw(pid, threshold_percent(raw).into()) == Some(raw)
}

/// Map a saved raw slider byte to the nearest supported threshold on load.
pub fn saved_threshold(pid: u16, raw: u8) -> Option<u8> {
    if writable_threshold(pid, raw) {
        return Some(raw);
    }
    if !(12..=63).contains(&raw) {
        return None;
    }
    let (min, max, step) = threshold_grid(pid)?;
    let percent = (u16::from(raw) * 100 + 127) / 255;
    if !(u16::from(min)..=u16::from(max)).contains(&percent) {
        return None;
    }
    let steps = (percent - u16::from(min) + u16::from(step) / 2) / u16::from(step);
    threshold_raw(pid, u16::from(min) + steps * u16::from(step))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{Change, Session, polling};
    use crate::link::Transport;
    use crate::pairing::{HYPERPOLLING, RECEIVERS, supports};
    use std::{cell::RefCell, rc::Rc};

    #[derive(Default)]
    struct Mouse {
        receiver: Option<u16>,
        shared: bool,
        unshare_on_read: bool,
        raw: u8,
        polling: u8,
        ignore: bool,
        lose_ack: bool,
        delayed: bool,
        pending: Option<u8>,
        base_status: Option<u8>,
        timers: std::collections::VecDeque<Vec<u8>>,
        last: Vec<u8>,
        packets: Rc<RefCell<Vec<[u8; 3]>>>,
    }
    impl Mouse {
        fn link(self, pid: u16) -> Link {
            Link {
                pid,
                io: Box::new(self),
            }
        }
    }
    impl Transport for Mouse {
        fn paired_receiver(&self) -> Option<(u16, bool)> {
            self.receiver.map(|pid| (pid, self.shared))
        }
        fn send(&mut self, b: &[u8; 90]) -> Result<()> {
            self.last = b.to_vec();
            match (b[1], b[5], b[6], b[7]) {
                (MOUSE, 1, 5, 0x84) => self.last[8] = 1,
                (MOUSE, 1, 0, 0x85) => self.last[8] = self.polling,
                (MOUSE, 1 | 2, 0, 0xc0) if b[8] == 0 => {
                    self.last[5] = 2;
                    self.last[9] = self.polling;
                }
                (BASE, 2, 7, 0x83) => {
                    assert_eq!(&b[8..10], &[0, 0]);
                    let bytes = self.timers.pop_front().expect("extra timer read");
                    self.last[5] = bytes.len() as u8;
                    self.last[8..8 + bytes.len()].copy_from_slice(&bytes);
                }
                (BASE, 2, 7, 3) => self.packets.borrow_mut().push([3, b[8], b[9]]),
                (tx, 1, 7, op @ (0x81 | 1)) => {
                    self.packets.borrow_mut().push([tx, op, b[8]]);
                    if op == 0x81 {
                        if tx == BASE && self.base_status.is_some() {
                            return Ok(());
                        }
                        if self.unshare_on_read {
                            self.shared = false;
                        }
                        self.last[8] = self.raw;
                        if let Some(raw) = self.pending.take() {
                            self.raw = raw;
                        }
                    } else if self.delayed {
                        self.pending = Some(b[8]);
                    } else if !self.ignore {
                        self.raw = b[8];
                    }
                }
                _ => panic!("Unexpected command {:?}", &b[..12]),
            }
            Ok(())
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            let mut b: [u8; 90] = self.last.as_slice().try_into()?;
            ensure!(!self.lose_ack || b[7] != 1, "Missing acknowledgement");
            b[0] = if (b[1], b[7]) == (BASE, 0x81) {
                self.base_status.unwrap_or(2)
            } else {
                2
            };
            b[88] = b[2..88].iter().fold(0, |a, v| a ^ v);
            Ok(b)
        }
    }

    #[test]
    fn threshold_always_verifies_the_byte_and_never_retries_the_write() {
        for (pid, get, set) in [
            (0xaa, BASE, BASE),
            (0xab, BASE, BASE),
            (0xb4, MOUSE, BASE),
            (0xb00b, MOUSE, MOUSE),
            (0x75, 0, 0),
        ] {
            for (ignore, lose_ack, delayed) in [
                (false, true, false),
                (true, true, false),
                (true, false, false),
                (false, true, true),
                (false, false, true),
            ] {
                // A stale 14 and the requested 13 both display 5%.
                let raw = if ignore && lose_ack { 14 } else { 77 };
                let mouse = Mouse {
                    raw,
                    ignore,
                    lose_ack,
                    delayed,
                    ..Default::default()
                };
                let packets = mouse.packets.clone();
                let c = Control::Threshold(get);
                assert!(PRODUCTS[&pid].controls.contains(&c));
                let result = c.change(
                    &mut mouse.link(pid),
                    Value::Threshold(raw),
                    Value::Threshold(13),
                );
                assert_eq!(result.is_ok(), !ignore, "{pid:04X} {result:?}");
                let mut expected = vec![[get, 0x81, 0], [set, 1, 13], [get, 0x81, 0]];
                if ignore {
                    expected.extend([[get, 0x81, 0]; 2]);
                } else if delayed {
                    expected.push([get, 0x81, 0]);
                }
                assert_eq!(*packets.borrow(), expected);
            }
        }
        for (actual, target) in [(0, 13), (64, 13), (77, 12), (77, 14)] {
            let mouse = Mouse {
                raw: actual,
                ..Default::default()
            };
            let packets = mouse.packets.clone();
            assert!(
                Control::Threshold(BASE)
                    .change(
                        &mut mouse.link(0xaa),
                        Value::Threshold(77),
                        Value::Threshold(target)
                    )
                    .is_err()
            );
            assert_eq!(*packets.borrow(), [[BASE, 0x81, 0]]);
        }
    }

    #[test]
    fn direct_threshold_timeout_requires_two_matching_mouse_reads_and_one_write() {
        let control = Control::Threshold(BASE);
        for pid in [0xa5, 0xa6, 0xaa, 0xab, 0xaf, 0xb0, 0xcc, 0xcd, 0xd6, 0xd7] {
            assert!(PRODUCTS[&pid].controls.contains(&control));
            for lose_ack in [true, false] {
                let mouse = Mouse {
                    raw: 77,
                    base_status: Some(4),
                    lose_ack,
                    ..Default::default()
                };
                let packets = mouse.packets.clone();
                control
                    .change(
                        &mut mouse.link(pid),
                        Value::Threshold(77),
                        Value::Threshold(13),
                    )
                    .unwrap();
                let log = packets.borrow();
                assert_eq!(log[..4], [[BASE, 0x81, 0]; 4]);
                let low = &log[4..];
                assert_eq!(low.len(), 4);
                assert!(low.iter().all(|p| p[0] < 31));

                assert_eq!(
                    low.iter().map(|p| (p[1], p[2])).collect::<Vec<_>>(),
                    [(0x81, 0), (0x81, 0), (1, 13), (0x81, 0)]
                );
            }
        }
    }

    #[test]
    fn direct_threshold_fallback_rejects_unconfirmed_or_unrelated_addresses() {
        for (pid, base_status, raw, pending, n) in [
            (0xab, 4, 77, Some(64), 2),
            (0xab, 4, 11, None, 1),
            (0xab, 4, 64, None, 2),
            (0xab, 3, 77, None, 0),
            (0xab, 5, 77, None, 0),
            (0xab, 2, 0, None, 0),
            (0x3f, 4, 50, None, 0),
            (0x9c, 4, 50, None, 0),
        ] {
            let mouse = Mouse {
                raw,
                base_status: Some(base_status),
                pending,
                ..Default::default()
            };
            let packets = mouse.packets.clone();
            assert!(
                Control::Threshold(BASE)
                    .change(
                        &mut mouse.link(pid),
                        Value::Threshold(77),
                        Value::Threshold(13)
                    )
                    .is_err()
            );
            assert!(packets.borrow().iter().all(|p| p[1] == 0x81));
            assert_eq!(packets.borrow().iter().filter(|p| p[0] != BASE).count(), n);
        }
    }

    #[test]
    fn threshold_on_paired_mice_uses_only_the_verified_mouse_address() {
        for pid in [0xa6, 0xab, 0xb0, 0xcd, 0xd7, 0xb00b, 0x9c, 0x25c] {
            let tx = if pid == 0xb00b { MOUSE } else { BASE };
            let c = Control::Threshold(tx);
            assert!(PRODUCTS[&pid].controls.contains(&c));
            for &(receiver, _) in RECEIVERS {
                let mouse = Mouse {
                    raw: 77,
                    receiver: Some(receiver),
                    ..Default::default()
                };
                let packets = mouse.packets.clone();
                let result = c.change(
                    &mut mouse.link(pid),
                    Value::Threshold(77),
                    Value::Threshold(13),
                );
                if supports(receiver, pid) && !matches!(pid, 0x9c | 0x25c) {
                    result.unwrap();
                    assert_eq!(
                        *packets.borrow(),
                        [[MOUSE, 0x81, 0], [MOUSE, 1, 13], [MOUSE, 0x81, 0]]
                    );
                } else {
                    assert!(result.is_err() && packets.borrow().is_empty());
                }
            }
        }
    }

    #[test]
    fn threshold_is_a_device_setting_even_when_the_profile_has_an_onboard_slot() {
        let key = "Low battery threshold";
        let settings = std::collections::BTreeMap::from([(key.to_owned(), Value::Threshold(13))]);
        for pid in [0xaa, 0xab] {
            let mouse = Mouse::default();
            let packets = mouse.packets.clone();
            let plan = crate::catalog::onboard_settings::review(&mut mouse.link(pid), 2, &settings)
                .unwrap();
            assert_eq!(plan.len(), 0);
            assert_eq!(plan.skipped, [key]);
            assert!(packets.borrow().is_empty());
        }
    }

    #[test]
    fn threshold_rechecks_the_live_rate_and_allows_a_return_to_1000_hz() {
        use polling::Query::{Profile, ShortLive, Standard};
        let pid = 0xab;
        let c = Control::Threshold(BASE);
        let change = Change {
            pid,
            control: c,
            previous: Value::Threshold(77),
            next: Value::Threshold(13),
        };
        let polling = |query| Control::FastPolling {
            tx: MOUSE,
            max: 8000,
            store_tx: Some(MOUSE),
            query,
        };
        let stored = Profile {
            slot: 1,
            receiver: Some((HYPERPOLLING, false)),
        };
        for (query, before, code, warning) in [
            (None, 0, 8, Some(RATE_UNKNOWN)),
            (Some(stored), 1000, 8, Some(RATE_UNKNOWN)),
            (Some(stored), 4000, 0, Some(RATE_UNKNOWN)),
            (Some(Standard), 1000, 0, Some(RATE_UNKNOWN)),
            (Some(Standard), 2000, 4, Some(RATE_WARNING)),
            (Some(Standard), 1000, 4, Some(RATE_WARNING)),
            (Some(Standard), 1000, 8, None),
            (Some(ShortLive), 1000, 2, Some(RATE_WARNING)),
            (Some(ShortLive), 1000, 8, None),
            (Some(ShortLive), 500, 16, None),
        ] {
            let mouse = Mouse {
                receiver: Some(HYPERPOLLING),
                raw: 77,
                polling: code,
                ..Default::default()
            };
            let packets = mouse.packets.clone();
            let mut readings = vec![(c, change.previous)];
            if let Some(query) = query {
                readings.push((polling(query), Value::Polling(before)));
            }
            let mut session = Session::from_controls(mouse.link(pid), readings, Some(1));
            let result = session.apply(change);
            if let Some(message) = warning {
                assert_eq!(result.unwrap_err().to_string(), message);
                assert!(packets.borrow().is_empty());
            } else {
                result.unwrap();
                assert_eq!(packets.borrow()[1], [MOUSE, 1, 13]);
            }
        }
    }

    #[test]
    fn a_confirmed_standard_live_polling_reply_is_rechecked_too() {
        let pid = 0xa6;
        let rate = Control::Polling(MOUSE);
        assert!(PRODUCTS[&pid].controls.contains(&rate));
        let change = Change {
            pid,
            control: Control::Threshold(BASE),
            previous: Value::Threshold(77),
            next: Value::Threshold(13),
        };
        for code in [0, 1] {
            let mouse = Mouse {
                receiver: Some(HYPERPOLLING),
                raw: 77,
                polling: code,
                ..Default::default()
            };
            let packets = mouse.packets.clone();
            let readings = vec![
                (change.control, change.previous),
                (rate, Value::Polling(1000)),
            ];
            let mut session = Session::from_controls(mouse.link(pid), readings, None);
            let result = session.apply(change);
            if code == 0 {
                assert_eq!(result.unwrap_err().to_string(), RATE_UNKNOWN);
                assert!(packets.borrow().is_empty());
            } else {
                result.unwrap();
                assert_eq!(packets.borrow()[1], [MOUSE, 1, 13]);
            }
        }
    }

    #[test]
    fn a_missing_rate_blocks_only_connections_capable_of_high_speed() {
        use crate::model::DOCK;
        for (pid, receiver, shared, unshare_on_read, blocked) in [
            (0xaa, None, false, false, false),
            (0xab, None, false, false, false),
            (0xa6, Some(DOCK), true, false, false),
            (0xab, Some(DOCK), true, false, true),
            (0xab, Some(DOCK), true, true, true),
            (0xab, Some(DOCK), false, false, true),
            (0xc1, Some(0xcf), false, false, false),
            (0xc1, None, false, false, true),
            (0xc3, None, false, false, true),
        ] {
            let c = *PRODUCTS[&pid]
                .controls
                .iter()
                .find(|c| matches!(c, Control::Threshold(_)))
                .unwrap();
            let change = Change {
                pid,
                control: c,
                previous: Value::Threshold(77),
                next: Value::Threshold(13),
            };
            let mouse = Mouse {
                receiver,
                shared,
                unshare_on_read,
                raw: 77,
                ..Default::default()
            };
            let packets = mouse.packets.clone();
            let mut link = mouse.link(pid);
            let slot = crate::catalog::onboard::baseline(&mut link).unwrap();
            let mut session = Session::from_controls(link, vec![(c, change.previous)], slot);
            let result = session.apply(change);
            if blocked {
                assert_eq!(result.unwrap_err().to_string(), RATE_UNKNOWN);
            } else {
                result.unwrap();
            }
            let sets = packets.borrow().iter().filter(|p| p[1] == 1).count();
            assert_eq!(sets, usize::from(!blocked), "{pid:04X} via {receiver:?}");
        }
    }

    #[test]
    fn epic_chroma_flash_warning_uses_the_original_five_stops() -> Result<()> {
        for pid in [0x003e, 0x003f] {
            assert_eq!(threshold_grid(pid), Some((5, 25, 5)));
            assert!(!short_timeouts(pid));
            assert!(valid_timeout(pid, 60) && valid_timeout(pid, 900));
            assert!(!valid_timeout(pid, 10_800));
            let c = Control::Threshold(BASE);
            assert!(PRODUCTS[&pid].controls.contains(&c));
            for (percent, raw) in [(5, 12), (10, 25), (15, 38), (20, 51), (25, 63)] {
                assert_eq!(threshold_raw(pid, percent), Some(raw));
                let mouse = Mouse {
                    raw: 13,
                    ..Default::default()
                };
                let packets = mouse.packets.clone();
                c.change(
                    &mut mouse.link(pid),
                    Value::Threshold(13),
                    Value::Threshold(raw),
                )?;
                assert_eq!(
                    &*packets.borrow(),
                    &[[BASE, 0x81, 0], [BASE, 1, raw], [BASE, 0x81, 0]]
                );
            }
            for n in [4, 9, 24, 26, 100, 256] {
                assert_eq!(threshold_raw(pid, n), None);
            }
            // Preserve off-grid bytes saved by the older editor. Never
            // expand the legacy firmware limits to the modern 100% range.
            for raw in 0..=255 {
                assert_eq!(readable_threshold(pid, raw), (12..=63).contains(&raw));
                assert_eq!(
                    saved_threshold(pid, raw),
                    (12..=63).contains(&raw).then_some(raw)
                );
            }
        }
        Ok(())
    }

    #[test]
    fn all_registered_threshold_grids_round_trip() {
        for p in PRODUCTS.values() {
            let Some((min, max, step)) = threshold_grid(p.pid) else {
                continue;
            };
            for n in min..=max {
                let raw = threshold_raw(p.pid, n.into());
                if (n - min).is_multiple_of(step) {
                    let raw = raw.unwrap();
                    assert_eq!(threshold_percent_for(p.pid, raw), n);
                    assert!(readable_threshold(p.pid, raw));
                    assert!(writable_threshold(p.pid, raw));
                } else {
                    assert_eq!(raw, None);
                }
            }
        }
        for pid in [0xa7, 0xa8, 0xe7, 0xe8] {
            assert_eq!(threshold_raw(pid, 25), Some(64));
            assert_eq!(threshold_raw(pid, 100), Some(255));
            assert_eq!(threshold_raw(pid, 101), None);
            assert_eq!(saved_threshold(pid, 38), Some(39));
            assert_eq!(saved_threshold(pid, 63), Some(64));
        }
        assert_eq!(threshold_raw(0x62, 3), Some(8));
        assert_eq!(threshold_raw(0x62, 11), None);
        assert!(!writable_threshold(0x80, 255));
    }

    #[test]
    fn legacy_timer_preserves_confirmed_seconds_but_only_sets_whole_minutes() {
        let writes = Rc::new(RefCell::new(vec![]));
        let link = |pid, timers| {
            Mouse {
                timers,
                packets: writes.clone(),
                ..Default::default()
            }
            .link(pid)
        };
        let sleep = Control::Sleep(BASE);
        let exact = Value::Sleep(125);
        for pid in [0x3e, 0x3f] {
            let mut l = link(
                pid,
                [
                    vec![0, 125],
                    vec![0, 125],
                    vec![0, 125, 0],
                    vec![0, 125, 0],
                    vec![0, 120],
                ]
                .into(),
            );
            assert_eq!(sleep.read(&mut l).unwrap(), exact);
            assert!(!valid_timeout(pid, 125));
            sleep.change(&mut l, exact, Value::Sleep(120)).unwrap();
            assert_eq!(writes.take(), [[3, 0, 120]]);
            for replies in [
                vec![vec![0, 0]],
                vec![vec![0, 59]],
                vec![vec![3, 133]],
                vec![vec![60]],
                vec![vec![0, 60, 1]],
                vec![vec![0, 125], vec![0, 126]],
                vec![vec![0, 120], vec![0, 120]],
            ] {
                let mut l = link(pid, replies.into());
                assert!(sleep.change(&mut l, exact, Value::Sleep(60)).is_err());
                assert!(writes.borrow().is_empty());
            }
        }
    }

    #[test]
    fn epic_long_idle_report_requires_a_stable_read_and_is_never_a_write_choice() {
        let sleep = Control::Sleep(BASE);
        let long = Value::Sleep(10_800);
        let report = vec![0x2a, 0x30];
        for pid in [0x3e, 0x3f] {
            let mouse = Mouse {
                timers: [
                    report.clone(),
                    report.clone(),
                    report.clone(),
                    report.clone(),
                    vec![3, 132],
                ]
                .into(),
                ..Default::default()
            };
            let packets = mouse.packets.clone();
            let mut link = mouse.link(pid);
            assert_eq!(sleep.read(&mut link).unwrap(), long);
            assert!(packets.borrow().is_empty());
            assert!(!valid_timeout(pid, 10_800));
            assert!(!crate::catalog::saved::compatible(pid, long, long, sleep));
            sleep.change(&mut link, long, Value::Sleep(900)).unwrap();
            assert_eq!(packets.take(), [[3, 3, 132]]);
        }
        for (pid, receiver, reply) in [
            (0x3f, None, vec![0x2a, 0x31]),
            (0x3f, Some(HYPERPOLLING), report.clone()),
            (0x86, None, report.clone()),
        ] {
            let mouse = Mouse {
                timers: [report.clone(), reply].into(),
                receiver,
                ..Default::default()
            };
            let packets = mouse.packets.clone();
            assert!(sleep.read(&mut mouse.link(pid)).is_err());
            assert!(packets.borrow().is_empty());
        }
    }

    #[test]
    fn timeout_units_follow_both_connections() {
        for pid in [0xc7, 0xc8, 0xd0, 0xd1] {
            assert!(
                PRODUCTS[&pid]
                    .controls
                    .iter()
                    .any(|c| matches!(c, Control::Sleep(_)))
            );
            for seconds in SHORT_TIMEOUTS {
                assert_eq!(sleep_seconds(pid, seconds), Some(seconds));
            }
            for seconds in [1, 5, 75, 180, 900] {
                assert_eq!(sleep_seconds(pid, seconds), None);
            }
        }
        assert_eq!(sleep_seconds(0xa8, 15), Some(900));
        assert_eq!(sleep_seconds(0xa8, u16::MAX), None);
    }
}
