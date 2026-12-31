//! Edit each priority table independently. Only an explicit Save can replace
//! its key list. Reading, changing editor tabs or cancelling is read-only.
use super::*;
use std::collections::BTreeMap;
use table::priority::{FEATURES, Feature, Row, Rule};

#[derive(Default)]
pub(super) struct Editor {
    tab: Option<Feature>,
    capture: pairs::Capture,
    drafts: BTreeMap<Feature, Rule>,
    review: Option<Id>,
}
pub(super) struct GateChoice {
    pub(super) scope: Id,
    pub(super) enabled: bool,
    pub(super) available: bool,
    pub(super) locked: bool,
}
pub(super) fn review_scope(
    power: Option<u64>,
    arrival: Option<Unit>,
    profile: &str,
    read: u64,
) -> Id {
    Id::new(("native-tap", power, arrival, profile, read))
}

fn dropdown(ui: &mut Ui, id: &str, label: &str, n: &mut u8, choices: &BTreeMap<u8, &str>) {
    ComboBox::from_id_salt(id)
        .width(136.)
        .selected_text(tr(choices.get(n).copied().unwrap_or(label)))
        .show_ui(ui, |ui| {
            for (&code, &name) in choices {
                ui.selectable_value(n, code, tr(name));
            }
        });
}
fn codes() -> BTreeMap<u8, &'static str> {
    (4..=231)
        .filter_map(|v| {
            let label = key_name(v);
            (label != "?").then_some((v, label))
        })
        .collect()
}

