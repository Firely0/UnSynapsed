//! Keep three scopes separate. Clearing profile data requires reviewing the
//! actual saved values and revoking related desktop permissions. A driver
//! default can only stage one manual edit. Neither action resets firmware.
use super::*;
use crate::{
    catalog::{
        Control, Value,
        camera::{self, defaults::Preview, framing},
        restore::Target,
        saved::setting_key,
        units::Unit,
    },
    product::{Preference, Preferences, preference_key},
    ui::shortcuts::Link,
};
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct State {
    driver: Option<Report>,
    review: Option<Plan>,
}
struct Report {
    unit: Unit,
    profile: String,
    result: Option<Result<Vec<Preview>, String>>,
}

type Values = BTreeMap<String, Value>;
#[derive(PartialEq, Eq)]
struct Plan {
    pid: u16,
    profile: String,
    fields: Preferences,
    saved: Values,
    reconnect: BTreeMap<String, Values>,
    links: Vec<Link>,
}

fn selected<'a>(app: &'a App, p: &Product) -> &'a str {
    app.library
        .products
        .get(&p.model)
        .map_or("Default", |s| &s.selected)
}

fn registered(p: &Product, key: &str) -> Option<Control> {
    p.controls
        .iter()
        .copied()
        .find(|&c| matches!(c, Control::Camera(_)) && setting_key(c) == key)
}

impl Plan {
    fn collect(app: &App, p: &Product) -> Self {
        let profile = selected(app, p);
        let profiles = app.library.products.get(&p.model);
        let mut fields = Preferences::new();
        if let Some(prefs) = profiles.and_then(|s| s.preferences.get(profile)) {
            for tab in ["Customize", "Camera", "Image", "Processing", "Mic"] {
                for panel in crate::panels::for_tab(p.model, tab) {
                    for field in &panel.fields {
                        let key = preference_key(tab, &panel.title, &field.label);
                        if let Some(
                            value @ (Preference::Number(_)
                            | Preference::Toggle(_)
                            | Preference::Choice(_)),
                        ) = prefs.get(&key)
                        {
                            fields.insert(key, value.clone());
                        }
                    }
                }
            }
            if let Some(value @ Preference::CameraViews(_)) = prefs.get(framing::KEY) {
                fields.insert(framing::KEY.into(), value.clone());
            }
        }
        let saved = profiles
            .and_then(|s| s.settings.get(profile))
            .and_then(|routes| routes.get(&p.pid))
            .into_iter()
            .flatten()
            .filter(|(key, _)| registered(p, key).is_some())
            .map(|(k, v)| (k.clone(), *v))
            .collect();
        let mut reconnect = BTreeMap::new();
        for (unit, device) in app.restore_settings() {
            if device.pid == p.pid
                && let Some(receipt) = device.profiles.get(profile)
            {
                let values: Values = receipt
                    .values
                    .iter()
                    .filter_map(|(key, target)| {
                        let Target::Setting(value) = target else {
                            return None;
                        };
                        registered(p, key).map(|_| (key.clone(), *value))
                    })
                    .collect();
                if !values.is_empty() {
                    reconnect.insert(unit.clone(), values);
                }
            }
        }
        let links = app
            .global_links()
            .iter()
            .filter(|l| {
                l.camera_view()
                    .is_some_and(|(_, a)| a.pid == p.pid && a.profile == profile)
            })
            .cloned()
            .collect();
        Self {
            pid: p.pid,
            profile: profile.into(),
            fields,
            saved,
            reconnect,
            links,
        }
    }
    fn empty(&self) -> bool {
        self.fields.is_empty()
            && self.saved.is_empty()
            && self.reconnect.is_empty()
            && self.links.is_empty()
    }

