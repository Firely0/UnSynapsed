//! Two named local curves per linked title and product. Editing or
//! exchanging a curve is a draft operation until Save and use.
use super::*;
use crate::catalog::levels::surround::spatial;
use audio::{Curves, Profiles, Style};

#[derive(Clone)]
struct Edit {
    baseline: Option<Curves>,
    pair: Curves,
    tab: Style,
    text: String,
    invalid: bool,
}

impl Edit {
    fn new(set: &Profiles) -> Self {
        Self {
            baseline: set.curves().cloned(),
            pair: set.curves().cloned().unwrap_or_default(),
            tab: match set.get(audio::Output) {
                Some(Mode::Competitive | Mode::Title(Style::Competitive)) => Style::Competitive,
                _ => Style::Immersive,
            },
            text: String::new(),
            invalid: false,
        }
    }
    fn load(&mut self) {
        self.invalid = match Curves::import(&self.text) {
            Some(pair) => {
                self.pair = pair;
                false
            }
            None => true,
        };
    }
    fn editor(&mut self, ui: &mut Ui, set: &Profiles) -> bool {
        ui.label(tr("Name"));
        ui.add(
            TextEdit::singleline(&mut self.pair.name)
                .char_limit(Curves::NAME_LIMIT)
                .desired_width(ui.available_width()),
        );
        let valid = self.pair.valid();
        if !valid && !self.pair.name.is_empty() {
            caption(ui, tr("Invalid name"));
        }
        ui.horizontal_wrapped(|ui| {
            for style in Style::ALL {
                ui.selectable_value(&mut self.tab, style, tr(style.label()));
            }
        });
        for (i, (band, label)) in self
            .pair
            .bands_mut(self.tab)
            .iter_mut()
            .zip([
                "31 Hz", "63 Hz", "125 Hz", "250 Hz", "500 Hz", "1 kHz", "2 kHz", "4 kHz", "8 kHz",
                "16 kHz",
            ])
            .enumerate()
        {
            ui.push_id((self.tab as u8, i), |ui| {
                ui.spacing_mut().slider_width = (ui.available_width() - 155.).clamp(75., 295.);
                ui.add(numeric_slider(band, -12..=12, |field| {
                    field.suffix(" dB").text(label)
                }));
            });
        }
        caption(
            ui,
            tr(
                "Save both curves, then compare them in Audio Output. Levels use the same stereo reference. Actual tracks vary.",
            ),
        );
        let mut save = false;
        ui.horizontal_wrapped(|ui| {
            let changed = self.baseline.as_ref() != Some(&self.pair)
                || set.get(audio::Output) != Some(&Mode::Title(self.tab));
            save = ui
                .add_enabled(
                    valid && changed,
                    Button::new(trf!("Save and use {0}", tr(self.tab.label()))),
                )
                .clicked();
            if command(ui, tr("Discard")).clicked() {
                *self = Self::new(set);
            }
        });
        let label = format!("{} / {} · JSON", tr("Import"), tr("Export"));
        ui.collapsing(label, |ui| self.transfer(ui, valid));
        save
    }

    fn transfer(&mut self, ui: &mut Ui, valid: bool) {
        caption(
            ui,
            tr(
                "Export includes the curve name and both sets of gains. Import replaces only this draft.",
            ),
        );
        ui.add(
            TextEdit::multiline(&mut self.text)
                .desired_rows(3)
                .char_limit(Curves::TEXT_LIMIT + 1)
                .desired_width(ui.available_width()),
        );
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(!self.text.trim().is_empty(), Button::new(tr("Import")))
                .clicked()
            {
                self.load();
            }
            if ui.add_enabled(valid, Button::new(tr("Export"))).clicked()
                && let Some(text) = self.pair.export()
            {
                self.text = text;
                self.invalid = false;
            }
            if ui
                .add_enabled(!self.text.is_empty(), Button::new(tr("Copy")))
                .clicked()
            {
                ui.ctx().copy_text(self.text.clone());
            }
        });
        if self.invalid {
            caption(
                ui,
                tr("Check the title EQ format, name and ten gains per curve."),
            );
        }
    }
}

