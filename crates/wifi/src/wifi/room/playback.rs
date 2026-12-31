use super::*;

#[derive(Default)]
pub(super) struct Player {
    source: Option<(Show, Instant)>,
    screen: Option<Box<screen::Target>>,
    canvas: Option<Canvas>,
    length: Option<u8>,
    meter: Option<crate::meter::Meter>,
    levels: unsynapsed_engine::brightness::Memory,
}
impl Player {
    pub(super) fn active(&self) -> bool {
        self.source.is_some() || self.screen.is_some()
    }
    pub(super) fn finished(&self, mode: device::Status) -> bool {
        self.screen.as_ref().is_some_and(|s| s.finished(mode))
    }
    pub(super) fn mode(&self, out: &mut Output) -> Result<Option<device::Status>> {
        if self.screen.is_none() {
            return out.reconcile().map(Some);
        }
        // End the share when this bar would go dark. Do not briefly turn
        // it off and back on or resume sampling on the next wake.
        if out.light.pid == 0x316
            && (out.options.display || out.options.idle)
            && out.options.off(crate::activity::sample())
        {
            return Ok(None);
        }
        let mode = out.check()?;
        Ok((!self.finished(mode)).then_some(mode))
    }
    // A settings read also restarts the periodic verification timer. Never
    // accept a shorter, longer or unreadable strip for an existing canvas.
    pub(super) fn confirm_controls(&mut self, c: &Controls) -> Result<()> {
        if self.length.is_some() {
            self.confirm_length(c.strip)?;
        }
        if let Some(s) = &mut self.screen {
            s.confirm(c)?;
        }
        Ok(())
    }
    pub(super) fn name(&self) -> Option<Track> {
        self.source.as_ref().and_then(|s| s.0.track())
    }
    fn confirm_length(&self, current: Option<u8>) -> Result<()> {
        ensure!(
            current == self.length,
            "Strip length changed. Check the layout and start the effect again."
        );
        Ok(())
    }
    pub(super) fn verify(&mut self, out: &mut Output) -> Result<()> {
        if self.screen.is_some() {
            ensure!(
                out.channel.brightness(false)? > 0,
                "Turn on color lighting before starting a Studio effect."
            );
        }
        if self.length.is_some() {
            self.confirm_length(Some(out.channel.strip_length()?))?;
        }
        Ok(())
    }
    fn quick(&mut self, out: &mut Output) -> Result<()> {
        let pid = out.light.pid;
        let current = out.channel.effects(pid)?;
        if let Some(effect) = current.current {
            out.channel
                .set_effect(pid, current, effect, || out.lease.check())?;
        } else {
            anyhow::bail!(
                "This lighting effect belongs to another controller. Returning to normal mode."
            )
        }
        *self = Self::default();
        Ok(())
    }
    pub(super) fn action(&mut self, out: &mut Output, job: Action) -> Result<&'static str> {
        let pid = out.light.pid;
        ensure!(self.screen.is_none(), "The lighting target changed.");
        Ok(match job {
            Action::Refresh => {
                self.verify(out)?;
                "Read from the light."
            }
            Action::Set(setting) => {
                out.channel.apply_aether(pid, setting, || {
                    out.lease.check()?;
                    // A canceled preflight leaves the idle rule responsible
                    // for returning the light to its original power state.
                    if matches!(setting, Setting::Power(_)) {
                        out.suspended = None;
                    }
                    Ok(())
                })?;
                if matches!(setting, Setting::Effect(..) | Setting::ColorMode(0)) {
                    *self = Self::default();
                }
                "Change verified on the light."
            }
            Action::Design(options) => {
                self.verify(out)?;
                out.options = options;
                if let Some((show, _)) = &self.source {
                    self.canvas = Some(Canvas::for_show(pid, self.length, options.bends, show)?);
                }
                "Layout and lighting rules saved on this computer."
            }
            Action::Identify => {
                out.lease.check()?;
                out.channel.identify()?;
                "Identify sent to the light."
            }
            Action::Flash { segment, expected } => {
                ensure!(pid == room_lights::STRIP, "Select an Aether Light Strip");
                let n = out.channel.strip_length()?;
                ensure!(
                    n == expected,
                    "The strip changed length. Read settings and try again."
                );
                let range = out
                    .options
                    .bends
                    .for_count(n)
                    .section(segment, n)
                    .context("Select a section of this strip")?;
                let on = frames::identify(n, range.clone(), true)?;
                let off = frames::identify(n, range, false)?;
                for _ in 0..3 {
                    for data in [&on, &off] {
                        if !out.lease.active() {
                            return Ok("Stopping identification.");
                        }
                        // Half a second separates these frames. The strip or
                        // controller can change during either interval.
                        let s = out.check()?;
                        ensure!(
                            s.power && s.kind != 0 && out.channel.strip_length()? == n,
                            "The strip was switched off or disconnected"
                        );
                        out.transmit(data)?;
                        let due = Instant::now() + Duration::from_millis(500);
                        while Instant::now() < due {
                            if !out.lease.active() {
                                return Ok("Stopping identification.");
                            }
                            thread::sleep(
                                due.saturating_duration_since(Instant::now())
                                    .min(Duration::from_millis(40)),
                            );
                        }
                    }
                }
                if !self.active() {
                    self.quick(out)?;
                }
                "Section preview finished."
            }
            Action::Screen(target) => {
                ensure!(target.matches(out), "The lighting target changed.");
                *self = Self {
                    length: target.length(),
                    screen: Some(target),
                    ..Default::default()
                };
                "Ambient"
            }
            Action::Play(show) => {
                show.check_meter()?;
                let state = out.channel.status()?;
                ensure!(
                    state.power && state.kind != 0,
                    "Turn on color lighting before starting a Studio effect."
                );
                let length = if pid == room_lights::STRIP {
                    Some(out.channel.strip_length()?)
                } else {
                    None
                };
                self.start(out, show, length)?
            }
            Action::Shortcut(job) => {
                let Some((change, length)) = job.preflight(out)? else {
                    return Ok(shortcuts::CHANGED);
                };
                match change {
                    shortcuts::Change::Play(show) => {
                        ensure!(show.shortcut(), "The lighting target changed.");
                        self.start(out, show, length)?
                    }
                    shortcuts::Change::Dim(expected, turns) => {
                        ensure!(self.length == length, "The lighting target changed.");
                        let (show, _) = self
                            .source
                            .as_mut()
                            .context("The lighting target changed.")?;
                        shortcuts::adjust(pid, &mut self.levels, &turns, &expected, show)?;
                        self.render(out)?;
                        "Streaming"
                    }
                }
            }
            Action::Quick => {
                if self.active() {
                    self.quick(out)?;
                }
                "Quick effects restored."
            }
        })
    }
    fn start(&mut self, out: &Output, show: Show, length: Option<u8>) -> Result<&'static str> {
        let pid = out.light.pid;
        let t = show.timeline();
        ensure!(compatible(t), "Select a Studio effect for all devices.");
        let meter = show.meter()?;
        self.canvas = Some(Canvas::for_show(pid, length, out.options.bends, &show)?);
        self.length = length;
        self.meter = meter;
        let live = show.track().and_then(|t| t.effect()).is_some();
        self.levels = Default::default();
        self.source = Some((show, Instant::now()));
        self.render(out)?;
        Ok(if live {
            "Streaming"
        } else {
            "Sending the Studio effect over the local network."
        })
    }
    pub(super) fn render(&mut self, out: &Output) -> Result<()> {
        if let Some(screen) = &self.screen {
            return screen.render(out);
        }
        if let (Some((show, local)), Some(board)) = (&self.source, &self.canvas) {
            let ms = show.time(*local, Instant::now());
            let t = show.timeline();
            let level = self
                .meter
                .as_mut()
                .map(crate::meter::Meter::frame)
                .transpose()?
                .unwrap_or_default();
            let game = out.link.frame();
            board.render(t, ms, level, game.as_deref(), |b| {
                if let Some(meter) = &self.meter {
                    meter.check_network_frame()?;
                }
                out.transmit(b)
            })?;
        }
        Ok(())
    }
}
