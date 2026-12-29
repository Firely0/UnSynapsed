use super::*;

#[derive(Default)]
pub(super) struct Player {
    source: Option<(String, Timeline, Instant)>,
    canvas: Option<Canvas>,
    length: Option<u8>,
    meter: Option<crate::meter::Meter>,
}
impl Player {
    pub(super) fn active(&self) -> bool {
        self.source.is_some()
    }
    pub(super) fn name(&self) -> Option<String> {
        self.source.as_ref().map(|s| s.0.clone())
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
    pub(super) fn action(
        &mut self,
        out: &mut Output,
        job: Action,
        stop: &AtomicBool,
    ) -> Result<&'static str> {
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
                if self.active() {
                    self.canvas = Some(Canvas::for_light(pid, self.length, options.bends)?);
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
                        if stop.load(Ordering::Acquire) {
                            return Ok("Stopping identification.");
                        }
                        out.transmit(data)?;
                        thread::sleep(Duration::from_millis(500));
                    }
                }
                if !self.active() {
                    self.quick(out)?;
                }
                "Section preview finished."
            }
            Action::Play(name, mut t) => {
                ensure!(compatible(&t), "Select a Studio effect for all devices.");
                let state = out.channel.status()?;
                ensure!(
                    state.power && state.kind != 0,
                    "Turn on color lighting before starting a Studio effect."
                );
                t.positions.clear();
                t.extents.clear();
                self.length = if pid == room_lights::STRIP {
                    Some(out.channel.strip_length()?)
                } else {
                    None
                };
                self.canvas = Some(Canvas::for_light(pid, self.length, out.options.bends)?);
                self.meter = if t
                    .layers
                    .iter()
                    .any(|l| l.enabled() && l.kind == crate::studio::Kind::Audio)
                {
                    Some(crate::meter::open()?)
                } else {
                    None
                };
                self.source = Some((name, t, Instant::now()));
                self.render(out)?;
                "Sending the Studio effect over the local network."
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
        if let (Some((_, t, start)), Some(board)) = (&self.source, &self.canvas) {
            let ms = (start.elapsed().as_millis() % u128::from(t.length)) as u32;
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
