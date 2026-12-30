//! Offline display editor. Reading a profile, selecting a frame, previewing
//! motion or opening an image never starts playback on a device.
use super::*;
use crate::ui::pixels::{Pen, draw};
use crate::{
    catalog::emote::{Animation, Frame as Slide, KEY, MAX},
    product::Preference,
    ui::file_browser::{Browser, Kind},
};
use std::time::Instant;
#[derive(Clone, Default)]
struct Edit {
    clip: Animation,
    index: usize,
}
#[derive(Default)]
pub(super) struct Editor {
    name: String,
    original: Edit,
    now: Edit,
    undo: Vec<Edit>,
    redo: Vec<Edit>,
    pen: Pen,
    preview: Option<Instant>,
    files: Browser,
    notice: String,
}
#[derive(Default, PartialEq, Eq)]
enum Push {
    #[default]
    None,
    Show,
    Play,
    Pause,
    Local,
    Undo,
    Redo,
}

impl Editor {
    fn load(&mut self, name: &str, current: &Animation) {
        if self.name != name || self.original.clip != *current {
            let edit = Edit {
                clip: current.clone(),
                index: 0,
            };
            *self = Self {
                name: name.into(),
                now: edit.clone(),
                original: edit,
                ..Default::default()
            };
        }
    }
    fn record(&mut self, push: &Push) {
        let before = std::mem::replace(&mut self.original, self.now.clone());
        if *push == Push::Undo {
            self.redo.push(before);
        } else {
            if self.undo.len() >= 32 {
                self.undo.remove(0);
            }
            self.undo.push(before);
            if *push != Push::Redo {
                self.redo.clear();
            }
        }
        self.preview = None;
    }
    fn enabled(ui: &mut Ui, name: &str, on: bool) -> bool {
        ui.add_enabled(on, Button::new(name)).clicked()
    }
    fn editor(&mut self, ui: &mut Ui, push: &mut Push) {
        card(ui, |ui| {
            heading(ui, tr("Emote editor"));
            self.pen.tools(ui);
            ui.add_space(12.);
            ui.vertical_centered(|ui| {
                self.pen.canvas(
                    ui,
                    self.now.clip.frames[self.now.index]
                        .pixels
                        .as_flattened_mut(),
                    8,
                );
            });
            ui.add_space(8.);
            ui.horizontal_wrapped(|ui| {
                if Self::enabled(ui, tr("Undo"), !self.undo.is_empty())
                    && let Some(a) = self.undo.pop()
                {
                    self.now = a;
                    *push = Push::Undo;
                }
                if Self::enabled(ui, tr("Redo"), !self.redo.is_empty())
                    && let Some(a) = self.redo.pop()
                {
                    self.now = a;
                    *push = Push::Redo;
                }
                let p = &mut self.now.clip.frames[self.now.index].pixels;
                if command(ui, tr("Flip"))
                    .on_hover_text(tr("Mirror horizontally"))
                    .clicked()
                {
                    for r in p.iter_mut() {
                        r.reverse();
                    }
                }
                if command(ui, tr("Rotate"))
                    .on_hover_text(tr("Turn clockwise"))
                    .clicked()
                {
                    *p = std::array::from_fn(|y| std::array::from_fn(|x| p[7 - x][y]));
                }
                if command(ui, tr("Clear")).clicked() {
                    *p = [[[0; 3]; 8]; 8];
                }
            });
            caption(ui, tr("Drag to draw. Right-click to erase."));
        });
    }
    fn frames(&mut self, ui: &mut Ui) {
        card(ui, |ui| {
            let slides = &mut self.now.clip.frames;
            let i = self.now.index;
            let n = slides.len();
            heading(ui, &trf!("Frame {0} of {1}", i + 1, n));
            ScrollArea::vertical()
                .id_salt("display-frames")
                .max_height(126.)
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        for (j, s) in slides.iter().enumerate() {
                            let (r, resp) =
                                ui.allocate_exact_size(Vec2::splat(52.), Sense::click());
                            draw(ui, r.shrink(2.), s.pixels.as_flattened(), 8, 100, 0.);
                            let stroke = if j == i {
                                GREEN
                            } else if resp.hovered() {
                                Color32::WHITE
                            } else {
                                Color32::from_gray(62)
                            };
                            ui.painter().rect_stroke(
                                r,
                                2.,
                                Stroke::new(1.5, stroke),
                                StrokeKind::Inside,
                            );
                            if resp
                                .on_hover_text(trf!("Frame {0} · {1} ms", j + 1, s.ms))
                                .clicked()
                            {
                                self.now.index = j;
                                self.preview = None;
                            }
                        }
                    });
                });
            ui.add_space(6.);
            ui.horizontal_wrapped(|ui| {
                if Self::enabled(ui, tr("Add frame"), n < MAX) {
                    slides.insert(i + 1, Slide::default());
                    self.now.index = i + 1;
                }
                if Self::enabled(ui, tr("Duplicate"), n < MAX) {
                    slides.insert(i + 1, slides[i].clone());
                    self.now.index = i + 1;
                }
                if Self::enabled(ui, tr("Earlier"), i > 0) {
                    slides.swap(i, i - 1);
                    self.now.index = i - 1;
                }
                if Self::enabled(ui, tr("Later"), i + 1 < n) {
                    slides.swap(i, i + 1);
                    self.now.index = i + 1;
                }
                if Self::enabled(ui, tr("Remove"), n > 1) {
                    slides.remove(i);
                    self.now.index = i.min(n - 2);
                }
            });
            if slides.len() > 1 {
                ui.horizontal_wrapped(|ui| {
                    ui.label(tr("Duration"));
                    let ms = &mut slides[self.now.index].ms;
                    ui.add(DragValue::new(ms).range(50..=10000).speed(10).suffix(" ms"));
                    let duration = *ms;
                    if small(ui, tr("Set all")).clicked() {
                        for slide in slides {
                            slide.ms = duration;
                        }
                    }
                });
            }
        });
    }

    fn image_files(&mut self, ui: &mut Ui, push: &mut Push) {
        card(ui, |ui| {
            heading(ui, tr("Emote files"));
            ui.horizontal_wrapped(|ui| {
                if command(ui, tr("Import PNG or GIF…")).clicked() {
                    self.files.toggle(Kind::Emote, None);
                }
                let export = if self.now.clip.frames.len() > 1 {
                    tr("Export GIF…")
                } else {
                    tr("Export PNG…")
                };
                if command(ui, export).clicked() {
                    self.files.toggle(Kind::Folder, None);
                }
                if self.files.kind().is_some() && small(ui, tr("Cancel")).clicked() {
                    self.files.close();
                }
            });
            if let Some(kind) = self.files.kind()
                && let Some(path) = self.files.show(ui)
            {
                if kind == Kind::Folder {
                    self.notice = match self.now.clip.export(&path) {
                        Ok(p) => format!("Saved {}", p.display()),
                        Err(e) => format!("Could not save. {e:#}"),
                    };
                } else {
                    self.notice = match Animation::open(&path) {
                        Ok(mut clip) => {
                            clip.brightness = self.now.clip.brightness;
                            self.now = Edit { clip, index: 0 };
                            self.preview = None;
                            *push = Push::Local;
                            "Imported locally. Use Show frame or Play to send it to the display."
                                .into()
                        }
                        Err(e) => format!("Could not import this image. {e:#}"),
                    };
                }
            }
            if !self.notice.is_empty() {
                caption(ui, notice(&self.notice));
            }
        });
    }
    fn monitor(&mut self, ui: &mut Ui, ready: bool, running: bool, free: bool, push: &mut Push) {
        card(ui, |ui| {
            heading(ui, tr("Microphone display"));
            let clip = &mut self.now.clip;
            let mut i = self.now.index;
            if let Some(t) = self.preview {
                let period: u64 = clip.frames.iter().map(|s| u64::from(s.ms)).sum();
                let mut phase = t.elapsed().as_millis() as u64 % period;
                for (j, frame) in clip.frames.iter().enumerate() {
                    let duration = u64::from(frame.ms);
                    if phase < duration {
                        i = j;
                        ui.ctx()
                            .request_repaint_after(Duration::from_millis(duration - phase));
                        break;
                    }
                    phase -= duration;
                }
            }
            ui.horizontal_wrapped(|ui| {
                let (r, _) = ui.allocate_exact_size(Vec2::splat(96.), Sense::hover());
                draw(
                    ui,
                    r,
                    clip.frames[i].pixels.as_flattened(),
                    8,
                    clip.brightness,
                    0.6,
                );
                ui.vertical(|ui| {
                    ui.set_max_width(ui.available_width().max(148.));
                    if clip.frames.len() > 1 {
                        if command(
                            ui,
                            if self.preview.is_none() {
                                tr("Preview")
                            } else {
                                tr("End preview")
                            },
                        )
                        .clicked()
                        {
                            self.preview = self.preview.is_none().then(Instant::now);
                        }
                        if primary(ui, tr("Play on display"), ready) {
                            *push = Push::Play;
                        }
                    }
                    if running && Self::enabled(ui, tr("Stop playback"), free) {
                        *push = Push::Pause;
                    }
                    if primary(ui, tr("Show frame"), ready) {
                        *push = Push::Show;
                    }
                });
            });
            ui.add_space(6.);
            ui.label(tr("Brightness"));
            amount(
                ui,
                "display-level",
                &mut clip.brightness,
                0..=100,
                1,
                "%",
                true,
            );
            caption(
                ui,
                tr(
                    "Edits save to this profile. Drawing sends one frame when you release. Keep UnSynapsed open for animation.",
                ),
            );
        });
    }
}

