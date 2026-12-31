//! ASRock B550 Taichi Razer Edition. 030A is Synapse's catalog ID.
//! Only edit the live color of an independent ARGB header already in
//! static mode. No initialization, mode switch, header write or NVM commit.
//!
//! Board/USB pairing: <https://lkml.iu.edu/2303.1/07834.html>
//! Packet fields: <https://gitlab.com/OpenRGBDevelopers/OpenRGB-Wiki/-/issues/1>
//! Color order and availability: OpenRGB ASRockPolychromeUSBController,
//! ReadConfigTables, GetZoneConfig and WriteZone.
use super::{Change, Control, Readings, Value, board_ports};
use anyhow::{Context, Result, bail, ensure};
use hidapi::{BusType, DeviceInfo, HidApi, HidDevice};

const BOARD: &str = "B550 Taichi Razer Edition";

fn matches_board(vendor: &str, model: &str) -> bool {
    vendor.trim().eq_ignore_ascii_case("ASRock") && model.trim().eq_ignore_ascii_case(BOARD)
}

#[cfg(windows)]
fn board_field(name: &str) -> Option<String> {
    use windows_sys::Win32::{
        Foundation::ERROR_SUCCESS,
        System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW},
    };
    let key: Vec<u16> = r"HARDWARE\DESCRIPTION\System\BIOS"
        .encode_utf16()
        .chain([0])
        .collect();
    let value: Vec<u16> = name.encode_utf16().chain([0]).collect();
    let mut data = [0u16; 256];
    let mut bytes = std::mem::size_of_val(&data) as u32;
    // SAFETY: key and value are terminated UTF-16 strings. The writable
    // data and byte count remain valid for this synchronous call.
    let result = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            data.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    if result != ERROR_SUCCESS || !bytes.is_multiple_of(2) {
        return None;
    }
    let value = data.get(..bytes as usize / 2)?.strip_suffix(&[0])?;
    String::from_utf16(value).ok()
}

fn supported_board() -> bool {
    #[cfg(windows)]
    let fields = (
        board_field("BaseBoardManufacturer"),
        board_field("BaseBoardProduct"),
    );
    #[cfg(target_os = "linux")]
    let fields = (
        std::fs::read_to_string("/sys/class/dmi/id/board_vendor").ok(),
        std::fs::read_to_string("/sys/class/dmi/id/board_name").ok(),
    );
    #[cfg(not(any(windows, target_os = "linux")))]
    let fields: (Option<String>, Option<String>) = (None, None);
    matches!(fields, (Some(vendor), Some(model)) if matches_board(&vendor, &model))
}

fn controller(api: &HidApi) -> Option<&DeviceInfo> {
    let mut devices = api
        .device_list()
        .filter(|d| crate::catalog::units::hid(d))
        .filter(|d| {
            d.vendor_id() == 0x26ce
                && d.product_id() == 0x01a2
                && matches!(d.bus_type(), BusType::Usb)
                && d.interface_number() == 0
        });
    let first = devices.next()?;
    if !devices.all(|d| cfg!(target_os = "linux") && d.path() == first.path()) || !supported_board()
    {
        return None;
    }
    Some(first)
}

pub(crate) fn present(api: &HidApi) -> bool {
    controller(api).is_some()
}

trait Reports {
    fn exchange(&self, packet: &[u8; 65]) -> Result<[u8; 64]>;
}

impl Reports for HidDevice {
    fn exchange(&self, packet: &[u8; 65]) -> Result<[u8; 64]> {
        let mut reply = [0; 64];
        ensure!(
            self.read_timeout(&mut reply, 0)? == 0,
            "Unexpected ASRock traffic. Close other lighting software"
        );
        ensure!(
            self.write(packet)? == packet.len(),
            "Incomplete ASRock report"
        );
        ensure!(
            self.read_timeout(&mut reply, 500)? == reply.len(),
            "Missing ASRock reply"
        );
        Ok(reply)
    }
}

