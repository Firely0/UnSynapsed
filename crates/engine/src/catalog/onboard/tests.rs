use super::*;
#[test]
fn paired_profile_keys_keep_the_exact_directory_checked_during_selection() -> Result<()> {
    for &pid in PRODUCTS.keys().filter(|&&id| bluetooth(id)) {
        let capacity = MODELS[&PRODUCTS[&pid].model].slots;
        for active in 1..=capacity {
            let ids = (1..=capacity).collect::<Vec<_>>();
            let inv = wireless_inventory(pid, capacity, active, ids.clone())?;
            assert_eq!(
                inv.key(inv.active)?,
                crate::model::Slot::named(active, &format!("Profile {active}"))
            );
            assert!(wireless_inventory(pid, capacity, active, vec![]).is_err());
            assert!(wireless_inventory(pid, capacity, active, vec![active, active]).is_err());
            assert!(wireless_inventory(pid, capacity + 1, active, ids).is_err());
        }
    }
    Ok(())
}

#[test]
fn table_matches_the_complete_model_catalog() {
    assert_eq!(MODELS.len(), 336);
    for &model in crate::product::LAYOUTS.keys() {
        let s = MODELS[&model];
        let main = &PRODUCTS[&model];
        if s.slots > 0 {
            assert!(spec(model).is_some() || main.dedicated(), "{model:04X}");
        } else {
            assert!(spec(model).is_none());
        }
        assert!(s.slots > 1 || SLOTS.iter().all(|(n, _)| !s.permits(*n)));
    }
    for p in PRODUCTS.values() {
        if spec(p.pid).is_some() {
            assert!(!p.dedicated() && !p.bluetooth && p.interface.is_some());
            assert!(matches!(p.variant, "Main" | "Receiver" | "USB"));
        }
    }
}
#[cfg(test)]
use crate::bindings::SLOTS;

#[test]
fn macro_storage_uses_only_confirmed_catalog_routes_and_never_changes_mode() -> Result<()> {
    use crate::device::MacroStorage;
    let mut supported = BTreeSet::new();
    for p in PRODUCTS.values() {
        if p.dedicated() {
            continue;
        }
        let expected = spec(p.pid).is_some_and(|s| s.allows_macro_bindings());
        assert_eq!(MacroStorage::supported(p.pid), expected, "{:04x}", p.pid);
        if expected {
            supported.insert(p.model);
        }
    }
    assert_eq!(supported.len(), 75);
    for pid in [0x0228, 0x02b3, 0x02b4, 0x00a7] {
        let (mut link, state) = device(pid);
        assert!(link.macro_storage().is_err());
        assert!(state.borrow().writes.is_empty());
        state.borrow_mut().driver = false;
        state
            .borrow_mut()
            .keys
            .insert([1, 64, 1], vec![3, 3, 0, 7, 1, 0, 0]);
        let report = link.macro_storage()?;
        assert_eq!(report.memory.available, 65536);
        assert_eq!(report.references, Ok([(7, [1].into())].into()), "{pid:04x}");
        assert_eq!(report.free_ids(), Some(99));
        assert!(state.borrow().writes.is_empty());
    }
    Ok(())
}

#[test]
fn reclusa_x_mini_keeps_fixed_controls_without_exposing_profile_storage() {
    let pid = 0x2e3;
    let limits = MODELS[&pid];
    assert_eq!((limits.protocol, limits.slots), ("none", 0));
    assert!(!limits.allows_macro_bindings());
    assert!(spec(pid).is_none());
    assert!(actuation::priority_on_customize(pid));
    assert!(actuation::gaming::custom(pid));
    assert!(actuation::behavior::interrupts(pid));
    assert!(super::super::polling::profile_keyboard(pid));
    assert!(crate::game_keys::assignments::board(&PRODUCTS[&pid]));

    struct NoReports;
    impl Transport for NoReports {
        fn send(&mut self, _: &[u8; 90]) -> Result<()> {
            panic!("No profile reports on a fixed switch table")
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            panic!("No profile reads on a fixed switch table")
        }
    }
    let mut link = Link {
        pid,
        io: Box::new(NoReports),
    };
    assert!(inspect(&mut link).is_err());
    assert!(active(&mut link).is_err());
    assert_eq!(baseline(&mut link).unwrap(), None);
}

#[test]
fn id_lists_require_consistent_unique_occupied_slots() {
    for limit in [4, 5, 6] {
        assert_eq!(ids(&[limit, 1, 0, 0], 1, limit, false).unwrap(), vec![1]);
        assert_eq!(
            ids(&[2, limit, 1, 0], 2, limit, false).unwrap(),
            vec![1, limit]
        );
        for bad in [
            vec![],
            vec![limit],
            vec![2, 1],
            vec![limit, 1, 1],
            vec![2, 1, 0],
            vec![2, 1, limit + 1],
            vec![2, 1, 2, 3],
        ] {
            assert!(ids(&bad, 2, limit, false).is_err());
        }
    }
}

use crate::{
    bindings::{ActionKind, Binding, Step},
    link::Transport,
    product::Assignment,
};
use std::{cell::RefCell, rc::Rc};

#[cfg(test)]
mod local_activation;
#[cfg(test)]
mod macro_revalidation;

struct State {
    active: u8,
    serial: u8,
    plate: u8,
    changed_macro: bool,
    wrong_offset: bool,
    reject_name: Option<(u8, u8, u8)>,
    wrong_count: bool,
    mode_reply: Option<Vec<u8>>,
    short_mode: bool,
    directory: Option<Vec<u8>>,
    first_directory: Option<Vec<u8>>,
    fixed_echo: Option<u8>,
    clobber_live: bool,
    replace_after_first_key: bool,
    after_second_header: Option<HeaderChange>,
    after_header_write: Option<(u8, HeaderChange)>,
    lose_allocation_reply: bool,
    export_reads: bool,
    driver: bool,
    function_row: Option<(u8, bool)>,
    slots: BTreeMap<u8, Vec<u8>>,
    dpi: BTreeMap<u8, Vec<u8>>,
    keys: BTreeMap<[u8; 3], Vec<u8>>,
    requests: Vec<(u8, u8)>,
    writes: Vec<(u8, u8)>,
}
type HeaderChange = fn(&mut State);

