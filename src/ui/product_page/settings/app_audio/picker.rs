//! Native app routes require a deliberate selection, even with one cable.
//! Results expire on page changes and carry no permission to use the mic.
use super::*;
use crate::{
    catalog::levels::surround::cable::{self, Cable},
    ui::levels::{AppSession, Scan},
};
use std::collections::BTreeMap;

#[test]
fn cable_picker_never_autoselects_or_reuses_a_cable_and_forgets_it_when_hidden() {
    let ctx = Context::default();
    let pid = 0x0555;
    let cable = Cable::simulated();
    let mut picker = CablePicker {
        page: Some((pid, Flow::Playback)),
        ..Default::default()
    };
    picker.scan.result = Some(Ok(vec![cable.clone()]));
    let mut sessions = BTreeMap::new();
    let draw = |picker: &mut CablePicker, sessions: &BTreeMap<Flow, AppSession>| {
        let mut selected = false;
        crate::ui::offscreen_frame(&ctx, Default::default(), |ui| {
            selected = picker.choose(ui, pid, Flow::Playback, sessions).is_some();
        });
        selected
    };
    assert!(!draw(&mut picker, &sessions));
    picker.selected = Some(cable.clone());
    assert!(draw(&mut picker, &sessions));
    let mut mic = AppSession::from(Session::simulated_app_mic(pid));
    mic.cable = Some(cable.clone());
    sessions.insert(Flow::Capture, mic);
    assert!(!draw(&mut picker, &sessions));
    assert!(picker.selected.is_none());
    picker.selected = Some(cable);
    for _ in 0..2 {
        crate::ui::offscreen_frame(&ctx, Default::default(), |_| {});
    }
    picker.expire(&ctx);
    assert!(picker.selected.is_none() && picker.scan.result.is_none());
}

#[derive(Default)]
pub(in crate::ui) struct CablePicker {
    page: Option<(u16, Flow)>,
    frame: u64,
    scan: Scan<Vec<Cable>>,
    selected: Option<Cable>,
}

impl CablePicker {
    pub(super) fn expire(&mut self, ctx: &Context) {
        if self.page.is_some() && ctx.cumulative_frame_nr().saturating_sub(self.frame) > 1 {
            *self = Self::default();
        }
    }

    pub(super) fn choose(
        &mut self,
        ui: &mut Ui,
        pid: u16,
        flow: Flow,
        sessions: &BTreeMap<Flow, AppSession>,
    ) -> Option<Cable> {
        if self.page != Some((pid, flow)) {
            *self = Self {
                page: Some((pid, flow)),
                ..Default::default()
            };
        }
        self.frame = ui.ctx().cumulative_frame_nr();
        let name = if cfg!(windows) {
            "VB-CABLE"
        } else {
            "BlackHole 2ch"
        };
        if self.scan.poll(ui) {
            return None;
        }
        if command(ui, trf!("Find installed cables · {0}", name)).clicked() {
            self.selected = None;
            self.scan.start(cable::scan);
            ui.ctx().request_repaint();
            return None;
        }
        let cables = match self.scan.result.as_ref()? {
            Ok(v) => v,
            Err(e) => {
                caption(ui, notice(e));
                return None;
            }
        };
        let eligible = |c: &&Cable| {
            c.available(flow)
                && !sessions
                    .values()
                    .filter_map(|s| s.cable.as_ref())
                    .any(|s| s.overlaps(c))
        };
        if !cables
            .iter()
            .filter(eligible)
            .any(|c| Some(c) == self.selected.as_ref())
        {
            self.selected = None;
        }
        if !cables.iter().any(|c| eligible(&c)) {
            caption(
                ui,
                tr(
                    "No free stereo cable. For mic processing, use a cable that is not a default output.",
                ),
            );
            return None;
        }
        let label = |c: &Cable| format!("{} → {}", c.output(), c.input());
        egui::ComboBox::from_id_salt(("app-cable", pid, flow))
            .width(ui.available_width().min(350.))
            .truncate()
            .selected_text(
                self.selected
                    .as_ref()
                    .map(label)
                    .unwrap_or_else(|| tr("Choose a device").to_owned()),
            )
            .show_ui(ui, |ui| {
                for c in cables.iter().filter(eligible) {
                    ui.selectable_value(&mut self.selected, Some(c.clone()), label(c));
                }
            });
        let cable = self.selected.as_ref()?;
        if flow == Flow::Capture {
            caption(
                ui,
                tr(
                    "Starting shares this mic with apps listening to the cable. Closing the window stops it by default.",
                ),
            );
            caption(
                ui,
                trf!("Select {0} as the input in your voice app.", cable.input()),
            );
        } else {
            caption(
                ui,
                trf!("Select {0} as the output in your app.", cable.output()),
            );
        }
        Some(cable.clone())
    }
}
