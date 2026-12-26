//! Offline routing foundation. No HID handles, device writes or hooks.
//! A future listener must verify descriptors, paths and report semantics
//! before constructing a route. A route is not a hardware capability.
use super::{Decoder, Event};
use crate::catalog::units::Unit;
use anyhow::{Result, ensure};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Collection {
    pub unit: Unit,
    pub path: String,
}

/// Fn and F10 may arrive on different Windows HID collections.
/// Keep the original USB arrival and exact paths for both sources.
#[derive(Debug)]
pub struct Route {
    fn_source: Collection,
    key_source: Collection,
    decoder: Decoder,
    closed: bool,
}

impl Route {
    /// Only call after independent verification of both report layouts.
    pub fn new(fn_source: Collection, key_source: Collection) -> Result<Self> {
        ensure!(
            fn_source.unit == key_source.unit && !fn_source.unit.bluetooth,
            "Advanced Shortcut Control collections must belong to the same USB arrival"
        );
        ensure!(
            !fn_source.path.is_empty() && !key_source.path.is_empty(),
            "Missing Advanced Shortcut Control collection path"
        );
        Ok(Self {
            fn_source,
            key_source,
            decoder: Decoder::default(),
            closed: false,
        })
    }

    pub fn is_closed(&self) -> bool {
        self.closed
    }

    pub fn close(&mut self) {
        self.closed = true;
        self.decoder.reset();
    }

    /// The listener must close this route on profile change, disconnect,
    /// lost input, or lease failure. Never reuse it after reconnect.
    pub fn observe(&mut self, source: &Collection, report: &[u8]) -> Option<Event> {
        if self.closed {
            return None;
        }
        if source.unit != self.fn_source.unit {
            return None;
        }
        let expected = match report.first() {
            Some(4) => &self.fn_source,
            Some(1) => &self.key_source,
            _ => return None,
        };
        if source != expected {
            return None;
        }
        if report.len() != 22 {
            self.close();
            return None;
        }
        self.decoder.observe(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(identity: &[u8], arrival: u64, path: &str) -> Collection {
        Collection {
            unit: Unit::new(0x02b3, identity, arrival),
            path: path.into(),
        }
    }

    fn report(id: u8, index: usize, value: u8) -> [u8; 22] {
        let mut bytes = [0; 22];
        bytes[0] = id;
        bytes[index] = value;
        bytes
    }

    #[test]
    fn separate_collections_and_arrivals() {
        let f = source(b"a", 1, "fn");
        let k = source(b"a", 1, "keys");
        let twin = source(b"b", 1, "keys");
        let replug = source(b"a", 2, "keys");
        assert!(Route::new(f.clone(), twin.clone()).is_err());
        assert!(Route::new(f.clone(), replug.clone()).is_err());
        let mut route = Route::new(f.clone(), k.clone()).unwrap();
        assert_eq!(route.observe(&f, &report(4, 1, 0)), None);
        assert_eq!(route.observe(&f, &report(4, 1, 1)), None);
        for wrong in [&f, &twin, &replug] {
            assert_eq!(route.observe(wrong, &report(1, 10, 8)), None);
        }
        assert_eq!(
            route.observe(&k, &report(1, 10, 8)),
            Some(Event::ToggleGaming)
        );
        assert_eq!(route.observe(&k, &report(1, 10, 8)), None);
        route.close();
        assert_eq!(route.observe(&k, &report(1, 10, 0)), None);
        assert_eq!(route.observe(&k, &report(1, 10, 8)), None);
    }

    #[test]
    fn malformed_owned_report_closes_route() {
        let f = source(b"a", 1, "fn");
        let k = source(b"a", 1, "keys");
        let mut route = Route::new(f.clone(), k.clone()).unwrap();
        route.observe(&f, &[4, 0]);
        route.observe(&f, &report(4, 1, 0));
        route.observe(&f, &report(4, 1, 1));
        assert_eq!(route.observe(&k, &report(1, 10, 8)), None);
    }
}
