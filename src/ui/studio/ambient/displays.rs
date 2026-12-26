//! Discover only display metadata here. Screen access belongs to a running
//! effect, and the system's Wayland picker opens only after Start.
use super::*;
use scenes::Monitor;
use std::sync::mpsc::{Receiver, TryRecvError};

enum Sources {
    Screens(Vec<Monitor>),
    Wayland(bool),
}

#[derive(Default)]
pub(super) struct Displays {
    pending: Option<Receiver<anyhow::Result<Sources>>>,
    sources: Option<Sources>,
    selected: Option<Monitor>,
    error: Option<String>,
    // Session-only. A fresh launch always stops on desktop idle.
    allow_idle: bool,
}

#[cfg(all(not(test), target_os = "linux"))]
fn preference(remember: Option<bool>) -> anyhow::Result<bool> {
    if let Some(value) = remember {
        scenes::set_remember_display(value)?;
    }
    scenes::remember_display()
}

#[cfg(all(not(test), not(target_os = "linux")))]
fn preference(_: Option<bool>) -> anyhow::Result<bool> {
    anyhow::bail!(FAILED)
}

const FAILED: &str = "Could not check displays. Refresh and try again.";

impl Displays {
    fn accept(&mut self, result: anyhow::Result<Sources>) {
        match result {
            Ok(sources) => {
                self.error = None;
                if let Sources::Screens(screens) = &sources {
                    // Only the very first load can preselect a display.
                    // A rearranged desktop must never silently change sources.
                    if !matches!(self.sources, Some(Sources::Screens(_))) {
                        self.selected = screens.first().copied();
                    }
                    self.selected = self.selected.filter(|m| screens.contains(m));
                } else {
                    self.selected = None;
                }
                self.sources = Some(sources);
            }
            Err(e) => self.error = Some(e.to_string()),
        }
    }

    #[cfg(not(test))]
    fn request(&mut self, wayland: bool, remember: Option<bool>) {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let read = move || -> anyhow::Result<Sources> {
            if wayland {
                return preference(remember).map(Sources::Wayland);
            }
            scenes::monitors().map(Sources::Screens)
        };
        match std::thread::Builder::new()
            .name("ambient-displays".into())
            .spawn(move || {
                let _ = tx.send(read());
            }) {
            Ok(_) => self.pending = Some(rx),
            Err(_) => self.error = Some(FAILED.into()),
        }
    }

    #[cfg(test)]
    fn request(&mut self, wayland: bool, remember: Option<bool>) {
        self.accept(Ok(if wayland {
            Sources::Wayland(remember.unwrap_or_default())
        } else {
            Sources::Screens(vec![Monitor::simulated(1, true, [1920, 1080])])
        }));
    }

