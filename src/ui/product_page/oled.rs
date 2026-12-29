//! The active mode and the artwork editor are independent. Choosing a draft
//! or a storage slot must never send a command that changes the display.
mod audio;
mod banner;
mod cards;
mod system;
use super::*;
use crate::{
    catalog::oled::{self, Edit, HEIGHT, Kind, LANGUAGES, Picture, Request, Slot, View, WIDTH},
    ui::file_browser::{Browser, Kind as FileKind},
};
use std::{
    sync::mpsc,
    time::{Duration, Instant},
};

struct Preview {
    art: Picture,
    texture: Option<(usize, TextureHandle)>,
    start: Instant,
    paused: Option<usize>,
}
impl Preview {
    fn new(art: Picture) -> Self {
        Self {
            art,
            texture: None,
            start: Instant::now(),
            paused: None,
        }
    }
    fn draw(&mut self, ui: &mut Ui) {
        let n = self.art.frames();
        let elapsed = self.start.elapsed().as_millis();
        let index = self
            .paused
            .unwrap_or((elapsed / u128::from(self.art.interval) % n as u128) as usize);
        if self.texture.as_ref().is_none_or(|(i, _)| *i != index) {
            let pixels = ColorImage::from_gray_iter(
                [self.art.width, self.art.height],
                self.art.frame(index),
            );
            if let Some((i, img)) = &mut self.texture {
                img.set(pixels, TextureOptions::NEAREST);
                *i = index;
            } else {
                self.texture = Some((
                    index,
                    ui.ctx()
                        .load_texture("oled-preview", pixels, TextureOptions::NEAREST),
                ));
            }
        }
        let w = ui
            .available_width()
            .clamp(120., (self.art.width * 2) as f32);
        let (rect, _) = ui.allocate_exact_size(
            vec2(w, w * HEIGHT as f32 / self.art.width as f32),
            Sense::hover(),
        );
        if let Some((_, tex)) = &self.texture {
            ui.painter().image(
                tex.id(),
                rect,
                Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                Color32::WHITE,
            );
        }
        if n > 1 {
            ui.horizontal_wrapped(|ui| {
                if command(
                    ui,
                    if self.paused.is_some() {
                        tr("Play")
                    } else {
                        tr("Pause")
                    },
                )
                .clicked()
                {
                    self.paused = if let Some(frame) = self.paused {
                        let elapsed =
                            Duration::from_millis(u64::from(self.art.interval) * frame as u64);
                        self.start = Instant::now()
                            .checked_sub(elapsed)
                            .unwrap_or_else(Instant::now);
                        None
                    } else {
                        Some(index)
                    };
                }
                if let Some(at) = &mut self.paused {
                    ui.add(Slider::new(at, 0..=n - 1).show_value(false));
                }
                ui.label(trf!("Frame {0} of {1}", index + 1, n));
                ui.add(
                    DragValue::new(&mut self.art.interval)
                        .range(33..=1000)
                        .suffix(" ms"),
                );
            });
            if self.paused.is_none() {
                ui.ctx()
                    .request_repaint_after(Duration::from_millis(u64::from(self.art.interval)));
            }
        }
    }
}

