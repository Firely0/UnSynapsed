//! Optional setup guide. No implicit endpoint or app scans and no saved
//! claims that the listener heard the test. All device choices stay in
//! the main controls so there is only one path to start or stop audio.
use super::*;
use crate::ui::levels::RouteCheck;

#[derive(Default)]
pub(super) struct Setup {
    pub show: bool,
    pub clients: RouteCheck,
    pending: Option<(Key, bool)>,
    complete: Option<(Key, bool)>,
    heard: bool,
    map: Vec<&'static str>,
    seen: [Option<Instant>; 12],
}

impl Setup {
    pub fn invalidate_test(&mut self) {
        self.pending = None;
        self.complete = None;
        self.heard = false;
    }
    pub fn sweep(&mut self, output: Option<Key>, heights: bool) {
        self.invalidate_test();
        self.pending = output.map(|key| (key, heights));
    }
    fn clear_signal(&mut self) {
        self.clients = RouteCheck::default();
        self.seen = [None; 12];
        self.map.clear();
    }
    pub fn finish(&mut self, ok: bool, stopped: bool) {
        self.clear_signal();
        if !ok {
            self.invalidate_test();
        } else if let Some(sweep) = self.pending.take()
            && !stopped
        {
            self.complete = Some(sweep);
        }
    }
    pub fn observe(&mut self, peaks: [u8; 12], map: Vec<&'static str>, now: Instant) {
        if map != self.map {
            self.seen = [None; 12];
            self.map = map;
        }
        for ((stamp, level), label) in self.seen.iter_mut().zip(peaks).zip(system::CHANNELS) {
            if level != 0 && self.map.contains(&label) {
                *stamp = Some(now);
            }
        }
    }
    fn recent(&self, now: Instant) -> Vec<&'static str> {
        self.seen
            .iter()
            .zip(system::CHANNELS)
            .filter_map(|(time, name)| {
                time.is_some_and(|t| now.saturating_duration_since(t) < Duration::from_secs(3))
                    .then_some(name)
            })
            .collect()
    }
    fn signal(&self, ui: &mut Ui) {
        let recent = self.recent(Instant::now());
        if recent.is_empty() {
            caption(
                ui,
                tr("No signal. Check mute and use shared PCM playback. Turn off exclusive mode."),
            );
            return;
        }
        caption(ui, trf!("Recent input · {0}", recent.join(" · ")));
        if self.map == ["FL", "FR"] {
            caption(
                ui,
                tr("This source is set to stereo. For 5.1 or 7.1, choose a multichannel source."),
            );
        } else if recent.iter().all(|&name| matches!(name, "FL" | "FR")) {
            caption(
                ui,
                tr(
                    "Only front left or right is active. Choose a surround track and decode it to PCM.",
                ),
            );
        }
    }
}

impl State {
    pub(super) fn check_setup(&mut self, ui: &mut Ui) {
        if ui
            .checkbox(&mut self.setup.show, tr("Check surround setup"))
            .changed()
        {
            self.setup.clear_signal();
        }
        if !self.setup.show {
            return;
        }
        let devices = self.choices.as_ref().map(|d| &d.outputs);
        let label = |key| {
            devices
                .zip(key)
                .map(|(list, key)| list.label_or(key, tr("Device unavailable")))
                .unwrap_or_else(|| tr("Select a device"))
        };
        ui.label(format!("1 · {} · {}", tr("Headphones"), label(self.output)));
        if devices.is_none() {
            caption(ui, tr("Refresh devices"));
            return;
        }
        let heights = self.height_source();
        ui.label(format!(
            "2 · {}",
            if heights {
                tr("Test 7.1.4")
            } else {
                tr("Test 7.1")
            }
        ));
        if self.setup.complete.is_some() && self.setup.complete == self.output.map(|k| (k, heights))
        {
            ui.checkbox(
                &mut self.setup.heard,
                tr("I heard every test position in these headphones."),
            );
        } else if self.setup.pending.is_some() {
            caption(ui, tr("Channel test"));
        } else {
            caption(
                ui,
                tr("Run the full test. Use Speaker positions to replay a sound."),
            );
        }
        let source = if self.direct() {
            label(self.output)
        } else if self.separate_source() {
            label(self.source)
        } else {
            "UnSynapsed 7.1"
        };
        ui.label(format!("3 · {} · {source}", tr("Playback source")));
        if !self.stopping
            && let Some(session) = &self.playback
            && session.opened()
            && !session.testing()
        {
            #[cfg(target_os = "macos")]
            let scoped = self.players.selected_name();
            #[cfg(not(target_os = "macos"))]
            let scoped = None::<&str>;
            if let Some(name) = scoped {
                caption(ui, format!("{} · {name}", tr("App audio")));
            } else if let Some(query) = session.client_check()
                && self.setup.clients.requested(ui)
            {
                self.setup.clients.start(move || query.inspect());
            }
            #[cfg(windows)]
            let can_route = true;
            #[cfg(target_os = "linux")]
            let can_route = session.streams().available();
            #[cfg(target_os = "macos")]
            let can_route = false;
            if can_route {
                caption(ui, format!("{} → {}", tr("App audio"), tr("Refresh apps")));
            }
            ui.label(format!("4 · {}", tr("Input channels")));
            self.setup.signal(ui);
        } else if !self.stopping {
            caption(
                ui,
                tr("Start playback, then set your player’s output to the source shown here."),
            );
        }
        ui.separator();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signal_uses_recent_source_lanes_only_and_forgets_changes() {
        let mut setup = Setup::default();
        let now = Instant::now();
        let map = Vec::from(system::CHANNELS);
        let mut peaks = [0; 12];
        peaks[11] = 8;
        setup.observe(peaks, map.clone(), now);
        setup.observe([0; 12], map, now + Duration::from_secs(1));
        assert_eq!(setup.recent(now + Duration::from_secs(2)), ["TBR"]);
        assert!(setup.recent(now + Duration::from_secs(3)).is_empty());
        peaks[0] = 12;
        setup.observe(peaks, vec!["FL", "FR"], now);
        assert_eq!(setup.recent(now), ["FL"]);
        setup.observe([0; 12], Vec::from(system::CHANNELS), now);
        assert!(setup.recent(now).is_empty());
        setup.observe(peaks, vec!["FL", "FR"], now);
        setup.clients.scan.result = Some(Ok(vec!["App".into()]));
        setup.finish(true, true);
        assert!(setup.recent(now).is_empty() && setup.clients.scan.result.is_none());
    }
    #[test]
    fn only_an_uninterrupted_sweep_allows_manual_confirmation() {
        let mut setup = Setup::default();
        let output = Some([1; 32]);
        for (ok, stopped) in [(false, false), (false, true), (true, true)] {
            setup.sweep(output, true);
            setup.finish(ok, stopped);
            setup.finish(true, false);
            assert!(setup.pending.is_none() && setup.complete.is_none() && !setup.heard);
        }
        setup.sweep(output, true);
        setup.finish(true, false);
        assert_eq!(setup.complete, Some(([1; 32], true)));
        assert!(!setup.heard);
        setup.heard = true;
        setup.sweep(output, false);
        assert!(!setup.heard && setup.complete.is_none());
        setup.invalidate_test();
        setup.finish(true, false);
        assert!(!setup.heard && setup.complete.is_none());
    }
}
