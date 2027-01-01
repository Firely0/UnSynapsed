//! Add and edit actions in paired columns. Permission is granted on Save,
//! independent of the selected tab or the stand's current sensor state.
use super::*;
use crate::catalog::levels::{Flow, outputs::routing::Command};
use config::{Item, Quick, effect_name};
use std::sync::mpsc::{self, Receiver};
mod imported;

const SIDES: [&str; 2] = ["Lifting a headset", "Placing a headset back"];
fn title(kind: Kind) -> &'static str {
    match kind {
        Kind::Chroma => kind.label(),
        _ => tr(kind.label()),
    }
}
pub(super) struct Editor {
    item: Item,
    old: Option<Item>,
    active: [bool; 2],
    profile: String,
    remove: bool,
    checking: Option<Receiver<Result<Action, String>>>,
    error: String,
}
impl Editor {
    fn open(profile: String, item: Item, existing: bool) -> Self {
        let kind = item.kind;
        let old = existing.then(|| item.clone());
        let active = if existing {
            std::array::from_fn(|i| item.events[i].is_some())
        } else {
            [true, kind != Kind::Game]
        };
        Self {
            item,
            old,
            active,
            profile,
            remove: false,
            checking: None,
            error: String::new(),
        }
    }
    fn saved(&self) -> Option<Item> {
        let mut item = self.item.clone();
        for i in 0..2 {
            if !self.active[i] {
                item.events[i] = None
            } else {
                item.events[i].as_ref()?;
            }
        }
        item.valid().then_some(item)
    }
    fn game(&mut self, app: &App, ui: &mut Ui) {
        if let Some(rx) = &self.checking {
            match rx.try_recv() {
                Ok(Ok(action)) => self.item.events[0] = Some(action),
                Ok(Err(e)) => self.error = e,
                Err(mpsc::TryRecvError::Empty) => {
                    ui.label(tr("Checking application…"));
                    ui.ctx().request_repaint_after(Duration::from_millis(60));
                    return;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.error = "Application check stopped.".into()
                }
            }
            self.checking = None;
        }
        let games = app
            .game_links()
            .iter()
            .filter_map(|(id, g)| {
                if g.removed {
                    return None;
                }
                Some((id, g.title(id), g.program.as_deref()?))
            })
            .collect::<Vec<_>>();
        if games.is_empty() {
            caption(ui, tr("Add an application file in Linked Games first."));
            return;
        }
        let current = self.item.events[0].as_ref().and_then(|a| {
            if let Action::Game(k, p) = a {
                app.stand_game(k, p).map(|g| g.title(k).to_owned())
            } else {
                None
            }
        });
        let mut target = None;
        ComboBox::from_id_salt("stand-game")
            .selected_text(current.as_deref().unwrap_or(tr("Launch a Game")))
            .width(ui.available_width())
            .show_ui(ui, |ui| {
                for (id, title, file) in games {
                    if ui
                        .selectable_label(
                            matches!(&self.item.events[0],Some(Action::Game(old,_))if old==id),
                            title,
                        )
                        .on_hover_text(file.display().to_string())
                        .clicked()
                    {
                        target = Some((id.clone(), file.to_owned()));
                    }
                }
            });
        if let Some((id, path)) = target {
            self.item.events[0] = None;
            self.error.clear();
            let (tx, rx) = mpsc::channel();
            self.checking = Some(rx);
            let ctx = ui.ctx().clone();
            std::thread::spawn(move || {
                let action = Launch::approve(path.to_str().unwrap_or(""), false)
                    .map(|p| Action::Game(id, p))
                    .map_err(|e| format!("{e:#}"));
                let _ = tx.send(action);
                ctx.request_repaint();
            });
        }
        if let Some(Action::Game(_, p)) = &self.item.events[0] {
            caption(ui, p.display());
        }
    }
    fn show(&mut self, app: &mut App, ui: &mut Ui, rules: &Rules) -> bool {
        let mut save = false;
        let mut close = false;
        let modal = Modal::new(Id::new("stand-action")).show(ui.ctx(), |ui| {
            let size = ui.ctx().content_rect().size();
            ui.set_width((size.x - 76.).clamp(360., 820.));
            if self.remove {
                heading(ui, tr("Delete Action"));
                ui.label(trf!("Remove {0} from this profile?", title(self.item.kind)));
                ui.horizontal(|ui| {
                    close = command(ui, tr("CANCEL")).clicked();
                    save = primary(ui, tr("DELETE"), true);
                });
                return;
            }
            heading(
                ui,
                if self.old.is_some() {
                    tr("Edit Automation")
                } else {
                    tr("Add Automation")
                },
            );
            ui.horizontal_wrapped(|ui| {
                ui.label(tr("ACTION"));
                let mut next = self.item.kind;
                ComboBox::from_id_salt("stand-actions")
                    .width(256.)
                    .selected_text(title(next))
                    .show_ui(ui, |ui| {
                        for k in Kind::ALL {
                            if Some(k) == self.old.as_ref().map(|x| x.kind)
                                || !rules.0.iter().any(|x| x.kind == k)
                            {
                                ui.selectable_value(&mut next, k, title(k));
                            }
                        }
                    });
                if next != self.item.kind {
                    let enabled = self.item.enabled;
                    self.item = Item::empty(next);
                    self.item.enabled = enabled;
                    self.active = [true, next != Kind::Game];
                    self.checking = None;
                    self.error.clear();
                }
            });
            ui.add_space(12.);
            ScrollArea::vertical()
                .max_height((size.y - 256.).max(128.))
                .show(ui, |ui| {
                    if ui.available_width() >= 600. {
                        ui.columns(2, |cols| {
                            for (index, col) in cols.iter_mut().enumerate() {
                                col.push_id(index, |ui| self.column(app, ui, index));
                            }
                        });
                    } else {
                        for i in 0..2 {
                            ui.push_id(i, |ui| self.column(app, ui, i));
                        }
                    }
                });
            if !self.error.is_empty() {
                ui.colored_label(Color32::LIGHT_RED, notice(&self.error));
            }
            ui.separator();
            caption(
                ui,
                if self.item.enabled {
                    tr("Enabled actions run locally while UnSynapsed is open, including in the tray.")
                } else {
                    tr("Check local selections, timing and sync. Saved actions stay off until you enable them.")
                },
            );
            ui.horizontal(|ui| {
                close = command(ui, tr("CANCEL")).clicked();
                let valid =
                    self.checking.is_none() && self.saved().is_some_and(|x| app.stand_ready(&x));
                save = primary(ui, tr("SAVE"), valid);
            });
        });
        if save {
            let mut next = rules.clone();
            if let Some(old) = &self.old {
                let Some(i) = next.0.iter().position(|item| item == old) else {
                    return true;
                };
                if self.remove {
                    next.0.remove(i);
                } else if let Some(new) = self.saved() {
                    next.0[i] = new;
                }
            } else if let Some(new) = self.saved() {
                next.0.push(new);
            }
            if app.store_stand(next) {
                return true;
            }
        }
        close || modal.should_close()
    }
    fn column(&mut self, app: &mut App, ui: &mut Ui, i: usize) {
        let kind = self.item.kind;
        ui.vertical(|ui| {
            ui.set_width(ui.available_width());
            ui.checkbox(&mut self.active[i], tr(SIDES[i]));
            ui.add_space(6.);
            ui.add_enabled_ui(self.active[i], |ui| {
                if kind == Kind::Game && i == 0 {
                    self.game(app, ui);
                    return;
                }
                let v = &mut self.item.events[i];
                match kind {
                    Kind::Chroma => chroma(app, ui, v),
                    Kind::Game => {
                        *v = Some(Action::Pause);
                        ui.label(tr("Pause game (Esc key command)"));
                        caption(ui, tr("Only while the selected game is in front."));
                    }
                    Kind::Macro => {
                        ui.label(tr("Play once"));
                        let items = app
                            .library
                            .macros
                            .iter()
                            .filter_map(|m| {
                                let n = m.name.clone();
                                Some((Action::Macro(n.clone(), *app.revisions().get(&n)?), n))
                            })
                            .collect();
                        pick(
                            ui,
                            v,
                            items,
                            tr("Select a macro"),
                            tr("Add a desktop-compatible macro first."),
                        );
                        if let Some(Action::Macro(name, _)) = v
                            && app.macro_uses_text(name)
                        {
                            caption(ui, text_route(true));
                        }
                    }
                    Kind::Shortcut => {
                        let items = app
                            .global_links()
                            .iter()
                            .filter(|l| l.enabled && eligible(&l.action))
                            .filter_map(|l| {
                                Some((
                                    Action::Shortcut(l.chord, hash(l)?),
                                    format!(
                                        "{} · {}",
                                        l.chord.label(),
                                        app.shortcut_title(&l.action)
                                    ),
                                ))
                            })
                            .collect();
                        pick(
                            ui,
                            v,
                            items,
                            tr("Select a global shortcut"),
                            tr("Enable a single-press global shortcut first."),
                        );
                        if let Some(Action::Shortcut(key, hash)) = v
                            && let Some(Destination::Macro { name, .. }) =
                                app.stand_shortcut(*key, hash)
                            && app.macro_uses_text(name)
                        {
                            caption(ui, text_route(true));
                        }
                        if let Some(Action::Shortcut(key, id)) = v
                            && let Some(link) = app.global_links().iter().find(|l| {
                                l.enabled && l.chord == *key && hash(l).as_deref() == Some(id)
                            })
                        {
                            app.shortcut_output_preview(ui, link);
                        }
                    }
                    Kind::Mic | Kind::Playback => audio(
                        ui,
                        &mut app.shortcuts.stand.audio,
                        kind.flow().unwrap(),
                        i,
                        v,
                    ),
                }
            });
        });
    }
}
fn pick(
    ui: &mut Ui,
    v: &mut Option<Action>,
    choices: Vec<(Action, String)>,
    prompt: &str,
    empty: &str,
) {
    let selected = choices
        .iter()
        .find(|(a, _)| Some(a) == v.as_ref())
        .map_or_else(
            || {
                v.as_ref().map_or_else(
                    || prompt.into(),
                    |a| trf!("{0} · Check selection", a.title()),
                )
            },
            |(_, t)| t.clone(),
        );
    if choices.is_empty() {
        caption(ui, empty);
    } else {
        ComboBox::from_id_salt("action-choice")
            .selected_text(selected)
            .width(ui.available_width())
            .show_ui(ui, |ui| {
                for (action, title) in choices {
                    ui.selectable_value(v, Some(action), title);
                }
            });
    }
}

