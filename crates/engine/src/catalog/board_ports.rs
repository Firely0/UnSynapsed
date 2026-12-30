//! ASRock B550 Taichi Razer Edition. The catalog and profile IDs are
//! logical. Only the guarded ASRock session can identify a physical board.
//! Its two addressable headers are rows 2 and 3 in all three drawings.
//! This layout cannot construct a controller count or per-LED write.
use super::strips::Port;
use serde::{Deserialize, Serialize};

pub const PID: u16 = 0x030a;
pub const KEY: &str = "Customize\u{1f}ARGB Port\u{1f}Mainboard layout";
pub const LIMIT: u8 = 80;
pub const ZONES: [u8; 2] = [2, 3];
pub const REGIONS: [u64; 2] = [0x8000_0003, 0x8000_0004];

/// 0x1e doubles as a missing-port sentinel on this controller.
pub fn confirmed(value: u8) -> bool {
    (1..=LIMIT).contains(&value) && value != 0x1e
}

pub(super) fn description(counts: [u8; 2]) -> String {
    let count = |n| {
        if confirmed(n) {
            format!("{n} LEDs")
        } else {
            "—".into()
        }
    };
    format!(
        "ARGB 1 · {}   ARGB 2 · {}",
        count(counts[0]),
        count(counts[1])
    )
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Layout(pub [Port; 2]);

impl Layout {
    pub fn valid(&self, model: u16) -> bool {
        model == PID
            && self.0.iter().all(|port| {
                *port == Port::default() || (port.validate(LIMIT) && confirmed(port.count() as u8))
            })
    }

    /// Check each saved header independently. Replacing one strip must
    /// never shift the other to a different row.
    pub fn matching(&self, index: usize, count: u8) -> Option<&Port> {
        let port = self.0.get(index)?;
        (confirmed(count) && port.validate(count) && port.count() == u32::from(count))
            .then_some(port)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mainboard_layout_preserves_each_header_order_without_a_strip_route() {
        assert!(super::super::strips::spec(PID).is_none());
        assert!(!super::super::scenes::candidate(PID));
        let layout = Layout([
            Port {
                fan: true,
                lengths: vec![12, 12],
                ..Default::default()
            },
            Port {
                lengths: vec![40, 16, 24],
                ..Default::default()
            },
        ]);
        assert!(layout.valid(PID));
        for i in [0, 1] {
            let n = [24, 80][i];
            assert_eq!(
                layout.matching(i, n).unwrap().points().len(),
                usize::from(n)
            );
            assert!(layout.matching(i, n - 1).is_none());
        }
        assert!(layout.matching(2, 24).is_none());
        for pid in [
            0x01a2,
            super::super::strips::USB,
            super::super::strips::WIRELESS,
            0,
        ] {
            assert!(!layout.valid(pid));
        }
        for n in [0, 30, 81, 255] {
            let mut malformed = layout.clone();
            malformed.0[1].lengths = vec![n];
            assert!(!malformed.valid(PID));
            assert!(malformed.matching(1, n).is_none());
            assert_eq!(malformed.matching(0, 24), Some(&layout.0[0]));
        }
        assert_eq!(description([0, 30]), "ARGB 1 · —   ARGB 2 · —");
        assert_eq!(description([24, 80]), "ARGB 1 · 24 LEDs   ARGB 2 · 80 LEDs");
    }
}
