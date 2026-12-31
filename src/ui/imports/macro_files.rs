//! Share files lack the playback timeline and reliable display geometry.
//! Show the same conversion choices for saved profiles and standalone macros.
use super::*;
use crate::{bindings::motion::Space, profile_file::Options};

pub(super) struct Picker {
    files: synapse::Prepared,
    before: Library,
    model: &'static Model,
    pub(super) missing_profiles: bool,
}

impl Picker {
    pub(super) fn open(
        paths: &[PathBuf],
        before: Library,
        model: &'static Model,
        cancel: &AtomicBool,
    ) -> Result<Self> {
        let files = synapse::Prepared::open(paths, || cancel.load(Ordering::Relaxed))?;
        Ok(Self {
            files,
            before,
            model,
            missing_profiles: false,
        })
    }

    pub(super) fn needs_review(&mut self) -> bool {
        self.files.shares().len() > 0
    }

    pub(super) fn read(self, cancel: &AtomicBool) -> Result<Change> {
        let mut group = self.files.read(|| cancel.load(Ordering::Relaxed))?;
        if self.missing_profiles {
            group.warnings.insert(0, "Only macros were found in this folder. To import profiles, open a profile file or a Synapse 4 database.".into());
        }
        Change::read(self.before, self.model, Data::Macros(group), None)
    }

    pub(super) fn show(&mut self, ui: &mut Ui) -> Action {
        heading(ui, tr("Review import"));
        let mut ready = true;
        ScrollArea::vertical()
            .id_salt("macro-file-options")
            .max_height((ui.ctx().content_rect().height() - 194.).clamp(122., 540.))
            .show(ui, |ui| {
                for (path, o) in self.files.shares() {
                    ui.push_id(path, |ui| {
                        ui.add(Label::new(path.display().to_string()).wrap());
                        options(ui, o);
                        ready &= o.valid_geometry();
                        for warning in &o.warnings {
                            ui.colored_label(ui.visuals().warn_fg_color, notice(warning));
                        }
                        ui.separator();
                    });
                }
            });
        ui.horizontal_wrapped(|ui| {
            if command(ui, tr("Cancel")).clicked() {
                Action::Close
            } else if primary(ui, tr("Review"), ready) {
                Action::CheckFile
            } else {
                Action::Wait
            }
        })
        .inner
    }
}

pub(super) fn options(ui: &mut Ui, o: &mut Options) {
    let selected = o.selected_macro_hints();
    ui.checkbox(&mut o.timing, tr("Include Synapse playback delays"));
    caption(
        ui,
        tr(
            "Standard macros add short pauses and 500 ms after each text action. Existing delays stay separate.",
        ),
    );
    if selected.wheel {
        ui.checkbox(&mut o.legacy, tr("Use older wheel codes (6 up, 7 down)"))
            .on_hover_text(tr(
                "Use when vertical scroll steps appear as horizontal tilt.",
            ));
    }
    if selected.spaces.is_empty() {
        return;
    }
    ui.label(tr("Original screen size and scale"));
    caption(
        ui,
        tr(
            "Verify the recording display. The file cannot tell us the monitor origin, mixed scaling or device counts.",
        ),
    );
    ui.horizontal_wrapped(|ui| {
        for (i, dimension) in o.screen.iter_mut().enumerate() {
            if i != 0 {
                ui.label("×");
            }
            ui.add(
                DragValue::new(dimension)
                    .range(1..=131072)
                    .clamp_existing_to_range(false)
                    .suffix(" px"),
            );
        }
        ui.add(
            DragValue::new(&mut o.scale)
                .speed(0.01)
                .range(0.25..=8.)
                .suffix("×"),
        );
    });
    if selected.spaces.contains(&Space::Screen) {
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("Source screen origin"));
            for (axis, n) in ["X", "Y"].into_iter().zip(&mut o.source_origin) {
                ui.add(
                    DragValue::new(n)
                        .range(-131072..=131072)
                        .prefix(format!("{axis} "))
                        .suffix(" px"),
                );
            }
        });
        if let Some([w, h]) = o.target_screen {
            caption(
                ui,
                trf!("Current display · {0} × {1} px · origin (0, 0)", w, h),
            );
        }
    }
    for space in &selected.spaces {
        ui.label(match space {
            Space::Screen => tr("Screen (absolute position)"),
            Space::Window => tr("Foreground (relative position)"),
            Space::Start => tr("Start point (mouse cursor)"),
        });
    }
    caption(
        ui,
        tr(
            "Screen uses absolute positions. Foreground scales to the active window. Start Point measures from the initial cursor position. All three modes need local playback.",
        ),
    );
    if selected.assume_screen {
        caption(
            ui,
            tr("Mouse movements with no recording mode use screen coordinates."),
        );
    }
    if !o.valid_geometry() {
        ui.colored_label(
            ui.visuals().warn_fg_color,
            tr("Check the source screen size and scaling"),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn picker_reviews_share_timing_and_wheel_without_saving_anything() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("a.synapse4");
        // Synthetic, checksummed envelope. Text "A", then stateless wheel 6.
        let payload = "eyJndWlkIjoiYSIsIm1hY3JvRXZlbnRzIjpbeyJUZXh0IjoiQSIsIlR5cGUiOjR9LHsiTW91c2VFdmVudCI6eyJNb3VzZUJ1dHRvbiI6Nn0sIlR5cGUiOjJ9XX0";
        let hash = "dff9188fa90503e2bec829f120f64209";
        let bytes = serde_json::to_vec(
            &json!({"macros":[{"name":"Test", "payload":payload, "hash":hash}]}),
        )?;
        std::fs::write(&path, &bytes)?;
        let model = ROUTES[0].model;
        let cancel = AtomicBool::new(false);
        let Transfer::MacroOptions(mut picker) = Input::Macros(vec![path.clone()])
            .read_cancellable(Library::default(), model, &cancel)?
        else {
            panic!()
        };
        let ctx = Context::default();
        let mut frame = |events| {
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    events,
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(420., 680.))),
                    ..Default::default()
                },
                |ui| assert!(picker.show(ui) == Action::Wait),
            )
        };
        for key in [
            "Include Synapse playback delays",
            "Use older wheel codes (6 up, 7 down)",
        ] {
            let point = frame(vec![])
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    Shape::Text(t) if t.galley.text() == tr(key) => {
                        Some(t.visual_bounding_rect().center())
                    }
                    _ => None,
                })
                .unwrap();
            frame(vec![Event::PointerMoved(point)]);
            for pressed in [true, false] {
                frame(vec![Event::PointerButton {
                    pos: point,
                    pressed,
                    button: PointerButton::Primary,
                    modifiers: Modifiers::NONE,
                }]);
            }
        }
        let change = picker.read(&cancel)?;
        assert!(change.before.macros.is_empty());
        assert_eq!(
            change.after.macros[0].steps,
            [
                Step::Text("A".into()),
                Step::Delay(500),
                Step::Wheel(true),
                Step::Delay(20),
            ]
        );
        assert_eq!(std::fs::read(path)?, bytes);
        assert_eq!(std::fs::read_dir(dir.path())?.count(), 1);
        Ok(())
    }
}