fn query(device: &dyn Reports, command: u8, selector: u8) -> Result<[u8; 64]> {
    ensure!(
        matches!((command, selector), (0x14, 1..=3) | (0x11, 2 | 3)),
        "Invalid ASRock query"
    );
    let mut packet = [0; 65];
    packet[1] = command;
    packet[3] = selector;
    let reply = device.exchange(&packet)?;
    ensure!(
        reply[..4] == [0xa6, 0, 0, selector],
        "Unexpected ASRock reply"
    );
    if command == 0x14 {
        // Config tables and zones 2 and 3 share reply selectors. A zone
        // reply has 0xff at offset 9, never a valid LED count or padding.
        ensure!(
            reply[9] != 0xff && (selector == 2 || reply[5..].iter().all(|&b| b == 0)),
            "Unexpected ASRock configuration table"
        );
    }
    Ok(reply)
}

fn led_counts(device: &dyn Reports) -> Result<[u8; 2]> {
    // The public protocol describes no transaction ID. Require equal
    // independent table reads and the board's 80-LED per-port limit.
    let first = query(device, 0x14, 2)?;
    let second = query(device, 0x14, 2)?;
    let counts = &first[4..12];
    ensure!(
        counts == &second[4..12]
            && counts.iter().any(|&n| n != 0)
            && counts[2] <= board_ports::LIMIT
            && counts[3] <= board_ports::LIMIT,
        "Invalid or changing ASRock LED counts"
    );
    Ok([counts[2], counts[3]])
}

// The first two ports are conventional RGB. Only the next two are ARGB.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct StaticColor {
    zone: u8,
    count: u8,
    swap: bool,
    speed: u8,
    rgb: [u8; 3],
}

fn color_order(mut bytes: [u8; 3], swap: bool) -> [u8; 3] {
    // Without the firmware's RG-swap flag, the wire format is GRB.
    if !swap {
        bytes.swap(0, 1);
    }
    bytes
}

impl StaticColor {
    fn read(device: &dyn Reports, zone: u8, counts: [u8; 2]) -> Result<Self> {
        ensure!(matches!(zone, 2 | 3), "Unknown ASRock ARGB header");
        let count = counts[usize::from(zone - 2)];
        // 0x1e is also the missing-port sentinel. Never treat that as a
        // writable 30-LED strip, even if the presence bitmap is set.
        ensure!(
            board_ports::confirmed(count) && query(device, 0x14, 1)?[4] & (1 << zone) != 0,
            "ARGB header unavailable or LED count ambiguous"
        );
        let swap = query(device, 0x14, 3)?[4] & (1 << zone) != 0;
        let reply = query(device, 0x11, zone)?;
        ensure!(
            reply == query(device, 0x11, zone)?,
            "Changing ASRock zone configuration"
        );
        ensure!(reply[4] == 1, "Header must already use static lighting");
        // ALL must be clear. Reject any extra flags or unknown payload
        // rather than discarding them when composing the single-zone write.
        ensure!(
            reply[9] == 0xff && reply[10..].iter().all(|&b| b == 0),
            "Synchronized or unsupported ASRock lighting"
        );
        Ok(Self {
            zone,
            count,
            swap,
            speed: reply[8],
            rgb: color_order([reply[5], reply[6], reply[7]], swap),
        })
    }

    fn set(self, device: &dyn Reports, next: [u8; 3]) -> Result<()> {
        let current = || Self::read(device, self.zone, led_counts(device)?);
        ensure!(
            current()? == self,
            "ARGB header changed. Read controls again"
        );
        let mut packet = [0; 65];
        packet[..5].copy_from_slice(&[0, 0x10, 0, self.zone, 1]);
        packet[5..8].copy_from_slice(&color_order(next, self.swap));
        packet[8] = self.speed;
        packet[9] = 0xff;
        crate::catalog::scenes::require_management()?;
        let ack = device.exchange(&packet)?;
        ensure!(
            ack[..4] == [0xa6, 0, 0, 7] && ack[4] == 0,
            "Unexpected ASRock acknowledgement"
        );
        ensure!(
            current()? == Self { rgb: next, ..self },
            "ASRock did not confirm the new color"
        );
        Ok(())
    }
}

