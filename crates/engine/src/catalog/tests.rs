//! Shared packet fixtures for the catalog tests.
use super::*;

mod audio_controls;
mod backlights;
mod connections;
mod input_settings;
mod lighting_ports;
mod polling_rates;
mod power_saving;
mod profile_lighting;
mod startup_effects;
mod switching;
mod systems;
mod verification;

#[derive(Default)]
struct Simulated {
    profile_id: Option<[u8; 16]>,
    processor: Option<Link>,
    receiver: Option<(u16, bool)>,
    last: Vec<u8>,
    values: BTreeMap<(u8, u8, u8, u8), Vec<u8>>,
    writes: std::rc::Rc<std::cell::RefCell<Vec<Vec<u8>>>>,
    ignore_write: bool,
}
fn key(b: &[u8; 90]) -> (u8, u8, u8, u8) {
    let (class, op) = (b[6], b[7] & 127);
    let (store, zone) = match (class, op) {
        (22, 9) if b[5] >= 3 => (b[9], b[10]),
        (13, 1 | 2 | 13) | (3, 0 | 2 | 3 | 33) | (15, 2 | 4) | (24, 3 | 16) => (b[8], b[9]),
        (0, 0x0e | 0x40) | (24, 28) | (2, 0x22 | 0x23 | 0x30) | (21, 11) | (7, 0x13) => (b[8], 0),
        _ => (0, 0),
    };
    (class, op, store, zone)
}
impl crate::link::Transport for Simulated {
    fn paired_receiver(&self) -> Option<(u16, bool)> {
        self.receiver
    }
    fn send(&mut self, b: &[u8; 90]) -> Result<()> {
        self.last = b.to_vec();
        let (class, op) = (b[6], b[7]);
        if op < 128 {
            let mut packet = vec![b[1], class, op];
            packet.extend_from_slice(&b[8..8 + b[5] as usize]);
            self.writes.borrow_mut().push(packet);
            if self.ignore_write {
                return Ok(());
            }
            match (class, op) {
                (8, 2 | 4 | 7 | 10 | 12 | 16..=18)
                | (4, 5 | 6)
                | (0, 5 | 8 | 0x0e | 0x33 | 0x40 | 0x55)
                | (2, 2 | 6 | 0x14..=0x17 | 0x22 | 0x23 | 0x28 | 0x30)
                | (21, 11)
                | (22, 9 | 12 | 35..=37)
                | (3, 0 | 2 | 3 | 33)
                | (15, 2 | 4 | 8)
                | (14, 4)
                | (11, 3 | 5 | 11 | 16 | 17 | 19 | 20)
                | (23, 3 | 4 | 6 | 13 | 18 | 22)
                | (24, 0 | 1 | 3 | 4 | 5 | 11 | 14 | 15 | 16 | 18 | 28 | 30 | 34 | 100)
                | (7, 1 | 3 | 8 | 11 | 15 | 16 | 18 | 0x14 | 0x15) => (),
                (7, 0x13) if b[5] == 3 && (1..=5).contains(&b[8]) && b[9] <= 1 && b[10] <= 2 => {}
                (24, 19) if b[5] == 1 && matches!(b[8], 7..=9 | 255) => (),
                _ => bail!("Unexpected write"),
            }
            let mut stored = b[8..8 + b[5] as usize].to_vec();
            if (b[1], class, op, b[9]) == (0x3f, 15, 4, 0) {
                // The Trinity's all-region SET changes each stored LED.
                for id in [1, 4, 17] {
                    self.values.insert((15, 4, b[8], id), vec![b[8], id, b[10]]);
                }
            }
            if (class, op) == (4, 5) {
                assert_eq!(stored[0], 1);
                stored[0] = 0;
            }
            if (class, op, b[9]) == (3, 0, 38) {
                stored[0] = 0;
                self.values.insert((3, 0, 0, 38), stored);
            } else {
                self.values.insert(key(b), stored);
            }
        }
        Ok(())
    }
    fn recv(&mut self) -> Result<[u8; 90]> {
        let mut b: [u8; 90] = self.last.as_slice().try_into()?;
        if let Some(mic) = &mut self.processor
            && (dsp::allowed(mic.pid, &b) || seiren::allowed(mic.pid, &b))
        {
            mic.io.send(&b)?;
            return mic.io.recv();
        }
        b[0] = 2;
        let key = key(&b);
        if b[7] >= 128 {
            let v = self
                .values
                .get(&key)
                .cloned()
                .unwrap_or_else(|| match (key.0, key.1, key.3) {
                    (13, 0, _) => vec![2, 1, 2],
                    (13, 2, _) => vec![1, b[9], 0, 0],
                    (13, 3, _) => vec![0, 0, 0, 0, 0, 0, 22, 0, 35, 0, 48, 0],
                    (13, 8, _) => vec![1, b[9], 31],
                    (13, 9, _) => vec![2, 0],
                    (13, 10, _) => vec![2, 3],
                    (13, 11, _) => vec![2, 0x50],
                    (13, 14, _) => vec![0],
                    (13, 15, _) => vec![2],
                    (13, 16, _) if b[5] == 3 => vec![0, 1, 44],
                    (7, 12, _) => vec![18, 18],
                    (23, 3, _) => vec![70],
                    (23, 4 | 6, _) => vec![2],
                    (23, 18, _) => vec![20],
                    (23, 13 | 22, _) => vec![0; b[5] as usize],
                    (24, 0, _) if b[8..10] == [1, 2] => vec![1, 2, 0, 32],
                    (24, 1, _) if b[8..10] == [1, 1] => {
                        vec![1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
                    }
                    (24, 1, _) if b[8..10] == [1, 2] => {
                        vec![1, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
                    }
                    (24, 22, 0) if b[5] == 1 => vec![32],
                    (24, 23, 0) if b[5] == 10 => vec![0; 10],
                    (24, 0, _) if b[8] == 1 => vec![1, 1, 0, 1],
                    (24, 0, 0) => vec![0, 1, 0, 1],
                    (24, 1, 0) => {
                        let mut gains = vec![0; 12];
                        gains[1] = 1;
                        gains
                    }
                    (24, 3, 3) => vec![b[8], 3, 5],
                    (24, 3, 4) => vec![0, 4, 10],
                    (24, 6, _) => vec![1, 1, 4],
                    (24, 100, _) if b[5] == 1 => vec![10],
                    (24, 96, _) if b[5] == 1 => vec![
                        b[8],
                        b[8],
                        1,
                        u8::from(b[8] == 0),
                        if b[8] < 4 { b[8] } else { b[8] + 6 },
                        0,
                    ],
                    (24, 21, _) if b[5] == 1 => vec![b[8], 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
                    (24, 19, 0) if b[5] == 1 => vec![7],
                    (24, 21, 0) if b[5] == 10 => vec![0; 10],
                    (24, 30, 0) if b[5] == 1 => vec![1],
                    (24, 11 | 14 | 30 | 34, _) => vec![1, 1],
                    (24, 18, _) => vec![1, 4],
                    (24, 16, 0 | 255) => vec![1, b[9], 0],
                    (24, 4, 0) => vec![b[8], 3, 1],
                    (24, 15, 0) => vec![0, 0],
                    (24, 28, 0) => {
                        let Value::Headset(_, v) = headset::Setting::ALL[b[8] as usize].initial()
                        else {
                            unreachable!()
                        };
                        let [hi, lo] = v.to_be_bytes();
                        vec![b[8], hi, lo]
                    }
                    (0, 7, 0) => vec![1, 10, 1, 0],
                    (0, 0x33 | 0x55, 0) => vec![0],
                    (0, 0x37 | 0x57, 0) if b[5] == 1 => vec![1],
                    (0, 8, 0) => vec![0, 1, 1, 0],
                    (2, 6, 0) => vec![b[8], 0],
                    (2, 0x28, 0) => vec![0],
                    (11, 16 | 17, 0) => vec![1, 0],
                    (11, 20, 0) => vec![1, 0, 0],
                    (11, 0, 0) => vec![1, 4],
                    (11, 3, 0) if b[8] == 1 => vec![1, 4, 0],
                    (11, 5, 0) if b[8] == 1 => vec![1, 4, 3, 0, 0, 0, 0, 0, 0, 0],
                    (11, 3, 0) => vec![0, 4, 1],
                    (11, 11, 0) => vec![0, 4, 1, 1],
                    (11, 5, 0) => vec![0, 4, 1, 12, 11, 0, 0, 0, 0, 0],
                    (4, 5, 0) => vec![0, 3, 32, 3, 32, 0, 0],
                    (4, 6, 0) => {
                        vec![1, 1, 2, 0, 3, 32, 3, 32, 0, 0, 1, 6, 64, 6, 64, 0, 0]
                    }
                    (0, 5, 0) => vec![1],
                    (0, 0x0e, 0) => vec![b[8], 1],
                    (5, 4, 0) => vec![1],
                    (5, 8, 0) if b[8] > 1 => {
                        let mut header = b[8..8 + b[5] as usize].to_vec();
                        if b[9..11] == [0, 0] {
                            if let Some(id) = self.profile_id {
                                header[5..21].copy_from_slice(&id);
                            } else {
                                header[5] = 1;
                            }
                            header[21..25].copy_from_slice(b"Work");
                        }
                        header
                    }
                    (0, 0x40, 0) => vec![b[8], 8],
                    (2, 0x14 | 0x16 | 0x17, 0) => vec![1, 0],
                    (2, 0x22 | 0x23, 0) => vec![b[8], 2],
                    (2, 0x30, 0) => vec![b[8], 0],
                    (21, 11, 0) => vec![b[8], 7],
                    (22, 9, 0) if b[5] == 0 => vec![67],
                    (22, 9, _) if b[5] == 3 => vec![0, b[9], b[10], 0, 80],
                    (22, 37, 0) => vec![1, 4],
                    (22, 36, 0) => vec![1],
                    (22, 35, 0) => vec![110],
                    (22, 12, 0) => vec![100],
                    (2, 2, 0) => vec![0, 20, 0, 40],
                    (3, 0, 4 | 8 | 12..=14 | 38) => vec![b[8], b[9], 0],
                    (8, 8, 0) => vec![1, 0],
                    (8, 2, 0) => vec![0, 1],
                    (8, 4, 0) => vec![0; usize::from(b[5])],
                    (8, 12, 0) => vec![0; 11],
                    (8, 7, 0) => vec![b[8], 4],
                    (8, 16..=18, 0) if b[5] == 2 => vec![b[8], 0],
                    (8, 10, _) => vec![b[8], 4],
                    (7, 0, 0) => vec![0, 255],
                    (7, 15, 0) => vec![0],
                    (7, 18, 0) => vec![80],
                    (3, 2, 4) => vec![b[8], 4, 0],
                    (3, 33, 38) => vec![0, 38, 0, 0],
                    (7, 1, 0) => vec![38],
                    (7, 3, 0) => vec![1, 44],
                    (7, 8, 0) => vec![0, 1],
                    (7, 11, 0) => vec![0, 1, 1, 44, 20],
                    (7, 4, 0) => vec![0, 1],
                    (7, 0x10, 0) => vec![1],
                    (7, 0x13, 0) if b[5] == 3 && (1..=5).contains(&b[8]) => {
                        vec![b[8], 1, 1]
                    }
                    (7, 0x14, 0) => vec![0],
                    (15, 4, 22 | 23) if b[8] == 1 => vec![1, b[9], 0],
                    (7, 0x15, 0) => vec![1, 2, 3],
                    (7, 0x16, 0) => vec![4],
                    (14, 4, 0) => vec![1, 127],
                    (0, 0x35, 0) if b[8] == 3 => {
                        let n = b[9];
                        [3, n]
                            .into_iter()
                            .chain((0..n).flat_map(|_| [0, 12]))
                            .collect()
                    }
                    (15, 8, 0) => std::iter::once(b[8])
                        .chain((0..b[8]).flat_map(|i| [26 + i, 12]))
                        .collect(),
                    (15, 0, 0) => [3, 4, 5, 10, 26, 28, 29]
                        .into_iter()
                        .flat_map(|id| [id, 1, 1, 1, 1])
                        .collect(),
                    (15, 1, _) => vec![b[8], 0, 1, 3, 8],
                    (15, 2, 4) => vec![0, 4, 8, 0, 0, 0],
                    (15, 2, _) => vec![b[8], b[9], 1, 0, 0, 1, 0, 255, 0],
                    (15, 0x10, 0) if b[5] == 1 => vec![0],
                    (3, 3, _) | (15, 4, _) => vec![b[8], b[9], 127],
                    (2, 0x2b, 0) if b[5] == 1 => vec![0],
                    _ => panic!("Unknown simulated read {key:?}"),
                });
            b[5] = v.len() as u8;
            b[8..8 + v.len()].copy_from_slice(&v);
        }
        b[88] = b[2..88].iter().fold(0, |a, x| a ^ x);
        Ok(b)
    }
}

fn headset() -> Simulated {
    let mut sim = Simulated::default();
    sim.values.insert((0, 0x38, 0, 0), vec![1]);
    sim.values.insert((7, 0, 0, 0), vec![0, 63]);
    sim.values.insert((7, 4, 0, 0), vec![0, 4]);
    sim.values
        .insert((7, 3, 0, 0), 900_u16.to_be_bytes().to_vec());
    sim.values.insert((7, 8, 0, 0), vec![0, 1]);
    sim.values.insert((24, 5, 0, 0), vec![1, 0]);
    sim
}
fn speaker() -> Simulated {
    let mut sim = Simulated::default();
    sim.values
        .insert((7, 3, 0, 0), 1200_u16.to_be_bytes().to_vec());
    sim.values.insert((7, 8, 0, 0), vec![0, 1, 0]);
    sim
}
pub(super) fn fake(pid: u16) -> Link {
    let mut sim = if pid == 0xf3c {
        fans()
    } else if pid == seiren::PID {
        Simulated {
            processor: Some(seiren::tests::simulated()),
            ..Default::default()
        }
    } else if dsp::supported(pid) {
        Simulated {
            processor: Some(dsp::tests::microphone(pid)),
            ..Default::default()
        }
    } else if audio::valkyrie(pid)
        || audio::headset_power(pid)
        || audio::earbuds(pid)
        || matches!(pid, 0x548 | 0x54a | 0x55a | 0x55c | 0x55e | 0x5ab | 0x5ad)
    {
        let mut sim = headset();
        if speakers::leviathan::supported(pid) {
            let x = pid == speakers::leviathan::X;
            let mut bands = vec![if x { 5 } else { 50 }; 11];
            bands[0] = u8::from(x);
            sim.values.insert((8, 4, 0, 0), bands);
        }
        if speakers::v2::supported(pid) {
            let mut bands = vec![12; 11];
            bands[0] = 0;
            sim.values.insert((8, 4, 0, 0), bands);
        }
        if matches!(pid, 0x567 | 0x568) {
            // Kraken V4 Pro uses preset 1 for Mic Boost, not BlackShark index 32.
            sim.values.insert((24, 22, 0, 0), vec![1]);
        }
        sim
    } else if pid == 0xf64 {
        let mut sim = headset();
        sim.values
            .insert((7, 3, 0, 0), 1200_u16.to_be_bytes().to_vec());
        sim
    } else if power::clio(pid) || pid == 0xf66 {
        speaker()
    } else if let Some(s) = PRODUCTS
        .get(&pid)
        .and_then(|p| calibration::surfaces::spec(p.model))
        .filter(|s| !s.focus())
    {
        // An unused surface register is empty. The generic proximity
        // fixture contains an active Orca asymmetric configuration.
        let class = u8::from(s.direct_lift());
        let id = if s.laser() { 5 } else { 4 };
        let mut sim = Simulated::default();
        sim.values.insert((11, 0, 0, 0), vec![1, id]);
        sim.values.insert((11, 3, 0, 0), vec![class, id, 0]);
        sim.values
            .insert((11, 5, 0, 0), vec![class, id, 0, 0, 0, 0, 0, 0, 0, 0]);
        if pid == 0x62 {
            sim.values.insert((7, 1, 0, 0), vec![13]);
        }
        if pid == 0x67 {
            sim.values.insert(
                (15, 0, 0, 0),
                [1, 4, 17]
                    .into_iter()
                    .flat_map(|id| [id, 1, 1, 1, 1])
                    .collect(),
            );
        }
        sim
    } else {
        Simulated::default()
    };
    // The original V3 Pro wireless dimming route requires a paired dock.
    if pid == 0xab {
        sim.receiver = Some((0xa4, false));
    }
    if quick_lighting::monochrome(pid) {
        // The generic logo fixture is a custom RGB frame, which
        // fixed-color editions cannot display or replace safely.
        sim.values
            .insert((15, 2, 0, 4), vec![0, 4, 1, 0, 0, 1, 0, 255, 0]);
    }
    if system::panel::Field::Startup.available(pid) {
        sim.values.insert((0, 7, 0, 0), vec![1, 8, 0, 0]);
        sim.values.insert((15, 24, 0, 0), vec![0]);
    }
    if let Some(spec) = legacy_matrix::find(pid) {
        let (rows, cols) = spec.size;
        sim.values.insert((15, 0, 0, 0), vec![5, 10, 3, cols, rows]);
    }
    if let Some((_, [rows, cols])) = keyboard_backlight(pid) {
        sim.values.insert((15, 0, 0, 0), vec![5, 10, 3, cols, rows]);
    }
    Link {
        pid,
        io: Box::new(sim),
    }
}

pub(super) fn without_region_list(pid: u16) -> Link {
    let mut sim = Simulated::default();
    sim.values.insert((15, 0, 0, 0), vec![]);
    Link {
        pid,
        io: Box::new(sim),
    }
}

fn fans() -> Simulated {
    let mut sim = Simulated::default();
    sim.values
        .insert((0, 0x35, 0, 0), vec![0, 8, 1, 1, 1, 1, 1, 1, 1, 1]);
    for sensor in 5..=12 {
        sim.values.insert((13, 2, 1, sensor), vec![1, sensor, 6, 0]);
        sim.values.insert((13, 13, 1, sensor), vec![1, sensor, 52]);
        sim.values
            .insert((13, 1, 1, sensor), vec![1, sensor, 0, 40, 4, sensor]);
    }
    sim
}

// A physical switch can happen between any two replies.
fn after_reply(
    sim: Simulated,
    hook: impl FnMut(&mut Simulated) + 'static,
) -> Box<dyn crate::link::Transport> {
    struct Endpoint<F>(Simulated, F);
    impl<F: FnMut(&mut Simulated)> crate::link::Transport for Endpoint<F> {
        fn send(&mut self, data: &[u8; 90]) -> Result<()> {
            self.0.send(data)
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            let reply = self.0.recv()?;
            self.1(&mut self.0);
            Ok(reply)
        }
    }
    Box::new(Endpoint(sim, hook))
}
fn switched(sim: Simulated, trigger: [u8; 2]) -> Box<dyn crate::link::Transport> {
    after_reply(sim, move |s| {
        if s.last[6..8] == trigger {
            s.values.insert((5, 4, 0, 0), vec![2]);
        }
    })
}

fn simulated_controls(p: &Product, l: &mut Link) -> Readings {
    read_controls_with(p, l, |c, l| match c {
        Control::Laptop(field) => field.simulated(l),
        _ => c.read(l),
    })
}
