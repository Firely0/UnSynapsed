use super::*;
use crate::link::Transport;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

fn list(host: u16, guest: u16) -> [u8; 7] {
    let [a, b] = host.to_be_bytes();
    let [c, d] = guest.to_be_bytes();
    [2, 0, a, b, u8::from(guest != 0xffff), c, d]
}

#[test]
fn bundled_pairs_follow_the_host_and_keep_the_original_device() -> Result<()> {
    let mut found = 0;
    let mut hosts = std::collections::BTreeSet::new();
    for &(id, _) in receivers().filter(|r| host(r.0)) {
        let p = &PRODUCTS[&id];
        assert!(!p.bluetooth && (p.has_hardware() || p.dedicated()));
        assert!(hosts.insert(id));
        let empty = Inventory::parse(id, &list(id, 0xffff))?;
        assert!(empty.known() && !empty.available(Kind::of(id)));
        assert!(!supports(id, id));
        assert!(empty.status(id) == Status::Occupied);
        let mut choices = 0;
        for &(guest, _) in MICE.iter().chain(KEYBOARDS) {
            let after = Inventory::parse(id, &list(id, guest))?;
            let eligible = supports(id, guest);
            assert_eq!(eligible, after.known());
            assert_eq!(eligible, empty.status(guest) == Status::Empty);
            if !eligible {
                continue;
            }
            assert!(host(guest) || guest == 0x02da);
            assert_ne!(keyboard(guest), keyboard(id));
            assert!(empty.available(Kind::of(guest)));
            assert!(empty.paired(&after, guest)?);
            assert!(!after.available(Kind::Mouse) && !after.available(Kind::Keyboard));
            assert_eq!(after.status(guest), Status::Awake);
            assert!(check_connections(id, guest, &[id]).is_ok());
            assert!(check_connections(id, guest, &[id, guest]).is_err());
            assert!(check_connections(id, guest, &[id, PRODUCTS[&guest].model]).is_err());
            choices += 1;
        }
        assert!(choices > 0);
        found += choices;
    }
    assert_eq!((hosts.len(), found), (35, 400));
    for (a, b) in [
        (0x00b4, 0x25c),
        (0x00b8, 0x2d5),
        (0x2f5, 0x90),
        (DONGLE, 0x271),
        (0xab, 0x2da),
        (0x02d5, 0xdf),
    ] {
        assert!(supports(a, b) && !supports(b, a));
    }
    assert!(supports(0x9a, 0x27b));
    assert!(supports(0x25c, 0xa6));
    for (a, b) in [
        (0x25c, 0x9a),
        (0x25c, 0xb5), // Bluetooth sibling of Naga V2 HyperSpeed
        (0x25c, 0xc1),
        (0x25c, 0xbf),
        (0x25c, 0xa5),
        (0x25c, 0x007b),
    ] {
        assert!(!supports(a, b) && !supports(b, a));
    }
    Ok(())
}

#[derive(Default)]
struct State {
    rows: Cell<[u8; 7]>,
    primary: Cell<[u8; 3]>,
    commands: RefCell<Vec<Vec<u8>>>,
    events: RefCell<Vec<Event>>,
}

struct Usb(Rc<State>, u8, [u8; 90]);
impl Transport for Usb {
    fn send(&mut self, data: &[u8; 90]) -> Result<()> {
        let channel = self.1;
        assert!(data[1] & 31 < 31);
        self.2 = *data;
        match data[5..8] {
            [80, 0, 0xbf] | [3, 0, 0xc5] => {
                assert_eq!(data[1] & 0xe0, channel);
                assert!(data[8..88].iter().all(|b| *b == 0));
                if data[7] == 0xbf {
                    self.2[8..15].copy_from_slice(&self.0.rows.get());
                } else {
                    self.2[8..11].copy_from_slice(&self.0.primary.get());
                }
            }
            [1, 0, 0x46] | [3, 0, 0x41] | [2, 0, 0x42] => {
                self.0
                    .commands
                    .borrow_mut()
                    .push(data[7..8 + usize::from(data[5])].to_vec());
                if data[7] == 0x42 {
                    assert_eq!(data[1] & 0xe0, channel);
                    let mut rows = self.0.rows.get();
                    assert_eq!(&rows[5..7], &data[8..10]);
                    rows[4..7].copy_from_slice(&[0, 255, 255]);
                    self.0.rows.set(rows);
                } else {
                    assert_eq!(data[1] & 0xe0, channel ^ 0x80);
                }
            }
            _ => panic!("Unexpected pairing request"),
        }
        self.2[0] = 2;
        self.2[88] = self.2[2..88].iter().fold(0, |a, b| a ^ b);
        Ok(())
    }

