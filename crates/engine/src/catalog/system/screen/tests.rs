use super::*;
use std::cell::{Cell, RefCell};

struct Fake {
    display: RefCell<Panel>,
    writes: Cell<usize>,
    ignore: Cell<bool>,
    disappear: Cell<u8>,
    unavailable: Cell<u8>,
    sku: Cell<&'static str>,
}
impl Fake {
    fn new() -> Self {
        Self {
            display: RefCell::new(Panel {
                key: "eDP-1".into(),
                size: (3840, 2400),
                rates: vec![240_000, 59_940, 240_000, 0, 60_000],
                rate: 240_000,
                signal: None,
                boe: false,
                colors: Ok(Profiles {
                    read_only: None,
                    names: vec!["Native.icm".into(), "Print.icc".into()],
                    current: "Native.icm".into(),
                }),
            }),
            writes: Cell::new(0),
            ignore: Cell::new(false),
            disappear: Cell::new(0),
            unavailable: Cell::new(0),
            sku: Cell::new(""),
        }
    }
}
impl Host for Fake {
    fn policy(&self, pid: u16) -> rates::Policy {
        rates::Policy::for_sku(pid, self.sku.get())
    }
    fn panel(&self) -> Result<Panel> {
        if self.unavailable.get() > 0 {
            self.unavailable.set(self.unavailable.get() - 1);
            bail!("Output unavailable");
        }
        Ok(self.display.borrow().clone())
    }
    fn set_rate(&self, _: &Panel, target: u32) -> Result<()> {
        self.writes.set(self.writes.get() + 1);
        if !self.ignore.get() {
            self.display.borrow_mut().rate = target;
            self.unavailable.set(self.disappear.take());
        }
        Ok(())
    }
    fn set_profile(&self, _: &Panel, name: &str) -> Result<()> {
        self.writes.set(self.writes.get() + 1);
        if !self.ignore.get() {
            self.display.borrow_mut().colors.as_mut().unwrap().current = name.into();
            self.unavailable.set(self.disappear.take());
        }
        Ok(())
    }
}
fn edit(h: &Fake, s: &mut Service, before: View, action: Action) -> Result<View> {
    s.edit(
        h,
        Request { before, action },
        Instant::now(),
        Some(Source::Plugged),
    )
}
#[test]
fn panel_capabilities_match_the_declared_sections() {
    use crate::catalog::PRODUCTS;
    for (name, count) in [(RATE, 29), (DISPLAY, 12), (COLOR, 21), (ICC, 8)] {
        let mut active = 0;
        for p in PRODUCTS.values().filter(|p| p.family == "Laptop") {
            if handles(p.pid, name) {
                active += 1;
                let tabs = p.tabs();
                assert!(tabs.iter().any(|t| {
                    crate::panels::for_tab(p.model, t)
                        .iter()
                        .any(|g| g.title == name)
                }));
                assert!(p.matches_setting(&name.to_lowercase()));
            }
        }
        assert_eq!(active, count, "{name}");
    }
}
#[test]
fn conditional_laptop_panels_use_only_the_active_os_modes() -> Result<()> {
    let h = Fake::new();
    let mut s = Service::default();
    for pid in [
        0x0234, 0x023b, 0x026d, 0x0276, 0x0279, 0x027a, 0x028a, 0x028b, 0x028c,
    ] {
        h.display.borrow_mut().rates = vec![240_000];
        let one = s.read(pid, &h)?;
        assert!(edit(&h, &mut s, one, Action::Try(60_000)).is_err());
        h.display.borrow_mut().rates.push(60_000);
        let two = s.read(pid, &h)?;
        assert!(edit(&h, &mut s, two.clone(), Action::Battery(true)).is_err());
        let preview = edit(&h, &mut s, two, Action::Try(60_000))?;
        let restored = edit(&h, &mut s, preview, Action::Revert)?;
        assert_eq!(restored.panel.rate, 240_000);
    }
    assert_eq!(h.writes.get(), 18);
    assert!(s.read(0x0224, &h).is_err());
    Ok(())
}

