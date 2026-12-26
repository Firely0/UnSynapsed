//! Volatile, opt-in screen color sampling. Only the live effect picker can
//! construct an Area. No screen images are saved, sent or returned to the UI.
use crate::studio::{Program, Rgb, quick::Area};
use anyhow::{Result, ensure};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod mac;
#[cfg(windows)]
mod windows;
#[cfg(target_os = "linux")]
use linux::color as sample;
#[cfg(target_os = "macos")]
use mac::color as sample;
#[cfg(windows)]
use windows::color as sample;

#[cfg(target_os = "linux")]
#[derive(Default)]
enum Capture {
    #[default]
    Idle,
    Sharing(crate::screencast::Subscription),
    Stopped(Option<&'static str>),
}

#[derive(Default)]
pub(super) struct Ambient {
    sampled: Option<Instant>,
    #[cfg(target_os = "linux")]
    capture: Capture,
}

impl Ambient {
    /// A controller writes all its ports together. Wait for the first complete
    /// sample instead of sending placeholder colors during the consent dialog.
    pub(super) fn refresh(&mut self, p: &mut Program) -> Result<bool> {
        let Program::Layers(t) = p else {
            #[cfg(target_os = "linux")]
            self.interrupt();
            return Ok(true);
        };
        #[cfg(target_os = "linux")]
        if !matches!(self.capture, Capture::Idle) || crate::foreground::LINUX_SESSION.wayland {
            return self.wayland(t);
        }
        if self.recent() {
            return Ok(true);
        }
        let mut colors = BTreeMap::new();
        for l in t.layers.iter_mut().filter(|l| l.enabled()) {
            if let Some(a) = l.quick.and_then(|q| q.screen) {
                if let std::collections::btree_map::Entry::Vacant(e) = colors.entry(a) {
                    e.insert(sample(a)?);
                }
                for value in l.stops.values_mut() {
                    *value = colors[&a];
                }
            }
        }
        self.sampled = Some(Instant::now());
        Ok(true)
    }

    fn recent(&self) -> bool {
        self.sampled
            .is_some_and(|s| s.elapsed() < Duration::from_millis(150))
    }

    #[cfg(target_os = "linux")]
    fn wayland(&mut self, t: &mut crate::studio::Timeline) -> Result<bool> {
        let areas: std::collections::BTreeSet<_> = t
            .layers
            .iter()
            .filter(|l| l.enabled())
            .filter_map(|l| l.quick.and_then(|q| q.screen))
            .collect();
        if areas.is_empty() {
            self.interrupt();
            return Ok(true);
        }
        match &mut self.capture {
            Capture::Idle => {
                let user = crate::screencast::Subscription::start(areas)
                    .map_err(|e| anyhow::anyhow!("Ambient screen capture failed. {e}"))?;
                self.capture = Capture::Sharing(user);
            }
            Capture::Sharing(user) => user.set_areas(areas),
            Capture::Stopped(_) => {
                ensure!(
                    self.sampled.is_some(),
                    "Ambient screen capture failed. The desktop closed the session."
                );
                return Ok(true);
            }
        }
        if self.recent() {
            return Ok(true);
        }
        let Capture::Sharing(user) = &self.capture else {
            unreachable!()
        };
        let colors = match user.read() {
            Ok(Some(colors)) => colors,
            Ok(None) => return Ok(false),
            Err(reason) => {
                // Once a row has been displayed keep its last measured colors
                // and other effects live. Another Start Ambient gets a new player.
                self.capture = Capture::Stopped(Some(reason));
                ensure!(
                    self.sampled.is_some(),
                    "Ambient screen capture failed. {reason}"
                );
                return Ok(true);
            }
        };
        for layer in t.layers.iter_mut().filter(|l| l.enabled()) {
            if let Some(area) = layer.quick.and_then(|q| q.screen) {
                for value in layer.stops.values_mut() {
                    *value = colors[&area];
                }
            }
        }
        self.sampled = Some(Instant::now());
        Ok(true)
    }

    #[cfg(target_os = "linux")]
    pub(super) fn interrupt(&mut self) {
        if matches!(self.capture, Capture::Sharing(_))
            || (matches!(self.capture, Capture::Idle) && crate::foreground::LINUX_SESSION.wayland)
        {
            self.capture = Capture::Stopped(None);
        }
    }

    #[cfg(target_os = "linux")]
    pub(super) fn take_warning(&mut self) -> Option<anyhow::Error> {
        let Capture::Stopped(reason) = &mut self.capture else {
            return None;
        };
        let reason = reason.take()?;
        Some(anyhow::anyhow!("Ambient screen capture failed. {reason}"))
    }
}
fn mean(it: impl Iterator<Item = Rgb>) -> Result<Rgb> {
    let mut sums = [0u64; 3];
    let mut n = 0;
    for pixel in it {
        for (i, v) in pixel.into_iter().enumerate() {
            sums[i] += u64::from(v)
        }
        n += 1;
    }
    ensure!(n > 0, "Could not read the selected screen region.");
    Ok(sums.map(|v| ((v + n / 2) / n) as u8))
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_channels_are_averaged_separately() {
        assert!(mean(std::iter::empty()).is_err());
        assert_eq!(
            mean([[10, 20, 30], [20, 40, 50]].into_iter()).unwrap(),
            [15, 30, 40]
        );
    }
}

#[cfg(all(test, target_os = "linux"))]
mod wayland_tests {
    use super::*;
    use crate::{
        catalog::{
            Value,
            scenes::{Bank, Panel, Player, tests::fixture},
        },
        screencast::Simulated,
        studio::{Output, quick::Live},
    };

