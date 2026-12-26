//! Live display metadata. A choice belongs to one desktop arrangement.
//! Neither native identifiers nor screen contents belong in a saved scene.
use super::{
    Area, Rgb,
    native::{Grid, TILES},
};
use anyhow::{Context, Result, ensure};
use std::{
    collections::hash_map::DefaultHasher,
    hash::{Hash, Hasher},
};

pub(super) const CHANGED: &str =
    "The display layout changed. Choose a screen and start Ambient again.";
pub(super) const INACTIVE: &str =
    "Ambient couldn’t read this screen. Try again on your normal desktop.";
pub(super) const LIMIT: usize = 64;

/// Opaque, temporary choice returned by [monitors]. Refresh the list after
/// a display change and let the user make a new choice.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Monitor {
    screen: Screen,
    layout: u64,
}

impl std::fmt::Debug for Monitor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Monitor")
            .field("size", &self.size())
            .field("primary", &self.primary())
            .finish_non_exhaustive()
    }
}

impl Monitor {
    /// Backing pixel dimensions, independent of the editor's scale factor.
    pub fn size(self) -> [u32; 2] {
        self.screen.pixels
    }

    /// Desktop position and extent in one coordinate space, which may
    /// differ from the pixel grid on a scaled or Retina display.
    pub fn placement(self) -> ([i32; 2], [u32; 2]) {
        (self.screen.origin, self.screen.extent)
    }

    pub fn primary(self) -> bool {
        self.screen.primary
    }