#[test]
fn panel_filter_needs_a_complete_matching_sku_and_never_creates_an_os_mode() -> Result<()> {
    let h = Fake::new();
    let mut s = Service::default();
    h.display.borrow_mut().rates = vec![
        59_940, 100_000, 119_880, 144_000, 165_000, 239_760, 360_000, 440_000,
    ];
    for (pid, sku, allowed) in [
        (0x029e, "RZ09-0485YEC3-R3U1", &[60, 360][..]),
        (0x029e, "RZ09-0485ZED3", &[60, 240]),
        (0x029e, "RZ09-0485YEF3", &[60, 144]),
        (0x02b6, "RZ09-0508XEJ3", &[60, 120, 240]),
        (0x02b7, "RZ09-0510XEM3", &[60, 120, 240]),
        (0x02c5, "RZ09-0530XEJ3", &[120, 240]),
        (0x02c5, "RZ09-0530XEM3", &[60, 120]),
        (0x02c5, "RZ09-0530XEN3", &[60, 240]),
        (0x02c5, "RZ09-0530XES3", &[60, 120]),
        (0x02c6, "RZ09-0528XEJ3", &[120, 240]),
        (0x02c6, "RZ09-0528XEN3", &[60, 240]),
        (0x02c7, "RZ09-0529XEM3", &[120, 240]),
        (0x02c7, "RZ09-0529XEN3", &[60, 120, 240]),
        (0x02e0, "RZ09-0581XEM3", &[120, 240]),
        (0x02e0, "RZ09-0581XEN3", &[60, 240]),
        (0x02e1, "RZ09-0582XEJ3", &[120, 240]),
        (0x02e1, "RZ09-0582XEN3", &[60, 120, 240]),
    ] {
        h.sku.set(sku);
        let view = s.read(pid, &h)?;
        for &rate in &view.panel.rates {
            assert_eq!(
                view.rate_allowed(rate),
                allowed.contains(&((rate + 500) / 1000)),
                "{pid:04X} {rate}"
            );
        }
        assert_eq!(view.battery_rate(), allowed.contains(&60).then_some(59_940));
        // OS offers fractional values. An integer target cannot replace one.
        assert!(!view.rate_allowed(60_000));
        assert!(edit(&h, &mut s, view.clone(), Action::Try(60_000)).is_err());
        assert!(edit(&h, &mut s, view, Action::Try(165_000)).is_err());
    }
    for sku in [
        "",
        "RZ09-0528XEJ",
        "RZ09-0529XEJ3",
        "RZ09-0528XEH3",
        "RZ09-0528éJ3",
        "RZ09-0528XEJ3-x",
        "RZ09-0528XEJ3-R3U1 copy",
        "Default string",
    ] {
        h.sku.set(sku);
        let view = s.read(0x02c6, &h)?;
        assert_eq!(view.policy, rates::Policy::Os);
        assert!(view.panel.rates.iter().all(|&rate| view.rate_allowed(rate)));
    }
    assert_eq!(h.writes.get(), 0);
    Ok(())
}

#[test]
fn panel_advice_requires_the_exact_controller_sku_and_installed_manufacturer() -> Result<()> {
    let h = Fake::new();
    let mut s = Service::default();
    for (pid, sku) in [
        (0x02b7, "RZ09-0510AAJ1"),
        (0x02c5, "RZ09-0530AAS1"),
        (0x02c6, "RZ09-0528AAN1"),
        (0x02c7, "RZ09-0529AAM1"),
        (0x02e0, "RZ09-0581AAJ1"),
        (0x02e1, "RZ09-0582AAJ1"),
    ] {
        h.sku.set(sku);
        h.display.borrow_mut().boe = false;
        assert!(!s.read(pid, &h)?.check_panel_separately());
        h.display.borrow_mut().boe = true;
        assert!(s.read(pid, &h)?.check_panel_separately());
        h.sku.set("");
        assert!(!s.read(pid, &h)?.check_panel_separately());
        h.sku.set("RZ09-0508AAJ1");
        assert!(!s.read(pid, &h)?.check_panel_separately());
        assert!(!s.read(0x02b6, &h)?.check_panel_separately());
    }
    assert_eq!(h.writes.get(), 0);
    Ok(())
}

