//! A profile replacement can keep both the slot number and the current
//! Custom color. The fresh header still distinguishes the new owner.
use super::*;

const KEYBOARDS: [(u16, u16); 3] = [(0x02d7, 0x62), (0x02d5, 0x62), (0x026c, 0x61)];

fn interrupted(reset: bool, op: u8, after: u8, expected: usize) -> Result<()> {
    for (pid, address) in KEYBOARDS {
        let (mut player, state) = keyboard_player(pid, 6, 22, address)?;
        player.frame()?;
        let before = state.borrow().writes.len();
        state.borrow_mut().replace_profile = Some((op, after));
        let result = with_recovery_deadline(Instant::now() + Duration::from_secs(5), || {
            if reset {
                reset_static_on(&mut player.link, &radio::Routes::new())
            } else {
                player.restore()
            }
        });
        let state = state.borrow();
        assert_eq!(state.identity, 8);
        assert_eq!(
            state.writes.len(),
            before + expected,
            "{pid:04X} {result:?}"
        );
        assert!(result.is_err(), "{pid:04X}");
    }
    Ok(())
}

#[test]
fn keyboard_shutdown_rechecks_profile_after_the_final_effect_read() -> Result<()> {
    interrupted(false, 0x82, 1, 0)
}

#[test]
fn keyboard_shutdown_rechecks_profile_before_returning_the_level() -> Result<()> {
    interrupted(false, 2, 1, 1)
}

#[test]
fn keyboard_reset_rechecks_profile_after_the_final_effect_read() -> Result<()> {
    interrupted(true, 0x82, 3, 0)
}

fn dim_or_wake(op: u8, expected: usize) -> Result<()> {
    for (pid, address) in KEYBOARDS {
        for waking in [false, true] {
            let (mut player, state) = keyboard_player(pid, 6, 22, address)?;
            player.frame()?;
            if waking {
                player.scale = 0;
                player.frame()?;
            }
            let before = state.borrow().writes.len();
            player.scale = if waking { 100 } else { 0 };
            player.verified = Instant::now() - Duration::from_secs(1);
            state.borrow_mut().replace_profile = Some((op, 1));
            let result = player.frame();
            let state = state.borrow();
            assert_eq!(state.identity, 8);
            assert_eq!(
                state.writes.len(),
                before + expected,
                "{pid:04X} {waking} {result:?}"
            );
            assert!(result.is_err(), "{pid:04X} {waking}");
        }
    }
    Ok(())
}

#[test]
fn a_new_profile_before_the_dark_or_resumed_frame_never_receives_the_old_level() -> Result<()> {
    dim_or_wake(0x84, 0)
}

#[test]
fn a_new_profile_after_the_level_set_never_receives_the_old_rows() -> Result<()> {
    dim_or_wake(4, 1)
}

#[test]
fn entering_custom_mode_requires_the_original_profile_after_zone_reads() -> Result<()> {
    for (pid, address) in KEYBOARDS {
        let (mut player, state) = keyboard_player(pid, 6, 22, address)?;
        state.borrow_mut().replace_profile = Some((0x82, 1));
        let result = player.frame();
        let state = state.borrow();
        assert_eq!(state.identity, 8);
        assert!(state.writes.is_empty(), "{pid:04X} {result:?}");
        assert!(result.is_err());
    }
    Ok(())
}