fn row_ui(
    ui: &mut Ui,
    p: &Product,
    kind: Feature,
    keys: &BTreeMap<u8, &str>,
    rule: &mut Rule,
    capture: &mut pairs::Capture,
) {
    let mut remove = None;
    if kind == Feature::Tap {
        ui.add_enabled_ui(rule.enabled || rule.rows.is_empty(), |ui| {
            capture.show(
                ui,
                rule,
                keys,
                kind.modes(p.pid),
                kind.limit(p.pid),
                |usage| {
                    p.layout().buttons.iter().find_map(|b| {
                        (crate::bindings::keycodes::keyboard_usage(&b.input).ok() == Some(usage))
                            .then(|| table::address(p, b))
                            .flatten()
                    })
                },
            );
        });
        return;
    }
    for (i, row) in rule.rows.iter_mut().enumerate() {
        ui.push_id(i, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(format!("{}", i + 1));
                dropdown(ui, "first", tr("Choose key"), &mut row.first, keys);
                if kind == Feature::Flex {
                    ui.label(tr("On release"));
                    dropdown(ui, "output", tr("Choose output"), &mut row.second, &codes());
                }
                if ui.small_button(tr("Remove")).clicked() {
                    remove = Some(i);
                }
            })
        });
    }
    if let Some(i) = remove {
        rule.rows.remove(i);
        if rule.rows.is_empty() {
            rule.enabled = false;
        }
    }
    if rule.rows.len() < kind.limit(p.pid) && ui.button(tr("+ Add key")).clicked() {
        let available: Vec<_> = keys
            .keys()
            .copied()
            .filter(|id| !rule.rows.iter().any(|r| r.first == *id))
            .collect();
        if let Some(&first) = available.first() {
            rule.rows.push(Row {
                first,
                second: 0,
                mode: 0,
            });
        }
    }
}
impl Editor {
    fn gaming_condition(
        &mut self,
        ui: &mut Ui,
        gate: &mut GateChoice,
        gated: bool,
        can_change: bool,
        read: bool,
    ) {
        // A stale press or a checked switch from an earlier read cannot
        // approve a different profile or a newly read table.
        let mut review = can_change && !gated && self.review == Some(gate.scope);
        ui.push_id(gate.scope, |ui| {
            ui.add_enabled_ui(can_change, |ui| {
                let option = if gated { &mut gate.enabled } else { &mut review };
                if pairs::gaming_only_option(ui, option) {
                    self.capture.cancel();
                }
            });
            if !gate.available && !gate.locked && !gated {
                caption(ui, tr(if read {
                    "Cannot verify the original keyboard profile."
                } else {
                    "Read switches on the original USB keyboard first."
                }));
            } else if review || gated {
                caption(ui, tr("This writes Snap Tap to the onboard profile. Switching profiles, disconnecting or closing the app unexpectedly can leave it off."));
                if review && primary(ui, tr("Start"), can_change) {
                    gate.enabled = true;
                    review = false;
                }
            }
        });
        self.review = review.then_some(gate.scope);
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        p: &Product,
        values: &Tuning,
        snapshot: Option<&SwitchState>,
        ready: bool,
        gate: &mut GateChoice,
    ) -> Option<Tuning> {
        let kinds = FEATURES
            .into_iter()
            .filter(|x| x.available(p.pid))
            .collect::<Vec<_>>();
        let mut kind = self
            .tab
            .filter(|k| kinds.contains(k))
            .or_else(|| kinds.first().copied())?;
        let mut edit = None;
        let rendered = Frame::new()
            .fill(PANEL)
            .corner_radius(5)
            .inner_margin(24)
            .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if kinds.len() > 1 || kind != Feature::Tap {
                ui.horizontal_wrapped(|ui| {
                    for tab in &kinds {
                        ui.selectable_value(&mut kind, *tab, tr(tab.title()));
                    }
                });
                ui.add_space(4.);
            }
            if self.tab != Some(kind) {
                self.capture.cancel();
                self.review = None;
            }
            self.tab = Some(kind);
            if let Some(error) = snapshot.and_then(|s| s.unavailable.get(&kind)) {
                caption(
                    ui,
                    trf!("{0} couldn’t be read. {1}", tr(kind.title()), notice(error)),
                );
                return;
            }
            if kind == Feature::Dual && table::active_table_only(p.pid) {
                super::live_only_hint(ui);
            }
            let keys: BTreeMap<_, _> = p
                .layout()
                .buttons
                .iter()
                .filter_map(|b| Some((table::address(p, b)?, b.label.as_str())))
                .collect();
            let original = values
                .priority
                .get(&kind)
                .cloned()
                .unwrap_or_else(|| kind.default_rule(&keys));
            let gated = kind == Feature::Tap && snapshot.is_some_and(|s| s.snap_tap_gated);
            let mut rule = self
                .drafts
                .remove(&kind)
                .unwrap_or_else(|| original.clone());

            if kind == Feature::Tap {
                ui.spacing_mut().item_spacing.y = 4.;
                pairs::card_header(
                    ui, kind.title(), &mut rule.enabled,
                    ready && !gated && !gate.locked,
                );
                caption(ui, tr(if kind.single(p.pid) {
                    "Prioritize the most recently pressed key."
                } else {
                    "Choose a priority for each key pair."
                }));
                ui.add_space(3.);
                if table::priority::GamingGate::supported(p.pid) {
                    let can_change = ready && snapshot.is_some() && !gate.locked
                        && (gated || gate.available && original.enabled && rule == original);
                    self.gaming_condition(ui, gate, gated, can_change, snapshot.is_some());
                }
            } else {
                pairs::card_header(ui, kind.title(), &mut rule.enabled, ready && !gated);
                caption(ui, match kind {
                    Feature::Flex => tr("Choose a physical switch and the key to send when that switch is released."),
                    Feature::Dual => tr("Choose up to four priority keys."),
                    Feature::Tap => unreachable!(),
                });
                ui.add_space(8.);
            }
            let mut cancelled = false;
            ui.push_id(kind, |ui| {
                ui.add_enabled_ui(ready && !gated && !(kind == Feature::Tap && (gate.enabled || gate.locked)), |ui| {
                    if kind == Feature::Tap {
                        ui.spacing_mut().item_spacing.y = 4.;
                    }
                    row_ui(ui, p, kind, &keys, &mut rule, &mut self.capture);
                    let valid = rule.validate(kind, p.pid, &keys);
                    if let Err(e) = &valid {
                        caption(ui, notice(e.to_string()));
                    }
                    ui.add_space(6.);
                    ui.horizontal_wrapped(|ui| {
                        if primary(
                            ui,
                            tr("Save"),
                            rule != original && valid.is_ok() && !self.capture.active(),
                        ) {
                            edit = Some(Tuning {
                                priority: BTreeMap::from([(kind, rule.clone())]),
                                ..Default::default()
                            });
                        }
                        if ui
                            .add_enabled(rule != original, Button::new(tr("Cancel")))
                            .clicked()
                        {
                            self.capture.cancel();
                            cancelled = true;
                        }
                    });
                })
            });
            if rule != original && !cancelled && edit.is_none() {
                self.drafts.insert(kind, rule);
            }
        });
        if kind == Feature::Tap {
            help(
                ui,
                rendered.response.rect.right_top() + vec2(-17., 17.),
                tr(if table::priority::GamingGate::supported(p.pid) {
                    "Choose how paired keys behave when both are held. Use each switch in one pair. Enable and save Snap Tap before activating the Gaming Mode condition."
                } else {
                    "Choose how each pair behaves when both keys are held. Use each switch in one pair."
                }),
            );
        }
        ui.add_space(12.);
        edit
    }
}