#[test]
fn dynamic_panel_reference_appears_only_if_the_os_exposes_it() -> Result<()> {
    let h = Fake::new();
    for (sku, rate) in [
        ("RZ09-0509XEK3", 300_000),
        ("RZ09-0509XEM3", 200_000),
        ("RZ09-0509XEP3", 200_000),
        ("RZ09-0509XER3", 240_000),
    ] {
        let mut s = Service::default();
        h.sku.set(sku);
        h.display.borrow_mut().rate = 60_000;
        h.display.borrow_mut().rates = vec![60_000, 165_000];
        let v = s.read(0x02b8, &h)?;
        assert!(v.panel_rate().is_none());
        assert!(v.rate_allowed(165_000));
        h.display.borrow_mut().rates.push(rate);
        assert_eq!(s.read(0x02b8, &h)?.panel_rate(), Some(rate));
    }
    assert_eq!(h.writes.get(), 0);
    Ok(())
}

#[test]
fn sku_filters_manual_and_battery_changes_without_stranding_an_unlisted_original() -> Result<()> {
    let h = Fake::new();
    let mut s = Service::default();
    h.sku.set("RZ09-0528XEJ3");
    h.display.borrow_mut().rates.extend([165_000, 120_000]);
    h.display.borrow_mut().rate = 165_000;
    let view = s.read(0x02c6, &h)?;
    assert!(view.panel.battery().is_some() && view.battery_rate().is_none());
    assert!(edit(&h, &mut s, view.clone(), Action::Battery(true)).is_err());
    assert!(edit(&h, &mut s, view.clone(), Action::Try(60_000)).is_err());
    assert_eq!(h.writes.get(), 0);
    let testing = edit(&h, &mut s, view, Action::Try(120_000))?;
    h.sku.set("RZ09-0528XEN3");
    assert!(edit(&h, &mut s, testing.clone(), Action::Keep).is_err());
    let restored = s
        .update(&h, testing.testing.unwrap(), Some(Source::Plugged))
        .unwrap()?;
    assert_eq!(restored.panel.rate, 165_000);
    assert_eq!(h.writes.get(), 2);
    assert!(!restored.battery_ready());
    let active = edit(&h, &mut s, restored, Action::Try(240_000))?;
    let selected = edit(&h, &mut s, active, Action::Keep)?;
    assert!(selected.battery_ready());
    h.sku.set("RZ09-0528XEJ3");
    assert!(edit(&h, &mut s, selected, Action::Battery(true)).is_err());
    assert_eq!(h.writes.get(), 3);
    Ok(())
}

#[test]
fn fractional_sixty_is_not_a_high_rate_power_pair() -> Result<()> {
    let h = Fake::new();
    h.display.borrow_mut().rates = vec![59_940];
    h.display.borrow_mut().rate = 60_060;
    let mut s = Service::default();
    let v = s.read(0x02b7, &h)?;
    assert_eq!(v.battery_rate(), Some(59_940));
    assert!(!v.battery_ready());
    assert!(edit(&h, &mut s, v, Action::Battery(true)).is_err());
    assert_eq!(h.writes.get(), 0);
    Ok(())
}