struct Device {
    pid: u16,
    inner: Rc<RefCell<State>>,
    reply: [u8; 90],
    flash: Link,
    spec: Spec,
}
impl Transport for Device {
    fn send(&mut self, req: &[u8; 90]) -> Result<()> {
        let mut s = self.inner.borrow_mut();
        let (class, op) = (req[6], req[7]);
        let expected = match (self.pid, class, op) {
            (_, 2, 0xa8) => s.function_row.unwrap().0,
            (0x67, 4, _) => 0xff,
            (0x67, 15, _) => 0x1f,
            _ => self.spec.tx,
        };
        if (matches!(
            self.pid,
            0x0067 | 0x008f | 0x0090 | 0x00a7 | 0x00a8 | 0x00e3
        ) || (self.pid == 0x0099 && req[8] == 0))
            && (class, op) == (2, 0x8c)
        {
            assert!(req[1] < 31);
        } else {
            assert_eq!(req[1], expected);
        }
        let a = &req[8..8 + req[5] as usize];
        s.requests.push((class, op));
        if op < 128 {
            s.writes.push((class, op));
        }
        if (class, op) == (2, 12) && std::mem::take(&mut s.replace_after_first_key) {
            s.slots.get_mut(&a[0]).unwrap()[0] ^= 1;
        }
        let data = match (class, op) {
            (0, 0x82) => vec![s.serial; 22],
            (0, 0xb9) => vec![s.plate],
            (0, 0x84) if s.mode_reply.is_some() => s.mode_reply.clone().unwrap(),
            (0, 0x84) if s.short_mode => {
                assert_eq!(a, [0, 0]);
                vec![if s.driver { 3 } else { 0 }]
            }
            (0, 0x84) => vec![if s.driver { 3 } else { 0 }, 0],
            (0, 4) => {
                assert_eq!(a, [0, 0]);
                s.driver = false;
                vec![]
            }
            (5, 0x84) => vec![s.active],
            (5, 4) => {
                assert!(s.slots.contains_key(&a[0]));
                s.active = a[0];
                vec![]
            }
            (5, 0x81) => {
                assert_eq!(a, [0; 80]);
                s.first_directory
                    .take()
                    .or_else(|| s.directory.clone())
                    .unwrap_or_else(|| {
                        std::iter::once(if self.spec.controller() {
                            s.slots.len() as u8
                        } else {
                            self.spec.slots
                        })
                        .chain(s.slots.keys().copied())
                        .collect()
                    })
            }
            (5, 0x80) => vec![s.slots.len() as u8 + u8::from(s.wrong_count)],
            (5, 0x8a) => vec![self.spec.slots],
            (5, 2) => {
                assert!(s.slots.insert(a[0], vec![0; 250]).is_none());
                if s.lose_allocation_reply {
                    bail!("Lost creation acknowledgement");
                }
                vec![]
            }
            (5, 0x88 | 8) => {
                let header = s.slots.get_mut(&a[0]).unwrap();
                let off = usize::from(a[2]);
                let mut v = a.to_vec();
                v[3..5].copy_from_slice(&(header.len() as u16).to_be_bytes());
                let bytes = &mut header[off..off + a.len() - 5];
                if op == 8 {
                    bytes.copy_from_slice(&a[5..]);
                }
                v[5..].copy_from_slice(bytes);
                if op == 8
                    && let Some((at, change)) = s.after_header_write
                    && a[2] == at
                {
                    change(&mut s);
                }
                if op == 0x88
                    && a[0] == 2
                    && off == 0
                    && let Some(change) = s.after_second_header.take()
                {
                    change(&mut s);
                }
                if s.wrong_offset {
                    v[2] ^= 1;
                }
                v
            }
            (4, 0x85 | 5) => {
                let id = a[0];
                assert!(id == 0 || s.slots.contains_key(&id));
                let dpi = s
                    .dpi
                    .entry(id)
                    .or_insert_with(|| vec![id, 3, 32, 3, 32, 0, 0]);
                if op == 5 {
                    dpi.copy_from_slice(a);
                }
                dpi.clone()
            }
            (15, 0x80) if self.pid == 0x67 => vec![1, 1, 1, 1, 1, 4, 1, 1, 1, 1, 17, 1, 1, 1, 1],
            (15, 0x81) if self.pid == 0x67 => vec![a[0], 1, 3],
            (15, 0x84) if self.pid == 0x67 => {
                assert!(matches!(a[1], 1 | 4 | 17));
                assert!(s.slots.contains_key(&a[0]));
                vec![a[0], a[1], 255]
            }
            (15, 0x82) if self.pid == 0x67 => {
                assert!(matches!(a[1], 1 | 4 | 17));
                // Slot 3 supplies a valid effect. Slot 2 returns a live
                // header even for a stored read. Slot 4 repeats this mismatch.
                vec![if a[0] == 3 { 3 } else { 0 }, a[1], 3, 0, 0, 0]
            }
            (2, 0xa8) => vec![u8::from(s.function_row.unwrap().1)],
            (2, 0x84) if self.pid == 0x00e3 => vec![7, 1, 14, 52, 57, 96, 106, 128],
            (2, 0x84) if self.pid == 0x0067 => vec![4, 11, 52, 53, 64],
            (2, 0x84) if self.pid == 0x85 => vec![2, 4, 5],
            (2, 0x84) if matches!(self.pid, 0xa7 | 0xa8) && s.plate == 4 => vec![2, 80, 81],
            (2, 0x84) if matches!(self.pid, 0x8f | 0x90 | 0x99) => vec![4, 3, 9, 10, 64],
            (2, 0x84) => vec![2, 64, 65],
            (2, 0x8c | 12 | 0x8d | 13) => {
                let key: [u8; 3] = a[..3].try_into()?;
                let action = s.keys.entry(key).or_insert_with(|| vec![0; 7]);
                if matches!(op, 12 | 13) {
                    action.copy_from_slice(&a[3..10]);
                }
                let mut result = [key.to_vec(), action.clone()].concat();
                if self.pid == 0x0067 && op == 0x8c && key[0] != 0 {
                    result[2] = u8::from(key[0] == 1);
                }
                if let Some(mode) = s.fixed_echo {
                    if op == 12 {
                        s.fixed_echo = Some(key[2]);
                        if s.clobber_live {
                            s.keys.get_mut(&[0, key[1], key[2] ^ 1]).unwrap()[3] ^= 1;
                        }
                    } else {
                        result[2] = mode;
                    }
                }
                result
            }
            (6, _) => {
                assert_ne!(op, 3);
                self.flash.io.send(req)?;
                self.reply = self.flash.io.recv()?;
                if s.changed_macro && op == 0x8c && a[3] == 0 {
                    // Same ID, name and action, new macro identity.
                    self.reply[14] ^= 1;
                    self.reply[88] ^= 1;
                }
                return Ok(());
            }
            (0, 0x8e) if s.export_reads => vec![a[0], 1],
            _ if s.export_reads && op >= 128 => {
                bail!("Stored control unavailable in test firmware")
            }
            _ => panic!("Unexpected command {class}/{op}"),
        };
        self.reply = [0; 90];
        self.reply[0] = match s.reject_name {
            Some((id, offset, status))
                if (class, op) == (5, 0x88) && a[0] == id && a[2] == offset =>
            {
                status
            }
            _ => 2,
        };
        self.reply[1] = req[1];
        self.reply[5] = data.len() as u8;
        self.reply[6..8].copy_from_slice(&[class, op]);
        self.reply[8..8 + data.len()].copy_from_slice(&data);
        self.reply[88] = self.reply[2..88].iter().fold(0, |a, v| a ^ v);
        Ok(())
    }
    fn recv(&mut self) -> Result<[u8; 90]> {
        Ok(self.reply)
    }
}

fn device(pid: u16) -> (Link, Rc<RefCell<State>>) {
    let s = *spec(pid).unwrap();
    let inner = Rc::new(RefCell::new(State {
        active: 1,
        serial: b'Y',
        plate: 3,
        changed_macro: false,
        wrong_count: false,
        mode_reply: None,
        short_mode: matches!(pid, 0x0228 | 0x028d | 0x0295 | 0x02b3 | 0x02b4),
        directory: None,
        first_directory: None,
        fixed_echo: None,
        clobber_live: false,
        replace_after_first_key: false,
        after_second_header: None,
        after_header_write: None,
        lose_allocation_reply: false,
        export_reads: false,
        wrong_offset: false,
        reject_name: None,
        driver: !s.controller(),
        function_row: match pid {
            0x2c2 | 0x2da => Some((0x9f, false)),
            0x2c4 | 0x2cd => Some((0x1f, false)),
            _ => None,
        },
        slots: BTreeMap::from([(1, vec![0; 250])]),
        dpi: BTreeMap::new(),
        keys: BTreeMap::new(),
        requests: vec![],
        writes: vec![],
    }));
    let io = Box::new(Device {
        pid,
        inner: inner.clone(),
        reply: [0; 90],
        flash: crate::simulation::mock(false),
        spec: s,
    });
    (Link { pid, io }, inner)
}
fn sample(pid: u16) -> Source {
    Source {
        pid,
        name: "Second".into(),
        dial: None,
        tuning: Default::default(),
        layers: Layers::default(),
        settings: BTreeMap::from([("DPI".into(), Value::Dpi(1600, 1600))]),
        macros: vec![],
    }
}

/// A keyboard profile with a macro and a profile key.
fn macro_sample(pid: u16) -> Source {
    let mut local = sample(pid);
    local.macros.push(Sequence {
        name: "Example".into(),
        steps: vec![Step::Down(4), Step::Up(4)],
    });
    for (id, kind, value, name) in [
        (64, ActionKind::MacroRepeat, 0, Some("Example".to_string())),
        (65, ActionKind::Profile, 4, None),
    ] {
        let p = &PRODUCTS[&pid];
        let key = p
            .layout()
            .buttons
            .iter()
            .find(|b| buttons::physical(p, &b.input, &b.view) == Some(id))
            .unwrap();
        let mut binding = Binding::new(kind);
        binding.value = value;
        binding.count = 1;
        local.layers[0].insert(key.id.clone(), Assignment { binding, name });
    }
    local
}
/// A controller preset with one remapped button.
fn mute_sample(pid: u16) -> Source {
    let mut local = sample(pid);
    local.settings.clear();
    let mut binding = Binding::new(ActionKind::Media);
    binding.value = 0xe2;
    local.layers[0].insert(
        "BUTTON_M1".into(),
        Assignment {
            binding,
            name: None,
        },
    );
    local
}

impl Inventory {
    /// Simulate a switch from the factory profile to a named USB bank.
    pub fn named_sample(pid: u16) -> Result<Self> {
        let (mut link, state) = device(pid);
        {
            let mut s = state.borrow_mut();
            s.driver = false;
            s.active = 2;
            s.slots
                .insert(2, onboard_meta::new_header("Work")?.to_vec());
        }
        inspect(&mut link)
    }
}

/// Store a sample on a simulated device, then export it from there. Lets the
/// file format be tested with what a device export really contains.
pub fn exported_sample(pid: u16) -> Result<crate::model::Library> {
    let ((mut link, state), local, slot) = if pid == 0xa7 {
        (device(pid), macro_sample(pid), 2)
    } else {
        (controller(pid, &[1, 2, 4]), mute_sample(pid), 4)
    };
    let inventory = Review::read(&mut link, local, slot)?.store(&mut link)?;
    state.borrow_mut().export_reads = true;
    Ok(inventory.export(&mut link, slot)?.0)
}

#[test]
fn allocation_rechecks_the_directory_after_profile_header_reads() -> Result<()> {
    fn take_slot(s: &mut State) {
        s.slots
            .insert(3, onboard_meta::new_header("Other").unwrap().to_vec());
    }
    let changes: [(u16, HeaderChange); 4] = [
        (0xa7, take_slot),
        (0x028d, take_slot),
        (0xa7, |s| s.driver = !s.driver),
        (0x028d, |s| s.directory = Some(vec![3, 1, 2, 0])),
    ];
    for (pid, change) in changes {
        let (mut link, state) = device(pid);
        state
            .borrow_mut()
            .slots
            .insert(2, onboard_meta::new_header("Work")?.to_vec());
        let inv = inspect(&mut link)?;
        state.borrow_mut().after_second_header = Some(change);
        assert!(inv.create(&mut link, 3, "New").is_err());
        let s = state.borrow();
        assert!(s.after_second_header.is_none());
        assert!(s.writes.is_empty());
        if let Some(header) = s.slots.get(&3) {
            assert_eq!(onboard_meta::profile_name(header)?, "Other");
        }
    }
    Ok(())
}

#[test]
fn a_lost_creation_reply_identifies_the_slot_and_stops_before_writing_its_name() -> Result<()> {
    let (mut link, state) = device(0xa7);
    let inv = inspect(&mut link)?;
    state.borrow_mut().lose_allocation_reply = true;
    let error = inv.create(&mut link, 2, "New").unwrap_err();
    assert_eq!(
        error.to_string(),
        "Could not confirm creation. Inspect onboard slot 2 before retrying"
    );
    assert!(format!("{error:#}").contains("Lost creation acknowledgement"));
    assert_eq!(state.borrow().writes, [(5, 2)]);
    Ok(())
}

#[test]
fn slot_creation_stops_if_the_directory_changes_after_a_header_page() -> Result<()> {
    for offset in [0, 64, 128, 192] {
        let (mut link, state) = device(0xa7);
        let inv = inspect(&mut link)?;
        state.borrow_mut().after_header_write = Some((offset, |s| {
            s.slots
                .insert(3, onboard_meta::new_header("Other").unwrap().to_vec());
        }));
        let error = inv.create(&mut link, 2, "New").unwrap_err();
        assert!(
            error
                .to_string()
                .contains("Onboard slot 2 may be incomplete"),
            "{error:#}"
        );
        let s = state.borrow();
        assert_eq!(s.writes.len(), 2 + usize::from(offset / 64));
        assert_eq!(onboard_meta::profile_name(&s.slots[&3])?, "Other");
    }
    Ok(())
}

