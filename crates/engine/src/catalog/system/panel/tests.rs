use super::*;
use crate::{
    catalog::{Control, PRODUCTS},
    link::Transport,
};
use std::{cell::RefCell, rc::Rc};

#[derive(Default)]
struct Laptop {
    mode: u8,
    resolution: u8,
    mask: u8,
    fixed: bool,
    support: bool,
    mode_reads: usize,
    empty_sku: bool,
    ignore: bool,
    writes: Vec<Vec<u8>>,
}
struct Bus(Rc<RefCell<Laptop>>, [u8; 90]);
impl Transport for Bus {
    fn send(&mut self, b: &[u8; 90]) -> Result<()> {
        let mut d = self.0.borrow_mut();
        let mut r = *b;
        assert_eq!((b[1], b[6]), (31, 13));
        if b[7] < 128 {
            d.writes.push(b[7..8 + b[5] as usize].to_vec());
        }
        match (b[7], b[5]) {
            (137, 2) => [r[8], r[9]] = [2, d.mode],
            (138, 2) => [r[8], r[9]] = [2, d.mask],
            (139, 2) => [r[8], r[9]] = [2, 0x50 | u8::from(d.fixed)],
            (142, 1) => {
                d.mode_reads += 1;
                r[8] = d.resolution;
            }
            (143, 1) if d.empty_sku => r[5] = 0,
            (143, 1) => r[8] = u8::from(d.support) * 2,
            (9, 2) => {
                assert_eq!(b[8], 0);
                if !d.ignore {
                    d.mode = b[9]
                }
            }
            (14, 1) => {
                if !d.ignore {
                    d.resolution = b[8]
                }
            }
            other => panic!("Unexpected message {other:?}"),
        }
        r[0] = 2;
        r[88] = r[2..88].iter().fold(0, |n, u| n ^ u);
        self.1 = r;
        Ok(())
    }
    fn recv(&mut self) -> Result<[u8; 90]> {
        Ok(self.1)
    }
}
fn link(pid: u16) -> (Link, Rc<RefCell<Laptop>>) {
    let state = Rc::new(RefCell::new(Laptop {
        mask: 3,
        ..Default::default()
    }));
    (
        Link {
            pid,
            io: Box::new(Bus(state.clone(), [0; 90])),
        },
        state,
    )
}

#[test]
fn system_controls_follow_laptop_tabs_and_stay_out_of_profiles() {
    for (field, count) in [
        (Field::Gpu, 25),
        (Field::Resolution, 8),
        (
            Field::Trackpad,
            if cfg!(target_os = "macos") { 0 } else { 15 },
        ),
    ] {
        let c = Control::Laptop(field);
        let mut found = 0;
        for (&pid, p) in PRODUCTS.iter() {
            if !p.controls.contains(&c) {
                continue;
            }
            found += 1;
            assert_eq!(p.family, "Laptop");
            assert!(field.available(pid));
            assert!(c.live_only());
            assert!(crate::catalog::saved::starting_value(pid, c).is_none());
            if field == Field::Resolution && !matches!(pid, 711 | 737) {
                continue;
            }
            assert!(
                crate::panels::for_tab(p.model, field.tab(pid))
                    .iter()
                    .any(|g| g.title == field.label()),
                "{pid} {field:?}"
            );
        }
        assert_eq!(found, count, "{field:?}");
    }
}