    fn playing() -> Result<(Panel, Player, Simulated)> {
        let (_, panel, mut player) = fixture()?;
        let Program::Layers(t) = &mut player.program else {
            unreachable!()
        };
        let area = Area([0, 0, 100, 100]);
        t.layers[0].quick = Some(Live {
            screen: Some(area),
            random: false,
        });
        let (user, worker) = Simulated::start(area);
        player.ambient.capture = Capture::Sharing(user);
        Ok((panel, player, worker))
    }

    #[test]
    fn pending_and_denied_capture_do_not_write_placeholder_colors() -> Result<()> {
        let (panel, mut player, mut worker) = playing()?;
        let region = panel.zones[&26];
        let before = region.read(&mut player.link)?;
        player.frame()?;
        assert_eq!(region.read(&mut player.link)?, before);
        worker.fail("Desktop permission denied or cancelled.");
        let error = player.frame().unwrap_err();
        assert_eq!(
            error.to_string(),
            "Ambient screen capture failed. Desktop permission denied or cancelled."
        );
        assert_eq!(region.read(&mut player.link)?, before);
        assert!(worker.stopped());
        Ok(())
    }

    #[test]
    fn pending_stop_and_lost_permission_never_overwrite_external_changes() -> Result<()> {
        for pending in [true, false] {
            let (panel, mut player, mut worker) = playing()?;
            let region = panel.zones[&26];
            if !pending {
                worker.frame([25, 40, 50]);
            }
            player.frame()?;
            let level = region.read(&mut player.link)?.level;
            let changed = Value::Brightness(230);
            region
                .level()
                .write_at(&mut player.link, 0, level, changed)?;
            if pending {
                player.scale = 0;
            } else {
                player.ambient.sampled = Some(Instant::now() - Duration::from_secs(1));
                worker.fail("The desktop closed the session.");
            }
            assert_eq!(player.frame().is_err(), pending);
            assert!(worker.stopped());
            assert_eq!(region.read(&mut player.link)?.level, changed);
        }
        Ok(())
    }

    #[test]
    fn lost_permission_freezes_only_screen_colors_reports_once_and_never_reopens() -> Result<()> {
        let (panel, mut player, mut worker) = playing()?;
        let target = Output::Product(panel.pid);
        let Program::Layers(t) = &mut player.program else {
            unreachable!()
        };
        let mut unrelated = t.layers[0].clone();
        unrelated.quick = None;
        unrelated.mask = [28].into();
        let saved = unrelated.stops.clone();
        t.layers.push(unrelated);

        worker.frame([12, 34, 56]);
        player.frame()?;
        let Program::Layers(t) = &player.program else {
            unreachable!()
        };
        assert!(t.layers[0].stops.values().all(|&c| c == [12, 34, 56]));
        assert_eq!(t.layers[1].stops, saved);
        player.ambient.sampled = Some(Instant::now() - Duration::from_secs(1));
        worker.fail("The desktop closed the session.");
        let mut bank = Bank::default();
        bank.0.insert(target, player);
        assert_eq!(
            bank.tick().unwrap_err().to_string(),
            "Ambient screen capture failed. The desktop closed the session."
        );
        assert!(worker.stopped());
        worker.frame([220, 220, 220]);
        bank.tick()?;
        let Program::Layers(t) = &bank.0[&target].program else {
            unreachable!()
        };
        assert!(t.layers[0].stops.values().all(|&c| c == [12, 34, 56]));
        assert_eq!(t.layers[1].stops, saved);
        assert!(matches!(
            bank.0[&target].ambient.capture,
            Capture::Stopped(None)
        ));
        Ok(())
    }

    #[test]
    fn stop_disable_removal_and_hidden_layers_release_pending_user() -> Result<()> {
        for action in ["stop", "disable", "unplug", "hidden"] {
            let (panel, player, mut worker) = playing()?;
            let mut bank = Bank::default();
            let target = Output::Product(panel.pid);
            bank.0.insert(target, player);
            bank.stop(Some(22), Some(target), None)?;
            assert!(!worker.stopped());
            match action {
                "stop" => bank.stop(Some(7), Some(target), None)?,
                "disable" => bank.relinquish(),
                "unplug" => bank.retain(&[]),
                _ => {
                    let player = bank.0.get_mut(&target).unwrap();
                    let Program::Layers(t) = &mut player.program else {
                        unreachable!()
                    };
                    t.layers[0].visible = false;
                    assert!(player.ambient.wayland(t)?);
                }
            }
            assert!(worker.stopped(), "{action}");
        }
        Ok(())
    }

    #[test]
    fn darkening_the_player_ends_capture_until_a_new_explicit_start() -> Result<()> {
        let (_, mut player, mut worker) = playing()?;
        worker.frame([1, 2, 3]);
        player.frame()?;
        player.scale = 0;
        player.frame()?;
        assert!(worker.stopped());
        player.scale = 100;
        player.frame()?;
        assert!(matches!(player.ambient.capture, Capture::Stopped(None)));
        Ok(())
    }
}