#[test]
fn new_slot_never_promotes_a_quick_effect_excluded_from_the_review() -> Result<()> {
    // Slot 2 is the probe for a new slot. The new slot may have a different
    // response for the effect. Neither case authorizes a lighting write.
    for destination in [4, 3] {
        let (mut link, state) = device(0x67);
        {
            let mut s = state.borrow_mut();
            s.driver = false;
            s.active = 2;
            s.slots
                .insert(2, onboard_meta::new_header("Active")?.to_vec());
        }
        let mut source = sample(link.pid);
        source
            .settings
            .insert("Quick effect".into(), Value::Effect(1, [1, 2, 3]));
        let review = Review::read(&mut link, source, destination)?;
        assert_eq!(review.settings.len(), 1);
        assert_eq!(review.settings.skipped.len(), 1);
        assert!(state.borrow().writes.is_empty());
        let stored = review.store(&mut link)?;
        assert_eq!(stored.active, 2);
        assert_eq!(stored.slots[&destination], "Second");
        let s = state.borrow();
        assert_eq!(s.dpi[&destination], [destination, 6, 64, 6, 64, 0, 0]);
        assert_eq!(s.dpi[&2], [2, 3, 32, 3, 32, 0, 0]);
        assert_eq!(s.writes, [(5, 2), (5, 8), (5, 8), (5, 8), (5, 8), (4, 5)]);
    }
    Ok(())
}

#[test]
fn new_slot_cannot_drop_a_previously_approved_effect_or_substitute_a_switch() -> Result<()> {
    let (mut link, state) = device(0x67);
    {
        let mut s = state.borrow_mut();
        s.driver = false;
        s.active = 3;
        s.slots
            .insert(3, onboard_meta::new_header("Active")?.to_vec());
    }
    let mut source = sample(link.pid);
    source
        .settings
        .insert("Quick effect".into(), Value::Effect(1, [1, 2, 3]));
    let mut binding = Binding::new(ActionKind::Mouse);
    binding.value = 104;
    let assignment = Assignment {
        binding,
        name: None,
    };
    source.layers[0].insert("RepeatScrollLeft".into(), assignment.clone());
    let review = Review::read(&mut link, source.clone(), 4)?;
    // DPI plus one quick effect on each of the three regions.
    assert_eq!(review.settings.len(), 4);
    assert_eq!(review.key_count(), 1);
    source.layers[0].clear();
    source.layers[0].insert("RepeatScrollRight".into(), assignment);
    let other = Review::read(&mut link, source.clone(), 4)?;
    assert_eq!(review.key_count(), other.key_count());
    assert!(!review.keys.same_scope(&other.keys));
    source.settings.insert("DPI".into(), Value::Dpi(900, 900));
    let other = Review::read(&mut link, source, 4)?;
    assert!(!review.settings.same_scope(&other.settings));
    assert!(state.borrow().writes.is_empty());
    let error = review.store(&mut link).unwrap_err();
    assert!(error.to_string().contains("New slot"));
    // No settings, mappings, mode switches or macro uploads after the new
    // header was allocated and the new slot could not verify the effect.
    assert_eq!(
        state.borrow().writes,
        [(5, 2), (5, 8), (5, 8), (5, 8), (5, 8)]
    );
    Ok(())
}

#[test]
fn occupied_trinity_slot_keeps_its_name_and_rejects_live_effects_before_writing_two_keys()
-> Result<()> {
    let (mut link, state) = device(0x67);
    {
        let mut s = state.borrow_mut();
        s.driver = false;
        s.active = 2;
        s.slots
            .insert(2, onboard_meta::new_header("Saved")?.to_vec());
        s.keys.insert([2, 11, 1], vec![1, 1, 105, 0, 0, 0, 0]);
    }
    let mut source = sample(link.pid);
    source.settings = BTreeMap::from([
        ("Brightness".into(), Value::Brightness(255)),
        ("Quick effect".into(), Value::Effect(1, [1, 2, 3])),
    ]);
    for (key, code) in [("RepeatScrollLeft", 104), ("RepeatScrollRight", 105)] {
        let mut binding = Binding::new(ActionKind::Mouse);
        binding.value = code;
        source.layers[0].insert(
            key.into(),
            Assignment {
                binding,
                name: None,
            },
        );
    }
    let review = Review::read(&mut link, source, 2)?;
    assert_eq!(review.inventory.slots[&2], "Saved");
    assert_eq!((review.key_count(), review.settings.len()), (2, 1));
    assert_eq!(review.settings.skipped.len(), 1);
    assert!(
        review.settings.skipped[0].contains("expected slot 2, zone 1, received slot 0, zone 1")
    );
    assert!(state.borrow().writes.is_empty());
    let inventory = review.store(&mut link)?;
    assert_eq!(inventory.active, 2);
    assert_eq!(inventory.slots, review.inventory.slots);
    let s = state.borrow();
    assert_eq!(s.writes, [(2, 12); 2]);
    assert_eq!(s.keys[&[2, 52, 0]][2], 104);
    assert_eq!(s.keys[&[2, 53, 0]][2], 105);
    assert_eq!(s.keys[&[2, 11, 1]][2], 105);
    Ok(())
}

#[test]
fn catalog_store_stops_before_the_next_assignment_on_a_replaced_inactive_bank() -> Result<()> {
    let (mut link, state) = device(0x0067);
    let mut source = sample(link.pid);
    source.settings.clear();
    {
        let mut s = state.borrow_mut();
        s.driver = false;
        s.slots
            .insert(2, onboard_meta::new_header("Second")?.to_vec());
        s.replace_after_first_key = true;
    }
    for key in ["RepeatScrollLeft", "RepeatScrollRight"] {
        source.layers[0].insert(
            key.into(),
            Assignment {
                binding: Binding {
                    value: 104,
                    ..Binding::new(ActionKind::Mouse)
                },
                name: None,
            },
        );
    }
    let plan = Review::read(&mut link, source, 2)?;
    let error = plan.store(&mut link).unwrap_err();
    assert!(
        format!("{error:#}").contains("Device profiles changed"),
        "{error:#}"
    );
    assert_eq!(state.borrow().writes, [(2, 12)]);
    Ok(())
}

#[test]
fn basilisk_receiver_only_restores_the_explicit_cycle_pair_in_the_selected_slot() -> Result<()> {
    for change in [false, true] {
        let (mut link, state) = device(0xe3);
        let mut source = sample(link.pid);
        source.settings.clear();
        {
            let mut s = state.borrow_mut();
            s.driver = false;
            s.slots
                .insert(2, onboard_meta::new_header("Second")?.to_vec());
            s.keys.insert([1, 14, 0], vec![7, 1, 4, 0, 0, 0, 0]);
            s.keys.insert([1, 14, 1], vec![0; 7]);
            s.fixed_echo = Some(0);
            s.replace_after_first_key = change;
        }
        let p = &PRODUCTS[&link.pid];
        let profile = "DKM_SB_01";
        let get = |name, shift| crate::product::defaults::assignment(p, name, shift).unwrap();
        source.layers[0].insert(profile.into(), get(profile, false));
        // The active slot distinguishes both layers. That never grants
        // permission to fill in a missing assignment in another slot.
        let err = Review::read(&mut link, source.clone(), 2).unwrap_err();
        assert!(err.to_string().contains("both layers"), "{err}");
        for name in [
            "RepeatScrollLeft",
            "DKM_HYPERSHIFT",
            "DKM_SB_03",
            "DKM_M_106",
            "DKM_AI_PROMPT",
        ] {
            source.layers[0].insert(name.into(), get(name, false));
        }
        source.layers[1].insert(profile.into(), get(profile, true));
        let plan = Review::read(&mut link, source, 2)?;
        assert!(plan.restores_cycle());
        assert_eq!(plan.key_count(), 2);
        assert_eq!(plan.skipped.len(), 5);
        assert!(state.borrow().writes.is_empty());
        let result = crate::simulation::with_control_links(vec![link], || {
            crate::catalog::Session::default()
                .memory(&Default::default(), Request::Store(Box::new(plan)))
        });
        if change {
            assert!(result.is_err());
        } else {
            let Response::Stored {
                inventory,
                slot: 2,
                partial: true,
                ..
            } = result?
            else {
                panic!("Expected a partial save in the reviewed slot");
            };
            assert_eq!(inventory.active, 1);
        }
        let s = state.borrow();
        assert_eq!(s.writes, vec![(2, 12); if change { 1 } else { 2 }]);
        for layer in 0..=1 {
            assert_eq!(s.keys[&[1, 14, layer]][0], if layer == 0 { 7 } else { 0 });
            assert_eq!(
                s.keys[&[2, 14, layer]],
                if change && layer == 1 {
                    vec![0; 7]
                } else {
                    vec![7, 1, 4, 0, 0, 0, 0]
                }
            );
        }
    }
    Ok(())
}

#[test]
fn trinity_reviews_both_slots_then_saves_only_the_confirmed_assignments() -> Result<()> {
    let (mut link, state) = device(0x0067);
    let mut source = sample(link.pid);
    source.settings.clear();
    {
        let mut s = state.borrow_mut();
        s.driver = false;
        s.active = 2;
        s.slots
            .insert(2, onboard_meta::new_header("Second")?.to_vec());
        s.keys.insert([2, 11, 1], vec![1, 1, 105, 0, 0, 0, 0]);
    }
    let mut binding = Binding::new(ActionKind::Mouse);
    binding.value = 104;
    for key in ["DKM_M_01", "RepeatScrollLeft", "RepeatScrollRight"] {
        source.layers[0].insert(
            key.into(),
            Assignment {
                binding: binding.clone(),
                name: None,
            },
        );
    }
    let first = Review::read(&mut link, source.clone(), 1)?;
    let second = Review::read(&mut link, source, 2)?;
    assert_eq!((first.key_count(), second.key_count()), (3, 3));
    assert!(state.borrow().writes.is_empty());
    let inventory = second.store(&mut link)?;
    assert_eq!(inventory.active, 2);
    let s = state.borrow();
    assert_eq!(s.writes, [(2, 12); 3]);
    assert_eq!(s.keys[&[2, 11, 1]][2], 105);
    for id in [11, 52, 53] {
        assert_eq!(s.keys[&[2, id, 0]][2], 104);
        assert_eq!(s.keys[&[1, id, 0]], vec![0; 7]);
    }
    Ok(())
}