fn audio(
    ui: &mut Ui,
    service: &mut monitor::Audio,
    flow: Flow,
    side: usize,
    v: &mut Option<Action>,
) {
    let waiting = service.pending(flow);
    if !service.lists.contains_key(&flow) && !waiting {
        service.start(ui.ctx(), flow, Command::Read);
    }
    let mut choices = vec![];
    if side == 1 {
        choices.push((Action::Restore, tr("Restore previous settings").into()));
    }
    match service.lists.get(&flow) {
        None => {
            ui.label(tr("Reading devices…"));
        }
        Some(Err(e)) => caption(ui, notice(e)),
        Some(Ok(list)) => {
            for o in &list.available {
                let item = Action::Endpoint(o.key, o.label.clone());
                if matches!(&*v,Some(Action::Endpoint(key,_))if *key==o.key) {
                    *v = Some(item.clone())
                }
                choices.push((item, o.label.clone()));
            }
        }
    }
    pick(
        ui,
        v,
        choices,
        tr("Select a device"),
        tr("No active audio devices."),
    );
    if ui
        .add_enabled(!waiting, Button::new(tr("Refresh")))
        .clicked()
    {
        service.start(ui.ctx(), flow, Command::Read);
    }
}

fn quick_picker(ui: &mut Ui, l: &mut Light) {
    ComboBox::from_id_salt("quick")
        .width(ui.available_width())
        .selected_text(tr(effect_name(l.effect)))
        .show_ui(ui, |ui| {
            for q in Quick::choices() {
                ui.selectable_value(&mut l.effect, q.id, tr(q.name));
            }
        });
}