#[test]
fn rate_preview_reverts_unless_explicitly_kept() -> Result<()> {
    let h = Fake::new();
    let mut s = Service::default();
    let v = s.read(711, &h)?;
    assert_eq!(v.panel.rates, [59940, 60000, 240000]);
    assert_eq!(hz(59940), "59.94 Hz");
    assert_eq!(hz(60000), "60 Hz");
    assert_eq!(v.panel.battery(), Some(60000));
    assert!(edit(&h, &mut s, v.clone(), Action::Try(440000)).is_err());
    let preview = edit(&h, &mut s, v.clone(), Action::Try(60000))?;
    assert_eq!(h.panel()?.rate, 60000);
    assert!(edit(&h, &mut s, v, Action::Keep).is_err());
    let expire = preview.testing.unwrap();
    assert!(
        s.update(&h, expire - Duration::from_millis(1), None)
            .is_none()
    );
    assert!(
        s.edit(
            &h,
            Request {
                before: preview,
                action: Action::Keep
            },
            expire,
            None
        )
        .is_err()
    );
    let restored = s.update(&h, expire, None).unwrap()?;
    assert_eq!(restored.panel.rate, 240000);
    let next = edit(&h, &mut s, restored, Action::Try(59940))?;
    let kept = edit(&h, &mut s, next, Action::Keep)?;
    assert!(kept.testing.is_none() && s.running().is_none());
    assert_eq!(h.panel()?.rate, 59940);
    assert_eq!(h.writes.get(), 3);
    Ok(())
}
#[test]
fn power_transitions_never_take_over_a_new_display() -> Result<()> {
    let h = Fake::new();
    let mut s = Service::default();
    let now = Instant::now();
    let v = s.read(711, &h)?;
    edit(&h, &mut s, v, Action::Battery(true))?;
    assert!(s.update(&h, now, None).is_none());
    assert_eq!(h.writes.get(), 0);
    let dc = s.update(&h, now, Some(Source::Battery)).unwrap()?;
    assert_eq!(dc.panel.rate, 60000);
    assert!(s.update(&h, now, Some(Source::Battery)).is_none());
    let ac = s.update(&h, now, Some(Source::Plugged)).unwrap()?;
    assert_eq!(ac.panel.rate, 240000);
    h.display.borrow_mut().key = "eDP-2".into();
    assert!(s.update(&h, now, Some(Source::Battery)).unwrap().is_err());
    assert!(s.running().is_none());
    assert_eq!(h.writes.get(), 2);
    let v = s.read(711, &h)?;
    edit(&h, &mut s, v, Action::Try(60000))?;
    h.display.borrow_mut().rate = 59940;
    assert!(s.restore(&h).is_err());
    assert_eq!(h.panel()?.rate, 59940);
    assert_eq!(h.writes.get(), 3);
    Ok(())
}
#[test]
fn plugging_in_waits_for_the_same_panel_before_restoring_the_desktop_rate() -> Result<()> {
    for changed in [false, true] {
        let h = Fake::new();
        let mut s = Service::default();
        let now = Instant::now();
        let v = s.read(711, &h)?;
        edit(&h, &mut s, v, Action::Battery(true))?;
        s.update(&h, now, Some(Source::Battery)).unwrap()?;
        h.unavailable.set(1);
        assert!(s.update(&h, now, Some(Source::Plugged)).is_none());
        assert_eq!(s.running(), Some(711));
        assert_eq!(h.writes.get(), 1);
        if changed {
            h.display.borrow_mut().key = "eDP-2".into();
        }
        let later = now + Duration::from_secs(1);
        let result = s.update(&h, later, Some(Source::Plugged)).unwrap();
        if changed {
            assert!(result.is_err());
            assert_eq!(h.writes.get(), 1);
        } else {
            assert_eq!(result?.panel.rate, 240_000);
            assert_eq!(h.writes.get(), 2);
        }
        assert!(s.running().is_none());
    }
    Ok(())
}