#[test]
fn mouse_control_identity_does_not_depend_on_device_mode() {
    struct NoMode(Box<dyn Transport>);

    impl Transport for NoMode {
        fn send(&mut self, data: &[u8; 90]) -> Result<()> {
            ensure!(
                data[7] >= 128 && (data[6], data[7]) != (0, 0x84),
                "Mode query or write not available"
            );
            self.0.send(data)
        }

        fn recv(&mut self) -> Result<[u8; 90]> {
            self.0.recv()
        }
    }

    for pid in [0xcc, 0xcd] {
        let (link, state) = device(pid);
        let link = Link {
            pid,
            io: Box::new(NoMode(link.io)),
        };
        let mut session = crate::catalog::Session::from_controls(link, vec![], Some(1));
        assert!(session.observed_key().is_none());
        assert_eq!(
            session.observed_control_key(),
            Some(crate::model::Slot::named(1, "Default"))
        );

        // The normal slot guard is still required even without a mode read.
        state.borrow_mut().active = 2;
        assert!(session.observed_control_key().is_none());
        assert!(state.borrow().writes.is_empty());
    }
}

#[test]
fn keyboard_short_mode_allows_inspection_and_keeps_the_two_byte_set() -> Result<()> {
    for pid in [
        0x0226, 0x0228, 0x0257, 0x0269, 0x026b, 0x026c, 0x028d, 0x0295, 0x02a6, 0x02b3, 0x02b4,
        0x02d1, 0x02ea, 0x02f4,
    ] {
        let (mut link, state) = device(pid);
        state.borrow_mut().short_mode = true;
        let inv = inspect(&mut link)?;
        assert_eq!(inv.active, 1);
        assert!(inv.driver);
        let mut session = crate::catalog::Session::from_controls(link, vec![], Some(1));
        assert_eq!(session.observed_key().unwrap().id, 1);
        assert!(state.borrow().writes.is_empty());
        let (mut link, _) = session.0.take().unwrap();
        inv.activate(&mut link, 1)?;
        assert!(!inspect(&mut link)?.driver);
        assert_eq!(state.borrow().writes, [(0, 4)]);
    }
    Ok(())
}

#[test]
fn huntsman_profile_save_pins_the_short_mode_and_still_verifies_keys() -> Result<()> {
    let (mut link, state) = device(0x0257);
    state.borrow_mut().short_mode = true;
    let mut local = sample(link.pid);
    local.settings.clear();
    let mut binding = Binding::new(ActionKind::Shortcut);
    binding.value = 5;
    local.layers[0].insert(
        "KEY_A".into(),
        Assignment {
            binding,
            name: None,
        },
    );
    let plan = Review::read(&mut link, local, 1)?;
    assert_eq!(plan.key_count(), 1);
    assert!(button_mode(&mut link, 0).is_err());
    state.borrow_mut().short_mode = false;
    assert!(plan.store(&mut link).is_err());
    assert!(state.borrow().writes.is_empty());
    state.borrow_mut().short_mode = true;
    let saved = plan.store(&mut link)?;
    assert!(saved.short_mode && !saved.driver);
    assert_eq!(state.borrow().writes, [(2, 0x0d), (0, 4)]);
    Ok(())
}

#[test]
fn keyboard_short_mode_is_scoped_to_the_profile_route() -> Result<()> {
    for pid in [0x0228, 0x0257, 0x026c, 0x0295, 0x02f4] {
        let (mut link, state) = device(pid);
        state.borrow_mut().short_mode = true;
        let inv = inspect(&mut link)?;
        assert!(inv.driver);
        // A profile reply doesn't authorize local media key interception.
        assert!(driver_mode(&mut link, 0).is_err());
        for bad in [
            vec![],
            vec![1],
            vec![2],
            vec![4],
            vec![255],
            vec![3, 1],
            vec![0, 0, 0],
        ] {
            state.borrow_mut().mode_reply = Some(bad);
            assert!(inspect(&mut link).is_err());
            assert!(inv.activate(&mut link, 1).is_err());
        }
        for changed in [vec![0], vec![3, 0]] {
            state.borrow_mut().mode_reply = Some(changed);
            assert!(inspect(&mut link).is_ok());
            assert!(inv.activate(&mut link, 1).is_err());
        }
        assert!(state.borrow().writes.is_empty());
    }
    for pid in [0x025a, 0x0292, 0x0290, 0x02f5, 0x00a7] {
        let (mut link, state) = device(pid);
        state.borrow_mut().mode_reply = Some(vec![3]);
        assert!(inspect(&mut link).is_err());
        assert!(state.borrow().writes.is_empty());
    }
    Ok(())
}

#[test]
fn v4_pro_checks_the_padded_directory_and_keeps_the_review_bound_to_it() -> Result<()> {
    // Synthetic, from product 653's getProfileIDList and loadProfilesFromDevice.
    let (mut link, state) = device(0x28d);
    {
        let mut s = state.borrow_mut();
        s.slots
            .insert(4, onboard_meta::new_header("Four")?.to_vec());
        s.active = 4;
        s.directory = Some(vec![4, 1, 4, 0, 0]);
    }
    let inv = inspect(&mut link)?;
    assert_eq!((inv.active, inv.capacity), (4, 5));
    assert_eq!(inv.slots.keys().copied().collect::<Vec<_>>(), [1, 4]);
    assert_eq!(inv.slots[&4], "Four");
    state.borrow_mut().directory = Some(vec![3, 1, 4, 0]);
    assert!(inspect(&mut link).is_ok());
    assert!(inv.activate(&mut link, 1).is_err());
    state.borrow_mut().first_directory = Some(vec![4, 1, 4, 0, 0]);
    assert!(inspect(&mut link).is_err());
    state.borrow_mut().active = 3;
    assert!(inspect(&mut link).is_err());
    assert!(state.borrow().writes.is_empty());
    Ok(())
}

#[test]
fn v4_pro_refuses_invalid_directories_and_reports_only_bounded_slot_data() -> Result<()> {
    let (mut link, state) = device(0x28d);
    state
        .borrow_mut()
        .slots
        .insert(4, onboard_meta::new_header("Private name")?.to_vec());
    let inv = inspect(&mut link)?;
    for bad in [
        vec![],
        vec![0],
        vec![1, 1, 4],
        vec![3, 1, 4],
        vec![4, 1, 0, 4, 0],
        vec![4, 4, 1, 0, 0],
        vec![4, 1, 1, 0, 0],
        vec![4, 1, 6, 0, 0],
        vec![4, 1, 4, 0, 0, 0, 222],
        vec![6, 1, 4, 0, 0, 0, 0],
    ] {
        state.borrow_mut().directory = Some(bad);
        let error = inspect(&mut link).unwrap_err().to_string();
        assert!(error.contains("028D") && error.contains("05/80=2") && error.contains("05/81"));
        assert!(!error.contains("Private") && !error.contains("222"));
        assert!(inv.activate(&mut link, 4).is_err());
    }
    state.borrow_mut().slots.clear();
    state.borrow_mut().directory = Some(vec![0]);
    assert!(
        inspect(&mut link)
            .unwrap_err()
            .to_string()
            .contains("05/80=0")
    );
    assert!(inv.activate(&mut link, 1).is_err());
    assert!(state.borrow().writes.is_empty());
    for pid in [0x0228, 0x0295, 0x02b3, 0x02b4, 0x00a7] {
        let (mut link, state) = device(pid);
        state.borrow_mut().directory = Some(vec![4, 1, 0, 0, 0]);
        assert!(inspect(&mut link).is_err(), "{pid:04X}");
        assert!(state.borrow().writes.is_empty());
    }
    Ok(())
}

#[test]
fn keyboard_factory_name_rejection_keeps_review_and_f15_trigger_verification() -> Result<()> {
    // Product 653 uses firmware key 160 for M1 and 123 for F12.
    for (input, key) in [("DKM_M_01", 160), ("KEY_F12", 123)] {
        for directory in [None, Some(vec![4, 1, 0, 0, 0])] {
            let (mut link, state) = device(0x028d);
            state.borrow_mut().directory = directory;
            let mut local = sample(link.pid);
            local.settings.clear();
            let mut binding = Binding::new(ActionKind::Shortcut);
            binding.value = 0x6a;
            local.layers[0].insert(
                input.into(),
                Assignment {
                    binding,
                    name: None,
                },
            );
            let named = inspect(&mut link)?;
            state.borrow_mut().reject_name = Some((1, 0, 3));
            let plan = Review::read(&mut link, local, 1)?;
            assert_eq!(plan.key_count(), 1);
            assert_eq!(
                plan.inventory.key(1)?,
                crate::model::Slot::named(1, "Default")
            );
            assert!(named.recheck(&mut link).is_err());
            state.borrow_mut().reject_name = None;
            assert!(plan.store(&mut link).is_err());
            assert!(state.borrow().writes.is_empty());
            state.borrow_mut().reject_name = Some((1, 0, 3));
            let original = state.borrow_mut().directory.replace(vec![3, 1, 0, 0]);
            assert!(plan.store(&mut link).is_err());
            assert!(state.borrow().writes.is_empty());
            state.borrow_mut().directory = original;
            plan.store(&mut link)?;
            let s = state.borrow();
            assert_eq!(s.writes, [(2, 13), (0, 4)]);
            assert_eq!(s.keys[&[1, key, 0]][..4], [2, 2, 0, 0x6a]);
        }
    }
    Ok(())
}

