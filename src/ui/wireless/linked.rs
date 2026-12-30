//! One reviewed change across explicitly selected Key Lights. The
//! selection is temporary and is never applied to Aether or future edits.
use super::*;

#[derive(Default)]
pub(super) struct Links {
    group: Option<(Light, Vec<Light>)>,
    pending: Option<Light>,
    review: Option<wifi::KeyReview>,
    results: wifi::KeyResults,
}

fn describe(setting: Setting) -> String {
    match setting {
        Setting::Temperature(n) => format!("{} · {n} K", tr("Temperature")),
        Setting::White(n) => format!("{} · {n}%", tr("White")),
        Setting::Chroma(n) => format!("Chroma · {n}%"),
        Setting::Effect(_, value) => notice(value.display()).to_string(),
        Setting::Power(_) | Setting::ColorMode(_) => tr("No change").to_string(),
    }
}

impl Links {
    fn current(&self, source: Light) -> bool {
        self.group
            .as_ref()
            .is_some_and(|(first, _)| *first == source)
            || self.pending == Some(source)
            || self
                .review
                .as_ref()
                .and_then(|v| v.items().first())
                .is_some_and(|(l, _)| *l == source)
            || self.results.first().is_some_and(|(l, _)| *l == source)
    }

    pub(super) fn route(&mut self, lights: &wifi::Lights, job: Request) -> anyhow::Result<Request> {
        if let Request::ApplyKeys(review) = job {
            anyhow::ensure!(
                review.ready() > 0 && review.items().iter().all(|(l, _)| lights.contains(l)),
                "Read lighting again before making this change."
            );
            return Ok(Request::ApplyKeys(review));
        }
        if let Request::Apply(light, change) = job {
            anyhow::ensure!(
                self.pending.is_none() && self.review.is_none() && self.results.is_empty(),
                "Read lighting again before making this change."
            );
            if let Some((source, others)) = &self.group {
                anyhow::ensure!(
                    light == *source
                        && lights.contains(source)
                        && others.iter().all(|l| lights.contains(l)),
                    "Read lighting again before making this change."
                );
                let plan = wifi::KeyPlan::new(light, others, change)?;
                self.pending = Some(light);
                self.group = None;
                return Ok(Request::ReviewKeys(plan));
            }
        }
        *self = Self::default();
        Ok(job)
    }

    pub(super) fn close(&mut self) {
        self.group = None;
        self.pending = None;
        self.review = None;
    }

    fn results(&mut self, ui: &mut Ui, lights: &wifi::Lights) {
        heading(ui, tr("Linked Key Lights"));
        for (l, r) in &self.results {
            ui.label(RichText::new(lights.title(*l)).strong());
            match r {
                Ok(true) => caption(ui, tr("Change verified on the light.")),
                Ok(false) => caption(ui, tr("No change")),
                Err(e) => caption(ui, notice(e)),
            }
        }
        if command(ui, tr("Close")).clicked() {
            self.results.clear();
        }
    }

    fn review(&mut self, ui: &mut Ui, lights: &wifi::Lights, job: &mut Option<Request>) {
        let Some(review) = self.review.as_ref() else {
            return;
        };
        heading(ui, tr("Linked Key Lights"));
        caption(
            ui,
            tr(
                "Only the listed changes will be sent. Busy lights and changed settings will be skipped.",
            ),
        );
        let mut current = true;
        for &(light, ref row) in review.items() {
            current &= lights.contains(&light);
            ui.label(RichText::new(lights.title(light)).strong());
            match row {
                Ok(change) if change.changed() => {
                    let before = change.before().map(describe).unwrap_or_default();
                    caption(ui, format!("{before} → {}", describe(change.next())));
                }
                Ok(_) => caption(ui, tr("No change")),
                Err(e) => caption(ui, format!("{} · {}", tr("Skipped"), notice(e))),
            }
        }
        let count = review.ready();
        let mut approve = false;
        let mut cancel = false;
        ui.horizontal_wrapped(|ui| {
            approve = primary(
                ui,
                &trf!("Apply linked changes · {0}", count),
                current && count > 0 && job.is_none(),
            );
            cancel = command(ui, tr("Cancel")).clicked();
        });
        if cancel {
            self.review = None;
        } else if approve {
            *job = self.review.take().map(Request::ApplyKeys);
        }
    }

    fn select(&mut self, ui: &mut Ui, lights: &wifi::Lights, source: Light) -> bool {
        let mut linked = self.group.is_some();
        if ui
            .checkbox(&mut linked, tr("Link Key Lights for one change"))
            .changed()
        {
            self.group = linked.then(|| (source, Vec::new()));
        }
        let Some((first, others)) = &mut self.group else {
            return true;
        };
        caption(ui, tr("Select 2 to 11 different Key Lights."));
        let mut included = true;
        ui.add_enabled(false, Checkbox::new(&mut included, lights.title(*first)));
        for &l in lights
            .iter()
            .filter(|l| l.pid == wifi::KEY_LIGHT && **l != *first)
        {
            let mut on = others.contains(&l);
            if ui
                .push_id((l.key(), l.ip), |ui| {
                    ui.add_enabled(
                        on || others.len() + 1 < wifi::MAX_LINKED,
                        Checkbox::new(&mut on, lights.title(l)),
                    )
                    .changed()
                })
                .inner
            {
                if on {
                    others.push(l);
                } else {
                    others.retain(|&v| v != l);
                }
            }
        }
        !others.is_empty()
    }
}