#[cfg(test)]
#[test]
fn native_snap_tap_warning_and_start_are_scoped_to_the_reviewed_read() {
    let ctx = Context::default();
    configure(&ctx);
    let original = Language::current();
    for &language in Language::ALL {
        language.activate();
        configure_fonts(&ctx);
        let mut gate = GateChoice {
            scope: review_scope(Some(1), None, "Default", 1),
            enabled: false,
            available: true,
            locked: false,
        };
        let mut editor = Editor {
            review: Some(gate.scope),
            ..Default::default()
        };
        let width = 272.;
        let draw = |editor: &mut Editor, gate: &mut GateChoice, events| {
            let input = RawInput {
                events,
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 600.))),
                ..Default::default()
            };
            crate::ui::offscreen_frame(&ctx, input, |ui| {
                editor.gaming_condition(ui, gate, false, true, true);
            })
        };
        let frame = draw(&mut editor, &mut gate, vec![]);
        let mut start = None;
        let mut warning = false;
        for item in frame.shapes {
            if let Shape::Text(t) = item.shape
                && !t.galley.text().is_empty()
            {
                let area = t.visual_bounding_rect();
                assert!(
                    area.left() >= 0. && area.right() <= width,
                    "{language:?} {area:?} {:?}",
                    t.galley.text()
                );
                if t.galley.text() == tr("Start") {
                    start = Some(t.pos + t.galley.size() * 0.5);
                }
                warning |= t.galley.text()
                    == tr(
                        "This writes Snap Tap to the onboard profile. Switching profiles, disconnecting or closing the app unexpectedly can leave it off.",
                    );
            }
        }
        assert!(warning);
        assert!(!gate.enabled);
        let pos = start.expect("Start");
        let click = |pressed| {
            vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ]
        };
        draw(&mut editor, &mut gate, click(true));
        let wake = review_scope(Some(2), None, "Default", 1);
        assert_ne!(gate.scope, review_scope(Some(1), None, "Default", 2));
        assert_ne!(gate.scope, wake);
        assert_ne!(wake, review_scope(None, None, "Default", 1));
        gate.scope = wake;
        draw(&mut editor, &mut gate, click(false));
        assert!(editor.review.is_none());
        assert!(!gate.enabled);
        editor.review = Some(gate.scope);
        draw(&mut editor, &mut gate, vec![]);
        draw(&mut editor, &mut gate, click(true));
        draw(&mut editor, &mut gate, click(false));
        assert!(gate.enabled, "{language:?}");
        assert!(editor.review.is_none());
    }
    original.activate();
}