#[test]
fn only_a_rejected_first_page_of_the_fixed_keyboard_slot_is_optional() -> Result<()> {
    for (pid, slot, offset, status) in [
        (0x28d, 1, 64, 3),
        (0x28d, 1, 0, 4),
        (0x28d, 1, 0, 5),
        (0x28d, 2, 0, 3),
        (0x2a7, 1, 0, 3),
        (0x00a7, 2, 0, 3),
    ] {
        let (mut link, state) = device(pid);
        state
            .borrow_mut()
            .slots
            .insert(2, onboard_meta::new_header("Two")?.to_vec());
        state.borrow_mut().reject_name = Some((slot, offset, status));
        assert!(inspect(&mut link).is_err(), "{pid:04X} {slot}/{offset}");
        assert!(state.borrow().writes.is_empty());
    }
    let (mut link, state) = device(0x28d);
    state.borrow_mut().wrong_offset = true;
    state.borrow_mut().reject_name = Some((1, 0, 3));
    assert!(inspect(&mut link).is_err());
    assert!(state.borrow().writes.is_empty());
    Ok(())
}

#[test]
fn device_counts_are_mouse_only_even_when_nested() -> Result<()> {
    let nested = Sequence {
        name: "Child".into(),
        steps: vec![Step::MouseDelta(2000, 0)],
    };
    let root = Sequence {
        name: "Parent".into(),
        steps: vec![Step::Macro(nested.name.clone())],
    };
    let macros = [nested];
    for pid in [0x85, 0xa7, 0xa8] {
        assert_eq!(
            root.playable_on(pid, &macros)?.encode()?,
            [21, 7, 208, 0, 0]
        );
    }
    for pid in [0x26c, 0x295, 0xffff] {
        assert!(root.playable_on(pid, &macros).is_err());
    }
    Ok(())
}

#[test]
fn switches_still_accept_a_short_mode_and_explicitly_unnamed_keyboard_default() -> Result<()> {
    let (mut link, state) = device(0x028d);
    {
        let mut s = state.borrow_mut();
        s.short_mode = true;
        s.reject_name = Some((1, 0, 3));
        s.slots.insert(2, onboard_meta::new_header("Two")?.to_vec());
    }
    let inv = inspect(&mut link)?;
    assert_eq!(inv.key(1)?, crate::model::Slot::named(1, "Default"));
    let second = inv.activate(&mut link, 2)?;
    assert_eq!(second.active, 2);
    assert_eq!(second.activate(&mut link, 1)?.active, 1);
    assert_eq!(state.borrow().writes, [(0, 4), (5, 4), (5, 4)]);
    Ok(())
}

#[test]
fn switching_stops_if_a_header_or_mode_changes_during_the_directory_read() -> Result<()> {
    fn replace(s: &mut State) {
        s.slots.get_mut(&2).unwrap()[0] ^= 1;
    }
    fn enter_driver(s: &mut State) {
        s.driver = true;
    }
    for (active, target, change) in [
        (3, 2, replace as fn(&mut State)),
        (2, 3, replace),
        (2, 3, enter_driver),
    ] {
        let (mut link, state) = device(0xa7);
        {
            let mut s = state.borrow_mut();
            s.driver = false;
            s.active = active;
            s.slots
                .insert(2, onboard_meta::new_header("Work")?.to_vec());
            s.slots
                .insert(3, onboard_meta::new_header("Play")?.to_vec());
        }
        let inv = inspect(&mut link)?;
        state.borrow_mut().after_second_header = Some(change);
        assert!(inv.activate(&mut link, target).is_err());
        assert_eq!(state.borrow().active, inv.active);
        assert!(state.borrow().writes.is_empty());
    }
    Ok(())
}

#[test]
fn catalog_switch_reads_back_a_lost_ack_without_repeating_the_selector() -> Result<()> {
    struct LostAck {
        inner: Box<dyn Transport>,
        state: Rc<RefCell<State>>,
        accepted: bool,
        replaced: bool,
    }
    impl Transport for LostAck {
        fn send(&mut self, packet: &[u8; 90]) -> Result<()> {
            self.inner.send(packet)?;
            if packet[6..8] == [5, 4] {
                let mut state = self.state.borrow_mut();
                if !self.accepted {
                    state.active = 1;
                }
                if self.replaced {
                    state.slots.get_mut(&2).unwrap()[0] ^= 1;
                }
                bail!("Lost switch acknowledgement");
            }
            Ok(())
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            self.inner.recv()
        }
    }
    for (accepted, replaced) in [(true, false), (false, false), (true, true)] {
        let pid = 0xa7;
        let (mut link, state) = device(pid);
        state.borrow_mut().driver = false;
        state
            .borrow_mut()
            .slots
            .insert(2, onboard_meta::new_header("Second")?.to_vec());
        let inv = inspect(&mut link)?;
        link.io = Box::new(LostAck {
            inner: link.io,
            state: state.clone(),
            accepted,
            replaced,
        });
        let mut session = crate::catalog::Session::default();
        let result = crate::simulation::with_control_links(vec![link], || {
            session.memory(&Default::default(), Request::Activate(inv, 2))
        });
        if accepted && !replaced {
            assert!(matches!(result?, Response::Switched(now) if now.active == 2));
            assert_eq!(session.physical_switch(), None);
        } else {
            assert!(result.is_err());
            state.borrow_mut().active = 2;
            assert_eq!(session.physical_switch(), Some((pid, 2)));
        }
        assert_eq!(state.borrow().writes, [(5, 4)]);
    }
    Ok(())
}

#[test]
fn preview_store_with_macro_then_switch_without_replaying_the_profile() -> Result<()> {
    let (mut link, state) = device(0xa7);
    let local = macro_sample(link.pid);
    let review = Review::read(&mut link, local.clone(), 2)?;
    assert_eq!(review.missing().count(), 1);
    assert!(state.borrow().writes.is_empty());
    let inv = review.store(&mut link)?;
    assert_eq!(inv.active, 1);
    assert_eq!(inv.slots[&2], local.name);
    // Check both identity pages, the still-empty macro directory and
    // the active selector once each before allocating the macro.
    let upload = [(5, 0x88), (5, 0x88), (6, 0x80), (5, 0x84), (6, 8)];
    assert!(
        state
            .borrow()
            .requests
            .windows(upload.len())
            .any(|w| w == upload)
    );
    assert!(!inv.driver);
    assert_eq!(state.borrow().keys[&[2, 65, 0]][..3], [7, 1, 4]);
    assert_eq!(state.borrow().keys[&[2, 64, 0]][2..4], [0, 1]);
    assert_eq!(state.borrow().dpi[&2][1..3], 1600_u16.to_be_bytes());
    assert_eq!(state.borrow().dpi[&1][1..3], 800_u16.to_be_bytes());
    state.borrow_mut().writes.clear();
    // Export the inactive slot with no local library, including the macro
    // referenced by its firmware ID. Unsupported controls must be reported.
    assert!(inv.export(&mut link, 3).is_err());
    state.borrow_mut().export_reads = true;
    let (snapshot, warnings) = inv.export(&mut link, 2)?;
    state.borrow_mut().export_reads = false;
    let model = PRODUCTS[&link.pid].model;
    assert!(!warnings.is_empty());
    let profiles = &snapshot.products[&model];
    assert!(profiles.onboard.is_empty());
    assert_eq!(
        profiles.settings["Second"][&link.pid]["DPI"],
        Value::Dpi(1600, 1600)
    );
    assert_eq!(snapshot.macros, local.macros);
    assert_eq!(profiles.entries["Second"][0], local.layers[0]);
    assert!(state.borrow().writes.is_empty());
    assert_eq!(state.borrow().active, 1);

    let saved = Review::read(&mut link, local, 2)?;
    assert_eq!(saved.missing().count(), 0);
    let active = inv.activate(&mut link, 2)?;
    assert_eq!(active.active, 2);
    assert!(saved.store(&mut link).is_err());
    assert_eq!(state.borrow().writes, [(5, 4)]);
    Ok(())
}

#[test]
fn single_memory_uses_only_the_default_and_never_cycles() -> Result<()> {
    let (mut link, state) = device(0x62);
    let src = sample(link.pid);
    assert!(Review::read(&mut link, src.clone(), 2).is_err());
    let review = Review::read(&mut link, src, 1)?;
    assert!(review.inventory.activate(&mut link, 1).is_err());
    assert!(state.borrow().writes.is_empty());
    let inv = review.store(&mut link)?;
    assert_eq!(inv.capacity, 1);
    assert_eq!(state.borrow().writes, [(4, 5), (0, 4)]);
    Ok(())
}
#[test]
fn detects_same_label_replacement_and_sixth_keyboard_slot() -> Result<()> {
    let (mut link, state) = device(0x2a6);
    state
        .borrow_mut()
        .slots
        .insert(6, onboard_meta::new_header("Six")?.to_vec());
    let before = inspect(&mut link)?;
    assert_eq!(before.slots[&6], "Six");
    state.borrow_mut().slots.get_mut(&6).unwrap()[0] ^= 1;
    assert!(before.export(&mut link, 6).is_err());
    assert!(before.activate(&mut link, 6).is_err());
    assert!(state.borrow().writes.is_empty());
    let now = inspect(&mut link)?.activate(&mut link, 6)?;
    assert_eq!(now.active, 6);
    Ok(())
}
fn controller(pid: u16, ids: &[u8]) -> (Link, Rc<RefCell<State>>) {
    let (link, state) = device(pid);
    state.borrow_mut().slots.clear();
    for &id in ids {
        let mut data = format!("Preset {id} 🎮")
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>();
        data.resize(80, 0);
        state.borrow_mut().slots.insert(id, data);
    }
    (link, state)
}
#[test]
fn controller_directory_authorizes_only_reported_presets_on_pc_routes() -> Result<()> {
    let mut routes = 0;
    for p in PRODUCTS.values().filter(|p| p.family == "Gamepad") {
        if matches!(p.variant, "Xbox" | "PS" | "BLE" | "Other") {
            assert!(spec(p.pid).is_none());
            continue;
        }
        routes += 1;
        let (mut link, state) = controller(p.pid, &[1, 2, 3, 4]);
        let inv = inspect(&mut link)?;
        assert_eq!(inv.slots[&4], "Preset 4 🎮");
        assert_eq!(inv.capacity, 4);
        let wireless = matches!(p.model, 0xa4c | 0xa57 | 0xa74 | 0x1025 | 0x1030);
        assert_eq!(inv.receiver.is_some(), wireless);
        assert_eq!(inv.key(4)?.identity, inv.receiver);
        assert!(state.borrow().writes.is_empty());
    }
    assert_eq!(routes, 15);
    let (mut link, state) = controller(0xa57, &[1]);
    let inv = inspect(&mut link)?;
    assert_eq!(inv.capacity, 1);
    assert!(inv.activate(&mut link, 2).is_err());
    assert!(Review::read(&mut link, sample(0xa57), 2).is_err());
    state.borrow_mut().wrong_offset = true;
    assert!(inspect(&mut link).is_err());
    state.borrow_mut().wrong_offset = false;
    state.borrow_mut().wrong_count = true;
    assert!(inspect(&mut link).is_err());
    assert!(state.borrow().writes.is_empty());
    Ok(())
}