    fn show(&self, ui: &mut Ui, p: &Product) {
        ui.strong(format!("{} · {}", p.name, self.profile));
        if self.empty() {
            caption(ui, tr("No camera settings are saved in this profile."));
            return;
        }
        caption(
            ui,
            tr("Remove these local items? Camera and driver settings stay unchanged."),
        );
        for (key, field) in &self.fields {
            let name = key.split('\u{1f}').map(tr).collect::<Vec<_>>().join(" · ");
            let text = match field {
                Preference::Choice(choice) => tr(choice).to_owned(),
                Preference::Number(n) => n.to_string(),
                Preference::Toggle(on) => if *on { tr("On") } else { tr("Off") }.to_owned(),
                Preference::CameraViews(bank) => {
                    if let Some(active) = bank.saved_selection() {
                        ui.label(format!(
                            "{} · {} {active}",
                            tr("View Presets"),
                            tr("Preset")
                        ));
                    } else {
                        ui.label(tr("View Presets"));
                    }
                    for slot in 1..=5 {
                        if let Some([z, x, y]) = bank.saved(slot) {
                            ui.label(format!(
                                "{} {slot} · {:.2}× · {} {x}\" · {} {y}\"",
                                tr("Preset"),
                                f64::from(z) / 100.,
                                tr("Pan"),
                                tr("Tilt")
                            ));
                        }
                    }
                    continue;
                }
                _ => continue,
            };
            ui.label(format!("{name} · {text}"));
        }
        if !self.saved.is_empty() {
            ui.strong(tr("Profile"));
            show_values(ui, p, &self.saved);
        }
        for (index, values) in self.reconnect.values().enumerate() {
            ui.strong(format!(
                "{} · {}",
                tr("Restore profile settings on reconnect"),
                index + 1
            ));
            show_values(ui, p, values);
        }
        for link in &self.links {
            if let Some((key, action)) = link.camera_view() {
                ui.label(format!(
                    "{} · {} · {} {}",
                    tr("Shortcut"),
                    key.label(),
                    tr("Preset"),
                    action.slot
                ));
            }
        }
    }
}

fn show_values(ui: &mut Ui, p: &Product, values: &Values) {
    for (key, value) in values {
        if let Some(control) = registered(p, key) {
            if let Value::Picture(pic) = value {
                for (prop, dial) in pic.parts() {
                    ui.label(format!(
                        "{} · {} · {}",
                        tr(control.label()),
                        tr(prop.label()),
                        hardware::reading(p.pid, Control::Camera(prop), prop.value(dial))
                    ));
                }
            } else {
                ui.label(format!(
                    "{} · {}",
                    tr(control.label()),
                    hardware::reading(p.pid, control, *value)
                ));
            }
        }
    }
}

impl App {
    fn reset_camera_profile(&mut self, p: &Product, plan: Plan) -> bool {
        if self.load_error.is_some() {
            self.info("Resolve the local library error before saving");
            return false;
        }
        if !self.scene_ready()
            || !camera::known(p.pid)
            || plan.empty()
            || plan != Plan::collect(self, p)
        {
            self.info("Camera settings changed. Review the reset again.");
            return false;
        }
        let mut next = self.library.clone();
        if let Some(s) = next.products.get_mut(&p.model) {
            if let Some(prefs) = s.preferences.get_mut(&plan.profile) {
                prefs.retain(|k, _| !plan.fields.contains_key(k));
            }
            if let Some(values) = s
                .settings
                .get_mut(&plan.profile)
                .and_then(|r| r.get_mut(&p.pid))
            {
                values.retain(|k, _| !plan.saved.contains_key(k));
            }
        }
        // Never leave an armed desktop action that could reapply a reset
        // value. Do not silently reauthorize it if a library save fails.
        if !self.clear_camera_links(&plan.profile, &plan.links, &plan.reconnect) {
            return false;
        }
        if next != self.library && !self.update_library(next) {
            if !plan.links.is_empty() || !plan.reconnect.is_empty() {
                self.info("Desktop actions removed. The camera profile could not be saved.");
            }
            return false;
        }
        self.product.local.forget_profile(p.model, &plan.profile);
        self.hardware.forget_profile(p.model, &plan.profile);
        self.product.camera_defaults = State::default();
        self.saved_locally(p.pid, false);
        true
    }

