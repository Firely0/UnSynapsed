//! A playing app is valid only on the endpoint where it was found.
//! Never broaden a failed single-app request to the whole output.
use super::*;
use system::Player;

#[derive(Default)]
pub(super) struct Picker {
    pub scoped: bool,
    pub redirect: bool,
    selected: Option<Player>,
    list: Option<Vec<Player>>,
    source: Option<Key>,
    pending: Option<Receiver<anyhow::Result<Vec<Player>>>>,
    error: Option<String>,
}

impl Picker {
    pub(super) fn selected_name(&self) -> Option<&str> {
        self.selected.as_ref().map(Player::name)
    }
    pub(super) fn reset(&mut self) {
        *self = Self {
            scoped: self.scoped,
            ..Self::default()
        };
    }
    fn find(&mut self, source: Key) {
        self.reset();
        self.scoped = true;
        self.source = Some(source);
        let (tx, rx) = mpsc::channel();
        match std::thread::Builder::new()
            .name("playing-apps".into())
            .spawn(move || {
                let _ = tx.send(system::players(source));
            }) {
            Ok(_) => self.pending = Some(rx),
            Err(e) => self.error = Some(e.to_string()),
        }
    }
    pub(super) fn poll(&mut self, ctx: &Context) {
        let Some(rx) = &self.pending else { return };
        match rx.try_recv() {
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(80));
                return;
            }
            Ok(Ok(apps)) => self.list = Some(apps),
            Ok(Err(error)) => self.error = Some(error.to_string()),
            Err(TryRecvError::Disconnected) => {
                self.error = Some(
                    "The selected app or its audio output changed. Find playing apps again."
                        .to_owned(),
                )
            }
        }
        self.pending = None;
        ctx.request_repaint();
    }
    pub(super) fn valid(&self, source: Option<Key>) -> bool {
        !self.scoped || (source == self.source && self.selected.is_some())
    }
    pub(super) fn start(&self, choice: Selection, settings: Settings) -> anyhow::Result<Playback> {
        if self.scoped {
            anyhow::ensure!(
                self.valid(choice.source) && choice.take_default.is_none(),
                "The selected app or its audio output changed. Find playing apps again."
            );
            if let Some(player) = &self.selected {
                return if self.redirect {
                    Playback::redirect_player(choice, settings, player.clone())
                } else {
                    Playback::start_player(choice, settings, player.clone())
                };
            }
            anyhow::bail!("The selected app or its audio output changed. Find playing apps again.");
        }
        anyhow::ensure!(
            !self.redirect,
            "The selected app or its audio output changed. Find playing apps again."
        );
        Playback::start(choice, settings)
    }
    pub(super) fn show(&mut self, ui: &mut Ui, source: Option<Key>, supported: &[Key]) {
        let available = source.filter(|id| supported.contains(id));
        if self.source != available && self.source.is_some() {
            self.reset();
        }
        if available.is_none() && !self.scoped {
            return;
        }
        ui.separator();
        ui.label(tr("App audio"));
        if let Some(key) = available {
            caption(
                ui,
                tr(
                    "Choose a playing app to process its sound without changing the system default.",
                ),
            );
            if self.pending.is_none() {
                if command(ui, tr("Find playing apps")).clicked() {
                    self.find(key);
                }
            } else {
                caption(ui, tr("Scanning…"));
            }
        }
        if let Some(message) = &self.error {
            ui.label(notice(message));
        }
        if !self.scoped {
            ui.label(tr("All apps on this output"));
            return;
        }
        if ui.radio(false, tr("All apps on this output")).clicked() {
            *self = Self::default();
            return;
        }
        if let Some(apps) = &self.list {
            caption(
                ui,
                tr(
                    "Only apps playing through this device appear. Browsers and other apps that use helper processes may be missing.",
                ),
            );
            if apps.is_empty() {
                caption(ui, tr("No apps are playing on this output."));
            }
            for (index, app) in apps.iter().enumerate() {
                if ui
                    .push_id(index, |ui| {
                        ui.radio(self.selected.as_ref() == Some(app), app.name())
                    })
                    .inner
                    .clicked()
                {
                    self.selected = Some(app.clone());
                    self.redirect = false;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn empty_or_disconnected_scan_does_not_grant_all_playback() {
        let (tx, rx) = mpsc::channel();
        let mut p = Picker {
            scoped: true,
            pending: Some(rx),
            source: Some([8; 32]),
            ..Picker::default()
        };
        drop(tx);
        let ctx = Context::default();
        p.poll(&ctx);
        assert!(p.error.is_some());
        assert!(!p.valid(Some([8; 32])));
        p.reset();
        assert!(!p.valid(None));
        let choice = Selection {
            source: Some([8; 32]),
            output: [1; 32],
            take_default: None,
            direct_stereo: false,
            loopback: None,
        };
        assert!(p.start(choice, Settings::default()).is_err());
    }
}