pub(super) struct Session {
    device: Box<dyn Reports>,
    colors: Vec<StaticColor>,
}

impl Session {
    fn read(device: Box<dyn Reports>) -> Result<(Self, Readings)> {
        // Counts outside the presence bitmap can be stale. Check the
        // two physical headers on either side of the count reads. Never
        // expose another row as a substitute or report the 0x1e sentinel.
        let available = || query(device.as_ref(), 0x14, 1).map(|v| v[4] & 0x0c);
        let presence = available()?;
        let reported = led_counts(device.as_ref())?;
        ensure!(
            presence == available()?,
            "Invalid or changing ASRock LED counts"
        );
        let counts = std::array::from_fn(|i| {
            let n = reported[i];
            if presence & (1 << board_ports::ZONES[i]) != 0 && board_ports::confirmed(n) {
                n
            } else {
                0
            }
        });
        let mut rows = vec![(Control::BoardLeds, Ok(Value::BoardLeds(counts)))];
        let mut colors = Vec::new();
        for zone in board_ports::ZONES {
            let value = StaticColor::read(device.as_ref(), zone, counts).map(|state| {
                colors.push(state);
                Value::BoardColor(state.rgb)
            });
            rows.push((
                Control::BoardColor(zone),
                value.map_err(|err| format!("{err:#}")),
            ));
        }
        Ok((Self { device, colors }, rows))
    }

    pub(super) fn apply(self, change: Change) -> Result<()> {
        let Change {
            pid: 0x30a,
            control: Control::BoardColor(zone),
            previous: Value::BoardColor(before),
            next: Value::BoardColor(next),
        } = change
        else {
            bail!("Invalid ASRock lighting change");
        };
        let state = self
            .colors
            .into_iter()
            .find(|c| c.zone == zone && c.rgb == before && before != next)
            .context("Read this ARGB header before changing its color")?;
        state.set(self.device.as_ref(), next)
    }
}