    fn camera_editor_unit(&self, pid: u16) -> Option<Unit> {
        let h = &self.hardware;
        if !cfg!(any(windows, target_os = "linux"))
            || !camera::known(pid)
            || self.product.preview
            || self.catalog_preview(pid)
            || h.selected != Some(pid)
            || h.pending_read(pid)
            || !h.connected.contains(&pid)
            || h.radios.contains_key(&pid)
            || !h
                .readings
                .iter()
                .any(|(c, r, _)| matches!(c, Control::Camera(_)) && r.is_ok())
        {
            return None;
        }
        h.arrival(pid).filter(|u| {
            !u.bluetooth && u.pid == pid && !h.units.iter().any(|v| v.pid == pid && v != u)
        })
    }

    fn request_camera_defaults(&mut self, p: &Product) {
        if self.scene_ready()
            && let Some(unit) = self.camera_editor_unit(p.pid)
        {
            self.send(Job::CameraDefaults(unit));
            if self.pending.is_some() {
                self.product.camera_defaults.driver = Some(Report {
                    unit,
                    profile: selected(self, p).into(),
                    result: None,
                });
            }
        }
    }

    pub(in crate::ui) fn camera_defaults_received(
        &mut self,
        unit: Unit,
        result: Result<Vec<Preview>, String>,
    ) {
        if self.camera_editor_unit(unit.pid) == Some(unit)
            && let Some(mut report) = self.product.camera_defaults.driver.take()
        {
            if report.unit == unit
                && report.profile == selected(self, &PRODUCTS[&unit.pid])
                && report.result.is_none()
            {
                report.result = Some(result);
            }
            self.product.camera_defaults.driver = Some(report);
        }
    }

    fn driver_defaults(&mut self, ui: &mut Ui, p: &Product, section: &str) {
        let Some(unit) = self.camera_editor_unit(p.pid) else {
            return;
        };
        let ready = self.scene_ready();
        if primary(ui, tr("Read driver defaults"), ready) {
            self.request_camera_defaults(p);
        }
        let Some(report) = &self.product.camera_defaults.driver else {
            return;
        };
        if unit != report.unit || selected(self, p) != report.profile {
            return;
        }
        let items = match &report.result {
            None => {
                ui.spinner();
                return;
            }
            Some(Err(error)) => {
                caption(ui, notice(error));
                return;
            }
            Some(Ok(items)) => items,
        };
        let choices = || {
            items
                .iter()
                .filter(|d| d.control().tab_for(p.pid) == section)
        };
        if choices().next().is_none() {
            caption(ui, tr("No verified manual defaults on this tab."));
            return;
        }
        caption(
            ui,
            trf!(
                "Preview one driver value, then choose {0} on that control.",
                tr("Write preview to device")
            ),
        );
        for item in choices() {
            let field = item.field();
            let (before, after) = item.values();
            let label = |d| hardware::reading(p.pid, Control::Camera(field), field.value(d));
            ui.horizontal_wrapped(|ui| {
                ui.label(format!(
                    "{} · {} → {}",
                    tr(field.label()),
                    label(before),
                    label(after)
                ));
                if let Some((_, Ok(current), edit)) = self
                    .hardware
                    .readings
                    .iter_mut()
                    .find(|(c, _, _)| *c == item.control())
                {
                    let mut draft = *edit;
                    if ready
                        && item.stage(*current, &mut draft)
                        && small(ui, tr("Preview")).clicked()
                    {
                        *edit = draft;
                    }
                }
            });
        }
    }

