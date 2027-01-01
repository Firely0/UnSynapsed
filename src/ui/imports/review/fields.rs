//! Display the import worker's field review without decoding source files or
//! recomputing settings during a frame. Identifiers are copied as written.

use super::*;
use crate::ui::games::device_name;
use synapse::profiles::{FieldReview, ProfileReview};

#[derive(Default)]
pub(in crate::ui) struct Panel {
    pub review: FieldReview,
    search: String,
    omissions: bool,
    page: usize,
}

fn omitted(row: &ProfileReview) -> bool {
    row.destination.is_none()
        || row.skipped > 0
        || !row.unsupported.is_empty()
        || !row.incomplete.is_empty()
        || row.unexamined > 0
        || row.inactive.iter().any(|key| !row.converted.contains(key))
}

fn matches(row: &ProfileReview, term: &str) -> bool {
    term.is_empty()
        || row.name.to_lowercase().contains(term)
        || row
            .destination
            .as_ref()
            .is_some_and(|s| s.to_lowercase().contains(term))
        || device_name(row.model).to_lowercase().contains(term)
        || format!("{:04x}", row.model).contains(term)
        || row
            .converted
            .iter()
            .chain(&row.unsupported)
            .chain(&row.incomplete)
            .chain(&row.inactive)
            .any(|key| key.to_ascii_lowercase().contains(term))
}

fn details(ui: &mut Ui, row: &ProfileReview) {
    let name = match &row.destination {
        Some(local) if local != &row.name => format!("{} → {local}", row.name),
        _ => row.name.clone(),
    };
    ui.strong(format!(
        "{} · {:04X} · {name}",
        device_name(row.model),
        row.model
    ));
    if row.destination.is_none() {
        ui.colored_label(ui.visuals().warn_fg_color, tr("Skipped"));
    }
    caption(
        ui,
        trf!(
            "Assignments · {0} converted · {1} skipped",
            row.assignments,
            row.skipped
        ),
    );
    if row.unexamined > 0 {
        ui.colored_label(
            ui.visuals().warn_fg_color,
            trf!("{0} fields not reviewed", row.unexamined),
        );
    } else if row.converted.is_empty() {
        caption(ui, tr("No settings converted."));
    }
    for (label, fields) in [
        (tr("Incomplete or invalid"), &row.incomplete),
        (tr("Unsupported or unchanged"), &row.unsupported),
        (tr("Disabled or superseded"), &row.inactive),
        (tr("Converted fields"), &row.converted),
    ] {
        if !fields.is_empty() {
            ui.label(label);
            ui.add(
                Label::new(RichText::new(fields.join(" · ")).monospace())
                    .selectable(true)
                    .wrap(),
            );
        }
    }
}

impl Panel {
    fn profiles(&self) -> Vec<usize> {
        let term = self.search.trim().to_lowercase();
        self.review
            .profiles
            .iter()
            .enumerate()
            .filter_map(|(i, row)| {
                ((!self.omissions || omitted(row)) && matches(row, &term)).then_some(i)
            })
            .collect()
    }

    pub(in crate::ui) fn show(&mut self, ui: &mut Ui) {
        let count = self.review.profiles.len();
        if count == 0 {
            return;
        }
        CollapsingHeader::new(trf!("Synapse import details · {0}", count))
            .id_salt("synapse_fields")
            .default_open(count == 1)
            .show(ui, |ui| {
                caption(ui,tr("A converted group supplied at least one setting. Disabled values may still be saved."));
                if self.review.omitted > 0 {
                    ui.colored_label(ui.visuals().warn_fg_color,
                        trf!("{0} profiles not reviewed",self.review.omitted));
                }
                if count>1 {
                    let search=ui.add(TextEdit::singleline(&mut self.search)
                        .hint_text(tr("Find a profile, device or field")).desired_width(f32::INFINITY));
                    if ui.checkbox(&mut self.omissions,tr("Show omissions only")).changed() || search.changed() {
                        self.page=0;
                    }
                } else {
                    self.search.clear();
                    self.omissions=false;
                }
                let profiles=self.profiles();
                let n=profiles.len();
                if n==0 {
                    caption(ui,tr("No matching profiles."));
                    return;
                }
                self.page=self.page.min(n-1);
                if n>1 {
                    ui.horizontal_wrapped(|ui| {
                        if ui.add_enabled(self.page>0, Button::new(tr("Previous"))).clicked() {
                            self.page-=1;
                        }
                        ui.label(trf!("{0} of {1} profiles",self.page+1,n));
                        if ui.add_enabled(self.page+1<n,Button::new(tr("Next"))).clicked() {
                            self.page+=1;
                        }
                    });
                }
                details(ui,&self.review.profiles[profiles[self.page]]);
            });
        ui.separator();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::offscreen_frame;
    use serde_json::json;
    use synapse::profiles::fixtures;

    fn change() -> Result<Change> {
        let source = fixtures::installed(
            vec![
                json!({"path":"/account/devices/204/profiles/","common":{"itemsMap":{"a":true}}}),
                fixtures::doc(
                    "/account/devices/204/profiles/a",
                    json!({
                        "guid":"a","name":"Settings","pollingRate":500,"brightness":{"isEnabled":false,"value":44},
                        "inGamePollingRate":{"state":0,"wired":1000,"wireless":333},
                        "sleepModeInSeconds":420,"futureField":"Private value"
                    }),
                ),
            ],
            vec![],
            vec![],
        );
        Change::read(
            Library::default().into(),
            route(WIRED).model,
            Data::Database {
                snapshot: source,
                product: Some(0xcc),
                profiles: true,
                macros: false,
            },
            None,
        )
    }

    #[test]
    fn field_search_and_omissions_filter_never_change_the_selection() -> Result<()> {
        let mut c = change()?;
        let before = c.after.clone();
        let panel = &mut c.fields;
        panel.review.profiles.push(ProfileReview {
            name: "Equal".into(),
            destination: Some("Equal".into()),
            model: 0xcc,
            converted: vec!["brightness.value".into()],
            ..Default::default()
        });
        assert_eq!(panel.profiles(), [0, 1]);
        panel.omissions = true;
        assert_eq!(panel.profiles(), [0]);
        for term in [
            "Settings",
            "00CC",
            "inGAME",
            "FUTURE",
            "sleepMode",
            "UnsupportedName",
        ] {
            panel.search = term.into();
            assert_eq!(
                panel.profiles().len(),
                usize::from(term != "UnsupportedName")
            );
        }
        assert_eq!(c.after.products, before.products);
        assert!(c.can_save());
        Ok(())
    }

    #[test]
    fn compact_review_shows_verbatim_source_fields_without_raw_values() -> Result<()> {
        let mut c = change()?;
        let ctx = Context::default();
        let mut frame = || {
            offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(rect(Pos2::ZERO, 0., 0., 350., 1800.)),
                    ..Default::default()
                },
                |ui| c.show(ui),
            )
        };
        frame();
        let output = frame();
        let text = output
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                Shape::Text(t) => Some(t.galley.text()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
        for label in [
            "inGamePollingRate.wireless",
            "futureField",
            tr("Converted fields"),
            tr("Disabled or superseded"),
            tr("Incomplete or invalid"),
            tr("Unsupported or unchanged"),
        ] {
            assert!(text.contains(label), "{label} missing from {text}");
        }
        assert!(!text.contains("Private value"));
        assert!(c.can_save());
        Ok(())
    }
}
