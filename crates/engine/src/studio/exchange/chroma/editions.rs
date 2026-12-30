//! A product name alone cannot resolve a regional key map. The XML and
//! JSON readers must agree on which captured editions share visual IDs.
use super::*;

pub(super) fn accepts(pid: u16, model: u16, layout: u8, edition: u8) -> bool {
    let Some(map) = layout::design::find(model, layout) else {
        return false;
    };
    if !map.preview_only() {
        return crate::catalog::scenes::supports_edition(pid, model, layout, edition);
    }
    // The V4 and Kitty receivers repeat the USB cells exactly. No such
    // mapping was supplied for the Kitty BLE product.
    if pid != model && !matches!((pid, model), (0x056c, 0x056b) | (0x0588, 0x0587)) {
        return false;
    }
    if model == 0x0209 && matches!(layout, 16..=18) {
        return edition == 130;
    }
    matches!(
        (model, edition, layout),
        (_, 0, _)
            | (0x0203, 1..=3, 1)
            | (0x0203, 3, 3..=7)
            | (0x0209, 1 | 128..=131, 1)
            | (0x0209, 128 | 130, 3 | 4 | 6 | 7)
            | (0x0211, 1, 3..=7)
            | (0x0216, 128..=130, 1)
            | (0x0216, 128, 7)
            | (0x0216, 129, 3 | 4 | 6)
            | (0x0221, 128 | 129, 1 | 3 | 4 | 6 | 7)
            | (0x0221, 129, 11 | 12)
            | (0x0239, 128, 1)
            | (0x051a | 0x0587, 128 | 129, 0)
            | (0x0530 | 0x0534 | 0x0554 | 0x056b, 128, 0)
            | (0x0537, 128..=130, 0)
            | (0x0562, 128..=134 | 137 | 138, 0)
            | (0x056d, 128..=131 | 133 | 135 | 136, 0)
            | (0x0574, 128 | 129 | 131, 0)
            | (0x0c00, 1, 0)
            | (0x0f36, 255, 0)
    )
}