    pub(super) fn camera_defaults(&mut self, ui: &mut Ui, p: &Product, section: &str) -> bool {
        let mut reset = false;
        CollapsingHeader::new(tr("Camera defaults"))
            .id_salt(("camera-defaults", p.pid, section))
            .show(ui, |ui| {
                caption(
                    ui,
                    tr("A factory reset is unavailable. No camera settings change during review."),
                );
                self.driver_defaults(ui, p, section);
                if command(ui, tr("Review camera profile reset")).clicked() {
                    self.product.camera_defaults.review = Some(Plan::collect(self, p));
                }
                if let Some(plan) = &self.product.camera_defaults.review {
                    plan.show(ui, p);
                    let has_items = !plan.empty();
                    if small(ui, tr("Cancel")).clicked() {
                        self.product.camera_defaults.review = None;
                    } else if has_items
                        && primary(ui, tr("Remove listed items"), self.scene_ready())
                        && let Some(plan) = self.product.camera_defaults.review.take()
                    {
                        reset = self.reset_camera_profile(p, plan);
                    }
                }
            });
        reset
    }
}

#[cfg(all(test, any(windows, target_os = "linux")))]
mod tests {
    use super::*;
    use crate::catalog::{
        camera::{Framing, Property, Views, shortcut::Action},
        restore,
    };
    use unsynapsed_engine::simulation::with_library_root;

    fn setup(app: &mut App, unit: Unit) {
        let p = &PRODUCTS[&unit.pid];
        let mut next = app.library.clone();
        let profiles = next.products.entry(p.model).or_default();
        profiles.entries.insert("Other".into(), Default::default());
        let mut links = Vec::new();
        for (i, name) in ["Default", "Other"].into_iter().enumerate() {
            let prefs = profiles.preferences.entry(name.into()).or_default();
            prefs.insert(
                preference_key("Camera", "Focus", "Auto Focus"),
                Preference::Toggle(false),
            );
            let frame = Framing::draft(p.pid).unwrap();
            Views::save(p.pid, prefs, frame);
            let action = Action::new(unit, name, Views::get(p.pid, Some(prefs)), 1).unwrap();
            links.push(
                serde_json::from_value(serde_json::json!({
                    "chord":{"usage":104+i,"mods":0},
                    "action":{"CameraView":action},
                    "enabled":true
                }))
                .unwrap(),
            );
            profiles
                .settings
                .entry(name.into())
                .or_default()
                .entry(p.pid)
                .or_default()
                .insert("Brightness".into(), Value::Camera(42));
        }
        assert!(app.update_library(next), "{}", app.msg);
        assert!(app.save_global_links(links), "{}", app.msg);
        app.save_restore_settings(|book| {
            for name in ["Default", "Other"] {
                let saved = restore::entry(book, unit, name.into(), None).unwrap();
                saved.paused = true;
                saved
                    .values
                    .insert("Brightness".into(), Target::Setting(Value::Camera(42)));
            }
        });
        assert!(
            app.restore_settings().contains_key(&unit.folder()),
            "{}",
            app.msg
        );
    }