fn chroma(app: &App, ui: &mut Ui, v: &mut Option<Action>) {
    let initial = || Action::Quick {
        light: Light {
            level: 100,
            effect: 4,
            ..Default::default()
        },
        sync: false,
    };
    if v.is_none() {
        *v = Some(initial())
    }
    let mode = match v {
        Some(Action::Scene(_)) => 1,
        Some(Action::Quick { light, .. }) if light.effect == 0 => 2,
        _ => 0,
    };
    if let Some(next) = option_strip(
        ui,
        &[tr("Quick Effects"), tr("Advanced Effects"), tr("Off")],
        mode,
    ) && mode != next
    {
        *v = Some(match next {
            1 => Action::Scene(String::new()),
            2 => Action::Quick {
                light: Light {
                    effect: 0,
                    level: 0,
                    ..Default::default()
                },
                sync: false,
            },
            _ => initial(),
        })
    }
    match v {
        Some(Action::Scene(_)) => {
            let choices = app
                .room_scenes()
                .into_keys()
                .map(|n| (Action::Scene(n.clone()), n))
                .collect();
            pick(
                ui,
                v,
                choices,
                tr("Chroma Profile"),
                tr("Save an effect in Studio first."),
            );
        }
        Some(Action::Quick { light: l, sync }) => {
            if l.effect != 0 {
                quick_picker(ui, l);
                if l.effect == 2 {
                    ui.checkbox(&mut l.random, tr("Random color"));
                } else {
                    l.random = false;
                }
                if matches!(l.effect, 1 | 2 | 6 | 11) && !l.random {
                    ui.horizontal(|ui| {
                        ui.label(tr("Color"));
                        ui.color_edit_button_srgb(&mut l.rgb);
                        if matches!(l.effect, 6 | 11) {
                            ui.color_edit_button_srgb(&mut l.alt);
                        }
                    });
                }
                if l.effect == 4 {
                    ui.label(tr("Direction"));
                    if let Some(n) =
                        option_strip(ui, &[tr("Up"), tr("Down")], usize::from(l.reverse))
                    {
                        l.reverse = n == 1;
                    }
                }
                if matches!(l.effect, 4 | 8 | 11) {
                    ui.label(tr("Speed"));
                    if let Some(n) = option_strip(
                        ui,
                        &[tr("Slow"), tr("Medium"), tr("Fast")],
                        l.speed.saturating_sub(1) as usize,
                    ) {
                        l.speed = n as u8 + 1;
                    }
                }
                ui.add(numeric_slider(&mut l.level, 1..=100, |field| {
                    field.suffix("%")
                }));
            }
            ui.checkbox(sync, tr("Apply to other Chroma-enabled devices"));
        }
        _ => {}
    }
}
impl App {
    pub(super) fn stand_ready(&self, item: &Item) -> bool {
        item.valid()
            && item.events.iter().flatten().all(|a| match a {
                Action::Shortcut(k, h) => self.stand_shortcut(*k, h).is_some(),
                Action::Game(id, p) => self.stand_game(id, p).is_some(),
                Action::Macro(n, h) => {
                    let triggers = self
                        .global_links()
                        .iter()
                        .filter(|l| l.enabled)
                        .map(|l| l.chord)
                        .collect::<Vec<_>>();
                    playback::check(n, &self.library.macros, *h, &triggers).is_ok()
                }
                Action::Scene(name) => {
                    self.saved_scenes().contains_key(name) || self.timelines().contains_key(name)
                }
                Action::Quick { light, .. } => {
                    Quick::for_light(*light).is_some_and(Quick::available)
                }
                Action::Endpoint(k, _) => item
                    .kind
                    .flow()
                    .and_then(|flow| self.shortcuts.stand.audio.lists.get(&flow))
                    .is_none_or(|list| {
                        list.as_ref()
                            .is_ok_and(|a| a.available.iter().any(|v| v.key == *k))
                    }),
                _ => true,
            })
    }
    pub(in crate::ui) fn stand_page(&mut self, ui: &mut Ui) {
        let rules = self.stand_rules();
        let profile = self
            .library
            .products
            .get(&PID)
            .map(|p| p.selected.clone())
            .unwrap_or_else(|| "Default".into());
        let mut changed = None;
        let mut edit = self
            .shortcuts
            .stand
            .editor
            .take()
            .filter(|e| e.profile == profile);
        scroll_page(ui, "stand-actions", |ui| {
            ui.add_space(18.);
            ui.vertical_centered(|ui| {
                ui.set_max_width(1080.);
                card(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        heading(ui, tr("Automations"));
                        crate::ui::style::FeatureDisclosure::software_with_origin(true, false)
                            .show(ui);
                    });
                    ui.label(tr("Customize actions when lifting or placing a headset on the stand."));
                    if self.stand_key().is_some() && rules.0.is_empty() {
                        caption(
                            ui,
                            tr("Set up actions on this computer before using this profile."),
                        );
                    }
                    if let Some(preview) = self.library.products.get(&PID)
                        .and_then(|p| p.preferences.get(&profile))
                        .and_then(imported::review)
                        && let Some(draft) = imported::show(ui, &profile, preview, &rules)
                    {
                        edit = Some(draft);
                    }
                    let state = &mut self.shortcuts.stand;
                    let mut retry = false;
                    if let Some(w) = &state.watcher {
                        if let Some(e) = &w.error {
                            ui.colored_label(Color32::LIGHT_RED, notice(e));
                            retry = command(ui, tr("Retry")).clicked();
                        } else {
                            caption(
                                ui,
                                if !w.ready {
                                    tr("Connecting to sensor…")
                                } else if state.message.is_empty() {
                                    tr("Listening to headset stand")
                                } else {
                                    &state.message
                                },
                            );
                        }
                    } else if !self.hardware.connected.contains(&PID) && rules.0.iter().any(|r| r.enabled) {
                        caption(
                            ui,
                            tr("Actions start when the stand reconnects and UnSynapsed is running."),
                        );
                    }
                    if let Some(e) = &state.audio.error {
                        ui.colored_label(Color32::LIGHT_RED, notice(e));
                    }
                    if retry {
                        state.stop();
                    }
                    #[cfg(target_os="linux")]
                    if crate::hotkeys::wayland::session() {
                        self.stand_permissions(ui,&rules,&profile);
                    }
                    ui.add_space(12.);
                    for (i, item) in rules.0.iter().enumerate() {
                        let ready = self.stand_ready(item);
                        ui.push_id(i, |ui| {
                            ui.separator();
                            ui.horizontal_wrapped(|ui| {
                                let mut enabled = item.enabled;
                                if ui.checkbox(&mut enabled, title(item.kind)).changed() {
                                    if enabled && !ready {
                                        edit =
                                            Some(Editor::open(profile.clone(), item.clone(), true));
                                    } else {
                                        let mut next = rules.clone();
                                        next.0[i].enabled = enabled;
                                        changed = Some(next);
                                    }
                                }
                                if command(ui, tr("Edit")).clicked() {
                                    edit = Some(Editor::open(profile.clone(), item.clone(), true))
                                }
                                if command(ui, tr("Delete")).clicked() {
                                    let mut e = Editor::open(profile.clone(), item.clone(), true);
                                    e.remove = true;
                                    edit = Some(e);
                                }
                                if !ready {
                                    caption(ui, tr("Review changed or unavailable actions."))
                                }
                            });
                            ui.columns(2, |cols| {
                                for (index, col) in cols.iter_mut().enumerate() {
                                    caption(col, tr(SIDES[index]));
                                    col.add(
                                        Label::new(
                                            item.events[index]
                                                .as_ref()
                                                .map_or_else(|| "—".to_string(), Action::title),
                                        )
                                        .wrap(),
                                    );
                                }
                            });
                            ui.add_space(8.);
                        });
                    }
                    if let Some(kind) = Kind::ALL
                        .into_iter()
                        .find(|k| !rules.0.iter().any(|i| i.kind == *k))
                    {
                        ui.separator();
                        if primary(ui, tr("ADD AUTOMATION"), true) {
                            edit = Some(Editor::open(profile.clone(), Item::empty(kind), false));
                        }
                    }
                });
            });
        });
        if let Some(next) = changed {
            self.store_stand(next);
        }
        if let Some(mut e) = edit
            && !e.show(self, ui, &rules)
        {
            self.shortcuts.stand.editor = Some(e);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starlight_saves_on_both_edges_without_changing_the_other_action_or_general_studio() {
        let light = Light {
            effect: 11,
            level: 76,
            speed: 3,
            ..Default::default()
        };
        let action = Action::Quick { light, sync: true };
        assert!(!light.valid_scene());
        for event in [StandEvent::Lift, StandEvent::Return] {
            let i = event.index();
            let other = 1 - i;
            let mut item = Item::empty(Kind::Chroma);
            item.events[other] = Some(Action::Scene("Save".into()));
            let mut edit = Editor::open("Desk".into(), item.clone(), true);
            edit.item.events[i] = Some(action.clone());
            // Cancelling or unchecking this event keeps the existing scene.
            assert_eq!(edit.old.as_ref(), Some(&item));
            assert_eq!(edit.saved(), Some(item.clone()));
            edit.active[i] = true;
            let rules = Rules(vec![edit.saved().unwrap()]);
            let id = hash(&rules).unwrap();
            let book = Book(BTreeMap::from([(id.clone(), rules)]));
            let restored: Book =
                serde_json::from_slice(&serde_json::to_vec(&book).unwrap()).unwrap();
            assert_eq!(book, restored);
            assert!(restored.valid());
            let entry = &restored.0[&id];
            assert_eq!(entry.actions(event).next(), Some((Kind::Chroma, &action)));
            assert_eq!(entry.0[0].events[other], item.events[other]);
        }
        for bad in [
            Light { speed: 0, ..light },
            Light { speed: 4, ..light },
            Light {
                level: 101,
                ..light
            },
            Light {
                random: true,
                ..light
            },
            Light {
                playback: crate::studio::Playback {
                    fps: 15,
                    ..Default::default()
                },
                ..light
            },
        ] {
            assert!(
                !Action::Quick {
                    light: bad,
                    sync: true
                }
                .fits(Kind::Chroma, 0)
            );
        }
    }

    #[test]
    fn stand_brightness_only_changes_on_a_primary_drag() {
        let app = App::workspace(&Context::default());
        let action = Action::Quick {
            light: Light {
                effect: 4,
                level: 60,
                ..Default::default()
            },
            sync: false,
        };
        crate::ui::test_input::assert_primary_field(Some(action), "60", |ui, draft| {
            chroma(&app, ui, draft)
        });
    }

    #[test]
    fn stand_picker_localizes_starlight_at_narrow_width() {
        let ctx = Context::default();
        ctx.set_pixels_per_point(1.5);
        let mut light = Light {
            effect: 11,
            ..Default::default()
        };
        let before = Language::current();
        for &language in Language::ALL {
            language.activate();
            configure_fonts(&ctx);
            let out = offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(240., 180.))),
                    ..Default::default()
                },
                |ui| quick_picker(ui, &mut light),
            );
            let name = Action::Quick { light, sync: false }.title();
            assert!(out.shapes.iter().any(|s| matches!(&s.shape,
                Shape::Text(t) if t.galley.text() == name && t.visual_bounding_rect().right() <= 240.)),
                "{language:?}: {name}");
            assert_eq!(name, tr("Starlight"));
            if language == Language::Japanese {
                assert_eq!(name, "スターライト");
            }
        }
        before.activate();
    }
}