    fn poll(&mut self, ctx: &Context) {
        let Some(rx) = &self.pending else {
            return;
        };
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(std::time::Duration::from_millis(80));
                return;
            }
            Err(TryRecvError::Disconnected) => Err(anyhow::anyhow!(FAILED)),
        };
        self.pending = None;
        self.accept(result);
    }

    pub(super) fn selected(&self) -> Option<Monitor> {
        self.selected
    }

    // A stale checkbox or a failed read must never authorize reuse. The
    // worker checks local permission again when claiming the single-use token.
    pub(super) fn choice(&self, wayland: bool) -> scenes::AmbientDisplay {
        if wayland {
            return scenes::AmbientDisplay::Wayland {
                stop_on_idle: !self.allow_idle,
                remember: matches!(self.sources, Some(Sources::Wayland(true)))
                    && self.error.is_none()
                    && self.pending.is_none(),
            };
        }
        self.selected
            .map(scenes::AmbientDisplay::Native)
            .unwrap_or_default()
    }

    pub(super) fn draw(&mut self, ui: &mut Ui, wayland: bool) -> bool {
        if self.pending.is_none()
            && self.error.is_none()
            && (self.sources.is_none()
                || matches!(self.sources, Some(Sources::Wayland(_))) != wayland)
        {
            self.request(wayland, None);
        }
        self.poll(ui.ctx());
        if wayland {
            ui.weak(tr("Next Ambient session"));
            let mut stop = !self.allow_idle;
            if ui
                .checkbox(&mut stop, tr("Stop Ambient when the desktop is idle"))
                .changed()
            {
                self.allow_idle = !stop;
            }
        }
        if let Some(error) = &self.error {
            caption(ui, notice(error.clone()));
            if wayland {
                caption(ui, tr("Use Start to choose a display without saving it."));
            }
            let mut ready = wayland && self.pending.is_none();
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(self.pending.is_none(), Button::new(tr("Refresh")))
                    .clicked()
                {
                    self.request(wayland, None);
                    ready = false;
                }
                if wayland
                    && ui
                        .add_enabled(self.pending.is_none(), Button::new(tr("Forget locally")))
                        .clicked()
                {
                    self.request(true, Some(false));
                    ready = false;
                }
            });
            if self.pending.is_some() {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(80));
            }
            return ready;
        }
        if self.pending.is_some() {
            ui.spinner();
            return false;
        }
        match &self.sources {
            Some(Sources::Wayland(value)) if wayland => {
                let mut remember = *value;
                if ui
                    .checkbox(&mut remember, tr("Remember this display on Wayland"))
                    .changed()
                {
                    self.request(true, Some(remember));
                    ui.ctx().request_repaint();
                    return false;
                }
                if remember {
                    caption(
                        ui,
                        tr("Uncheck to forget the selection. Use Stop to end sharing now."),
                    );
                }
                true
            }
            Some(Sources::Screens(screens)) if !wayland => {
                let selected = &mut self.selected;
                let refresh = ui
                    .horizontal_wrapped(|ui| {
                        ui.label(tr("Display"));
                        let text = selected
                            .map(display_name)
                            .unwrap_or_else(|| tr("Select…").into());
                        let width = (text_width(ui, &text, 14.) + 48.)
                            .clamp(110., 285.)
                            .min(ui.max_rect().width());
                        ComboBox::from_id_salt("ambient-display")
                            .width(width)
                            .wrap()
                            .selected_text(text)
                            .show_ui(ui, |ui| {
                                for &screen in screens {
                                    ui.selectable_value(
                                        selected,
                                        Some(screen),
                                        display_name(screen),
                                    );
                                }
                            });
                        ui.button(tr("Refresh")).clicked()
                    })
                    .inner;
                if screens.is_empty() {
                    caption(ui, tr(FAILED));
                } else if screens.len() > 1 {
                    display_map(ui, screens, selected);
                }
                if refresh {
                    self.request(false, None);
                    ui.ctx().request_repaint();
                    return false;
                }
                self.selected.is_some()
            }
            _ => false,
        }
    }
}

// The ordering of this list is private to the app. A number could point
// to the wrong screen in the OS settings, especially with identical panels.
pub(super) fn display_name(monitor: Monitor) -> String {
    let [w, h] = monitor.size();
    if monitor.primary() {
        format!("{w} × {h} · {}", tr("Primary"))
    } else {
        let ([x, y], _) = monitor.placement();
        format!("{w} × {h} · X {x} · Y {y}")
    }
}

