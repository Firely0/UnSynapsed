use super::*;
use crate::catalog::oled::audio::{Program, Settings};

#[derive(Default)]
pub(super) struct Panel {
    config: Settings,
    preview: Option<Program>,
    changed: bool,
    asked: bool,
    error: String,
}

const STYLES: [&str; 3] = ["Centered bars", "Bottom bars", "Dots"];
fn bars(ui: &Ui, rect: Rect, style: u8, levels: &[u8], max: u8, color: Color32) {
    let width = rect.width() / levels.len() as f32;
    let painter = ui.painter().with_clip_rect(ui.clip_rect().intersect(rect));
    for (i, level) in levels.iter().enumerate() {
        if *level == 0 {
            continue;
        }
        let h = rect.height() * f32::from(*level) / f32::from(max);
        let center = pos2(
            rect.left() + width * (i as f32 + 0.5),
            match style {
                0 => rect.center().y,
                1 => rect.bottom() - h * 0.5,
                _ => rect.bottom() - h,
            },
        );
        if style == 2 {
            painter.circle_filled(center, (width * 0.32).max(1.), color);
        } else {
            painter.rect_filled(
                Rect::from_center_size(center, vec2((width * 0.72).max(1.), h)),
                0,
                color,
            );
        }
    }
}
impl Panel {
    pub(super) fn stop(&mut self) {
        self.preview = None;
        self.error.clear();
    }
    pub(super) fn update(&mut self, s: Option<Settings>) {
        if !self.changed
            && self.preview.is_none()
            && let Some(original) = s
            && original.valid()
        {
            self.config = original;
        }
    }
    fn options(&mut self, ui: &mut Ui, pid: u16) {
        let before = self.config;
        let s = &mut self.config;
        ui.horizontal_wrapped(|ui| {
            field_switch(ui, &mut s.media, tr("Media information"));
            ui.add_enabled_ui(s.media, |ui| {
                ui.horizontal_wrapped(|ui| {
                    radio_value(ui, &mut s.bottom, false, tr("Top"));
                    radio_value(ui, &mut s.bottom, true, tr("Bottom"));
                });
            });
        });
        if s.media {
            #[cfg(target_os = "macos")]
            caption(
                ui,
                tr(
                    "Read the current track and artist in Apple Music. Allow Automation if prompted.",
                ),
            );
            #[cfg(not(target_os = "macos"))]
            caption(
                ui,
                tr("Read the current track title and artist from the local media player."),
            );
            caption(
                ui,
                tr(
                    "Applying this option stores changing track titles in display memory. The last title can remain after exit.",
                ),
            );
        }
        field_switch(ui, &mut s.visualizer, tr("Visualizer"));
        if s.visualizer {
            if pid == oled::RECEIVER {
                caption(
                    ui,
                    tr("The receiver creates the waveform directly from playback."),
                );
            } else {
                caption(
                    ui,
                    tr(
                        "Preview uses the default playback device. Live updates require UnSynapsed. No microphone input or audio files.",
                    ),
                );
            }
            ui.horizontal_wrapped(|ui| {
                for (i, label) in STYLES.into_iter().enumerate() {
                    let active = s.pattern == i as u8;
                    let w = ui
                        .fonts_mut(|f| {
                            f.layout_no_wrap(label.into(), FontId::proportional(13.), INK)
                                .size()
                                .x
                        })
                        .max(92.)
                        + 18.;
                    let (rect, r) = ui.allocate_exact_size(vec2(w, 62.), Sense::click());
                    let color = if active || r.hovered() { GREEN } else { INK };
                    ui.painter().rect(
                        rect,
                        4,
                        Color32::BLACK,
                        Stroke::new(1., if active { GREEN } else { EDGE }),
                        StrokeKind::Inside,
                    );
                    let plot = Rect::from_min_max(
                        rect.min + vec2(9., 6.),
                        rect.right_bottom() - vec2(9., 26.),
                    );
                    bars(
                        ui,
                        plot,
                        i as u8,
                        &[3, 5, 6, 4, 2, 5, 8, 4, 3, 5, 6, 2, 4, 2, 1, 4],
                        9,
                        color,
                    );
                    ui.painter().text(
                        rect.center_bottom() - vec2(0., 4.),
                        Align2::CENTER_BOTTOM,
                        label,
                        FontId::proportional(13.),
                        color,
                    );
                    if r.on_hover_text(tr(label)).clicked() {
                        s.pattern = i as u8;
                    }
                }
            });
        }
        if before != self.config {
            self.stop();
            self.changed = true;
        }
        if !self.config.valid() {
            caption(ui, tr("Turn on media information or the visualizer."));
        }
    }
    fn display(&self, ui: &mut Ui, packet: Option<[u8; 33]>, title: Option<String>) {
        let Some(frame) = packet else {
            if let Some(text) = title {
                ui.label(if text.is_empty() {
                    tr("No media playing").into()
                } else {
                    text
                });
            }
            return;
        };
        let w = ui.available_width().min(348.);
        let scale = w / WIDTH as f32;
        let (rect, _) = ui.allocate_exact_size(vec2(w, HEIGHT as f32 * scale), Sense::hover());
        ui.painter().rect_filled(rect, 3, Color32::BLACK);
        let mut plot = rect;
        if let Some(text) = title {
            let mut band = rect;
            if self.config.bottom {
                band.min.y = rect.bottom() - 20. * scale;
                plot.max.y = band.top();
            } else {
                band.max.y = rect.top() + 20. * scale;
                plot.min.y = band.bottom();
            }
            let label = if text.is_empty() {
                tr("No media playing")
            } else {
                &text
            };
            let font = FontId::proportional(14. * scale);
            let p = ui.painter().with_clip_rect(band.intersect(ui.clip_rect()));
            let line = p.layout_no_wrap(label.into(), font, Color32::WHITE);
            let max = (line.size().x - band.width()).max(0.);
            let scroll = if max > 0. {
                let secs = ui.input(|i| i.time) as f32;
                ((secs * 24.).rem_euclid(max + 46.) - 23.).clamp(0., max)
            } else {
                -0.5 * (band.width() - line.size().x)
            };
            p.galley(
                band.left_center() - vec2(scroll, line.size().y / 2.),
                line,
                Color32::WHITE,
            );
        }
        bars(
            ui,
            plot,
            frame[0],
            &frame[1..],
            self.config.height(),
            Color32::WHITE,
        );
    }
    fn trial(&mut self, ui: &mut Ui, pid: u16) -> bool {
        if !self.config.media && pid == oled::RECEIVER {
            return self.config.valid();
        }
        if self.preview.is_some() {
            if command(ui, tr("End preview")).clicked() {
                self.stop();
            }
        } else if ui
            .add_enabled(self.config.valid(), Button::new(tr("Start live preview")))
            .clicked()
        {
            self.stop();
            match Program::new(pid, self.config, banner::title) {
                Ok(program) => self.preview = Some(program),
                Err(e) => self.error = e.to_string(),
            }
        }
        if let Some(plan) = &self.preview {
            ui.ctx().request_repaint_after(if plan.uses_meter() {
                Duration::from_millis(40)
            } else {
                Duration::from_millis(500)
            });
            match plan.preview() {
                Ok((packet, title)) => {
                    self.display(ui, packet, title);
                    return true;
                }
                Err(e) => caption(ui, notice(format!("{e:#}"))),
            }
        }
        if !self.error.is_empty() {
            caption(ui, notice(&self.error));
        }
        false
    }
}
impl Editor {
    pub(super) fn live_audio(&mut self, ui: &mut Ui, ready: bool) -> Option<Request> {
        ui.separator();
        let mut cancel = false;
        let top = ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(tr("Edit Audio Meter")).color(GREEN));
            cancel = command(ui, tr("Close editor")).clicked();
            if command(ui, tr("Reset to default")).clicked() {
                self.audio = Panel {
                    changed: true,
                    ..Default::default()
                };
            }
        });
        if self.jump {
            self.jump = false;
            top.response.scroll_to_me(Some(Align::Min));
        }
        if cancel {
            self.editing = None;
            self.reset_art();
            self.audio = Panel::default();
            return None;
        }
        let pid = self.pid;
        let panel = &mut self.audio;
        panel.options(ui, pid);
        let playing = panel.trial(ui, pid);
        let view = self.view.as_ref().filter(|v| v.audio().is_some());
        let mut job = None;
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(ready, Button::new(tr("Read audio display")))
                .clicked()
                || (ready && view.is_none() && !panel.asked)
            {
                panel.asked = true;
                job = Some(Request::audio(pid));
            }
            if primary(
                ui,
                tr("Apply Audio Meter"),
                playing && ready && view.is_some(),
            ) && let Some(v) = view
            {
                let program = match panel.preview.take() {
                    Some(p) => Ok(p),
                    None => Program::new(pid, panel.config, banner::title),
                };
                match program {
                    Ok(p) => job = Some(Request::change(v.clone(), Edit::Audio(p))),
                    Err(e) => panel.error = e.to_string(),
                }
            }
        });
        if !self.message.is_empty() {
            caption(ui, notice(&self.message));
        }
        job
    }
}
