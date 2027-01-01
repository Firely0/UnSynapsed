//! Each player has its own transfer interval and minimum quiet time.
//! The worker passes both players the same capture batch for a single wake.
use super::*;

impl Session {
    pub(super) fn tick_panel_frame(
        &mut self,
        batch: &mut scenes::AmbientBatch,
        send: &impl Fn(Reply),
    ) -> Instant {
        let start = Instant::now();
        let fast = self.panels.fast_matrix();
        let result = self.managed_lighting(|s| {
            s.panels.tick_in(batch)?;
            Ok::<Vec<_>, anyhow::Error>(s.panels.frame_timings().collect())
        });
        let interval = self.panels.frame_interval();
        let quiet = panel_quiet(interval, fast && matches!(result, Some(Ok(_))));
        match result {
            Some(Err(e)) => {
                self.games.interrupted(&self.live, &self.panels);
                send(Reply::Error(format!("{e:#}")));
            }
            Some(Ok(samples)) if !samples.is_empty() => {
                send(Reply::SceneTimings(samples));
            }
            _ => {}
        }
        next_frame(start, Instant::now(), interval, quiet)
    }

    pub(super) fn tick_mouse_frame(
        &mut self,
        batch: &mut scenes::AmbientBatch,
        now: Instant,
        next_refresh: &mut Instant,
        send: &impl Fn(Reply),
    ) -> Instant {
        let start = Instant::now();
        let interval = self.live.frame_interval();
        let mut quiet = FRAME;
        if let Some(result) = self.managed_lighting(|s| {
            let Some(link) = s.link.as_mut() else {
                return Ok(FRAME);
            };
            s.live.tick_in(link, s.power.0, &s.lighting, batch)
        }) {
            #[cfg(target_os = "linux")]
            if let Some(e) = self.live.take_ambient_warning() {
                send(Reply::Error(format!("{e:#}")));
            }
            if result.is_err() {
                self.games.interrupted(&self.live, &self.panels);
            }
            match result {
                Ok(delay) => quiet = delay,
                // Live effects can detect a physical switch
                // before the next scheduled refresh.
                Err(_)
                    if self.link.as_mut().is_some_and(|link| {
                        link.slot().is_ok_and(|s| self.observed_slot != Some(s))
                    }) =>
                {
                    *next_refresh = now;
                }
                Err(e) => send(Reply::Error(format!("{e:#}"))),
            }
        }
        let quiet = if interval < FRAME {
            quiet.min(interval * 4 / 5)
        } else {
            quiet
        };
        next_frame(start, Instant::now(), interval, quiet)
    }
}