    #[test]
    fn review_covers_only_the_selected_profile_and_revokes_permissions_before_removing_values() {
        let dir = tempfile::tempdir().unwrap();
        with_library_root(dir.path(), || {
            let ctx = Context::default();
            let mut app = Box::new(App::workspace(&ctx));
            app.test_desktop(&dir);
            let (worker, script) = Worker::scripted();
            app.worker = worker;
            let unit = Unit::new(0xe08, b"test", 4);
            let p = &PRODUCTS[&unit.pid];
            setup(&mut app, unit);
            let plan = Plan::collect(&app, p);
            assert_eq!(
                (
                    plan.fields.len(),
                    plan.saved.len(),
                    plan.links.len(),
                    plan.reconnect.len()
                ),
                (2, 1, 1, 1)
            );
            crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| plan.show(ui, p));
            let mut next = app.library.clone();
            next.products.get_mut(&p.model).unwrap().selected = "Other".into();
            assert!(app.update_library(next));
            assert!(!app.reset_camera_profile(p, plan));
            assert_eq!(app.global_links().len(), 2);
            let plan = Plan::collect(&app, p);
            let mut next = app.library.clone();
            next.products
                .get_mut(&p.model)
                .unwrap()
                .settings
                .get_mut("Other")
                .unwrap()
                .get_mut(&p.pid)
                .unwrap()
                .insert("Brightness".into(), Value::Camera(32));
            assert!(app.update_library(next));
            assert!(!app.reset_camera_profile(p, plan));
            assert_eq!(app.global_links().len(), 2);
            let plan = Plan::collect(&app, p);
            assert!(app.reset_camera_profile(p, plan), "{}", app.msg);
            assert!(Plan::collect(&app, p).empty());
            assert_eq!(app.global_links().len(), 1);
            assert_eq!(
                app.global_links()[0].camera_view().unwrap().1.profile,
                "Default"
            );
            let remaining = &app.restore_settings()[&unit.folder()].profiles;
            assert!(remaining["Other"].paused);
            assert!(remaining["Other"].values.is_empty());
            assert!(remaining["Default"].values.contains_key("Brightness"));
            let library = &app.library.products[&p.model];
            assert_eq!(
                library.settings["Default"][&p.pid]["Brightness"],
                Value::Camera(42)
            );
            assert_eq!(library.preferences["Default"].len(), 2);
            assert!(script.next_request().is_none());
        });
    }

    #[test]
    fn desktop_save_conflict_cannot_remove_profile_values_or_reapply_them() {
        let dir = tempfile::tempdir().unwrap();
        with_library_root(dir.path(), || {
            let mut app = Box::new(App::workspace(&Context::default()));
            app.test_desktop(&dir);
            let (worker, script) = Worker::scripted();
            app.worker = worker;
            let unit = Unit::new(0xe08, b"test", 4);
            let p = &PRODUCTS[&unit.pid];
            setup(&mut app, unit);
            let plan = Plan::collect(&app, p);
            let before = app.library.clone();
            app.load_error = Some("invalid".into());
            assert!(!app.reset_camera_profile(p, Plan::collect(&app, p)));
            assert_eq!(app.global_links().len(), 2);
            app.load_error = None;
            std::fs::write(dir.path().join("desktop.json"), "{").unwrap();
            assert!(!app.reset_camera_profile(p, plan));
            assert_eq!(app.global_links().len(), 2);
            assert_eq!(before, app.library);
            assert!(script.next_request().is_none());
        });
    }

    #[test]
    fn read_driver_defaults_is_explicit_and_replug_discards_the_reply() {
        let dir = tempfile::tempdir().unwrap();
        with_library_root(dir.path(), || {
            let mut app = Box::new(App::workspace(&Context::default()));
            app.test_desktop(&dir);
            let (worker, script) = Worker::scripted();
            app.worker = worker;
            let unit = Unit::new(0xe03, b"test", 4);
            let p = &PRODUCTS[&unit.pid];
            let control = Control::Camera(Property::Brightness);
            let value = Value::Camera(42);
            app.hardware.selected = Some(p.pid);
            app.hardware.connected = vec![p.pid];
            app.hardware.arrivals.insert(p.pid, unit);
            app.hardware
                .readings
                .push((control, Ok(value), Some(value)));
            app.product.preview = true;
            app.request_camera_defaults(p);
            assert!(script.next_request().is_none());
            app.product.preview = false;
            app.request_camera_defaults(p);
            let Some((id, Job::CameraDefaults(u), arrival)) = script.next_request() else {
                panic!("expected exactly one manual request")
            };
            assert_eq!((u, arrival), (unit, Some(unit)));
            app.hardware
                .arrivals
                .insert(p.pid, Unit::new(p.pid, b"test", 5));
            script.deliver(Some(id), Reply::CameraDefaults(unit, Ok(vec![])));
            app.replies();
            assert!(
                app.product
                    .camera_defaults
                    .driver
                    .as_ref()
                    .is_none_or(|r| r.result.is_none())
            );
            assert_eq!(app.hardware.readings[0], (control, Ok(value), Some(value)));
            assert!(script.next_request().is_none());
        });
    }
}
