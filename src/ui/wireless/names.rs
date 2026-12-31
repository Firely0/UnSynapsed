//! A private name edits only the saved list, even during an override.
use super::*;

#[derive(Default)]
pub(super) struct Names {
    unit: Option<Light>,
    local: String,
    network: Option<NetworkName>,
}

struct NetworkName {
    actual: String,
    draft: String,
    confirmed: bool,
}

impl NetworkName {
    fn request(&self, light: Light) -> Option<Request> {
        (self.confirmed && self.draft != self.actual && wifi::valid_network_name(&self.draft))
            .then(|| Request::Rename(light, self.actual.clone(), self.draft.clone()))
    }
}

impl WifiDialog {
    pub(super) fn local_name(&mut self, ui: &mut Ui, light: Light) {
        let saved = self.lights.alias(light).unwrap_or_default().to_owned();
        if self.names.unit != Some(light) {
            self.names = Names {
                unit: Some(light),
                local: saved.clone(),
                network: None,
            };
        }
        ui.push_id(("local-name", light.key(), light.ip), |ui| {
            ui.separator();
            caption(ui, format!("{} · {}", light.name(), light.suffix()));
            ui.label(tr("Name on this computer"));
            let save = ui
                .horizontal_wrapped(|ui| {
                    ui.add(
                        TextEdit::singleline(&mut self.names.local)
                            .char_limit(48)
                            .desired_width(210.)
                            .hint_text(light.name()),
                    );
                    primary(
                        ui,
                        tr("Save locally"),
                        !self.load_error && self.names.local.trim() != saved,
                    )
                })
                .inner;
            if save {
                let mut next = self.lights.clone();
                match next.rename(light, &self.names.local) {
                    Ok(()) => {
                        if self.save(next) {
                            self.names.local = self.lights.alias(light).unwrap_or_default().into();
                            self.message = "Local name saved.".into();
                        }
                    }
                    Err(e) => self.message = e.to_string(),
                }
            }
        });
    }

    fn can_name(&self, light: Light) -> bool {
        self.selected == Some(light)
            && self.names.unit == Some(light)
            && self.lights.contains(&light)
            && !self.room.active(light)
            && self.controls.as_ref().is_some_and(|c| {
                if light.pid == wifi::KEY_LIGHT {
                    c.key_access == wifi::KeyAccess::Free
                } else {
                    c.kind.is_some()
                }
            })
    }
    pub(super) fn receive_network_name(&mut self, light: Light, name: String, changed: bool) {
        if !self.can_name(light) {
            return;
        }
        self.names.network = Some(NetworkName {
            actual: name.clone(),
            draft: name,
            confirmed: false,
        });
        self.message = if changed {
            "Change verified on the light."
        } else {
            "Read from the light."
        }
        .into();
    }
    pub(super) fn network_name(&mut self, ui: &mut Ui, light: Light, job: &mut Option<Request>) {
        if !self.can_name(light) {
            self.names.network = None;
            return;
        }
        ui.push_id(("network-name", light.key(), light.ip), |ui| {
            if command(ui, tr("Read network name")).clicked() && job.is_none() {
                self.names.network = None;
                *job = Some(Request::ReadName(light));
            }
            let Some(name) = &mut self.names.network else {
                return;
            };
            caption(ui, trf!("Network name · {0}", &name.actual));
            if ui
                .add(
                    TextEdit::singleline(&mut name.draft)
                        .desired_width(230.)
                        .char_limit(32),
                )
                .changed()
            {
                name.confirmed = false;
            }
            caption(ui, tr(wifi::NETWORK_NAME_HINT));
            if name.actual != name.draft {
                let valid = wifi::valid_network_name(&name.draft);
                ui.add_enabled_ui(valid, |ui| {
                    ui.checkbox(
                        &mut name.confirmed,
                        tr("Other devices on this network can see the new name."),
                    )
                });
                if primary(
                    ui,
                    tr("Change network name"),
                    valid && name.confirmed && job.is_none(),
                ) {
                    *job = name.request(light);
                    name.confirmed = false;
                }
            }
        });
    }
}

#[test]
fn switching_private_name_drafts_never_moves_a_label_to_another_unit() {
    let ctx = Context::default();
    let mut dialog = WifiDialog::default();
    let a: Light =
        serde_json::from_str(r#"{"pid":780,"ip":"192.168.8.11","mac":[2,3,4,5,6,7]}"#).unwrap();
    let b: Light =
        serde_json::from_str(r#"{"pid":780,"ip":"192.168.8.12","mac":[3,3,4,5,6,7]}"#).unwrap();
    for l in [a, b] {
        dialog.lights.remember(l);
    }
    dialog.lights.rename(a, "Desk").unwrap();
    let before = Language::current();
    for &lang in Language::ALL {
        lang.activate();
        crate::ui::configure_fonts(&ctx);
        for (l, text) in [(a, "Desk"), (b, "")] {
            let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                ui.set_width(295.);
                dialog.local_name(ui, l);
            });
            assert_eq!(dialog.names.local, text);
            assert!(dialog.pending.is_none());
            assert!(frame.shapes.iter().any(|shape| matches!(&shape.shape, Shape::Text(t) if t.galley.text()==tr("Name on this computer"))));
            dialog.names.local = "Uncommitted".into();
        }
    }
    before.activate();
}

#[test]
fn reading_one_network_name_neither_saves_it_locally_nor_authorizes_a_rename() {
    let ctx = Context::default();
    let light: Light =
        serde_json::from_str(r#"{"pid":780,"ip":"192.168.8.11","mac":[2,3,4,5,6,7]}"#).unwrap();
    let mut dialog = WifiDialog::default();
    dialog.lights.remember(light);
    dialog.lights.rename(light, "Private label").unwrap();
    dialog.selected = Some(light);
    dialog.names.unit = Some(light);
    dialog.controls = Some(Controls {
        key_access: wifi::KeyAccess::Free,
        ..Default::default()
    });
    let before = Language::current();
    for &lang in Language::ALL {
        lang.activate();
        crate::ui::configure_fonts(&ctx);
        dialog.receive_network_name(light, "Old".into(), false);
        let state = dialog.names.network.as_mut().unwrap();
        state.draft = "New".into();
        assert!(state.request(light).is_none());
        let mut job = None;
        let output = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            ui.set_width(350.);
            dialog.network_name(ui, light, &mut job);
        });
        assert!(output.shapes.iter().any(
            |s| matches!(&s.shape, Shape::Text(t) if t.galley.text()==tr("Change network name"))
        ));
        assert!(job.is_none());
        let state = dialog.names.network.as_mut().unwrap();
        state.confirmed = true;
        assert!(
            matches!(state.request(light),Some(Request::Rename(l,old,new)) if l==light && old=="Old" && new=="New")
        );
        dialog.receive_network_name(light, "New".into(), true);
        assert_eq!(dialog.lights.alias(light), Some("Private label"));
        assert!(!dialog.names.network.as_ref().unwrap().confirmed);
    }
    before.activate();
    dialog.controls.as_mut().unwrap().key_access = wifi::KeyAccess::Busy;
    assert!(!dialog.can_name(light));
}