#[test]
fn controller_store_targets_inactive_preset_and_preserves_other_slots() -> Result<()> {
    for pid in [0xa4c, 0xa74, 0xa79] {
        let (mut link, state) = controller(pid, &[1, 2, 4]);
        let local = mute_sample(pid);
        assert!(Review::read(&mut link, local.clone(), 3).is_err());
        let review = Review::read(&mut link, local, 4)?;
        assert!(state.borrow().writes.is_empty());
        let inv = review.store(&mut link)?;
        assert_eq!(inv.active, 1);
        assert_eq!(state.borrow().keys.len(), 1);
        assert_eq!(state.borrow().keys[&[4, 16, 0]], [10, 2, 0xe2, 0, 0, 0, 0]);
        state.borrow_mut().export_reads = true;
        let (snapshot, _) = inv.export(&mut link, 4)?;
        state.borrow_mut().export_reads = false;
        let model = PRODUCTS[&pid].model;
        let set = &snapshot.products[&model];
        let mute = &set.entries[&set.selected][0]["BUTTON_M1"].binding;
        assert_eq!((mute.kind, mute.value), (ActionKind::Media, 0xe2));
        assert_eq!(inv.activate(&mut link, 4)?.active, 4);
        assert_eq!(state.borrow().writes, [(2, 12), (5, 4)]);
    }
    Ok(())
}

#[test]
fn receiver_replacement_blocks_switch_even_when_controller_names_match() -> Result<()> {
    let (mut link, state) = controller(0xa78, &[1, 2]);
    let inv = inspect(&mut link)?;
    state.borrow_mut().serial = b'Z';
    assert!(inv.activate(&mut link, 2).is_err());
    state.borrow_mut().serial = 0;
    assert!(inspect(&mut link).is_err());
    assert!(state.borrow().writes.is_empty());
    Ok(())
}

#[test]
fn stored_controller_links_follow_usb_aliases_and_reject_replacement_peers() -> Result<()> {
    for routes in [
        &[0xa4c][..], // shared USB and receiver ID
        &[0xa57, 0xa59],
        &[0xa74, 0xa75, 0xa78, 0xa79],
        &[0x1025, 0x1027],
        &[0x1030, 0x1032],
    ] {
        let (mut wired, _) = controller(routes[0], &[1, 2]);
        let key = inspect(&mut wired)?.key(2)?;
        let saved: crate::model::Slot = serde_json::from_slice(&serde_json::to_vec(&key)?)?;
        assert!(saved.identity.is_some());
        for &pid in routes {
            let (mut link, state) = controller(pid, &[1, 2]);
            state.borrow_mut().active = 2;
            assert!(saved.matches(&inspect(&mut link)?.key(2)?));
            assert!(saved.matches(&active_key(&mut link, 2)?.0));
            state.borrow_mut().serial = b'Z';
            // A later switch starts with a fresh inventory, not the one
            // that originally authorized storage on this receiver.
            let replacement = inspect(&mut link)?.key(2)?;
            assert_eq!(saved.label, replacement.label);
            assert!(!saved.matches(&replacement));
            assert!(!saved.matches(&active_key(&mut link, 2)?.0));
            assert!(state.borrow().writes.is_empty());
        }
    }
    Ok(())
}

#[test]
fn profile_change_invalidates_previous_live_authorization_without_a_write() {
    let (link, state) = device(0xa7);
    let mut session = crate::catalog::Session::from_controls(
        link,
        vec![(crate::catalog::Control::FreeSpin, Value::Toggle(false))],
        Some(1),
    );
    assert_eq!(session.physical_switch(), None);
    state.borrow_mut().active = 2;
    assert_eq!(session.physical_switch(), Some((0xa7, 2)));
    assert!(session.0.as_ref().unwrap().1.is_empty());
    assert_eq!(session.physical_switch(), None);
    assert!(state.borrow().writes.is_empty());
}

#[test]
fn slot_links_survive_reopening_and_follow_local_renames() -> Result<()> {
    let mut set = crate::product::Profiles::default();
    set.copy_active("Work".into(), false);
    set.onboard.insert(2, "Work".into());
    set.copy_active("Creative".into(), true);
    let mut restored: crate::product::Profiles =
        serde_json::from_slice(&serde_json::to_vec(&set)?)?;
    assert_eq!(restored.onboard[&2], "Creative");
    restored.copy_active("Copy".into(), false);
    assert_eq!(restored.onboard[&2], "Creative");
    assert!(restored.validate());
    restored.onboard.insert(3, "Missing".into());
    assert!(!restored.validate());
    Ok(())
}

#[test]
fn all_special_inputs_are_explicit_and_never_matrix_addresses() {
    use inputs::Route::*;
    let mut models = BTreeSet::new();
    let mut counts = [0; 5];
    let mut direct = 0;
    for &pid in MODELS.keys().filter(|&&pid| spec(pid).is_some()) {
        let p = &PRODUCTS[&pid];
        for b in p.layout().buttons.iter().filter(|b| b.editable(p)) {
            let address = buttons::stored_address(p, b);
            let Some(r) = inputs::route(p, b) else {
                assert!(address.is_some(), "unclassified {pid:04x} {}", b.id);
                direct += 1;
                continue;
            };
            assert!(address.is_none(), "duplicate {pid:04x} {}", b.id);
            models.insert(pid);
            counts[match r {
                Paired => {
                    assert!(knob::model(pid).unwrap().inputs.contains(&b.id.as_str()));
                    0
                }
                Fixed => 1,
                Volume(up) => {
                    if b.label.starts_with("Volume") {
                        assert_eq!(up, b.label == "Volume Up");
                    }
                    2
                }
                Special(_) => 3,
                Stick(_) => 4,
                Pod(_) | Cooling(_) | Keypad(_) | StickGroup => {
                    panic!("A software-only device was listed as an onboard device")
                }
            }] += 1;
        }
    }
    assert_eq!(direct, 4262);
    assert_eq!(models.len(), 27);
    assert_eq!(counts, [4, 9, 50, 17, 12]);
}

#[test]
fn media_buttons_use_physical_keys_only_when_firmware_supports_them() {
    for pid in [0x0226, 0x0228, 0x025a, 0x025c, 0x028d, 0x02cc] {
        let p = &PRODUCTS[&pid];
        for (name, key, code, usage) in [
            ("DKM_KBMK_01", 201, 0x54, 0xb6),
            ("DKM_KBMK_02", 205, 0x55, 0xcd),
            ("DKM_KBMK_03", 202, 0x53, 0xb5),
            ("DKM_KBMK_04", 200, 0x52, 0xe2),
        ] {
            let b = p.layout().buttons.iter().find(|b| b.id == name).unwrap();
            assert!(b.layer_editable(p, false), "{pid:04X} {name}");
            assert_eq!(
                crate::product::defaults::binding(p.model, name, false)
                    .unwrap()
                    .value,
                usage
            );
            if pid == 0x0228 {
                assert_eq!(buttons::stored_address(p, b), None);
                assert_eq!(inputs::route(p, b), Some(inputs::Route::Special(code)));
                assert_eq!(reports::code(p.model, name), Some(code));
                // The three playback keys have a local second layer.
                // The volume wheel click is reserved on this model.
                assert_eq!(b.layer_editable(p, true), name != "DKM_KBMK_04");
            } else {
                assert_eq!(buttons::stored_address(p, b), Some(key));
                assert_eq!(inputs::route(p, b), None);
            }
        }
        for id in inputs::volume_wheel(p).unwrap() {
            let b = p.layout().buttons.iter().find(|b| b.id == id).unwrap();
            assert!(b.layer_editable(p, false));
            assert_eq!(buttons::stored_address(p, b), None);
        }
    }
    assert!(!local::supported(0x025b));
}

#[test]
fn local_dial_preset_survives_profile_changes_without_cross_device_leakage() -> Result<()> {
    let mut set = crate::product::Profiles::default();
    let p = &PRODUCTS[&0x02c4];
    let dial = knob::model(p.pid).unwrap();
    inputs::set_preset(&mut set, Some(dial.modes[5]));
    set.copy_active("B".into(), false);
    inputs::set_preset(&mut set, Some(dial.modes[3]));
    set.copy_active("C".into(), true);
    let mut set: crate::product::Profiles = serde_json::from_str(&serde_json::to_string(&set)?)?;
    assert_eq!(inputs::preset(&PRODUCTS[&0x02c2], &set), Some(3));
    assert_eq!(inputs::preset(&PRODUCTS[&0x02b3], &set), None);
    inputs::set_preset(&mut set, None);
    assert_eq!(inputs::preset(p, &set), None);
    set.selected = "Default".into();
    assert_eq!(inputs::preset(p, &set), Some(5));
    Ok(())
}

