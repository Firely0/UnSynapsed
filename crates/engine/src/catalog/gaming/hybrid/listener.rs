//! Read-only, opt-in input adapter. No device mode changes or input suppression.
//! Exact descriptors must be independently verified against physical captures.
use super::{
    Event,
    routing::{Collection, Route},
};
use crate::catalog::units::{self, Scope};
use anyhow::{Result, ensure};
use hidapi::{BusType, HidDevice};

struct Source {
    collection: Collection,
    device: HidDevice,
}

impl Source {
    fn open(collection: Collection, expected: &[u8]) -> Result<Self> {
        ensure!(
            !collection.unit.bluetooth && !expected.is_empty(),
            "Missing verified USB descriptor"
        );
        let device = Scope::Device(collection.unit).run(|| -> Result<HidDevice> {
            let api = units::usb_hid_api()?;
            let mut matches = api.device_list().filter(|d| {
                d.vendor_id() == 0x1532
                    && d.product_id() == collection.unit.pid
                    && matches!(d.bus_type(), BusType::Usb)
                    && d.path().to_str().ok() == Some(collection.path.as_str())
                    && units::hid(d)
            });
            let info = matches.next().ok_or_else(|| {
                anyhow::anyhow!("Advanced Shortcut Control collection unavailable")
            })?;
            ensure!(
                matches.next().is_none(),
                "Ambiguous Advanced Shortcut Control collection"
            );
            let device = units::open_usb_hid(info, &api)?;
            let actual = device.get_device_info()?;
            ensure!(
                actual.path() == info.path() && units::hid(&actual),
                "Advanced Shortcut Control collection changed"
            );
            let mut descriptor = [0; hidapi::MAX_REPORT_DESCRIPTOR_SIZE];
            let len = device.get_report_descriptor(&mut descriptor)?;
            ensure!(
                descriptor.get(..len) == Some(expected),
                "Advanced Shortcut Control descriptor mismatch"
            );
            Ok(device)
        })?;
        Ok(Self { collection, device })
    }
}

/// Experimental adapter, intentionally not called by runtime. The caller must
/// supply independently validated exact descriptors and close on lease loss,
/// profile transition or disconnect. Poll only on a background input thread.
pub struct Listener {
    route: Route,
    sources: Vec<Source>,
    closed: bool,
}

impl Listener {
    pub fn open(
        fn_source: Collection,
        fn_descriptor: &[u8],
        key_source: Collection,
        key_descriptor: &[u8],
    ) -> Result<Self> {
        let route = Route::new(fn_source.clone(), key_source.clone())?;
        let same = fn_source == key_source;
        ensure!(
            !same || fn_descriptor == key_descriptor,
            "Conflicting Advanced Shortcut Control descriptors"
        );
        let mut sources = vec![Source::open(fn_source, fn_descriptor)?];
        if !same {
            sources.push(Source::open(key_source, key_descriptor)?);
        }
        Ok(Self {
            route,
            sources,
            closed: false,
        })
    }

    pub fn close(&mut self) {
        self.closed = true;
        self.route.close();
        self.sources.clear();
    }

    /// One nonblocking read per collection. Separate collections do not
    /// establish cross-collection event ordering; runtime must validate it.
    pub fn poll(&mut self) -> Result<Vec<Event>> {
        ensure!(!self.closed, "Advanced Shortcut Control listener closed");
        let result = self.read_once();
        if result.is_err() {
            self.close();
        }
        result
    }

    fn read_once(&mut self) -> Result<Vec<Event>> {
        let mut events = Vec::new();
        for source in &self.sources {
            let actual = source.device.get_device_info()?;
            ensure!(
                actual.path().to_str().ok() == Some(source.collection.path.as_str())
                    && Scope::Device(source.collection.unit).run(|| units::hid(&actual)),
                "Advanced Shortcut Control device changed"
            );
            let mut report = [0; 1024];
            let len = source.device.read_timeout(&mut report, 0)?;
            if len == 0 {
                continue;
            }
            let data = report.get(..len).ok_or_else(|| {
                anyhow::anyhow!("Invalid Advanced Shortcut Control report length")
            })?;
            if let Some(event) = self.route.observe(&source.collection, data) {
                events.push(event);
            }
            ensure!(
                !self.route.is_closed(),
                "Invalid Advanced Shortcut Control input report"
            );
        }
        Ok(events)
    }
}
