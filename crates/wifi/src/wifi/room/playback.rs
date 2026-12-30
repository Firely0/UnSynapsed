use super::*;

#[derive(Default)]
pub(super) struct Player {
    source: Option<(Show, Instant)>,
    canvas: Option<Canvas>,
    length: Option<u8>,
    meter: Option<crate::meter::Meter>,
}
impl Player {
    pub(super) fn active(&self) -> bool {
        self.source.is_some()
    }
    pub(super) fn name(&self) -> Option<Track> {
        self.source.as_ref().and_then(|s| s.0.track())
    }
    pub(super) fn verify(&mut self, out: &mut Output) -> Result<()> {
        if let Some(length) = self.length {
            ensure!(
                out.channel.strip_length()? == length,
                "Strip length changed. Check the layout and start the effect again."
            )
        }
        Ok(())
    }
    fn quick(&mut self, out: &mut Output) -> Result<()> {
        let pid = out.light.pid;
        let current = out.channel.effects(pid)?;
        if let Some(effect) = current.current {
            out.channel.set_effect(pid, current, effect)?;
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
        Ok(match job {
            Action::Refresh => {
                self.verify(out)?;
                "Read from the light."
            }
            Action::Set(setting) => {
                if matches!(setting, Setting::Power(_)) {
                    out.suspended = None;
                }
                out.channel.apply(pid, setting)?;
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
                    let s = out.check()?;
                    ensure!(
                        s.power && s.kind != 0 && out.channel.strip_length()? == n,
                        "The strip was switched off or disconnected"
                    );
                    for data in [&on, &off] {
                        if !out.lease.active() {
                            return Ok("Stopping identification.");
                        }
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
            Action::Play(show) => {
                let t = show.timeline();
                ensure!(compatible(t), "Select a Studio effect for all devices.");
                let state = out.channel.status()?;
                ensure!(
                    state.power && state.kind != 0,
                    "Turn on color lighting before starting a Studio effect."
                );
                self.length = if pid == room_lights::STRIP {
                    Some(out.channel.strip_length()?)
                } else {
                    None
                };
                self.canvas = Some(Canvas::for_show(
                    pid,
                    self.length,
                    out.options.bends,
                    &show,
                )?);
                self.meter = if t
                    .layers
                    .iter()
                    .any(|l| l.enabled() && l.kind == crate::studio::Kind::Audio)
                {
                    Some(crate::meter::open()?)
                } else {
                    None
                };
                let live = show.track().and_then(|t| t.effect()).is_some();
                self.source = Some((show, Instant::now()));
                self.render(out)?;
                if live {
                    "Streaming"
                } else {
                    "Sending the Studio effect over the local network."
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
    pub(super) fn render(&mut self, out: &Output) -> Result<()> {
        if let (Some((show, local)), Some(board)) = (&self.source, &self.canvas) {
            let ms = show.time(*local, Instant::now());
            let t = show.timeline();
            let level = self
                .meter
                .as_mut()
                .map(crate::meter::Meter::peak)
                .transpose()?
                .unwrap_or_default();
            let game = out.link.frame();
            board.render(t, ms, level, game.as_deref(), |b| out.transmit(b))?;
        }
        Ok(())
    }
}