/// A picker made of desktop rectangles only. No screenshots, identifiers
/// or per-display permissions are needed to distinguish matching panels.
fn display_map(ui: &mut Ui, screens: &[Monitor], selected: &mut Option<Monitor>) {
    let rect = |monitor: Monitor| {
        let ([x, y], [w, h]) = monitor.placement();
        Rect::from_min_size(pos2(x as f32, y as f32), vec2(w as f32, h as f32))
    };
    let desktop = screens.iter().fold(Rect::NOTHING, |r, &m| r.union(rect(m)));
    if !desktop.is_positive() {
        return;
    }
    let scale = (ui.available_width().min(320.) / desktop.width()).min(68. / desktop.height());
    if scale <= 0.
        || screens
            .iter()
            .any(|&m| rect(m).size().min_elem() * scale < 12.)
    {
        return;
    }
    let (box_rect, _) = ui.allocate_exact_size(desktop.size() * scale, Sense::hover());
    for &display in screens {
        let r = rect(display);
        let pos = box_rect.min + (r.min - desktop.min) * scale;
        let cell = Rect::from_min_size(pos, r.size() * scale).shrink(2.);
        let response = ui
            .interact(cell, ui.id().with(("screen", display)), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text(display_name(display));
        if response.clicked() {
            *selected = Some(display);
        }
        let active = *selected == Some(display);
        let edge = if active {
            GREEN
        } else if response.hovered() {
            INK
        } else {
            SOFT
        };
        ui.painter().rect_filled(
            cell,
            3,
            if active {
                GREEN.gamma_multiply(0.25)
            } else {
                Color32::from_gray(45)
            },
        );
        border(ui, cell, 3, edge);
        if display.primary() {
            let mark = cell.center_bottom() - vec2(0., 3.);
            let span = vec2(cell.width().min(36.) / 4., 0.);
            line(ui, mark - span, mark + span, edge);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identical_monitors_show_their_relative_positions_and_keep_the_live_source() {
        use crate::studio::{Kind, Layer, Timeline, quick::Live};
        let trio = [
            Monitor::simulated(1, true, [1920, 1080]),
            Monitor::simulated_at(2, false, [1920, 1080], [-1920, 0]),
            Monitor::simulated_at(3, false, [1920, 1080], [1920, 0]),
        ];
        let mut d = Displays::default();
        d.accept(Ok(Sources::Screens(trio.to_vec())));
        let ctx = Context::default();
        let click = |picker: &mut Displays, x: f32| {
            let pos = pos2(x, 28.);
            let button = |pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            for events in [
                vec![],
                vec![Event::PointerMoved(pos), button(true)],
                vec![button(false)],
            ] {
                crate::ui::offscreen_frame(
                    &ctx,
                    RawInput {
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        ui.set_width(300.);
                        display_map(ui, &trio, &mut picker.selected);
                    },
                );
            }
        };
        click(&mut d, 50.);
        assert_eq!(d.selected(), Some(trio[1]));
        let mut layer = Layer::new(Kind::Static, 4000);
        layer.quick = Some(Live {
            rate: Rate::Ten,
            screen: Some(Area([0, 0, 100, 100])),
            ..Default::default()
        });
        let mut live = Program::Layers(Timeline {
            layers: vec![layer],
            ..Default::default()
        });
        scenes::select_display(&mut live, d.choice(false));
        click(&mut d, 250.);
        assert_eq!(d.selected(), Some(trio[2]));
        let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            assert!(requested_regions(ui, std::iter::once(&live), true));
        });
        let contains = |s: &str| {
            frame
                .shapes
                .iter()
                .any(|item| matches!(&item.shape, Shape::Text(t) if t.galley.text().contains(s)))
        };
        assert!(contains(&display_name(trio[1])));
        assert!(contains(&trf!("Up to {0} fps", 10)));
        assert!(!contains(&display_name(trio[2])));
    }

    #[test]
    fn monitor_change_or_disconnection_never_adopts_a_replacement() {
        let mut d = Displays::default();
        let [a, b, c] = [1, 2, 3].map(|n| Monitor::simulated(n, n == 1, [1920, 1080]));
        d.accept(Ok(Sources::Screens(vec![a, b])));
        assert_eq!(d.selected(), Some(a));
        d.selected = Some(b);
        d.accept(Ok(Sources::Screens(vec![b, a])));
        assert_eq!(d.selected(), Some(b));
        d.accept(Ok(Sources::Screens(vec![a, c])));
        assert_eq!(d.selected(), None);
        d.accept(Ok(Sources::Screens(vec![a, b])));
        assert_eq!(d.selected(), None);
        assert_ne!(display_name(a), display_name(b));
        d.selected = Some(a);
        d.accept(Ok(Sources::Wayland(false)));
        assert_eq!(d.selected(), None);
    }

    #[test]
    fn a_failed_preference_change_cannot_reuse_the_old_portal_selection() {
        use scenes::AmbientDisplay;
        let mut d = Displays::default();
        d.accept(Ok(Sources::Wayland(true)));
        assert_eq!(
            d.choice(true),
            AmbientDisplay::Wayland {
                remember: true,
                stop_on_idle: true
            }
        );
        d.allow_idle = true;
        assert_eq!(
            d.choice(true),
            AmbientDisplay::Wayland {
                remember: true,
                stop_on_idle: false
            }
        );
        d.allow_idle = false;
        d.pending = Some(std::sync::mpsc::channel().1);
        assert_eq!(
            d.choice(true),
            AmbientDisplay::Wayland {
                remember: false,
                stop_on_idle: true
            }
        );
        let ctx = Context::default();
        crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            assert!(d.draw(ui, true));
        });
        assert!(d.error.is_some());
        assert_eq!(
            d.choice(true),
            AmbientDisplay::Wayland {
                remember: false,
                stop_on_idle: true
            }
        );
        d.accept(Ok(Sources::Wayland(false)));
        assert_eq!(
            d.choice(true),
            AmbientDisplay::Wayland {
                remember: false,
                stop_on_idle: true
            }
        );
    }

    #[test]
    fn metadata_query_blocks_start_until_success_and_reports_lost_worker() {
        let mut d = Displays::default();
        d.request(false, None);
        let (tx, rx) = std::sync::mpsc::channel();
        d.pending = Some(rx);
        let ctx = Context::default();
        for response in [false, true] {
            crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                assert_eq!(d.draw(ui, false), response);
            });
            if !response {
                tx.send(Ok(Sources::Screens(vec![d.selected().unwrap()])))
                    .unwrap();
            }
        }
        d.pending = Some(std::sync::mpsc::channel().1);
        crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            assert!(!d.draw(ui, false));
        });
        assert!(d.error.is_some());
    }
}