#[derive(Default)]
pub(in crate::ui) struct Editor {
    editing: Option<u8>,
    system: system::Panel,
    audio: audio::Panel,
    search: String,
    jump: bool,
    preset: Option<&'static str>,
    pid: u16,
    kind: Kind,
    index: u8,
    banner: banner::Panel,
    message: String,
    view: Option<View>,
    preview: Option<Preview>,
    files: Browser,
    reading: Option<mpsc::Receiver<Result<Picture, String>>>,
    attempted: Option<Slot>,
}
impl Editor {
    fn device(&mut self, pid: u16) {
        if self.pid != pid {
            *self = Self {
                pid,
                system: system::Panel::for_device(pid),
                ..Default::default()
            };
        }
    }
    fn slot(&self) -> Slot {
        Slot {
            kind: self.kind,
            index: self.index,
        }
    }
    fn load(&mut self, read: impl FnOnce(u16, Kind) -> anyhow::Result<Picture> + Send + 'static) {
        let (tx, rx) = mpsc::channel();
        let (pid, kind) = (self.pid, self.kind);
        self.message.clear();
        self.preview = None;
        match std::thread::Builder::new()
            .name("oled-picture".into())
            .spawn(move || {
                let result = read(pid, kind).map_err(|e| format!("{e:#}"));
                let _ = tx.send(result);
            }) {
            Ok(_) => self.reading = Some(rx),
            Err(e) => self.message = e.to_string(),
        }
    }
    fn prepare(&mut self, ui: &mut Ui) {
        if let Some(rx) = &self.reading {
            let result = match rx.try_recv() {
                Ok(v) => v,
                Err(mpsc::TryRecvError::Disconnected) => Err("Could not open the image".into()),
                Err(mpsc::TryRecvError::Empty) => {
                    ui.spinner();
                    ui.ctx().request_repaint_after(Duration::from_millis(40));
                    return;
                }
            };
            self.reading = None;
            match result {
                Ok(art) => self.preview = Some(Preview::new(art)),
                Err(e) => self.message = e,
            }
        }
        if self.kind == Kind::Banner {
            self.banner
                .show(ui, self.pid, &mut self.preview, &mut self.message);
        }
        ui.horizontal_wrapped(|ui| {
            let open = self.files.kind().is_some();
            if command(
                ui,
                if open {
                    tr("Cancel")
                } else if self.kind.animated() {
                    tr("Open GIF or PNG…")
                } else {
                    tr("Open image…")
                },
            )
            .clicked()
            {
                self.files.toggle(
                    if self.kind.animated() {
                        FileKind::Emote
                    } else {
                        FileKind::Display
                    },
                    None,
                );
            }
            if self.preview.is_some() && command(ui, tr("Clear preview")).clicked() {
                self.preset = None;
                self.preview = None;
            }
            caption(ui, trf!("{0} × {1} · 16 shades", WIDTH, HEIGHT));
        });
        if self.files.kind().is_some()
            && let Some(path) = self.files.show(ui)
        {
            self.files.close();
            self.preset = None;
            self.load(move |pid, kind| Picture::open(pid, kind, &path));
        }
        if let Some(name) = self.preset {
            ui.label(RichText::new(name).color(GREEN));
        }
        if let Some(preview) = &mut self.preview {
            if self.kind == Kind::Banner {
                self.banner.show_preview(ui, preview);
            } else {
                preview.draw(ui);
            }
        }
    }
    fn language(&self, ui: &mut Ui, ready: bool) -> Option<Request> {
        let Some(v) = &self.view else {
            caption(ui, tr("Read the display to check the menu language."));
            return primary(ui, tr("Read language"), ready).then(|| Request::read(self.pid, None));
        };
        let mut job = None;
        ui.label(tr("Select a language"));
        let id = ui.id().with(("oled-language-draft", self.pid, v.language));
        let mut selected = ui.data(|d| d.get_temp::<u8>(id)).unwrap_or(v.language);
        ui.horizontal_wrapped(|ui| {
            ui.add_enabled_ui(ready, |ui| {
                ComboBox::from_id_salt(id)
                    .width(210.)
                    .selected_text(
                        LANGUAGES
                            .get(selected as usize)
                            .copied()
                            .map(tr)
                            .unwrap_or(tr("Select…")),
                    )
                    .show_ui(ui, |ui| {
                        for (i, name) in LANGUAGES.iter().enumerate() {
                            ui.selectable_value(&mut selected, i as u8, tr(name));
                        }
                    });
            });
            if primary(
                ui,
                tr("APPLY"),
                ready && selected != v.language && (selected as usize) < LANGUAGES.len(),
            ) {
                job = Some(Request::change(v.clone(), Edit::Language(selected)));
            }
        });
        ui.data_mut(|d| {
            if job.is_some() || selected == v.language {
                d.remove::<u8>(id);
            } else {
                d.insert_temp(id, selected);
            }
        });
        caption(
            ui,
            tr("Keep the device connected and UnSynapsed running while the language updates."),
        );
        if v.language > 1 {
            caption(
                ui,
                tr("A menu transfer is incomplete. Choose a language to restore it."),
            );
        }
        caption(ui, tr("The menu is shared across profiles."));
        job
    }
    fn media(&mut self, ui: &mut Ui, ready: bool) -> Option<Request> {
        self.editing?;
        ui.separator();
        let mut close = false;
        let top = ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(trf!("Edit {0}", tr(self.kind.label()))).color(GREEN));
            close = command(ui, tr("Close editor")).clicked();
        });
        if self.jump {
            self.jump = false;
            top.response.scroll_to_me(Some(Align::Min));
        }
        if close {
            self.editing = None;
            self.reset_art();
            return None;
        }
        if self.kind.count() > 1 {
            ui.horizontal_wrapped(|ui| {
                ui.label(tr("Slot"));
                for i in 0..self.kind.count() {
                    ui.selectable_value(&mut self.index, i, (i + 1).to_string());
                }
            });
        }
        let slot = self.slot();
        let mut job = None;
        let matched = self
            .view
            .as_ref()
            .and_then(|v| v.item.as_ref())
            .is_some_and(|i| i.slot == slot);
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(ready, Button::new(tr("Read slot")))
                .clicked()
                || (ready && !matched && self.attempted != Some(slot))
            {
                self.attempted = Some(slot);
                job = Some(Request::read(self.pid, Some(slot)));
            }
            if matched
                && let Some(v) = &self.view
                && let Some(item) = &v.item
            {
                caption(
                    ui,
                    if item.custom() {
                        tr("Custom")
                    } else {
                        tr("Built-in")
                    },
                );
                if self.kind.count() > 1 {
                    let mut enabled = item.enabled();
                    if ui
                        .add_enabled_ui(ready && !item.last_enabled(), |ui| {
                            check_option(ui, &mut enabled, tr("Include in rotation"))
                        })
                        .inner
                        .on_disabled_hover_text(tr("Keep at least one item enabled"))
                        .changed()
                    {
                        job = Some(Request::change(v.clone(), Edit::Enable(enabled)));
                    }
                }
            }
        });
        self.gallery(ui);
        self.prepare(ui);
        if let Some(v) = &self.view
            && let Some(item) = v.item.as_ref().filter(|i| i.slot == slot)
        {
            let changed = self.preview.as_ref().is_some_and(|p| !item.matches(&p.art));
            let title = if changed {
                trf!("Replace {0} and show", notice(slot.label()))
            } else {
                trf!("Show {0} on display", notice(slot.label()))
            };
            if primary(
                ui,
                &title,
                ready
                    && self.reading.is_none()
                    && self.files.kind().is_none()
                    && (self.kind != Kind::Banner
                        || self
                            .preview
                            .as_ref()
                            .is_none_or(|p| self.banner.layout().valid(p.art.width, p.art.height))),
            ) {
                job = Some(Request::change(
                    v.clone(),
                    Edit::Use {
                        banner: self.banner.layout(),
                        picture: self.preview.as_ref().map(|p| p.art.clone()),
                    },
                ));
            }
        }
        if !self.message.is_empty() {
            caption(ui, notice(&self.message));
        }
        job
    }
}
impl App {
    pub(super) fn oled_controls(&mut self, ui: &mut Ui, pid: u16, language: bool) {
        let ready = self.hardware.selected == Some(pid)
            && self.hardware.connected.contains(&pid)
            && !self.catalog_preview(pid)
            && self.pending.is_none()
            && self.confirmation.is_none()
            && ui.is_enabled();
        if !language && self.hardware.displays.contains(&pid) {
            let mut stop = false;
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(tr("Live display")).color(GREEN));
                stop = ui
                    .add_enabled(self.pending.is_none(), Button::new(tr("Stop live updates")))
                    .clicked();
            });
            if stop {
                self.send(Job::StopOled(pid));
                return;
            }
        }
        let e = &mut self.product.oled;
        e.device(pid);
        let request = if language {
            e.language(ui, ready)
        } else if e.editing == Some(5) {
            e.live_audio(ui, ready)
        } else if e.editing == Some(6) {
            e.live_system(ui, ready)
        } else {
            e.media(ui, ready)
        };
        if let Some(req) = request {
            let confirm = matches!(
                req.edit,
                Some((
                    _,
                    Edit::Language(_)
                        | Edit::Audio(_)
                        | Edit::System(_)
                        | Edit::Use {
                            picture: Some(_),
                            ..
                        }
                ))
            );
            let job = Job::Oled(Box::new(req));
            if confirm {
                self.confirmation = Some(job)
            } else {
                self.send(job);
            }
        }
    }
    pub(in crate::ui) fn oled_received(
        &mut self,
        pid: u16,
        writing: bool,
        result: Result<View, String>,
    ) {
        self.hardware.oled_progress = None;
        if let Some((device, name)) = self.hardware.oled_profile.take()
            && device == pid
            && writing
            && let Ok(v) = &result
        {
            self.save_display_mode(pid, name, v.active);
        }
        if self.hardware.selected != Some(pid) || self.product.oled.pid != pid {
            if let Err(e) = result {
                self.info(&e);
            }
            return;
        }
        let e = &mut self.product.oled;
        self.hardware.message.clear();
        match result {
            Ok(v) => {
                let field = oled::Setting::Active;
                if let Some((_, read, draft)) = self
                    .hardware
                    .readings
                    .iter_mut()
                    .find(|(c, _, _)| *c == crate::catalog::Control::Oled(field))
                {
                    let now = crate::catalog::Value::Oled(field, v.active);
                    if draft.is_none() || read.as_ref().ok() == draft.as_ref() {
                        *draft = Some(now);
                    }
                    *read = Ok(now);
                }
                if v.item.is_none() {
                    e.attempted = None;
                }
                if let Some(config) = v.audio() {
                    e.audio.update(config);
                }
                e.view = Some(v);
                e.message = if writing {
                    "Display updated and verified.".into()
                } else {
                    String::new()
                };
            }
            Err(err) => {
                e.view = None;
                e.message.clear();
                self.hardware.message = err.clone();
                self.info(&err);
            }
        }
    }
}