#[test]
fn excluded_assignments_never_reach_flash_or_block_an_ordinary_key() -> Result<()> {
    let (mut link, state) = device(0x2c4);
    let mut local = sample(link.pid);
    local.settings.clear();
    for id in ["ScrollLeft", "ScrollUp", "DKM_SB_68", "DKM_SB_247"] {
        local.layers[1].insert(
            id.into(),
            Assignment {
                binding: Binding::new(ActionKind::MacroRepeat),
                name: Some("Unresolved".into()),
            },
        );
    }
    let err = Review::read(&mut link, local.clone(), 1).unwrap_err();
    assert!(err.to_string().contains("Kept locally"));
    assert!(state.borrow().writes.is_empty());
    let p = &PRODUCTS[&link.pid];
    let key = p.layout().buttons.iter().find(|b| b.id == "KEY_A").unwrap();
    let address = buttons::stored_address(p, key).unwrap();
    local.layers[0].insert(key.id.clone(), Assignment::default());
    let review = Review::read(&mut link, local.clone(), 1)?;
    assert_eq!(review.source, local);
    assert_eq!(review.skipped.len(), 4);
    assert_eq!(review.key_count(), 1);
    assert_eq!(review.missing().count(), 0);
    review.store(&mut link)?;
    let s = state.borrow();
    assert!(s.keys.keys().all(|a| a[0] == 1 && a[1] == address));
    assert!(s.writes.contains(&(2, 13)));
    assert!(s.writes.iter().all(|&(class, _)| class != 6));
    drop(s);
    local.layers[1].insert("UNKNOWN".into(), Assignment::default());
    assert!(Review::read(&mut link, local, 1).is_err());
    Ok(())
}

#[test]
fn keypad_links_survive_rename_and_never_reuse_the_last_profile_for_an_unknown_map() {
    use crate::model::Library;
    let mut lib = Library::default();
    let set = lib.products.entry(joystick::PID).or_default();
    set.link_slot(1, Some(1), "Default".into());
    set.copy_active("Right".into(), false);
    set.link_slot(1, Some(3), "Right".into());
    set.copy_active("Travel".into(), true);
    assert!(set.follow_keymap(1, 1));
    assert_eq!(set.selected, "Default");
    assert!(set.follow_keymap(1, 3));
    assert_eq!(set.selected, "Travel");
    assert_eq!(set.onboard[&1], "Travel");
    assert!(!set.follow_keymap(1, 2));
    assert!(!set.onboard.contains_key(&1));
    assert_eq!(set.selected, "Travel");
    assert!(set.validate());
    let text = serde_json::to_string(&lib).unwrap();
    let mut copy: Library = serde_json::from_str(&text).unwrap();
    assert_eq!(copy, lib);
    assert!(copy.remove_product_profile(joystick::PID, "Travel"));
    let set = copy.products.get_mut(&joystick::PID).unwrap();
    assert!(!set.follow_keymap(1, 3));
    assert!(set.validate());
    set.keymaps
        .entry(1)
        .or_default()
        .insert(2, "Unlinked".into());
    assert!(!set.validate());
}

pub use single_button::button_slot_sample;
mod single_button {
    use super::*;
    use crate::{
        catalog::{Control, Session},
        model::Library,
    };

    struct Fixture {
        session: Session,
        state: Rc<RefCell<State>>,
        target: buttons::Target,
        lib: Library,
        next: Binding,
    }

    impl Fixture {
        fn new(pid: u16, slot: u8, shift: bool) -> Result<Self> {
            let (link, state) = device(pid);
            let p = &PRODUCTS[&pid];
            let dpi = *p
                .controls
                .iter()
                .find(|k| matches!(k, Control::Dpi { .. }))
                .unwrap();
            let mut session =
                Session::from_controls(link, vec![(dpi, Value::Dpi(800, 800))], Some(slot));
            let mut next = Binding::new(ActionKind::Mouse);
            next.value = 104;
            let target = buttons::Target { pid, id: 9, shift };
            {
                let mut s = state.borrow_mut();
                s.driver = false;
                s.active = slot;
                s.slots
                    .insert(2, onboard_meta::new_header("Stored")?.to_vec());
                let old = vec![1, 1, 9, 0, 0, 0, 0];
                let sibling = vec![2, 2, 0, 7, 0, 0, 0];
                s.keys.insert([slot, 9, u8::from(shift)], old);
                s.keys.insert([slot, 9, u8::from(!shift)], sibling.clone());
                s.keys.insert([0, 9, u8::from(!shift)], sibling);
                s.keys
                    .insert([0, 9, u8::from(shift)], next.encode()?.to_vec());
            }
            let mut lib = Library::default();
            let set = lib.products.entry(p.model).or_default();
            set.entries.get_mut(&set.selected).unwrap()[usize::from(shift)].insert(
                "ScrollUp".into(),
                Assignment {
                    binding: next.clone(),
                    name: None,
                },
            );
            set.link_slot(slot, None, set.selected.clone());
            set.stored_slots
                .insert(slot, session.observed_key().unwrap());
            Ok(Self {
                session,
                state,
                target,
                lib,
                next,
            })
        }

        fn review(&mut self) -> Result<buttons::SlotEdit> {
            self.session.review_button_slot(
                self.target,
                self.next.encode()?,
                "Default".into(),
                self.next.clone(),
            )
        }
    }

    /// A review made from simulated HID replies, without a stored write.
    pub fn button_slot_sample() -> Result<(Library, Box<buttons::SlotEdit>)> {
        let mut f = Fixture::new(0x99, 2, false)?;
        let review = f.review()?;
        assert!(f.state.borrow().writes.is_empty());
        Ok((f.lib, Box::new(review)))
    }

    #[test]
    fn confirmation_writes_only_the_linked_button_and_layer() -> Result<()> {
        for (pid, slot, shift) in [
            (0x99, 1, false),
            (0x99, 2, true),
            (0x8f, 2, true),
            (0x90, 2, false),
        ] {
            let mut f = Fixture::new(pid, slot, shift)?;
            let mut expected = f.state.borrow().keys.clone();
            let mut edit = f.review()?;
            assert_eq!(
                edit.slot_name(),
                if slot == 1 { "Default" } else { "Stored" }
            );
            assert_eq!(edit.previous(), [1, 1, 9, 0, 0, 0, 0]);
            assert!(!edit.approved());
            assert!(edit.approve(&f.lib));
            assert!(f.state.borrow().writes.is_empty());
            assert_eq!(f.session.store_button(edit)?, slot);
            expected.insert([slot, 9, u8::from(shift)], f.next.encode()?.to_vec());
            assert_eq!(f.state.borrow().keys, expected);
            assert_eq!(f.state.borrow().writes, [(2, 12)]);
            assert!(
                f.review().is_err(),
                "No repeat offer after a confirmed save"
            );
            assert_eq!(f.state.borrow().writes, [(2, 12)]);
        }
        Ok(())
    }

    #[test]
    fn post_save_mode_change_requires_the_exact_same_live_payloads() -> Result<()> {
        for pid in [0x8f, 0x90] {
            for shift in [false, true] {
                for case in 0..3 {
                    let mut f = Fixture::new(pid, 2, shift)?;
                    f.state.borrow_mut().fixed_echo = Some(u8::from(!shift));
                    let mut edit = f.review()?;
                    assert!(edit.approve(&f.lib));
                    if case == 1 {
                        f.state.borrow_mut().fixed_echo = Some(u8::from(shift));
                    } else if case == 2 {
                        f.state.borrow_mut().clobber_live = true;
                    }
                    let result = f.session.store_button(edit);
                    if case == 0 {
                        assert_eq!(result?, 2);
                    } else {
                        assert!(result.is_err());
                    }
                    let state = f.state.borrow();
                    assert_eq!(state.writes.len(), usize::from(case != 1));
                }
            }
        }
        Ok(())
    }

    #[test]
    fn no_store_on_stale_or_missing_profile_and_action_approval() -> Result<()> {
        let mut f = Fixture::new(0x99, 2, true)?;
        let mut edit = f.review()?;
        for change in 0..6 {
            let mut stale = f.lib.clone();
            let set = stale.products.get_mut(&0x99).unwrap();
            match change {
                0 => set.selected = "Another".into(),
                1 => set.onboard.clear(),
                2 => set.stored_slots.clear(),
                3 => set.stored_slots.get_mut(&2).unwrap().identity = None,
                4 => set.entries.get_mut("Default").unwrap().swap(0, 1),
                _ => {
                    set.entries.get_mut("Default").unwrap()[1]
                        .get_mut("ScrollUp")
                        .unwrap()
                        .binding
                        .value = 105
                }
            }
            assert!(edit.approve(&f.lib));
            assert!(!edit.approve(&stale));
        }
        assert!(f.session.store_button(edit).is_err());
        assert!(f.state.borrow().writes.is_empty());
        Ok(())
    }

    #[test]
    fn confirmation_refuses_changed_mouse_mode_slot_identity_or_either_bank() -> Result<()> {
        for change in 0..9 {
            let mut f = Fixture::new(0x99, 2, false)?;
            let mut edit = f.review()?;
            assert!(edit.approve(&f.lib));
            {
                let mut state = f.state.borrow_mut();
                match change {
                    0 => state.serial = b'Z',
                    1 => state.driver = true,
                    2 => state.active = 1,
                    3 => state.slots.get_mut(&2).unwrap()[0] ^= 1,
                    8 => state.wrong_count = true,
                    _ => {
                        let addr = [if change < 6 { 0 } else { 2 }, 9, change % 2];
                        state.keys.get_mut(&addr).unwrap()[2] ^= 1;
                    }
                }
            }
            assert!(f.session.store_button(edit).is_err(), "change {change}");
            assert!(f.state.borrow().writes.is_empty());
        }
        Ok(())
    }