type Link<'a> = (&'a str, &'a String, &'a Mode, &'a Profiles);
pub(super) fn show(
    ui: &mut Ui,
    p: &Product,
    links: &[Link<'_>],
    active: Option<&String>,
) -> Option<(String, Curves, Style)> {
    let mut save = None;
    ui.push_id(("title-eq", p.model), |ui| {
        ui.collapsing(tr("Title EQ"), |ui| {
            let (_, name, mode, set) = select(ui, links, active);
            let key = ui.id().with(name);
            let mut edit = ui
                .data(|d| d.get_temp::<Edit>(key))
                .filter(|e| e.baseline.as_ref() == set.curves())
                .unwrap_or_else(|| Edit::new(set));
            detail(ui, p, mode);
            ui.push_id(key, |ui| {
                if edit.editor(ui, set) {
                    save = Some((name.clone(), edit.pair.clone(), edit.tab));
                }
            });
            ui.data_mut(|d| d.insert_temp(key, edit));
        });
    });
    save
}

fn select<'a>(ui: &mut Ui, links: &[Link<'a>], active: Option<&String>) -> Link<'a> {
    let id = ui.id().with("selection");
    let saved = ui.data(|d| d.get_temp::<String>(id));
    let mut current = links
        .iter()
        .position(|&(_, k, ..)| Some(k) == saved.as_ref())
        .or_else(|| links.iter().position(|&(_, k, ..)| Some(k) == active))
        .unwrap_or(0);
    ComboBox::from_id_salt("title")
        .width(ui.available_width())
        .truncate()
        .selected_text(links[current].0)
        .show_ui(ui, |ui| {
            for (index, &(title, key, ..)) in links.iter().enumerate() {
                ui.selectable_value(&mut current, index, title)
                    .on_hover_text(key);
            }
        });
    ui.data_mut(|d| d.insert_temp(id, links[current].1.clone()));
    links[current]
}

fn detail(ui: &mut Ui, p: &Product, mode: &Mode) {
    if !spatial::supported(p.pid) {
        caption(ui, tr("These curves use stereo EQ on this device."));
    } else if !matches!(mode, Mode::Title(_)) {
        caption(
            ui,
            tr(
                "No title EQ is active for this link. Immersive and Competitive use generic tuning.",
            ),
        );
    }
    if crate::catalog::levels::surround::blade::supported(p.pid) {
        caption(
            ui,
            tr("Blade speakers start at 250 Hz. The three lower bands apply to headphones."),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translated_editor_keeps_the_user_curve_name() {
        let ctx = Context::default();
        let mut set = Profiles::default();
        set.set(audio::Output, Some(Mode::Current));
        let pair = Curves {
            name: "Save".into(),
            ..Default::default()
        };
        assert!(set.select_curves(pair, Style::Immersive));
        let mut edit = Edit::new(&set);
        for &language in Language::ALL {
            language.activate();
            configure_fonts(&ctx);
            let frame = crate::ui::offscreen_frame(&ctx, Default::default(), |ui| {
                ui.set_width(300.);
                assert!(!edit.editor(ui, &set));
            });
            for expected in ["Save", tr("Name"), tr("Immersive"), tr("Competitive")] {
                assert!(
                    frame
                        .shapes
                        .iter()
                        .any(|s| matches!(&s.shape,Shape::Text(t) if t.galley.text()==expected)),
                    "{language:?} {expected}"
                );
            }
            if language == Language::Japanese {
                assert_eq!(tr("Title EQ"), "タイトル別 EQ");
            }
        }
        Language::English.activate();
    }
    #[test]
    fn title_editor_keeps_imports_in_the_draft_and_bad_text_keeps_both_curves() {
        let original = Curves {
            name: "Horizon".into(),
            immersive: [1; 10],
            competitive: [-1; 10],
        };
        let other = Curves {
            name: "Studio".into(),
            immersive: [2; 10],
            competitive: [-2; 10],
        };
        let mut set = Profiles::default();
        set.set(audio::Output, Some(Mode::Current));
        assert!(set.select_curves(original.clone(), Style::Competitive));
        let mut edit = Edit::new(&set);
        assert_eq!(edit.tab, Style::Competitive);
        edit.text = other.export().unwrap();
        edit.load();
        assert_eq!(edit.pair, other);
        assert_eq!(set.curves(), Some(&original));
        edit.text = "wrong".into();
        edit.load();
        assert!(edit.invalid);
        assert_eq!(edit.pair, other);
        assert_eq!(Edit::new(&set).pair, original);
        let ctx = Context::default();
        for width in [265., 490.] {
            let frame = crate::ui::offscreen_frame(&ctx, Default::default(), |ui| {
                ui.set_width(width);
                assert!(!edit.editor(ui, &set));
            });
            assert!(!frame.shapes.is_empty());
        }
        assert_eq!(set.curves(), Some(&original));
    }
}