#[test]
fn a_confirmed_default_remains_readable_without_a_selectable_icc_list() -> Result<()> {
    let h = Fake::new();
    let mut s = Service::default();
    h.display
        .borrow_mut()
        .colors
        .as_mut()
        .unwrap()
        .names
        .clear();
    let view = s.read(0x02c7, &h)?;
    let active = view.panel.colors.as_ref().unwrap();
    assert_eq!(active.current, "Native.icm");
    assert!(active.read_only.is_some());
    assert!(edit(&h, &mut s, view, Action::Profile(0)).is_err());
    h.display.borrow_mut().colors.as_mut().unwrap().names =
        vec!["Native.icm".into(), "Print.icc".into()];
    h.display.borrow_mut().colors.as_mut().unwrap().read_only = Some("Read only");
    let locked = s.read(0x02c7, &h)?;
    assert!(edit(&h, &mut s, locked, Action::Profile(1)).is_err());
    assert_eq!(h.writes.get(), 0);
    Ok(())
}

#[test]
fn interrupted_icc_confirmation_restores_only_our_selection_on_the_original_display() -> Result<()>
{
    for case in [
        "returned",
        "another",
        "profile",
        "scope",
        "missing",
        "lost read",
        "power",
    ] {
        let h = Fake::new();
        let mut s = Service::default();
        let mut view = s.read(0x02b7, &h)?;
        if case == "power" {
            view = edit(&h, &mut s, view, Action::Battery(true))?;
        }
        h.disappear.set(1);
        assert!(edit(&h, &mut s, view.clone(), Action::Profile(1)).is_err());
        assert_eq!(h.writes.get(), 1);
        assert_eq!(s.running(), Some(0x02b7));
        assert!(edit(&h, &mut s, view, Action::Try(60_000)).is_err());
        assert!(s.read(0x02b7, &h).is_err());
        let later = Instant::now() + Duration::from_secs(1);
        h.display.borrow_mut().key = "external".into();
        assert!(s.update(&h, later, None).is_none());
        assert_eq!(h.writes.get(), 1);
        if case == "another" {
            for _ in 0..15 {
                let _ = s.update(&h, later, None);
            }
            assert_eq!(h.writes.get(), 1);
            assert_eq!(s.running(), None);
            continue;
        }
        h.display.borrow_mut().key = "eDP-1".into();
        match case {
            "profile" => {
                let mut panel = h.display.borrow_mut();
                let profiles = panel.colors.as_mut().unwrap();
                profiles.current = "Other.icc".into();
                profiles.names.push("Other.icc".into());
            }
            "scope" => {
                h.display.borrow_mut().colors.as_mut().unwrap().read_only = Some("Read only")
            }
            "missing" => h
                .display
                .borrow_mut()
                .colors
                .as_mut()
                .unwrap()
                .names
                .retain(|n| n != "Native.icm"),
            "lost read" => h.disappear.set(1),
            _ => (),
        }
        let result = s.update(&h, later + Duration::from_secs(2), None);
        if matches!(case, "profile" | "scope" | "missing") {
            assert!(result.unwrap().is_err());
            assert_eq!(h.writes.get(), 1);
        } else {
            let result = if case == "lost read" {
                assert!(result.is_none());
                s.update(&h, later + Duration::from_secs(3), None)
            } else {
                result
            };
            assert_eq!(result.unwrap()?.panel.colors.unwrap().current, "Native.icm");
            assert_eq!(h.writes.get(), 2);
        }
        if case == "power" {
            assert_eq!(s.running(), Some(0x02b7));
            assert!(s.restore(&h).is_ok());
        }
        assert!(s.running().is_none());
    }
    Ok(())
}