pub(super) fn open() -> Result<(Session, Readings)> {
    let api = HidApi::new()?;
    let device = controller(&api)
        .context("Expected one B550 Taichi Razer Edition LED controller")?
        .open_device(&api)?;
    Session::read(Box::new(device))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        cell::RefCell,
        rc::Rc,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
    };

    #[test]
    fn shared_polychrome_controller_requires_exact_board() {
        assert!(matches_board("ASRock\n", "B550 Taichi Razer Edition\n"));
        for name in [
            "B550 Taichi",
            "X570 Taichi Razer Edition",
            "B550 Taichi Razer Edition X",
            "",
        ] {
            assert!(!matches_board("ASRock", name));
        }
        assert!(!matches_board("", BOARD));
    }

    #[derive(Clone)]
    struct Board {
        counts: [u8; 8],
        available: u8,
        swap: u8,
        zones: [[u8; 64]; 2],
        writes: Vec<[u8; 65]>,
        handoff: Option<Arc<AtomicBool>>,
        ignore: bool,
    }

    fn board() -> Rc<RefCell<Board>> {
        Rc::new(RefCell::new(Board {
            counts: [1, 1, 24, 80, 5, 5, 7, 0],
            available: 0x7f,
            swap: 1 << 3,
            zones: [2, 3].map(|zone| {
                let mut r = [0; 64];
                r[..10].copy_from_slice(&[0xa6, 0, 0, zone, 1, 11, 22, 33, 84, 0xff]);
                r
            }),
            writes: Vec::new(),
            handoff: None,
            ignore: false,
        }))
    }

    impl Reports for Rc<RefCell<Board>> {
        fn exchange(&self, packet: &[u8; 65]) -> Result<[u8; 64]> {
            let mut board = self.borrow_mut();
            let mut r = [0; 64];
            r[..4].copy_from_slice(&[0xa6, 0, 0, packet[3]]);
            if packet[1] != 0x10 {
                assert!(packet[4..].iter().all(|&b| b == 0));
            }
            match packet[..4] {
                [0, 0x14, 0, 1] => r[4] = board.available,
                [0, 0x14, 0, 2] => r[4..12].copy_from_slice(&board.counts),
                [0, 0x14, 0, 3] => r[4] = board.swap,
                [0, 0x11, 0, zone @ (2 | 3)] => {
                    r = board.zones[usize::from(zone - 2)];
                    if let Some(flag) = &board.handoff {
                        flag.store(true, Ordering::Release);
                    }
                }
                [0, 0x10, 0, zone @ (2 | 3)] => {
                    board.writes.push(*packet);
                    if !board.ignore {
                        board.zones[usize::from(zone - 2)][4..10].copy_from_slice(&packet[4..10]);
                    }
                    r[3] = 7;
                }
                _ => panic!("Unexpected ASRock command"),
            }
            Ok(r)
        }
    }

    fn change(zone: u8) -> Change {
        Change {
            pid: 0x30a,
            control: Control::BoardColor(zone),
            previous: Value::BoardColor(if zone == 2 {
                [22, 11, 33]
            } else {
                [11, 22, 33]
            }),
            next: Value::BoardColor([44, 55, 66]),
        }
    }

    #[test]
    fn counts_require_two_matching_tables_and_reject_zone_replies() {
        struct Pair(RefCell<[[u8; 64]; 2]>);
        impl Reports for Pair {
            fn exchange(&self, packet: &[u8; 65]) -> Result<[u8; 64]> {
                assert_eq!(&packet[..4], &[0, 0x14, 0, 2]);
                let mut replies = self.0.borrow_mut();
                replies.swap(0, 1);
                Ok(replies[1])
            }
        }
        let mut first = [0; 64];
        first[..4].copy_from_slice(&[0xa6, 0, 0, 2]);
        assert!(led_counts(&Pair(RefCell::new([first; 2]))).is_err());
        first[4..12].copy_from_slice(&board().borrow().counts);
        let mut changed = first;
        changed[6] += 1;
        assert!(led_counts(&Pair(RefCell::new([first, changed]))).is_err());
        let zone = board().borrow().zones[0];
        assert!(led_counts(&Pair(RefCell::new([zone; 2]))).is_err());
    }

    #[test]
    fn only_stable_present_headers_contribute_layouts_and_no_read_changes_the_board() {
        for (zone, count, present) in [(2, 30, true), (3, 0, true), (3, 14, false)] {
            let device = board();
            let mut expected = [24, 80];
            expected[zone - 2] = 0;
            device.borrow_mut().counts[zone] = count;
            if !present {
                device.borrow_mut().available &= !(1 << zone);
            }
            let (session, rows) = Session::read(Box::new(device.clone())).unwrap();
            assert_eq!(rows[0].1, Ok(Value::BoardLeds(expected)));
            assert!(rows[zone - 1].1.is_err());
            assert!(session.apply(change(zone as u8)).is_err());
            assert!(device.borrow().writes.is_empty());
        }

        // A non-static header can still have a stable geometry. Keep
        // that separate from the single allowed color change.
        let device = board();
        device.borrow_mut().zones[0][4] = 2;
        let (session, rows) = Session::read(Box::new(device.clone())).unwrap();
        assert_eq!(rows[0].1, Ok(Value::BoardLeds([24, 80])));
        assert!(rows[1].1.is_err() && rows[2].1.is_ok());
        assert!(session.apply(change(2)).is_err());
        assert!(device.borrow().writes.is_empty());
    }

    #[test]
    fn a_changing_presence_bitmap_rejects_even_matching_counts() {
        struct Changing(Rc<RefCell<Board>>);
        impl Reports for Changing {
            fn exchange(&self, packet: &[u8; 65]) -> Result<[u8; 64]> {
                let answer = self.0.exchange(packet)?;
                if packet[1] == 0x14 && packet[3] == 1 {
                    self.0.borrow_mut().available ^= 1 << 3;
                }
                Ok(answer)
            }
        }
        let device = board();
        assert!(Session::read(Box::new(Changing(device.clone()))).is_err());
        assert!(device.borrow().writes.is_empty());
    }

    #[test]
    fn only_changes_the_selected_static_header_and_preserves_speed() {
        for zone in [2, 3] {
            let device = board();
            let (session, rows) = Session::read(Box::new(device.clone())).unwrap();
            assert_eq!(
                rows[0],
                (Control::BoardLeds, Ok(Value::BoardLeds([24, 80])))
            );
            let edit = change(zone);
            assert_eq!(
                rows[usize::from(zone - 1)],
                (edit.control, Ok(edit.previous))
            );
            assert!(device.borrow().writes.is_empty());
            session.apply(edit).unwrap();
            let board = device.borrow();
            assert_eq!(board.writes.len(), 1);
            let packet = &board.writes[0];
            assert_eq!(packet[..5], [0, 0x10, 0, zone, 1]);
            assert_eq!(
                packet[5..8],
                if zone == 2 {
                    [55, 44, 66]
                } else {
                    [44, 55, 66]
                }
            );
            assert_eq!(packet[8..10], [84, 0xff]);
            assert!(packet[10..].iter().all(|&v| v == 0));
        }
    }

    #[test]
    fn changing_or_ambiguous_zone_state_blocks_writes() {
        let cases: &[fn(&mut Board)] = &[
            |b| b.available &= !(1 << 2),
            |b| b.swap ^= 1 << 2,
            |b| b.counts[2] = 0x1e,
            |b| b.counts[2] = 81,
            |b| b.counts[2] = 14,
            |b| b.zones[0][0] = 0,
            |b| b.zones[0][3] = 3,
            |b| b.zones[0][4] = 2,
            |b| b.zones[0][5] ^= 1,
            |b| b.zones[0][8] ^= 1,
            |b| b.zones[0][9] = 0,
            |b| b.zones[0][10] = 1,
            |b| b.zones[0][16] = 1,
        ];
        for mutate in cases {
            let device = board();
            let (session, _) = Session::read(Box::new(device.clone())).unwrap();
            mutate(&mut device.borrow_mut());
            assert!(session.apply(change(2)).is_err());
            assert!(device.borrow().writes.is_empty());
        }
    }

    #[test]
    fn lighting_handoff_during_the_board_recheck_skips_the_color_write() -> Result<()> {
        let device = board();
        let (session, _) = Session::read(Box::new(device.clone()))?;
        let blocked = Arc::<AtomicBool>::default();
        device.borrow_mut().handoff = Some(blocked.clone());
        let result = crate::catalog::scenes::with_management(&blocked, || session.apply(change(2)));
        assert!(blocked.load(Ordering::Acquire));
        assert!(device.borrow().writes.is_empty());
        assert!(result.is_err());
        Ok(())
    }

    #[test]
    fn missing_baseline_or_unconfirmed_write_is_an_error() {
        let device = board();
        device.borrow_mut().zones[0][4] = 0xe2;
        let (session, rows) = Session::read(Box::new(device.clone())).unwrap();
        assert!(rows[0].1.is_ok() && rows[1].1.is_err() && rows[2].1.is_ok());
        device.borrow_mut().zones[0][4] = 1;
        assert!(session.apply(change(2)).is_err());
        assert!(device.borrow().writes.is_empty());
        let (session, _) = Session::read(Box::new(device.clone())).unwrap();
        device.borrow_mut().ignore = true;
        assert!(session.apply(change(2)).is_err());
        assert_eq!(device.borrow().writes.len(), 1);
    }
}