    /// Editor fixture. Test builds cannot open any native capture backend.
    #[cfg(any(test, feature = "test-support"))]
    pub fn simulated(number: u32, primary: bool, size: [u32; 2]) -> Self {
        Self::simulated_at(number, primary, size, [0, 0])
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn simulated_at(number: u32, primary: bool, size: [u32; 2], origin: [i32; 2]) -> Self {
        Self {
            screen: Screen::new(number.into(), origin, size, primary, ()),
            layout: 0,
        }
    }
}

/// List active displays, primary first, without opening a capture session.
/// On Wayland selection belongs to the desktop's sharing dialog at Start.
pub fn monitors() -> Result<Vec<Monitor>> {
    if crate::TEST_SUPPORT {
        return Ok(Vec::new());
    }
    #[cfg(target_os = "linux")]
    use super::linux as platform;
    #[cfg(target_os = "macos")]
    use super::mac as platform;
    #[cfg(windows)]
    use super::windows as platform;
    #[cfg(target_os = "linux")]
    if crate::foreground::LINUX_SESSION.wayland {
        return Ok(Vec::new());
    }
    platform::discover()
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Screen {
    id: u64,
    origin: [i32; 2],
    extent: [u32; 2],
    pixels: [u32; 2],
    primary: bool,
    details: u64,
}

fn fingerprint(value: impl Hash) -> u64 {
    let mut hash = DefaultHasher::new();
    value.hash(&mut hash);
    hash.finish()
}

impl Screen {
    pub(super) fn new(
        id: u64,
        origin: [i32; 2],
        extent: [u32; 2],
        primary: bool,
        details: impl Hash,
    ) -> Self {
        Self {
            id,
            origin,
            extent,
            pixels: extent,
            primary,
            details: fingerprint(details),
        }
    }

    #[cfg(any(windows, target_os = "linux", test))]
    pub(super) fn desktop_rect(self, area: Area) -> Result<[i32; 4]> {
        let [x, y, w, h] = area.rect(self.extent[0], self.extent[1])?.map(|v| v as i32);
        // The entire display rectangle was checked by layout(). Keep signed
        // virtual coordinates for screens to the left of or above the main one.
        Ok([self.origin[0] + x, self.origin[1] + y, w, h])
    }

    #[cfg(any(target_os = "macos", test))]
    pub(super) fn quartz(
        id: u32,
        bounds: [f64; 4],
        pixels: [usize; 2],
        primary: bool,
        details: impl Hash,
    ) -> Result<Self> {
        ensure!(
            bounds.iter().all(|&n| n == f64::from(n as i32))
                && pixels.iter().all(|&n| (1..=32767).contains(&n)),
            "Cannot enumerate active displays"
        );
        let [x, y, width, height] = bounds;
        let mut screen = Self::new(
            id.into(),
            [x as i32, y as i32],
            [width as u32, height as u32],
            primary,
            details,
        );
        screen.pixels = pixels.map(|n| n as u32);
        Ok(screen)
    }

    #[cfg(any(target_os = "macos", test))]
    pub(super) fn quartz_rect(self, area: Area) -> Result<(u32, [f64; 4])> {
        // Core Graphics takes display-local coordinates. A secondary display's
        // global origin and the Retina backing scale must not shift this crop.
        let crop = area.rect(self.extent[0], self.extent[1])?;
        Ok((self.id.try_into()?, crop.map(f64::from)))
    }

    #[cfg(target_os = "macos")]
    pub(super) fn quartz_id(self) -> Result<u32> {
        Ok(self.id.try_into()?)
    }
}

/// CGSession.h defines the first two dictionary keys. The optional lock
/// indication is only an additional veto. Its absence cannot prove that
/// a Mac is unlocked. Reject a malformed value for any of the three keys.
#[cfg(any(target_os = "macos", test))]
pub(super) fn quartz_session(flag: impl Fn(&str) -> Result<Option<bool>>) -> Result<()> {
    ensure!(
        flag("kCGSSessionOnConsoleKey")? == Some(true)
            && flag("kCGSessionLoginDoneKey")? == Some(true)
            && flag("CGSSessionScreenIsLocked")? != Some(true),
        INACTIVE
    );
    Ok(())
}

pub(super) fn layout(mut screens: Vec<Screen>, desktop: impl Hash) -> Result<Vec<Monitor>> {
    ensure!(!screens.is_empty(), "No monitor connected");
    ensure!(
        screens.len() <= LIMIT && screens.iter().filter(|s| s.primary).count() == 1,
        "Cannot enumerate active displays"
    );
    for (index, screen) in screens.iter().enumerate() {
        ensure!(
            screen.id != 0
                && !screens[..index].iter().any(|other| other.id == screen.id)
                && screen
                    .extent
                    .into_iter()
                    .zip(screen.origin)
                    .all(|(size, start)| {
                        (1..=32767).contains(&size) && start.checked_add(size as i32).is_some()
                    }),
            "Cannot enumerate active displays"
        );
    }
    screens.sort_unstable_by_key(|s| (!s.primary, s.origin, s.id));
    let layout = fingerprint((desktop, &screens));
    Ok(screens
        .into_iter()
        .map(|screen| Monitor { screen, layout })
        .collect())
}

#[cfg(test)]
pub(super) fn capture(
    selected: Option<Monitor>,
    grid: Option<&mut Grid>,
    list: impl FnMut() -> Result<Vec<Monitor>>,
    read: impl FnOnce(Screen, Option<&mut Grid>) -> Result<Rgb>,
) -> Result<Rgb> {
    guarded_capture(selected, grid, list, |_| Ok(()), read)
}

/// Check both the selected monitor and the desktop session around the read.
/// A lock or user switch can leave the entire display layout unchanged.
pub(super) fn guarded_capture(
    selected: Option<Monitor>,
    grid: Option<&mut Grid>,
    mut list: impl FnMut() -> Result<Vec<Monitor>>,
    mut guard: impl FnMut(Screen) -> Result<()>,
    read: impl FnOnce(Screen, Option<&mut Grid>) -> Result<Rgb>,
) -> Result<Rgb> {
    let current = list()?
        .into_iter()
        .find(|&m| selected.map_or_else(|| m.primary(), |target| target == m))
        .context(CHANGED)?;
    let mut scratch = grid.as_ref().map(|_| Grid([[0; 3]; TILES]));
    guard(current.screen)?;
    let average = read(current.screen, scratch.as_mut())?;
    ensure!(list()?.contains(&current), CHANGED);
    guard(current.screen)?;
    if let (Some(output), Some(complete)) = (grid, scratch) {
        *output = complete;
    }
    Ok(average)
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHOLE: Area = Area([0, 0, 100, 100]);

    fn setup() -> [Screen; 3] {
        [
            Screen::new(9, [0, 0], [3840, 2160], true, "main"),
            Screen::new(4, [-1920, -1080], [1920, 1080], false, "left"),
            Screen::new(3, [3840, 120], [1920, 1080], false, "right"),
        ]
    }

    #[test]
    fn discovery_is_inert_in_test_builds() -> Result<()> {
        assert!(monitors()?.is_empty());
        assert!(super::super::sample(WHOLE, None, None).is_err());
        let fake = Monitor::simulated(1, true, [1440, 900]);
        assert!(fake.primary());
        assert_eq!(fake.size(), [1440, 900]);
        assert!(super::super::sample(WHOLE, None, Some(fake)).is_err());
        Ok(())
    }

    #[test]
    fn signed_virtual_origins_and_equal_resolutions_remain_distinct() -> Result<()> {
        let [main, left, right] = setup();
        let displays = layout(vec![right, main, left], 1)?;
        assert_eq!(displays, layout(vec![main, left, right], 1)?);
        assert!(displays[0].primary());
        assert_eq!(displays[0].size(), [3840, 2160]);
        assert_eq!(displays[1].size(), displays[2].size());
        assert_ne!(displays[1], displays[2]);
        let area = Area([25, 25, 75, 75]);
        assert_eq!(
            displays[1].screen.desktop_rect(area)?,
            [-1440, -810, 960, 540]
        );
        assert_eq!(
            displays[2].screen.desktop_rect(area)?,
            [4320, 390, 960, 540]
        );
        assert_eq!(main.desktop_rect(WHOLE)?, [0, 0, 3840, 2160]);
        assert!(left.desktop_rect(Area([60, 0, 60, 90])).is_err());
        Ok(())
    }

    #[test]
    fn quartz_crops_are_local_and_retina_scale_changes_invalidate_the_choice() -> Result<()> {
        let bounds = [-1512., 100., 1512., 982.];
        let retina = Screen::quartz(7, bounds, [3024, 1964], false, 0)?;
        let normal = Screen::quartz(7, bounds, [1512, 982], false, 0)?;
        let main = setup()[0];
        let target = layout(vec![main, retina], ())?[1];
        assert_eq!(target.size(), [3024, 1964]);
        assert_eq!(retina.quartz_rect(WHOLE)?, (7, [0., 0., 1512., 982.]));
        assert_eq!(
            retina.quartz_rect(Area([50, 0, 100, 50]))?,
            (7, [756., 0., 756., 491.])
        );
        assert!(!layout(vec![main, normal], ())?.contains(&target));
        for bad in [f64::NAN, f64::INFINITY, -0.5, f64::from(i32::MAX) + 1.] {
            assert!(Screen::quartz(7, [bad, 0., 1280., 800.], [2560, 1600], true, ()).is_err());
        }
        assert!(Screen::quartz(7, bounds, [0, 1], false, ()).is_err());
        Ok(())
    }

    #[test]
    fn quartz_requires_an_active_login_and_rejects_positive_or_malformed_lock_hints() {
        let check = |console, login, lock| {
            quartz_session(|key| match key {
                "kCGSSessionOnConsoleKey" => Ok(console),
                "kCGSessionLoginDoneKey" => Ok(login),
                "CGSSessionScreenIsLocked" => Ok(lock),
                _ => panic!("unexpected session field"),
            })
        };
        for console in [None, Some(false), Some(true)] {
            for login in [None, Some(false), Some(true)] {
                for lock in [None, Some(false), Some(true)] {
                    assert_eq!(
                        check(console, login, lock).is_ok(),
                        console == Some(true) && login == Some(true) && lock != Some(true)
                    );
                }
            }
        }
        for unknown in [
            "kCGSSessionOnConsoleKey",
            "kCGSessionLoginDoneKey",
            "CGSSessionScreenIsLocked",
        ] {
            assert!(
                quartz_session(|key| {
                    ensure!(key != unknown, INACTIVE);
                    Ok(Some(key != "CGSSessionScreenIsLocked"))
                })
                .is_err()
            );
        }
    }

    #[test]
    fn invalid_or_ambiguous_metadata_is_never_listed() {
        let [main, left, _] = setup();
        assert!(layout(vec![], ()).is_err());
        assert!(layout(vec![left], ()).is_err());
        assert!(
            layout(
                vec![
                    main,
                    Screen {
                        primary: true,
                        ..left
                    }
                ],
                ()
            )
            .is_err()
        );
        assert!(
            layout(
                vec![
                    main,
                    Screen {
                        id: main.id,
                        ..left
                    }
                ],
                ()
            )
            .is_err()
        );
        for bad in [
            Screen { id: 0, ..main },
            Screen {
                origin: [i32::MAX, 0],
                ..main
            },
            Screen {
                extent: [0, 1],
                ..main
            },
            Screen {
                extent: [1, 32768],
                ..main
            },
        ] {
            assert!(layout(vec![bad], ()).is_err());
        }
        assert!(
            layout(
                (1..=LIMIT as u64 + 1)
                    .map(|n| Screen {
                        id: n,
                        primary: n == 1,
                        ..main
                    })
                    .collect(),
                ()
            )
            .is_err()
        );
    }

    #[test]
    fn stale_choices_never_fall_back_to_a_screen_with_the_same_size_or_index() -> Result<()> {
        let [main, left, right] = setup();
        let pinned = layout(setup().to_vec(), 1)?[1];
        let cases = [
            layout(vec![main, right], 1)?,
            layout(vec![main, Screen { id: 8, ..left }, right], 1)?,
            layout(
                vec![
                    main,
                    Screen {
                        details: 45,
                        ..left
                    },
                    right,
                ],
                1,
            )?,
            layout(
                vec![
                    main,
                    Screen {
                        extent: [1280, 720],
                        ..left
                    },
                    right,
                ],
                1,
            )?,
            layout(
                vec![
                    main,
                    left,
                    Screen {
                        origin: [3840, 0],
                        ..right
                    },
                ],
                1,
            )?,
            layout(
                vec![
                    Screen {
                        primary: false,
                        ..main
                    },
                    left,
                    Screen {
                        primary: true,
                        ..right
                    },
                ],
                1,
            )?,
            layout(setup().to_vec(), 2)?,
        ];
        for current in cases {
            let err = capture(
                Some(pinned),
                None,
                || Ok(current.clone()),
                |_, _| panic!("stale choice reached pixel acquisition"),
            )
            .unwrap_err();
            assert_eq!(err.to_string(), CHANGED);
        }
        Ok(())
    }

    #[test]
    fn a_racing_layout_change_or_short_frame_does_not_publish_any_tile() -> Result<()> {
        let pinned = layout(setup().to_vec(), 1)?[1];
        let mut output = Grid([[7; 3]; TILES]);
        for partial in [false, true] {
            let mut generation = 0;
            let result = capture(
                Some(pinned),
                Some(&mut output),
                || {
                    generation += 1;
                    layout(setup().to_vec(), generation)
                },
                |screen, tiles| {
                    assert_eq!(screen, setup()[1]);
                    tiles.unwrap().0[0] = [255; 3];
                    ensure!(!partial, "Display changed while sampling");
                    Ok([255; 3])
                },
            );
            assert!(result.is_err());
            assert_eq!(generation, if partial { 1 } else { 2 });
            assert_eq!(output.0, [[7; 3]; TILES]);
        }
        Ok(())
    }

    #[test]
    fn a_lost_session_blocks_pixels_or_discards_the_whole_delivery() -> Result<()> {
        let list = || layout(setup().to_vec(), ());
        let pinned = list()?[1];
        for target in [None, Some(pinned)] {
            for spatial in [false, true] {
                for blocked in [1, 2, 3] {
                    let mut guards = 0;
                    let mut reads = 0;
                    let mut output = Grid([[7; 3]; TILES]);
                    let result = guarded_capture(
                        target,
                        spatial.then_some(&mut output),
                        list,
                        |screen| {
                            assert_eq!(screen, setup()[usize::from(target.is_some())]);
                            guards += 1;
                            ensure!(guards != blocked, "inactive desktop");
                            Ok(())
                        },
                        |_, tiles| {
                            reads += 1;
                            if let Some(grid) = tiles {
                                grid.0.fill([42; 3]);
                            }
                            Ok([42; 3])
                        },
                    );
                    assert_eq!(guards, blocked.min(2));
                    assert_eq!(reads, usize::from(blocked > 1));
                    if blocked <= 2 {
                        assert_eq!(result.unwrap_err().to_string(), "inactive desktop");
                    } else {
                        assert_eq!(result?, [42; 3]);
                    }
                    let expected = if blocked > 2 && spatial { 42 } else { 7 };
                    assert_eq!(output.0, [[expected; 3]; TILES]);
                }
            }
        }
        Ok(())
    }

    #[test]
    fn only_a_complete_sample_reaches_the_requested_target() -> Result<()> {
        let list = || layout(setup().to_vec(), ());
        let mut output = Grid([[0; 3]; TILES]);
        for (target, index) in [(None, 0), (Some(list()?[2]), 2)] {
            let rgb = capture(target, Some(&mut output), list, |screen, tiles| {
                assert_eq!(screen, setup()[index]);
                tiles.unwrap().0.fill([1, 2, 3]);
                Ok([1, 2, 3])
            })?;
            assert_eq!(rgb, [1, 2, 3]);
            assert_eq!(output.0, [rgb; TILES]);
        }
        Ok(())
    }
}