#[test]
fn reject_changed_profile_lists_invalid_actions_and_ignored_writes() -> Result<()> {
    let h = Fake::new();
    let mut s = Service::default();
    let v = s.read(711, &h)?;
    assert!(edit(&h, &mut s, v.clone(), Action::Profile(99)).is_err());
    let v = edit(&h, &mut s, v, Action::Profile(1))?;
    assert_eq!(v.panel.colors.as_ref().unwrap().current, "Print.icc");
    h.display
        .borrow_mut()
        .colors
        .as_mut()
        .unwrap()
        .names
        .push("Other.icc".into());
    assert!(edit(&h, &mut s, v, Action::Profile(0)).is_err());
    let v = s.read(711, &h)?;
    h.ignore.set(true);
    assert!(edit(&h, &mut s, v.clone(), Action::Profile(0)).is_err());
    assert!(edit(&h, &mut s, v, Action::Try(60000)).is_err());
    assert_eq!(h.writes.get(), 3);
    assert!(s.running().is_none());
    Ok(())
}

#[test]
fn a_lost_confirmation_reverts_only_the_panel_and_mode_we_changed() -> Result<()> {
    for drift in 0..=2 {
        let h = Fake::new();
        let mut s = Service::default();
        let v = s.read(711, &h)?;
        h.disappear.set(2);
        assert!(edit(&h, &mut s, v, Action::Try(60_000)).is_err());
        assert_eq!(s.running(), Some(711));
        assert!(s.read(711, &h).is_err());
        let later = Instant::now() + Duration::from_secs(1);
        assert!(s.update(&h, later, None).is_none());
        assert_eq!(h.writes.get(), 1);
        match drift {
            1 => h.display.borrow_mut().key = "another".into(),
            2 => h.display.borrow_mut().rate = 59_940,
            _ => {}
        }
        let result = s.update(&h, later + Duration::from_secs(1), None).unwrap();
        if drift == 0 {
            assert_eq!(result?.panel.rate, 240_000);
            assert_eq!(h.writes.get(), 2);
        } else {
            assert!(result.is_err());
            assert_eq!(h.writes.get(), 1);
        }
        assert!(s.running().is_none());
    }
    Ok(())
}

#[test]
fn lost_read_during_restore_does_not_resend_the_rate() -> Result<()> {
    let h = Fake::new();
    let mut s = Service::default();
    let v = s.read(711, &h)?;
    edit(&h, &mut s, v, Action::Try(60_000))?;
    h.disappear.set(1);
    assert!(s.restore(&h).is_err());
    assert_eq!(s.restore(&h)?.panel.rate, 240_000);
    assert_eq!(h.writes.get(), 2);
    assert!(s.running().is_none());
    Ok(())
}

#[test]
fn external_screen_uses_its_own_modes_and_has_no_battery_rule() -> Result<()> {
    for name in [MONITOR_RATE, COLOR] {
        assert!(handles(FAST, name));
        assert!(!handles(crate::catalog::display::STANDARD, name));
        let p = &crate::catalog::PRODUCTS[&FAST];
        assert!(p.tabs().iter().any(|tab| {
            crate::panels::for_tab(p.model, tab)
                .iter()
                .any(|g| g.title == name)
        }));
    }
    let h = Fake::new();
    let mut s = Service::default();
    {
        let mut external = h.display.borrow_mut();
        external.key = "DP-1".into();
        external.rate = 165000;
        external.rates = vec![60000, 144000, 165000];
    }
    let before = s.read(FAST, &h)?;
    assert!(edit(&h, &mut s, before.clone(), Action::Battery(true)).is_err());
    assert!(edit(&h, &mut s, before.clone(), Action::Try(240000)).is_err());
    let preview = edit(&h, &mut s, before, Action::Try(144000))?;
    assert!(s.read(711, &Fake::new()).is_err());
    assert_eq!(s.running(), Some(FAST));
    let reverted = s.update(&h, preview.testing.unwrap(), None).unwrap()?;
    assert_eq!(reverted.panel.rate, 165000);
    let profile = edit(&h, &mut s, reverted, Action::Profile(1))?;
    assert_eq!(profile.panel.colors.unwrap().current, "Print.icc");
    Ok(())
}
