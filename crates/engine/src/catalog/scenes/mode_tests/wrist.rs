//! The BlackWidow V4 Pro reports a 9 × 24 RGB region. The verified
//! frame has eight rows. Its last row carries the 20 wrist rest lights.
use super::*;
use crate::studio::layout;

const BOARD: u16 = 0x028d;
// Keywrist1 through keywrist20 in layouts 8 and 9, along row 7 in
// DeviceManifest_653_{0,128,129,130}. The last four columns are unused.
const REST: [u16; 20] = [
    0x900, 0xa00, 0xb00, 0xc00, 0xd01, 0xd03, 0xd05, 0xd07, 0xd09, 0xd0b, 0xd0e, 0xd10, 0xd12,
    0xd14, 0xd16, 0xd18, 0xc19, 0xb19, 0xa19, 0x919,
];

#[test]
fn every_regional_wrist_rest_follows_the_same_twenty_addresses() {
    let base = layout::find(BOARD, 9).unwrap();
    assert_eq!(base, layout::find(BOARD, 2).unwrap());
    assert!(!layout::same_frame_map(BOARD, 2, 9));
    let mut count = 0;
    for (id, map) in layout::variants(BOARD) {
        assert_eq!((map.rows, map.cols), (8, 24));
        let mut last = map.visible().filter(|c| c.id >= 0x900).collect::<Vec<_>>();
        last.sort_by_key(|c| c.leds[0]);
        assert_eq!(last.len(), REST.len());
        for (i, c) in last.iter().enumerate() {
            assert_eq!(c.id, REST[i], "layout {id}");
            assert_eq!(c.leds, [0xe0 + i as u16]);
            assert_eq!((c.groups, c.key), (1 << 8, None));
            assert_eq!(*c, base.visible().find(|b| b.id == c.id).unwrap());
        }
        assert!(
            last[..4]
                .windows(2)
                .all(|w| w[0].bounds[1] < w[1].bounds[1])
        );
        assert!(
            last[3..17]
                .windows(2)
                .all(|w| w[0].bounds[0] < w[1].bounds[0])
        );
        assert!(
            last[16..]
                .windows(2)
                .all(|w| w[0].bounds[1] > w[1].bounds[1])
        );
        count += 1;
    }
    assert_eq!(count, 16);
}

#[test]
fn wrist_masks_send_one_last_row_with_four_dark_columns_and_restore() -> Result<()> {
    let keys = REST
        .iter()
        .enumerate()
        .map(|(i, &id)| (id, 0xe0 + i))
        .collect::<Vec<_>>();
    let routes = radio::Routes::new();
    for (layout, edition) in [(2, 0), (2, 128), (9, 0), (9, 128), (1, 129), (1, 130)] {
        let (mut link, state) = device(BOARD, &[3]);
        state.borrow_mut().edition = layout;
        state.borrow_mut().variant = edition;
        state.borrow_mut().regions = vec![5, 1, 3, 9, 24];
        let panel = Panel::capture(&mut link, &routes)?.0;
        assert_eq!(panel.lighting_map(), Some((layout, true)));
        let (program, group) = sampled_keys(BOARD, layout, &keys);
        let mut player = Player::prepare(link, &routes, &panel, &group, program, None)?;
        player.frame()?;
        player.restore()?;
        let writes = &state.borrow().writes;
        assert_eq!(writes[0], [15, 2, 0, 0, 8, 0, 0, 0]);
        assert_eq!(writes[1], [15, 4, 0, 5, 89]);
        check_rows(&writes[2..10], 24, &keys);
        assert_eq!(
            &writes[10..],
            [vec![15, 2, 0, 5, 3, 0, 0, 0], vec![15, 4, 0, 5, 102],]
        );
    }
    Ok(())
}