    #[test]
    fn an_erased_identity_cannot_link_a_named_slot_for_a_single_button_save() -> Result<()> {
        for erased in [0, u8::MAX] {
            let mut f = Fixture::new(0x99, 2, false)?;
            f.state.borrow_mut().slots.get_mut(&2).unwrap()[..16].fill(erased);
            let key = f.session.observed_key().unwrap();
            assert_eq!(key.label, "Stored");
            f.lib
                .products
                .get_mut(&0x99)
                .unwrap()
                .stored_slots
                .insert(2, key);
            if let Ok(mut edit) = f.review() {
                assert!(
                    !edit.approve(&f.lib),
                    "approved an erased {erased:02x} identity"
                );
            }
            assert!(f.state.borrow().writes.is_empty());
        }
        Ok(())
    }

    #[test]
    fn unknown_or_driver_mode_is_never_a_stored_edit() -> Result<()> {
        let mut f = Fixture::new(0x99, 2, false)?;
        f.state.borrow_mut().driver = true;
        assert!(f.review().is_err());
        f.state.borrow_mut().driver = false;
        f.state.borrow_mut().serial = 0;
        assert!(f.review().is_err());
        f.state.borrow_mut().serial = b'L';
        f.state.borrow_mut().slots.insert(2, vec![0; 250]);
        assert!(f.review().is_err());
        assert!(f.state.borrow().writes.is_empty());
        Ok(())
    }
}

#[test]
fn catalog_button_approval_pins_the_source_actions_and_original_button() -> Result<()> {
    use crate::catalog::{Control, Session};
    let pid = 0xa7;
    let (l, state) = device(pid);
    let dpi = PRODUCTS[&pid]
        .controls
        .iter()
        .find(|k| matches!(k, Control::Dpi { .. }))
        .copied()
        .unwrap();
    let mut session = Session::from_controls(l, vec![(dpi, Value::Dpi(800, 800))], Some(1));
    let target = buttons::Target {
        pid,
        id: 64,
        shift: false,
    };
    let mut edit = buttons::Edit {
        old: session.button(target, None)?,
        binding: Binding::new(ActionKind::MacroRepeat),
        sequence: Some(Sequence {
            name: "Example".into(),
            steps: vec![Step::Down(4), Step::Up(4)],
        }),
        profile: "Game".into(),
        overlay: None,
        upload: None,
    };
    assert!(session.prepare_button(target, &mut edit, None)?);
    state
        .borrow_mut()
        .keys
        .insert([0, 64, 0], vec![2, 2, 0, 5, 0, 0, 0]);
    assert!(session.prepare_button(target, &mut edit, None).is_err());
    state.borrow_mut().keys.insert([0, 64, 0], vec![0; 7]);
    edit.sequence.as_mut().unwrap().steps.push(Step::Delay(10));
    assert!(session.prepare_button(target, &mut edit, None).is_err());
    assert!(state.borrow().writes.is_empty());
    use crate::catalog::units::{Scope, Unit};
    let arrival = |n| Scope::Device(Unit::new(pid, b"mouse", n));
    assert!(arrival(1).run(|| session.prepare_button(target, &mut edit, None))?);
    assert!(
        arrival(2)
            .run(|| session.prepare_button(target, &mut edit, None))
            .is_err()
    );
    assert!(state.borrow().writes.is_empty());
    assert!(session.prepare_button(target, &mut edit, None)?);
    assert!(!session.prepare_button(target, &mut edit, None)?);
    let mut reuse = buttons::Edit {
        sequence: edit.sequence.clone(),
        binding: edit.binding.clone(),
        profile: edit.profile.clone(),
        overlay: None,
        upload: None,
        old: edit.old,
    };
    let report = session.button(target, Some(edit))?;
    assert_eq!(report, [3, 3, 0, 1, 1, 0, 0]);
    assert_eq!(state.borrow().keys[&[0, 64, 0]], report);
    state.borrow_mut().writes.clear();
    reuse.old = report;
    assert!(!session.prepare_button(target, &mut reuse, None)?);
    assert_eq!(session.button(target, Some(reuse))?, report);
    assert!(state.borrow().writes.is_empty());
    Ok(())
}

#[test]
fn changed_catalog_macro_upload_preserves_old_actions_and_slot_identity() -> Result<()> {
    let (mut l, state) = device(0xa7);
    let mut source = sample(l.pid);
    let p = &PRODUCTS[&l.pid];
    let id = p
        .layout()
        .buttons
        .iter()
        .find(|b| buttons::physical(p, &b.input, &b.view) == Some(64))
        .unwrap()
        .id
        .clone();
    source.macros.push(Sequence {
        name: "Jump".into(),
        steps: vec![Step::Down(5), Step::Up(5)],
    });
    let mut binding = Binding::new(ActionKind::MacroRepeat);
    binding.value = 0;
    source.layers[0].insert(
        id,
        Assignment {
            binding,
            name: Some("Jump".into()),
        },
    );
    Review::read(&mut l, source.clone(), 2)?.store(&mut l)?;
    let original = l.read_macro_body(1)?;
    source.macros[0].steps.push(Step::Delay(100));
    state.borrow_mut().writes.clear();
    let revised = Review::read(&mut l, source.clone(), 2)?;
    assert_eq!(revised.earlier_copies("Jump"), [1]);
    assert_eq!(revised.missing().count(), 1);
    assert!(state.borrow().writes.is_empty());
    revised.store(&mut l)?;
    assert_eq!(original, l.read_macro_body(1)?);
    assert!(source.macros[0].matches_onboard(&l.read_macro_body(2)?));
    assert_eq!(state.borrow().keys[&[2, 64, 0]][2..4], [0, 2]);
    let repeat = Review::read(&mut l, source, 2)?;
    assert_eq!(repeat.missing().count(), 0);
    assert!(repeat.earlier_copies("Jump").is_empty());
    Ok(())
}

#[test]
fn only_the_visible_function_bank_can_be_saved_and_must_stay_selected() -> Result<()> {
    for pid in [0x2c4, 0x2cd, 0x2c2, 0x2da] {
        let p = &PRODUCTS[&pid];
        let key = p
            .layout()
            .buttons
            .iter()
            .find(|b| b.id == "KEY_F2")
            .unwrap();
        for function in [false, true] {
            let (mut link, state) = device(pid);
            let layer = usize::from(!function);
            let mut src = sample(pid);
            src.settings =
                BTreeMap::from([("Function Key Primary".into(), Value::Toggle(function))]);
            let mut binding = Binding::new(ActionKind::Shortcut);
            binding.value = 5;
            src.layers[layer].insert(
                key.id.clone(),
                Assignment {
                    binding,
                    name: None,
                },
            );
            src.layers[1 - layer].insert(
                key.id.clone(),
                Assignment {
                    binding: Binding::new(ActionKind::MacroRepeat),
                    name: Some("Hidden".into()),
                },
            );
            let set = |v| state.borrow_mut().function_row.as_mut().unwrap().1 = v;
            set(!function);
            assert!(Review::read(&mut link, src.clone(), 1).is_err());
            set(function);
            let review = Review::read(&mut link, src, 1)?;
            assert_eq!((review.key_count(), review.skipped.len()), (1, 1));
            assert_eq!(review.missing().count(), 0);
            assert!(review.includes_key(key, !function));
            assert!(!review.includes_key(key, function));
            set(!function);
            assert!(review.store(&mut link).is_err());
            assert!(state.borrow().writes.is_empty());
            set(function);
            review.store(&mut link)?;
            let s = state.borrow();
            // Both siblings are read to guard the transition. Only one may change.
            assert_eq!(s.writes.iter().filter(|&&(c, _)| c == 2).count(), 1);
            assert_ne!(s.keys[&[1, 113, layer as u8]], [0; 7]);
            assert_eq!(s.keys[&[1, 113, (1 - layer) as u8]], [0; 7]);
        }
    }
    Ok(())
}

#[test]
fn lighting_handoff_during_a_profile_store_stops_the_next_brightness_write() -> Result<()> {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    struct Handoff {
        io: Box<dyn Transport>,
        revoked: Arc<AtomicBool>,
        remaining: usize,
        state: Rc<RefCell<State>>,
    }
    impl Transport for Handoff {
        fn send(&mut self, packet: &[u8; 90]) -> Result<()> {
            match (packet[6], packet[7]) {
                (15, 0x84) if packet[9] == 17 && self.remaining > 0 => {
                    self.remaining -= 1;
                    if self.remaining == 0 {
                        self.revoked.store(true, Ordering::Release);
                    }
                }
                (15, 4) => {
                    self.state.borrow_mut().writes.push((15, 4));
                    bail!("Unexpected brightness write");
                }
                _ => {}
            }
            self.io.send(packet)
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            self.io.recv()
        }
    }

    // Trinity reads three zones when repeating the review, checking the
    // settings and finally rechecking the master level inside write_at.
    for remaining in [1, 3, 0] {
        let (mut link, state) = device(0x67);
        state.borrow_mut().driver = false;
        let mut source = sample(link.pid);
        if remaining > 0 {
            source
                .settings
                .insert("Brightness".into(), Value::Brightness(56));
        }
        let plan = Review::read(&mut link, source, 1)?;
        assert_eq!(plan.settings.has_lighting(), remaining > 0);
        let revoked = Arc::new(AtomicBool::new(remaining == 0));
        link.io = Box::new(Handoff {
            io: link.io,
            revoked: revoked.clone(),
            remaining,
            state: state.clone(),
        });
        let request = Request::Store(Box::new(plan));
        let result = crate::simulation::with_control_links(vec![link], || {
            crate::catalog::Session::default().memory_with_lighting(
                &Default::default(),
                request,
                Some(&revoked),
            )
        });
        assert!(revoked.load(Ordering::Acquire));
        if remaining == 0 {
            assert!(matches!(result?, Response::Stored { partial: false, .. }));
            assert_eq!(state.borrow().writes, [(4, 5)]);
        } else {
            assert!(state.borrow().writes.is_empty());
            let Err(err) = result else {
                panic!("Expected a handoff error")
            };
            assert!(format!("{err:#}").contains(crate::catalog::scenes::MANAGEMENT_DISABLED));
        }
    }
    Ok(())
}