impl App {
    pub(super) fn display_emote(&mut self, ui: &mut Ui, p: &Product) {
        self.emote_audio_references(ui, p.pid, false);
        if self.hardware.lighting_paused(p.pid) {
            self.lighting_paused(ui);
            return;
        }
        let profiles = self.library.products.get(&p.model);
        let name = profiles.map_or("Default", |s| &s.selected).to_owned();
        let original = match profiles
            .and_then(|s| s.preferences.get(&name))
            .and_then(|s| s.get(KEY))
        {
            Some(Preference::Emote(a)) if a.validate(p.model).is_ok() => a.clone(),
            _ => Animation::default(),
        };
        let connected = self.hardware.connected.contains(&p.pid) && !self.catalog_preview(p.pid);
        let ready = connected && self.pending.is_none();
        let stream = self.emote_stream.upgrade();
        let feed = self.room_feed().cloned();
        let ed = &mut self.product.emote;
        ed.load(&name, &original);
        let mut push = Push::None;
        let width = ui.available_width();
        let margin = ((width - 1200.) / 2.).max(14.);
        ui.add_space(16.);
        ui.horizontal(|ui| {
            ui.add_space(margin);
            ui.vertical(|ui| {
                ui.set_width(width - 2. * margin);
                let status = if !connected {
                    tr("Local preview. Connect the microphone to send a frame.")
                } else if self.hardware.message.is_empty() {
                    tr("Connected")
                } else {
                    &self.hardware.message
                };
                ui.add(Label::new(RichText::new(status).size(13.).color(SOFT)).truncate())
                    .on_hover_text(notice(status));
                if connected && let Some(stream) = &stream {
                    crate::ui::wireless::link_switch(ui, stream, feed.as_ref());
                }
                if ui.available_width() >= 794. {
                    ui.columns(2, |cols| {
                        ed.editor(&mut cols[0], &mut push);
                        ed.monitor(
                            &mut cols[1],
                            ready,
                            stream.is_some(),
                            self.pending.is_none(),
                            &mut push,
                        );
                        ed.frames(&mut cols[1]);
                        ed.image_files(&mut cols[1], &mut push);
                    });
                } else {
                    ed.editor(ui, &mut push);
                    ed.frames(ui);
                    ed.monitor(
                        ui,
                        ready,
                        stream.is_some(),
                        self.pending.is_none(),
                        &mut push,
                    );
                    ed.image_files(ui, &mut push);
                }
            });
        });
        if ui.input(|i| !i.focused || i.key_pressed(Key::Escape)) {
            ed.now = ed.original.clone();
            ed.pen = Default::default();
            return;
        }
        if ui.input(|i| i.pointer.any_down()) {
            return;
        }
        let changed = ed.now.clip != original;
        if changed {
            let mut next = self.library.clone();
            next.products
                .entry(p.model)
                .or_default()
                .preferences
                .entry(name)
                .or_default()
                .insert(KEY.into(), Preference::Emote(ed.now.clip.clone()));
            if !self.update_library(next) {
                self.product.emote = Default::default();
                return;
            }
            self.product.emote.record(&push);
            if push != Push::Local {
                self.product.emote.notice.clear();
                if connected && !ready {
                    self.hardware.message =
                        tr("Saved locally. Use Show frame when the device is ready.").into();
                }
            }
        } else {
            ed.original.index = ed.now.index;
        }
        let edit = &self.product.emote.now;
        match push {
            Push::Pause => self.send(Job::Emote(None)),
            Push::Play => self.send(Job::Emote(Some(edit.clip.clone()))),
            Push::Local => {}
            _ if ready && (changed || push == Push::Show) => {
                self.send(Job::Emote(Some(edit.clip.still(edit.index))))
            }
            _ => {}
        }
    }
}
