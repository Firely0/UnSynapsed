use super::*;
use crate::studio::{Kind, Layer};
use crate::wifi::scenes::{Review, Scenes, Show};
use serde::{Deserialize, Serialize};

#[derive(PartialEq, Eq, Clone, Serialize, Deserialize)]
enum Scene {
    Effect(Kind),
    Studio(String),
    Unavailable,
}

impl Scene {
    fn retarget(&mut self, old: &str, new: Option<&str>) {
        if matches!(self, Self::Studio(name) if name == old) {
            *self = new.map_or(Self::Unavailable, |name| Self::Studio(name.to_owned()));
        }
    }
    fn label(&self) -> &str {
        match self {
            Self::Effect(kind) => tr(kind.label()),
            Self::Studio(name) => name,
            Self::Unavailable => tr("Choose an effect"),
        }
    }
    fn review<'a>(&self, saved: &'a BTreeMap<String, Timeline>) -> Option<Review<'a>> {
        let Self::Studio(name) = self else {
            return None;
        };
        Review::new(saved.get(name)?)
    }

    fn prepare(
        &self,
        color: [u8; 3],
        saved: &BTreeMap<String, Timeline>,
        scenes: &mut Scenes,
        reviewed: bool,
    ) -> anyhow::Result<Show> {
        match self {
            Self::Unavailable => anyhow::bail!("Choose an available effect."),
            Self::Effect(kind) => {
                let mut layer = Layer::new(*kind, 4000);
                if *kind == Kind::Static {
                    layer.stops = BTreeMap::from([(0, color), (1000, color)]);
                }
                Show::temporary(&Timeline {
                    layers: vec![layer],
                    level: 100,
                    ..Default::default()
                })
            }
            Self::Studio(name) => {
                if reviewed && let Some(review) = self.review(saved) {
                    return Ok(scenes.reviewed(name, review));
                }
                let timeline = saved
                    .get(name)
                    .ok_or_else(|| anyhow::anyhow!("Choose an available effect."))?;
                scenes.play(name, timeline)
            }
        }
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Preset {
    level: u8,
    color: [u8; 3],
    scene: Scene,
}
impl Default for Preset {
    fn default() -> Self {
        Self {
            level: 50,
            color: [63, 232, 30],
            scene: Scene::Effect(Kind::Wave),
        }
    }
}

// Store only user choices. Bridge addresses, authorizations, channel
// layouts, ownership and running sessions must never be restored here.
#[derive(Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct BridgeChoices {
    selected: String,
    areas: BTreeMap<String, Preset>,
}
#[derive(Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::ui) struct HueSettings(BTreeMap<String, BridgeChoices>);
impl HueSettings {
    pub(in crate::ui) fn uses_scene(&self, name: &str) -> bool {
        self.0
            .values()
            .flat_map(|bridge| bridge.areas.values())
            .any(|preset| matches!(&preset.scene, Scene::Studio(n) if n == name))
    }

    pub(in crate::ui) fn retarget(&mut self, old: &str, new: Option<&str>) {
        for bridge in self.0.values_mut() {
            for preset in bridge.areas.values_mut() {
                preset.scene.retarget(old, new);
            }
        }
    }
    pub(in crate::ui) fn empty(&self) -> bool {
        self.0.is_empty()
    }
    fn preset(&self, bridge: &str, area: &str) -> Preset {
        self.0
            .get(bridge)
            .and_then(|b| b.areas.get(area))
            .filter(|p| p.level <= 100 && p.scene != Scene::Effect(Kind::Battery))
            .cloned()
            .unwrap_or_default()
    }
    fn save(&mut self, bridge: &str, area: &str, preset: &Preset) {
        let entry = self.0.entry(bridge.to_owned()).or_default();
        entry.selected = area.to_owned();
        entry.areas.insert(area.to_owned(), preset.clone());
    }
    fn selection<'a>(
        &self,
        bridge: &str,
        current: Option<&str>,
        available: impl Iterator<Item = &'a str> + Clone,
    ) -> Option<String> {
        let saved = self.0.get(bridge).map(|b| b.selected.as_str());
        let mut ids = available.clone();
        let first = ids.next();
        current
            .into_iter()
            .chain(saved)
            .find(|&id| available.clone().any(|a| a == id))
            .or_else(|| first.filter(|_| ids.next().is_none()))
            .map(str::to_owned)
    }
}

