use super::super::{Protocol, tests::Script};
use super::*;
use crate::catalog::Charge;
use std::cell::Cell;

#[test]
fn the_inventory_only_probes_models_with_an_explicit_bluetooth_battery() {
    let mut count = 0;
    for &pid in PRODUCTS.keys() {
        assert_eq!(
            BatteryPoll::supports(pid),
            input_battery(pid) || pid == KITTY_V3
        );
        count += usize::from(BatteryPoll::supports(pid));
    }
    assert_eq!(count, 41);
}

#[test]
fn a_slow_first_peer_yields_the_next_scan_without_carrying_a_sample_forward() {
    let peers = [0xe9, 0xba, KITTY_V3].map(|pid| Unit::paired(pid, b"paired"));
    let mut poll = BatteryPoll::default();
    let value = (82, Charge::Known(false));
    for (i, &expected) in peers.iter().enumerate() {
        let available = Cell::new(true);
        let fresh = poll.collect(
            &peers,
            || available.get(),
            |unit, _| {
                available.set(false);
                assert_eq!(unit, expected);
                if i == 1 {
                    anyhow::bail!("Bluetooth timeout")
                }
                Ok(value)
            },
        );
        if i == 1 {
            assert!(fresh.is_empty());
        } else {
            assert_eq!(fresh, [(expected.pid, value)].into());
        }
    }
    let empty = poll.collect(&peers, || false, |_, _| panic!("queued action"));
    assert!(empty.is_empty());
    assert!(poll.collect(&[], || true, |_, _| panic!()).is_empty());
    assert_eq!(poll.next, None);
}

#[test]
fn an_interruption_between_queries_leaves_the_editor_usable() -> Result<()> {
    for allowed in 0..3 {
        let pid = 0xe9;
        let unit = Unit::paired(pid, b"mouse");
        let io = Script::default();
        io.stream().bind(unit)?;
        if allowed > 0 {
            io.reply(&[1]);
        }
        if allowed > 1 {
            io.reply(&[127]);
        }
        let result = read(&io, unit, &mut || io.sends.borrow().len() < allowed);
        assert!(result.is_err());
        assert_eq!(io.sends.borrow().len(), allowed);
        assert!(io.replies.borrow().is_empty());
        io.stream().ready()?;
        io.reply(&[2]);
        assert_eq!(Protocol { io: &io, pid }.get([3, 0x82, 0, 0], 1)?, [2]);
    }
    Ok(())
}

#[test]
fn a_replacement_cannot_supply_a_skipped_or_failed_battery_read() -> Result<()> {
    let first = Unit::paired(0xe9, b"first");
    let replacement = Unit::paired(first.pid, b"replacement");
    let io = Script::default();
    io.stream().bind(replacement)?;
    let mut poll = BatteryPoll::default();
    let sample = poll.collect(
        &[
            first,
            Unit::new(0xba, b"USB", 1),
            Unit::paired(0xe7, b"other"),
        ],
        || true,
        |peer, proceed| {
            assert_eq!(peer, first);
            read(&io, peer, proceed)
        },
    );
    assert!(sample.is_empty());
    assert!(io.sends.borrow().is_empty());

    io.reply(&[1]);
    io.reply(&[127]);
    io.reply(&[1]);
    let sample = poll.collect(
        &[replacement],
        || true,
        |peer, proceed| read(&io, peer, proceed),
    );
    assert_eq!(
        sample,
        [(replacement.pid, (49, Charge::Known(true)))].into()
    );
    Ok(())
}
