mod startup;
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
    power: u8,
    power_reads: usize,
    change_at: Option<usize>,
    mode_reads: usize,
    empty_sku: bool,
    extra_sku: u8,
    ignore: bool,
    writes: Vec<Vec<u8>>,
}
struct Bus(Rc<RefCell<Laptop>>, [u8; 90]);
impl Transport for Bus {
    fn send(&mut self, b: &[u8; 90]) -> Result<()> {
        let mut d = self.0.borrow_mut();
        let mut r = *b;
        assert_eq!(b[1], 31);
        if b[7] < 128 {
            d.writes.push(b[7..8 + b[5] as usize].to_vec());
        }
        match (b[6], b[7], b[5]) {
            (7, 143, 1) => {
                d.power_reads += 1;
                if d.change_at == Some(d.power_reads) {
                    d.power ^= 4;
                }
                r[8] = d.power;
            }
            (7, 15, 1) => {
                if !d.ignore {
                    d.power = b[8];
                }
            }
            (13, 137, 2) => [r[8], r[9]] = [2, d.mode],
            (13, 138, 2) => [r[8], r[9]] = [2, d.mask],
            (13, 139, 2) => [r[8], r[9]] = [2, 0x50 | u8::from(d.fixed)],
            (13, 142, 1) => {
                d.mode_reads += 1;
                r[8] = d.resolution;
            }
            (13, 143, 1) if d.empty_sku => r[5] = 0,
            (13, 143, 1) => r[8] = (u8::from(d.support) * 2) | d.extra_sku,
            (13, 9, 2) => {
                assert_eq!(b[8], 0);
                if !d.ignore {
                    d.mode = b[9]
                }
            }
            (13, 14, 1) => {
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
        (Field::LocalDimming, 5),
        (Field::Startup, 5),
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
            if field == Field::Startup {
                // This conditional card is in a separate Lighting chunk
                // and is absent from the static layouts.
                assert_eq!(field.tab(pid), "Lighting");
                assert!(p.tabs().contains(&"Lighting"));
                continue;
            }
            if field == Field::LocalDimming {
                assert!(
                    crate::panels::layout::plan(p.model, field.tab(pid))
                        .is_some_and(|layout| layout.names().any(|name| name == field.label()))
                );
                continue;
            }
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
fn dimming_and_native_switches_are_independent_capabilities() -> Result<()> {
    use Field::LocalDimming as dim;
    for (pid, dimming, native) in [
        (0x02b6, false, false),
        (0x02b7, true, true),
        (0x02b8, true, false),
        (0x02c5, true, true),
        (0x02c6, true, true),
        (0x02c7, false, true),
        (0x02e0, true, true),
        (0x02e1, false, true),
    ] {
        let (mut l, d) = link(pid);
        assert_eq!(dim.available(pid), dimming);
        assert_eq!(Field::Resolution.available(pid), native);
        if dimming {
            let v = Setting::LocalDimming(None);
            assert!(v.choices().is_none());
            assert_eq!(dim.simulated(&mut l)?, Value::Laptop(v));
            assert!(commit(&mut l, dim, v, Setting::LocalDimming(Some(true))).is_err());
            d.borrow_mut().empty_sku = true;
            assert!(dim.simulated(&mut l).is_err());
            d.borrow_mut().empty_sku = false;
        }
        assert_eq!(d.borrow().power_reads, 0);
        d.borrow_mut().support = true;
        if dimming {
            let off = Setting::LocalDimming(Some(false));
            assert_eq!(dim.simulated(&mut l)?, Value::Laptop(off));
            assert!(off.choices().is_some());
        } else {
            assert!(dim.simulated(&mut l).is_err());
            assert!(
                commit(
                    &mut l,
                    dim,
                    Setting::LocalDimming(Some(false)),
                    Setting::LocalDimming(Some(true))
                )
                .is_err()
            );
            assert_eq!(d.borrow().power_reads, 0);
        }
        assert_eq!(d.borrow().mode_reads, 0);
        assert_eq!(Field::Resolution.simulated(&mut l).is_ok(), native);
        assert_eq!(d.borrow().mode_reads, usize::from(native));
        assert!(d.borrow().writes.is_empty());
    }
    Ok(())
}

#[test]
fn unknown_sku_layouts_cannot_authorize_a_panel_switch() -> Result<()> {
    let (mut l, d) = link(0x02b7);
    for flags in 0..=7 {
        d.borrow_mut().extra_sku = flags;
        assert_eq!(mini_led(&mut l)?, flags & 2 != 0);
    }
    for flags in [u8::MAX, 0x82, 10, 8] {
        d.borrow_mut().extra_sku = flags;
        assert!(set_dimming(&mut l, true).is_err());
        assert!(d.borrow().writes.is_empty());
        d.borrow_mut().power_reads = 0;
        assert!(Field::LocalDimming.simulated(&mut l).is_err());
        assert!(Field::Resolution.simulated(&mut l).is_err());
        assert_eq!(d.borrow().power_reads, 0);
        assert_eq!(d.borrow().mode_reads, 0);
    }
    Ok(())
}

#[test]
fn mini_led_edits_preserve_all_other_power_bits_and_check_readback() -> Result<()> {
    use Field::LocalDimming as dim;
    for pid in [0x02b7, 0x02b8, 0x02c5, 0x02c6, 0x02e0] {
        for before in 0..=u8::MAX {
            let (mut l, d) = link(pid);
            d.borrow_mut().support = true;
            d.borrow_mut().power = before;
            let a = Setting::LocalDimming(Some(before & 8 != 0));
            let b = Setting::LocalDimming(Some(before & 8 == 0));
            assert_eq!(dim.simulated(&mut l)?, Value::Laptop(a));
            commit(&mut l, dim, a, b)?;
            assert_eq!(d.borrow().writes, [vec![15, before ^ 8]]);
            assert_eq!(dim.simulated(&mut l)?, Value::Laptop(b));
            assert_eq!(d.borrow().mode_reads, 0);
        }
    }
    Ok(())
}

#[test]
fn dimming_never_restarts_consumed_charge_or_retries_an_uncertain_change() {
    use Field::LocalDimming as dim;
    let off = Setting::LocalDimming(Some(false));
    let on = Setting::LocalDimming(Some(true));
    for (support, flags, drift, ignore, writes) in [
        (false, 4, None, false, 0),
        (true, 12, None, false, 0),
        (true, 4, Some(2), false, 0),
        (true, 4, Some(3), false, 1),
        (true, 4, None, true, 1),
    ] {
        let (mut l, d) = link(0x02b8);
        d.borrow_mut().support = support;
        d.borrow_mut().power = flags;
        d.borrow_mut().change_at = drift;
        d.borrow_mut().ignore = ignore;
        assert!(commit(&mut l, dim, off, on).is_err());
        assert_eq!(d.borrow().writes.len(), writes);
        if drift.is_some() {
            assert_eq!(d.borrow().power & 4, 0);
        }
    }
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