impl HueDialog {
    pub(in crate::ui) fn retarget_scene(&mut self, old: &str, new: Option<&str>) {
        self.presets.retarget(old, new);
        self.entertainment.preset.scene.retarget(old, new);
    }
}

#[derive(Default)]
pub(super) struct Entertainment {
    areas: Vec<Area>,
    selected: Option<String>,
    loaded: bool,
    preset: Preset,
    pub session: Option<Session>,
}
impl Entertainment {
    pub fn update(&mut self, areas: Vec<Area>, bridge: &str, book: &HueSettings) {
        let selected = book.selection(
            bridge,
            self.selected.as_deref(),
            areas.iter().map(|a| a.id.as_str()),
        );
        if self.selected != selected {
            self.preset = selected
                .as_ref()
                .map(|id| book.preset(bridge, id))
                .unwrap_or_default();
            self.selected = selected;
        }
        self.areas = areas;
        self.loaded = true;
    }
}
impl Preset {
    fn copy_brightness(&mut self, ui: &mut Ui, profiles: Option<&Profiles>) {
        let mut levels = imported::levels(profiles).peekable();
        if levels.peek().is_none() {
            return;
        }
        ComboBox::from_id_salt("hue-import-level")
            .selected_text(tr("Copy profile brightness"))
            .width(ui.available_width().min(320.))
            .truncate()
            .show_ui(ui, |ui| {
                for (name, level) in levels {
                    if ui
                        .selectable_label(false, level_label(name, level))
                        .clicked()
                    {
                        self.level = level.level();
                    }
                }
            });
    }

