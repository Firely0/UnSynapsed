//! Synapse names virtual audio levels in a display profile. Keep them
//! visible for comparison without feeding them into a mixer or USB request.

use super::*;
use crate::catalog::emote::{
    PID,
    reference::{AUDIO, levels},
};

impl App {
    pub(in crate::ui) fn emote_audio_references(&mut self, ui: &mut Ui, pid: u16, mic_only: bool) {
        if !matches!(pid, PID | AUDIO) {
            return;
        }
        let display = pid == PID;
        let list = || {
            levels(self.library.products.get(&PID))
                .filter(|(_, flow, _)| !mic_only || *flow == Flow::Capture)
        };
        let available = list().next().is_some();
        if !display && !available {
            return;
        }
        CollapsingHeader::new(tr("Imported Seiren Emote levels"))
            .id_salt(("emote-reference",pid,mic_only))
            .default_open(available && !display)
            .show(ui,|ui| {
                if available {
                    caption(ui,tr("For reference only. Compare with USB Audio (0524) and adjust the matching channel manually. The scales may differ."));
                    ScrollArea::vertical().id_salt("levels").max_height(148.).show(ui,|ui| {
                        for (name,flow,level) in levels(self.library.products.get(&PID)) {
                            if mic_only && flow!=Flow::Capture {
                                continue;
                            }
                            let enabled=if level.enabled {tr("On")} else {tr("Off")};
                            ui.label(format!("{name} · {} · {}% · {enabled}",tr(flow.label()),level.percent));
                        }
                    });
                }
                if display {
                    ui.horizontal_wrapped(|ui| {
                        if command(ui,tr("Import Razer profiles")).clicked() {
                            self.import_source(crate::ui::imports::Source::Product(PID));
                        }
                        self.profile_file_buttons(ui,Some(PID));
                    });
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{PRODUCTS, emote::reference::Level};

    fn app(ctx: &Context) -> App {
        let mut app = App::workspace(ctx);
        let values = app
            .library
            .products
            .entry(PID)
            .or_default()
            .preferences
            .entry("Default".into())
            .or_default();
        Level {
            enabled: false,
            percent: 83,
        }
        .save(values, Flow::Capture);
        Level {
            enabled: true,
            percent: 39,
        }
        .save(values, Flow::Playback);
        app
    }

    #[test]
    fn emote_reference_panel_is_passive_on_the_matching_route_only() {
        let ctx = Context::default();
        let mut app = app(&ctx);
        let original = app.library.clone();
        for (pid, mic_only) in [(AUDIO, false), (AUDIO, true), (0x544, false)] {
            let mut frame = || {
                crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                    ui.set_width(310.);
                    app.emote_audio_references(ui, pid, mic_only);
                    assert!(ui.min_rect().width() <= 311.);
                })
            };
            frame();
            let out = frame();
            let text = out
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    Shape::Text(t) => Some(t.galley.text()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n");
            assert_eq!(text.contains("83%"), pid == AUDIO, "{text}");
            assert_eq!(text.contains("39%"), pid == AUDIO && !mic_only, "{text}");
            assert!(app.pending.is_none() && app.confirmation.is_none());
        }
        assert!(app.library == original);
    }

    #[test]
    fn emote_reference_does_not_create_a_mixer_channel_or_restore_a_level() {
        let ctx = Context::default();
        let mut app = app(&ctx);
        app.hardware.selected = Some(AUDIO);
        let original = app.library.clone();
        crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            ui.set_width(360.);
            app.system_audio_panel(ui, &PRODUCTS[&AUDIO]);
        });
        assert!(app.hardware.mixer.0.is_empty() && app.pending.is_none());
        assert!(app.library == original && !app.library.products.contains_key(&AUDIO));
    }
}
