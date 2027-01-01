use super::*;

#[test]
fn reviewed_strip_lengths_reject_another_table_or_an_empty_port() -> Result<()> {
    for pid in [strips::USB, strips::WIRELESS] {
        let mut link = fake(pid);
        let field = Control::Ports;
        let old = field.read(&mut link)?;
        let Value::Ports(mut p) = old else { panic!() };
        p.configured[2] = 30;
        let next = Value::Ports(p);
        field.change(&mut link, old, next)?;
        assert_eq!(field.read(&mut link)?, next);
        p.configured[1] = 18;
        assert!(field.change(&mut link, old, Value::Ports(p)).is_err());
        assert_eq!(field.read(&mut link)?, next);
        field.change(&mut link, next, old)?;
    }
    Ok(())
}

#[test]
fn argb_live_channel_names_keep_stored_profile_keys_distinct() {
    for zone in 26..=31 {
        let live = Control::Zone { tx: 0x3f, zone };
        let stored = Control::Brightness {
            tx: 0x3f,
            extended: true,
            zone,
        };
        assert_eq!(
            live.label(),
            format!("Live channel {} brightness", zone - 25)
        );
        assert_eq!(stored.label(), format!("Channel {} brightness", zone - 25));
        assert_eq!(saved::setting_key(live), format!("zone-{zone}"));
        assert_ne!(saved::setting_key(live), saved::setting_key(stored));
    }
}

#[test]
fn usb_argb_aggregate_requires_individual_effect_readback() -> Result<()> {
    struct Aggregate {
        reply: [u8; 90],
        wrong_zone: bool,
        geometry: [u8; 5],
    }
    impl crate::link::Transport for Aggregate {
        fn send(&mut self, b: &[u8; 90]) -> Result<()> {
            assert_eq!(b[1], 0x3f);
            let mut response = *b;
            response[0] = 2;
            let bytes = match (b[6], b[7]) {
                (15, 0x80) => self.geometry.to_vec(),
                (0, 0xb5) => vec![3, 6, 0, 3, 0, 0, 0, 0, 0, 8, 0, 6, 0, 74],
                (15, 0x88) => vec![6, 26, 6, 27, 12, 28, 12, 29, 8, 30, 6, 31, 24],
                (15, 0x81) if b[8] == 0 => vec![0, 0, 1, 3, 8],
                (15, 0x81) => {
                    response[0] = 5;
                    vec![]
                }
                (15, 0x82) => vec![0, if self.wrong_zone { 0 } else { b[9] }, 3, 0, 0, 0],
                _ => panic!("Unexpected request: {:02x}/{:02x}", b[6], b[7]),
            };
            response[5] = bytes.len() as u8;
            response[8..8 + bytes.len()].copy_from_slice(&bytes);
            response[88] = response[2..88].iter().fold(0, |a, b| a ^ b);
            self.reply = response;
            Ok(())
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            Ok(self.reply)
        }
    }
    let open = |wrong_zone, geometry| Link {
        pid: strips::USB,
        io: Box::new(Aggregate {
            reply: [0; 90],
            wrong_zone,
            geometry,
        }),
    };
    let geometry = [0, 0x19, 3, 6, 80];
    let mut link = open(false, geometry);
    assert_eq!(
        regions(&mut link, 0x3f)?,
        [26, 29, 30, 31].map(|zone| Control::Zone { tx: 0x3f, zone })
    );
    let control = effect_control(&mut link, 0x3f, 29)?;
    assert_eq!(control.read_at(&mut link, 0)?, Value::Effect(3, [0; 3]));
    assert!(effect_control(&mut link, 0x3f, 27).is_err());
    assert!(effect_control(&mut open(true, geometry), 0x3f, 29).is_err());
    assert!(effect_control(&mut open(false, [0, 0x19, 3, 3, 80]), 0x3f, 29).is_err());
    Ok(())
}

#[test]
fn wireless_argb_uses_only_advertised_physical_ports() {
    let mut link = fake(0xf2c);
    assert!(regions(&mut link, 0x3f).is_err());
    assert_eq!(
        regions(&mut link, 0x1f).unwrap(),
        [26, 28].map(|zone| Control::Zone { tx: 0x1f, zone })
    );
}

#[test]
fn physical_dock_region_fifteen_is_local_to_the_receiver() {
    let mut sim = Simulated::default();
    sim.values.insert((15, 0, 0, 0), vec![15, 25, 3, 1, 1]);
    let mut link = Link {
        pid: 0xa4,
        io: Box::new(sim),
    };
    assert!(regions(&mut link, 0x1f).is_err());
    assert_eq!(
        regions(&mut link, 0xff).unwrap(),
        [Control::Zone { tx: 0xff, zone: 15 }]
    );
}

#[test]
fn dock_lighting_is_limited_to_its_own_address_and_region() {
    let mut link = fake(0xa4);
    assert!(regions(&mut link, 0x1f).is_err());
    assert_eq!(
        regions(&mut link, 0xff).unwrap(),
        [Control::Zone { tx: 0xff, zone: 10 }]
    );
    let c = Control::Brightness {
        tx: 0xff,
        extended: true,
        zone: 15,
    };
    assert!(PRODUCTS[&0xa4].controls.contains(&c));
    let mut sim = Simulated::default();
    let log = sim.writes.clone();
    // A plausible brightness value echoed from the wrong selector
    // must not authorize a saved write.
    sim.values.insert((15, 4, 1, 15), vec![0, 15, 127]);
    link.io = Box::new(sim);
    assert!(
        c.change(&mut link, Value::Brightness(127), Value::Brightness(73))
            .is_err()
    );
    assert!(log.borrow().is_empty());
}