    fn choose(
        &mut self,
        ui: &mut Ui,
        saved: &BTreeMap<String, Timeline>,
        session: Option<&Session>,
        scenes: &mut Scenes,
        profiles: Option<&Profiles>,
    ) -> bool {
        let mut changed = false;
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("Effect"));
            ComboBox::from_id_salt("hue-effect")
                .width(212.)
                .truncate()
                .selected_text(self.scene.label())
                .show_ui(ui, |ui| {
                    for kind in Kind::ALL {
                        if matches!(kind, Kind::Battery | Kind::Reactive) || (kind == Kind::Audio && !crate::meter::AVAILABLE) {
                            continue;
                        }
                        changed |= ui
                            .selectable_value(&mut self.scene, Scene::Effect(kind), tr(kind.label()))
                            .clicked();
                    }
                    if !saved.is_empty() {
                        ui.separator();
                        caption(ui, tr("Studio"));
                        for (name, t) in saved {
                            let option = Scene::Studio(name.clone());
                            ui.add_enabled_ui(Review::new(t).is_some(), |ui| {
                                changed |= ui.selectable_value(&mut self.scene, option, name.as_str()).clicked();
                            })
                            .response
                            .on_disabled_hover_text(
                                tr("Use layers without device, key or zone selections, battery effects or unavailable audio."),
                            );
                        }
                    }
                });
            if self.scene == Scene::Effect(Kind::Static) {
                changed |= ui.color_edit_button_srgb(&mut self.color).changed();
            }
        });
        let preview = self.scene.review(saved);
        let mixed = preview.is_some_and(Review::mixed);
        if let Some(track) = session.and_then(Session::playing) {
            projection::playing(ui, &track);
        }
        if let Some(review) = preview.filter(|r| r.mixed()) {
            projection::review(ui, review);
        }
        // Choosing a mixed scene only opens its review. Starting the subset
        // on an already streaming area requires a second explicit click.
        if let Some(s) = session {
            let apply = if mixed {
                primary(ui, tr("Play global layers"), true)
            } else {
                changed
            };
            if apply
                && let Err(e) = self
                    .scene
                    .prepare(self.color, saved, scenes, mixed)
                    .and_then(|show| s.effect(show))
            {
                ui.label(notice(e.to_string()));
            }
        }
        ui.label(tr("Global brightness"));
        if session.is_none() {
            self.copy_brightness(ui, profiles);
        }
        if amount(ui, "stream-level", &mut self.level, 0..=100, 1, "%", true)
            && let Some(s) = session
        {
            s.level(self.level);
        }
        let valid = match &self.scene {
            Scene::Unavailable => false,
            Scene::Studio(_) => preview.is_some(),
            Scene::Effect(Kind::Battery | Kind::Reactive) => false,
            Scene::Effect(Kind::Audio) => crate::meter::AVAILABLE,
            _ => true,
        };
        if !valid {
            caption(
                ui,
                tr("That scene is no longer available for this area. Choose another effect."),
            );
        }
        valid
    }
}
impl Entertainment {
    pub fn show(
        &mut self,
        ui: &mut Ui,
        bridge: &Bridge,
        saved: &BTreeMap<String, Timeline>,
        (book, dirty): (&mut HueSettings, &mut bool),
        scenes: &mut Scenes,
        profiles: Option<&Profiles>,
    ) -> anyhow::Result<()> {
        if !bridge.can_stream() {
            caption(
                ui,
                tr(
                    "Disconnect and pair again with the bridge link button to enable Entertainment.",
                ),
            );
            return Ok(());
        }
        if self.areas.is_empty() {
            if self.loaded {
                ui.label(tr(
                    "Create an Entertainment area in the Philips Hue app, then refresh.",
                ));
            }
            return Ok(());
        }
        let previous = self.selected.clone();
        let name = self
            .areas
            .iter()
            .find(|a| Some(&a.id) == self.selected.as_ref())
            .map_or(tr("Select an area"), |a| a.name.as_str());
        ui.add_enabled_ui(self.session.is_none(), |ui| {
            ComboBox::from_id_salt("hue-area")
                .width(300.)
                .truncate()
                .selected_text(name)
                .show_ui(ui, |ui| {
                    for area in &self.areas {
                        let state = if area.busy {
                            format!("  ·  {}", tr("In use"))
                        } else {
                            String::new()
                        };
                        ui.selectable_value(
                            &mut self.selected,
                            Some(area.id.clone()),
                            trf!(
                                "{0}  ·  {1} channels{2}",
                                area.name,
                                area.points.len(),
                                state
                            ),
                        );
                    }
                });
        });
        let Some(area) = self
            .areas
            .iter()
            .find(|a| Some(&a.id) == self.selected.as_ref())
        else {
            return Ok(());
        };
        let switched = previous != self.selected;
        if switched {
            self.preset = book.preset(bridge.id(), &area.id);
        }
        if area.busy {
            caption(
                ui,
                tr("Another app is using this area. Stop its stream and refresh to try again."),
            );
            return Ok(());
        }
        if area.points.is_empty() {
            caption(
                ui,
                tr(
                    "Add color lights to this Entertainment area in the Philips Hue app, then refresh.",
                ),
            );
            return Ok(());
        }
        let size = area.points.len();
        let stopping = self.session.as_ref().is_some_and(Session::stopping);
        let before = self.preset.clone();
        let valid = ui
            .add_enabled_ui(!stopping, |ui| {
                self.preset
                    .choose(ui, saved, self.session.as_ref(), scenes, profiles)
            })
            .inner;
        if switched || before != self.preset {
            book.save(bridge.id(), &area.id, &self.preset);
            *dirty = true;
        }
        ui.add_space(6.);
        if let Some(s) = &self.session {
            if stopping {
                ui.label(tr("Stopping the area…"));
            } else {
                ui.horizontal_wrapped(|ui| {
                    if primary(ui, tr("Stop"), true) {
                        s.stop();
                    }
                    ui.label(if s.active() {
                        tr("Streaming")
                    } else {
                        tr("Connecting…")
                    });
                });
            }
            caption(
                ui,
                tr("Closing this panel keeps the effect running. Stop it here or exit UnSynapsed."),
            );
        } else {
            caption(
                ui,
                trf!(
                    "Start takes control of {0} channels in this area until you stop streaming. Studio scenes use the saved layers and the bridge’s light positions.",
                    size
                ),
            );
            let mixed = self.preset.scene.review(saved).is_some_and(Review::mixed);
            let label = if mixed {
                tr("Play global layers")
            } else {
                tr("Start streaming")
            };
            if primary(ui, label, valid) {
                let Some(area) = self
                    .areas
                    .iter()
                    .find(|a| Some(&a.id) == self.selected.as_ref())
                else {
                    return Ok(());
                };
                self.session = Some(Session::begin(
                    bridge.clone(),
                    area.clone(),
                    self.preset
                        .scene
                        .prepare(self.preset.color, saved, scenes, mixed)?,
                    self.preset.level,
                )?);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn levels() -> Profiles {
        let mut set = Profiles::default();
        for (enabled, name, value) in [(true, "Dusk", 78), (false, "Night", 36)] {
            set.entries.insert(name.into(), Default::default());
            imported::Brightness { enabled, value }
                .save(set.preferences.entry(name.into()).or_default());
        }
        set
    }

    #[test]
    fn hue_import_page_keeps_profiles_available_without_discovery_or_area_changes() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        app.library.products.insert(imported::MODEL, levels());
        let output = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| app.hue_page(ui));
        let text = output
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                Shape::Text(t) => Some(t.galley.text()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
        for item in ["Dusk · 78%", "Night", "36%", tr("Import Razer profiles")] {
            assert!(text.contains(item), "{text}");
        }
        let hue = &app.wifi.hue;
        assert!(hue.bridge.is_none() && !hue.busy() && !hue.streaming());
        assert!(hue.presets.empty() && !hue.presets_dirty);
    }

    #[test]
    fn only_an_explicit_choice_copies_a_level_to_the_stopped_area_draft() {
        let ctx = Context::default();
        let set = levels();
        let mut preset = Preset::default();
        let mut choose = |text: &str| {
            let mut frame = |events| {
                crate::ui::offscreen_frame(
                    &ctx,
                    RawInput {
                        events,
                        screen_rect: Some(rect(Pos2::ZERO, 0., 0., 380., 640.)),
                        ..Default::default()
                    },
                    |ui| preset.copy_brightness(ui, Some(&set)),
                )
            };
            frame(Vec::new());
            let out = frame(Vec::new());
            let pos = out
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    Shape::Text(t) if t.galley.text().contains(text) => {
                        Some(t.visual_bounding_rect().center())
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing {text}"));
            frame(vec![Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                frame(vec![Event::PointerButton {
                    pos,
                    pressed,
                    button: PointerButton::Primary,
                    modifiers: Modifiers::NONE,
                }]);
            }
            preset.clone()
        };
        assert!(choose(tr("Copy profile brightness")) == Preset::default());
        assert!(
            choose("Dusk")
                == Preset {
                    level: 78,
                    ..Preset::default()
                }
        );
        assert_eq!(choose(tr("Copy profile brightness")).level, 78);
        assert!(
            choose("Night")
                == Preset {
                    level: 0,
                    ..Preset::default()
                }
        );
        assert_eq!(set, levels());
    }

    #[test]
    fn a_saved_hue_choice_only_joins_a_lamp_clock_after_reviewing_the_same_copy() {
        let mut t = Timeline::default();
        let mut mouse = Layer::new(Kind::Static, 4000);
        mouse.target = Some(crate::studio::Output::Mouse);
        mouse.name = "Right button".into();
        t.layers.push(mouse);
        let mut saved = BTreeMap::from([("Dusk".into(), t)]);
        let mut scenes = Scenes::default();
        let scene = Scene::Studio("Dusk".into());
        let lamp = scenes.reviewed("Dusk", scene.review(&saved).unwrap());
        assert!(scene.prepare([0; 3], &saved, &mut scenes, false).is_err());
        let area = scene.prepare([0; 3], &saved, &mut scenes, true).unwrap();
        assert_eq!(area.timeline().layers.len(), 1);
        assert_eq!(area.timeline(), lamp.timeline());
        assert!(area.track().unwrap().same(&lamp.track().unwrap()));
        saved.get_mut("Dusk").unwrap().level = 90;
        scenes.changed(&saved);
        assert!(!area.track().unwrap().matches("Dusk"));
        assert_eq!(area.timeline().level, 35);
        assert!(scene.prepare([0; 3], &saved, &mut scenes, false).is_err());
        let revision = scene.prepare([0; 3], &saved, &mut scenes, true).unwrap();
        assert!(!area.track().unwrap().same(&revision.track().unwrap()));
        assert_eq!(revision.timeline().level, 90);

        let ctx = Context::default();
        let previous = Language::current();
        for &lang in Language::ALL {
            lang.activate();
            crate::ui::configure_fonts(&ctx);
            let output = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                ui.set_width(265.);
                projection::playing(ui, &area.track().unwrap());
                projection::review(ui, scene.review(&saved).unwrap());
            });
            for msg in ["Dusk", "Right button", tr("Skipped"), tr("Play")] {
                assert!(
                    output.shapes.iter().any(|s| matches!(&s.shape,
                    Shape::Text(t) if t.galley.text().contains(msg))),
                    "{lang:?}: {msg}"
                );
            }
        }
        previous.activate();
    }

    #[test]
    fn reconnect_restores_choices_only_for_the_same_bridge_and_current_areas() {
        let mut settings = HueSettings::default();
        let static_red = Preset {
            level: 17,
            color: [255, 0, 0],
            scene: Scene::Effect(Kind::Static),
        };
        let studio = Preset {
            level: 88,
            scene: Scene::Studio("Dusk".into()),
            ..Preset::default()
        };
        settings.save("first", "desk", &static_red);
        settings.save("first", "sofa", &studio);
        settings.save("second", "desk", &studio);
        let restored: HueSettings =
            serde_json::from_slice(&serde_json::to_vec(&settings).unwrap()).unwrap();
        assert!(restored.preset("first", "desk") == static_red);
        assert!(restored.preset("second", "desk") == studio);
        assert!(restored.preset("second", "sofa") == Preset::default());
        let ids = ["desk", "sofa"].into_iter();
        assert_eq!(
            restored.selection("first", None, ids.clone()).as_deref(),
            Some("sofa")
        );
        assert_eq!(
            restored
                .selection("first", Some("desk"), ids.clone())
                .as_deref(),
            Some("desk")
        );
        assert_eq!(restored.selection("new", None, ids), None);
        assert_eq!(
            restored.selection("first", None, ["a", "b"].into_iter()),
            None
        );
        assert_eq!(
            restored
                .selection("first", None, ["desk"].into_iter())
                .as_deref(),
            Some("desk")
        );
        assert!(
            studio
                .scene
                .prepare(
                    studio.color,
                    &BTreeMap::new(),
                    &mut Scenes::default(),
                    false
                )
                .is_err()
        );
    }

    #[test]
    fn studio_renames_follow_the_live_area_and_deleted_names_are_not_reused() {
        let mut hue = HueDialog::default();
        let area = Preset {
            scene: Scene::Studio("Dusk".into()),
            level: 31,
            ..Preset::default()
        };
        hue.presets.save("bridge", "one", &area);
        hue.presets.save("bridge", "two", &area);
        hue.entertainment.preset = area;
        hue.retarget_scene("Dusk", Some("Night"));
        assert_eq!(hue.entertainment.preset.scene.label(), "Night");
        assert_eq!(hue.presets.preset("bridge", "one").scene.label(), "Night");
        hue.retarget_scene("Night", None);
        let saved = BTreeMap::from([("Night".to_owned(), Timeline::default())]);
        let loaded = hue.presets.preset("bridge", "two");
        assert_eq!(loaded.level, 31);
        assert!(
            loaded
                .scene
                .prepare(loaded.color, &saved, &mut Scenes::default(), true)
                .is_err()
        );
        assert!(hue.entertainment.preset.scene == Scene::Unavailable);
    }

    #[test]
    fn invalid_presets_do_not_reach_streaming_controls() {
        let mut settings = HueSettings::default();
        for p in [
            Preset {
                level: 101,
                ..Default::default()
            },
            Preset {
                scene: Scene::Effect(Kind::Battery),
                ..Default::default()
            },
        ] {
            settings.save("bridge", "room", &p);
            assert!(settings.preset("bridge", "room") == Preset::default());
        }
    }
}