#[test]
fn sku_capabilities_keep_driver_only_switches_read_only() -> Result<()> {
    let (mut l, d) = link(588);
    let actual = read_gpu(&mut l, SystemId::Standard)?;
    let next = actual.choices().unwrap()[1];
    for (id, mask, fixed, pid) in [
        (SystemId::Unknown, 3, false, 588),
        (SystemId::Driver, 3, false, 650),
        (SystemId::Standard, 7, false, 588),
        (SystemId::Standard, 2, false, 588),
        (SystemId::Standard, 3, true, 588),
        (SystemId::Standard, 3, false, 695),
    ] {
        l.pid = pid;
        d.borrow_mut().mask = mask;
        d.borrow_mut().fixed = fixed;
        let v = read_gpu(&mut l, id)?;
        assert!(v.choices().is_none());
        assert!(commit(&mut l, Field::Gpu, v, next).is_err());
    }
    l.pid = 588;
    d.borrow_mut().mode = 2;
    assert!(read_gpu(&mut l, SystemId::Standard)?.choices().is_none());
    d.borrow_mut().mode = 1;
    assert!(
        Field::Gpu
            .change(&mut l, Value::Laptop(actual), Value::Laptop(next))
            .is_err()
    );
    assert!(d.borrow().writes.is_empty());
    d.borrow_mut().mode = 0;
    commit(&mut l, Field::Gpu, actual, next)?;
    d.borrow_mut().ignore = true;
    assert!(commit(&mut l, Field::Gpu, next, actual).is_err());
    assert_eq!(d.borrow().writes, [vec![9, 0, 1], vec![9, 0, 0]]);
    Ok(())
}

#[test]
fn blade_18_2024_keeps_os_refresh_without_exposing_a_firmware_switch() {
    use crate::catalog::system::screen;
    let pid = 0x02b8;
    assert_eq!(screen::laptop_rate(pid), Some(screen::DISPLAY));
    assert!(
        !PRODUCTS[&pid]
            .controls
            .contains(&Control::Laptop(Field::Resolution))
    );
    let (mut l, d) = link(pid);
    d.borrow_mut().support = true;
    assert!(Field::Resolution.simulated(&mut l).is_err());
    assert!(
        commit(
            &mut l,
            Field::Resolution,
            Setting::Resolution {
                high: true,
                fast: false
            },
            Setting::Resolution {
                high: false,
                fast: false
            },
        )
        .is_err()
    );
    assert_eq!(d.borrow().mode_reads, 0);
    assert!(d.borrow().writes.is_empty());
}

#[test]
fn a_fixed_panel_is_a_known_capability_and_never_a_write_target() -> Result<()> {
    for pid in PRODUCTS
        .keys()
        .copied()
        .filter(|&p| Field::Resolution.available(p))
    {
        let (mut l, d) = link(pid);
        let setting = read_resolution(&mut l)?;
        if pid == 711 {
            assert!(setting.choices().is_some());
            assert_eq!(d.borrow().mode_reads, 1);
            continue;
        }
        assert_eq!(setting, Setting::SingleResolution);
        assert!(setting.choices().is_none());
        let next = Setting::Resolution {
            high: true,
            fast: false,
        };
        assert!(commit(&mut l, Field::Resolution, setting, next).is_err());
        d.borrow_mut().empty_sku = true;
        assert!(read_resolution(&mut l).is_err());
        assert_eq!(d.borrow().mode_reads, 0);
        assert!(d.borrow().writes.is_empty());
    }
    Ok(())
}

#[test]
fn dual_mode_panel_is_gated_by_hardware_and_model() -> Result<()> {
    let (mut l, d) = link(671);
    assert_eq!(read_resolution(&mut l)?, Setting::SingleResolution);
    d.borrow_mut().support = true;
    let hi = read_resolution(&mut l)?;
    assert!(hi.label().ends_with("120 Hz"));
    l.pid = 737;
    let fast = read_resolution(&mut l)?;
    let low = fast.choices().unwrap()[1];
    assert!(low.label().ends_with("440 Hz"));
    assert!(commit(&mut l, Field::Resolution, hi, low).is_err());
    commit(&mut l, Field::Resolution, fast, low)?;
    assert_eq!(read_resolution(&mut l)?, low);
    d.borrow_mut().ignore = true;
    assert!(commit(&mut l, Field::Resolution, low, fast).is_err());
    assert_eq!(d.borrow().writes, [vec![14, 1], vec![14, 0]]);
    d.borrow_mut().resolution = 2;
    assert!(read_resolution(&mut l).is_err());
    Ok(())
}