    fn recv(&mut self) -> Result<[u8; 90]> {
        Ok(self.2)
    }
}
impl Events for Rc<State> {
    fn drain(&mut self) -> Result<Vec<Event>> {
        Ok(self.events.take())
    }
}
fn usb(id: u16) -> (Rc<State>, Link) {
    let keyboard = keyboard(id);
    let [hi, lo] = id.to_be_bytes();
    let state = Rc::new(State::default());
    state.rows.set(list(id, 0xffff));
    state.primary.set([if keyboard { 2 } else { 1 }, hi, lo]);
    let link = Link {
        pid: id,
        io: Box::new(Usb(state.clone(), if keyboard { 128 } else { 0 }, [0; 90])),
    };
    (state, link)
}

#[test]
fn scan_bind_and_remove_address_the_correct_channel_in_both_directions() -> Result<()> {
    let pairs = receivers().filter(|r| host(r.0)).flat_map(|&(id, _)| {
        MICE.iter()
            .chain(KEYBOARDS)
            .filter_map(move |&(guest, _)| supports(id, guest).then_some((id, guest)))
    });
    for (id, guest) in pairs {
        let (state, link) = usb(id);
        let mut review = Review::from_link(link)?;
        assert!(review.validate(id, Some(id)).is_err());
        let before = review.inventory;
        let mut session = Pairing::scan(
            review.claim(id)?,
            Box::new(state.clone()),
            Kind::of(guest),
            before,
        )?;
        state
            .events
            .borrow_mut()
            .push(Event::Found(vec![id, guest]));
        assert_eq!(session.advance(|| Ok(vec![id]))?, None);
        assert_eq!(session.found(), Some(&[guest][..]));
        assert_eq!(*state.commands.borrow(), [vec![0x46, 1]]);
        assert!(session.confirm(id, id).is_err());
        session.confirm(id, guest)?;
        let mut released = false;
        assert_eq!(
            session.advance_with(
                || Ok(vec![id]),
                |slots| {
                    assert_eq!(slots, before);
                    released = true;
                    Ok(())
                }
            )?,
            None
        );
        assert!(released);
        state.rows.set(list(id, guest));
        assert_eq!(session.advance(|| Ok(vec![id]))?, Some(guest));
        let mut review = Review::from_link(session.dock)?;
        assert!(review.validate(id, Some(id)).is_err());
        assert_eq!(review.remove(id, guest)?, before);
        let [a, b] = guest.to_be_bytes();
        assert_eq!(
            *state.commands.borrow(),
            [vec![0x46, 1], vec![0x41, 1, a, b], vec![0x42, a, b]]
        );
    }
    Ok(())
}

#[test]
fn malformed_or_changed_originals_never_allow_a_write() -> Result<()> {
    let (state, mut link) = usb(0xa6);
    for invalid in [[1, 0, 0xa5], [2, 0, 0xa6], [1, 0, 0], [0; 3]] {
        state.primary.set(invalid);
        assert!(Inventory::read(&mut link).is_err());
    }
    state.primary.set([1, 0, 0xa6]);
    for invalid in [
        list(0x25c, 0xffff),
        list(0xa6, 0xa6),
        [1, 1, 0, 0xa6, 0, 0, 0],
        [2, 0, 0, 0xa6, 1, 255, 255],
    ] {
        state.rows.set(invalid);
        assert!(Inventory::read(&mut link).is_err());
    }
    state.rows.set(list(0xa6, 0xffff));
    let before = Inventory::read(&mut link)?;
    state.primary.set([1, 0, 0xab]);
    assert!(Pairing::scan(link, Box::new(state.clone()), Kind::Keyboard, before).is_err());
    assert!(state.commands.borrow().is_empty());
    Ok(())
}
