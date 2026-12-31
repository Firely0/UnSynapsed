//! The USB BlackWidow Elite and V3 keep a six-row, 22-column report.
//! A few editions retain the same selectable keys with fewer media LEDs.
//! Keep those columns dark without removing a key from a saved selection.
use super::{Coverage, Layout};

// Reviewed LedMatrix differences in DeviceManifest_552 and _590. The
// drawings and visible assignments agree even on V3 edition 133, where
// (5, 5) has decoration but no selector, input assignment or LED.
pub(super) fn reduced(pid: u16, layout: u8, edition: u8) -> Option<Coverage> {
    match (pid, layout, edition) {
        (0x0228, 2 | 5 | 8 | 9 | 11, 128 | 129) | (0x0228, 4 | 10 | 15..=18, 129) => {
            Some(Coverage::EliteSingleMedia(edition))
        }
        (0x024e, 1, 128..=130 | 132 | 133) | (0x024e, 7..=9 | 11 | 12 | 19, 129) => {
            Some(Coverage::V3WithoutMedia(edition))
        }
        _ => None,
    }
}

pub(super) fn matches_map(map: &Layout, coverage: Coverage) -> bool {
    if (map.rows, map.cols) != (6, 22) {
        return false;
    }
    match coverage {
        Coverage::EliteSingleMedia(_) => {
            map.visible().any(|c| c.id == 19 && c.leds == [18, 19, 20])
        }
        Coverage::V3WithoutMedia(_) => [19, 20].into_iter().all(|id| {
            map.cells
                .iter()
                .any(|c| c.id == id && !c.visible() && c.leds == [id])
        }),
        _ => false,
    }
}

pub(super) fn omitted(coverage: Coverage) -> &'static [usize] {
    match coverage {
        Coverage::EliteSingleMedia(_) => &[18, 20],
        Coverage::V3WithoutMedia(_) => &[19, 20],
        _ => &[],
    }
}
