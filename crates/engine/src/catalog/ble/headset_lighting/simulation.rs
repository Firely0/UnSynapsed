//! No radio or catalog discovery. Commands exercise the same framing,
//! guards and layer renderer as the paired connection.
use super::*;
use crate::{
    catalog::{ble::Stream, units::Scope},
    studio::{Layer, layout::Selection},
};
use std::cell::{Cell, RefCell};

struct Script {
    wire: Stream,
    product: Cell<u16>,
    edition: Cell<u8>,
    level: Cell<u8>,
    mode: Cell<u8>,
    seen: RefCell<Vec<Vec<u8>>>,
    connected: Cell<bool>,
    reject: Cell<bool>,
    ignore: Cell<bool>,
    drop_ack: Cell<bool>,
    bad_mode: RefCell<Option<Vec<u8>>>,
    revoke_on_mode: RefCell<Option<Arc<AtomicBool>>>,
    takeover: Cell<bool>,
    fail_frame: Cell<bool>,
}
impl Channel for Script {
    fn stream(&self) -> &Stream {
        &self.wire
    }
    fn transmit(&self, data: &[u8]) -> Result<()> {
        self.seen.borrow_mut().push(data.to_vec());
        match data {
            [3 | 4 | 64 | 65, 0, 0] => {}
            [192, 0, 1, mode @ (1 | 5)] => {
                if !self.ignore.get() && !self.reject.get() {
                    self.mode.set(*mode)
                }
            }
            [196, 0, 6, _, _, _, _, _, _] => {
                assert_eq!(self.mode.get(), 5);
                if self.takeover.get() {
                    self.mode.set(3)
                }
                ensure!(!self.fail_frame.get(), "frame failed");
            }
            _ => panic!("unexpected transfer {data:?}"),
        }
        Ok(())
    }
    fn next_packet(&self) -> Result<Vec<u8>> {
        let cmd = self.seen.borrow().last().unwrap()[0];
        match cmd {
            3 => {
                let [hi, lo] = self.product.get().to_be_bytes();
                Ok(vec![3, 1, 2, hi, lo])
            }
            4 => Ok(vec![4, 1, 1, self.edition.get()]),
            65 => Ok(vec![65, 1, 1, self.level.get()]),
            64 => {
                if let Some(revoke) = self.revoke_on_mode.take() {
                    revoke.store(true, Ordering::Release);
                }
                Ok(self
                    .bad_mode
                    .borrow_mut()
                    .take()
                    .unwrap_or_else(|| vec![64, 1, 1, self.mode.get()]))
            }
            192 => {
                ensure!(!self.drop_ack.get(), "lost acknowledgment");
                Ok(vec![192, 1, 1, u8::from(self.reject.get())])
            }
            _ => panic!("unexpected read for {cmd}"),
        }
    }
}
impl Owner for Rc<Script> {
    fn io(&self) -> &dyn Channel {
        self.as_ref()
    }
    fn verify(&self) -> Result<()> {
        ensure!(self.connected.get(), "dropped");
        Ok(())
    }
}
fn paired(pid: u16) -> Unit {
    Unit::paired(pid, b"paired script")
}
fn script(pid: u16, edition: u8) -> Rc<Script> {
    let io = Rc::new(Script {
        wire: Stream::default(),
        product: Cell::new(pid),
        edition: Cell::new(edition),
        level: Cell::new(123),
        mode: Cell::new(1),
        seen: RefCell::new(vec![]),
        connected: Cell::new(true),
        reject: Cell::new(false),
        ignore: Cell::new(false),
        drop_ack: Cell::new(false),
        bad_mode: RefCell::new(None),
        revoke_on_mode: RefCell::new(None),
        takeover: Cell::new(false),
        fail_frame: Cell::new(false),
    });
    io.wire.bind(paired(pid)).unwrap();
    io
}
impl Script {
    fn sent(&self) -> Vec<Vec<u8>> {
        self.seen
            .borrow()
            .iter()
            .filter(|packet| packet[0] >= 128)
            .cloned()
            .collect()
    }
    fn pinned(self: &Rc<Self>) -> Headset {
        Headset {
            unit: self.wire.unit.get().unwrap(),
            owner: Box::new(self.clone()),
        }
    }
    fn baseline(&self) -> Baseline {
        let edition = self.edition.get();
        Baseline {
            edition,
            brightness: if self.product.get() == 0x562 && matches!(edition, 134 | 137) {
                Value::LimitedBrightness(123)
            } else {
                Value::Brightness(123)
            },
        }
    }
    fn begin(self: &Rc<Self>) -> Result<Player> {
        Player::begin(
            self.pinned(),
            self.baseline(),
            17,
            timeline(self.product.get()),
            Stamp::now(),
            7,
        )
    }
}
fn timeline(pid: u16) -> Timeline {
    let layers = [[240, 40, 60], [0, 200, 88]]
        .into_iter()
        .enumerate()
        .map(|(i, rgb)| {
            let mut layer = Layer::new(Kind::Static, 4000);
            layer.target = Some(Output::Product(pid));
            layer.pixels = Some(Selection {
                layout: 0,
                cells: [i as u16].into(),
            });
            layer.stops = [(0, rgb), (1000, rgb)].into();
            layer
        })
        .collect();
    Timeline {
        level: 50,
        layers,
        ..Default::default()
    }
}

/// Start a synthetic stream on the test worker's existing route. The
/// monitor holds its own synthetic editor. Its receipts cannot match
/// any other editor, including a real paired service.
#[cfg(feature = "test-support")]
pub struct Monitor(Rc<Script>, Option<Weak<()>>);

#[cfg(feature = "test-support")]
impl Monitor {
    pub fn paired(pid: u16) -> Unit {
        paired(pid)
    }
    pub fn start(bank: &mut scenes::Bank, pid: u16) -> Result<Self> {
        let io = script(pid, 0);
        Scope::Device(paired(pid)).run(|| -> Result<()> {
            bank.test_headset(io.begin()?);
            Ok(())
        })?;
        Ok(Self(io, None))
    }
    pub fn check(pid: u16, generation: u64) -> Result<(Self, Review)> {
        Scope::Device(paired(pid)).run(|| {
            let io = script(pid, 0);
            let mut grant = None;
            let review = inspect(
                &io.pinned(),
                &[(Control::BluetoothLight, io.baseline().brightness)],
                &mut grant,
                generation,
            )?;
            Ok((Self(io, grant), review))
        })
    }
    pub fn test_colors(&mut self, review: Review) -> Result<Sample> {
        Scope::Device(paired(self.0.product.get())).run(|| {
            let (mut p, sample) = Player::sample_on(self.0.pinned(), &mut self.1, review)?;
            p.last.when -= SAMPLE_FOR;
            p.last.wall -= SAMPLE_FOR;
            ensure!(p.sample_elapsed(), CHECK);
            p.finish_sample()?;
            Ok(sample)
        })
    }
    pub fn writes(&self) -> Vec<Vec<u8>> {
        self.0.sent()
    }
    pub fn handoff(&self) {
        self.0.mode.set(3)
    }
}

#[cfg(test)]
mod tests;