impl WifiDialog {
    pub(super) fn reviewed_keys(&mut self, review: wifi::KeyReview) {
        let source = self.links.pending.take();
        self.message.clear();
        if source.is_some()
            && source == self.selected
            && review
                .items()
                .first()
                .is_some_and(|(l, _)| Some(*l) == source)
        {
            self.links.review = Some(review);
        }
    }
    pub(super) fn applied_keys(&mut self, results: wifi::KeyResults) {
        self.preview = None;
        self.controls = None;
        self.message = "Read settings to check the light.".into();
        self.links = Links {
            results,
            ..Default::default()
        };
    }
    pub(super) fn has_links(&self, source: Light) -> bool {
        source.pid == wifi::KEY_LIGHT
            && (self.links.current(source)
                || self
                    .controls
                    .as_ref()
                    .is_some_and(|c| c.key_access == wifi::KeyAccess::Free)
                    && self
                        .lights
                        .iter()
                        .any(|l| l.pid == wifi::KEY_LIGHT && *l != source))
    }
    pub(super) fn linked_keys(
        &mut self,
        ui: &mut Ui,
        source: Light,
        job: &mut Option<Request>,
    ) -> bool {
        if !self.has_links(source) {
            return true;
        }
        if !self.links.current(source) {
            self.links = Default::default();
        }
        let ready = ui
            .push_id(("linked-keys", source.key(), source.ip), |ui| {
                if !self.links.results.is_empty() {
                    self.links.results(ui, &self.lights);
                } else if self.links.review.is_some() {
                    self.links.review(ui, &self.lights, job);
                } else if self.links.pending.is_none() {
                    return self.links.select(ui, &self.lights, source);
                }
                false
            })
            .inner;
        if !ready {
            self.preview = None;
        }
        ready
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source() -> (WifiDialog, Light, Light) {
        let mut dialog = WifiDialog::default();
        let a: Light =
            serde_json::from_str(r#"{"pid":780,"ip":"192.168.8.11","mac":[2,3,4,5,6,7]}"#).unwrap();
        let b: Light =
            serde_json::from_str(r#"{"pid":780,"ip":"192.168.8.12","mac":[2,3,4,5,6,8]}"#).unwrap();
        for (l, name) in [(a, "Front"), (b, "Back")] {
            dialog.lights.remember(l);
            dialog.lights.rename(l, name).unwrap();
        }
        dialog.controls = Some(Controls {
            key_access: wifi::KeyAccess::Free,
            ..Default::default()
        });
        dialog.selected = Some(a);
        (dialog, a, b)
    }

    #[test]
    fn linked_edits_only_stage_a_review_and_cannot_follow_a_different_light() {
        let (mut dialog, a, b) = source();
        let job = || Request::Apply(a, Setting::White(65));
        let links = &mut dialog.links;
        assert!(matches!(
            links.route(&dialog.lights, job()),
            Ok(Request::Apply(..))
        ));
        links.group = Some((a, vec![]));
        assert!(links.route(&dialog.lights, job()).is_err());
        links.group = Some((a, vec![b]));
        assert!(
            links
                .route(&dialog.lights, Request::Apply(b, Setting::White(65)))
                .is_err()
        );
        assert!(matches!(
            links.route(&dialog.lights, job()),
            Ok(Request::ReviewKeys(_))
        ));
        assert!(links.route(&dialog.lights, job()).is_err());
        links.close();
        links.group = Some((a, vec![b]));
        dialog.lights.forget(b);
        assert!(links.route(&dialog.lights, job()).is_err());
        assert!(matches!(
            links.route(&dialog.lights, Request::Read(a)),
            Ok(Request::Read(_))
        ));
        assert!(links.group.is_none());
        assert!(dialog.pending.is_none());
    }

    #[test]
    fn linked_changes_and_partial_results_identify_each_private_name_without_requesting_network_access()
     {
        let ctx = Context::default();
        let previous = Language::current();
        for &lang in Language::ALL {
            lang.activate();
            crate::ui::configure_fonts(&ctx);
            let (mut dialog, a, b) = source();
            dialog.links.group = Some((a, vec![b]));
            for result in [false, true] {
                if result {
                    dialog.applied_keys(vec![
                        (a, Ok(true)),
                        (
                            b,
                            Err("Lighting changed on the lamp. Refresh before editing.".into()),
                        ),
                    ]);
                }
                let mut job = None;
                let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                    ui.set_width(295.);
                    assert_eq!(dialog.linked_keys(ui, a, &mut job), !result);
                });
                assert!(job.is_none() && dialog.pending.is_none());
                for l in [a, b] {
                    let title = dialog.lights.title(l);
                    assert!(
                        frame
                            .shapes
                            .iter()
                            .any(|s| matches!(&s.shape, Shape::Text(t) if t.galley.text()==title)),
                        "{lang:?} {title}"
                    );
                }
            }
        }
        previous.activate();
    }
}
