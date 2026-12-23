//! Key pairs are entered on release. Keep partial pairs out of the profile
//! and discard an unfinished change on Escape, tab change or lost focus.
use super::*;
use std::collections::BTreeMap;
use table::priority::{Row, Rule};

#[derive(Default)]
pub(in crate::ui) struct Capture {
    row: Option<usize>,
    first: Option<u8>,
    error: Option<&'static str>,
    frame: Option<u64>,
}
impl Capture {
    fn start(&mut self, index: usize, first: Option<u8>) {
        *self = Self {
            row: Some(index),
            first,
            ..Default::default()
        };
    }
    pub fn active(&self) -> bool {
        self.row.is_some()
    }
    pub fn cancel(&mut self) {
        *self = Self::default();
    }
    fn release(&mut self, rule: &mut Rule, id: Option<u8>) {
        let Some(i) = self.row else {
            return;
        };
        let Some(id) = id else {
            self.error = Some("Choose a key on this keyboard.");
            return;
        };
        if self.first == Some(id)
            || rule
                .rows
                .iter()
                .enumerate()
                .any(|(j, r)| i != j && (r.first == id || r.second == id))
        {
            self.error = Some("That key is already in a pair. Choose a different key.");
            return;
        }
        self.error = None;
        let Some(first) = self.first else {
            self.first = Some(id);
            return;
        };
        if i == rule.rows.len() {
            rule.rows.push(Row {
                first,
                second: id,
                mode: 0,
            });
        } else if let Some(pair) = rule.rows.get_mut(i) {
            pair.first = first;
            pair.second = id;
        }
        self.cancel();
    }
    fn events(
        &mut self,
        ui: &mut Ui,
        rule: &mut Rule,
        keys: &BTreeMap<u8, &str>,
        map: &impl Fn(u8) -> Option<u8>,
    ) {
        let frame = ui.ctx().cumulative_frame_nr();
        if self.frame.is_some_and(|n| frame > n + 1) || !ui.is_enabled() || !ui.input(|i| i.focused)
        {
            self.cancel();
        }
        self.frame = Some(frame);
        if !self.active() {
            return;
        }
        ui.input_mut(|input| {
            input.events.retain(|event| {
                if !self.active() {
                    return true;
                }
                match event {
                    Event::Key {
                        key: Key::Escape, ..
                    } => {
                        self.cancel();
                        false
                    }
                    Event::Key {
                        key,
                        physical_key,
                        pressed,
                        repeat,
                        ..
                    } => {
                        if !pressed && !repeat {
                            let id = crate::recorder::usage(physical_key.unwrap_or(*key))
                                .and_then(map)
                                .filter(|v| keys.contains_key(v));
                            self.release(rule, id);
                        }
                        false
                    }
                    Event::Text(_) => false,
                    _ => true,
                }
            });
        });
    }
    pub fn show(
        &mut self,
        ui: &mut Ui,
        rule: &mut Rule,
        keys: &BTreeMap<u8, &str>,
        modes: &[&str],
        limit: usize,
        map: impl Fn(u8) -> Option<u8>,
    ) {
        self.events(ui, rule, keys, &map);
        let mut remove = None;
        for (i, row) in rule.rows.iter_mut().enumerate() {
            ui.push_id(("pair", i), |ui| {
                ui.horizontal_wrapped(|ui| {
                    let editing = self.row == Some(i);
                    let cap = |ui: &mut Ui, k: u8| {
                        ui.add_sized(
                            [84., 30.],
                            Button::new(*keys.get(&k).unwrap_or(&tr("Choose key")))
                                .selected(editing),
                        )
                        .on_hover_text(tr("Press a new key for this position"))
                        .clicked()
                    };
                    if cap(ui, row.first) {
                        self.start(i, None);
                    }
                    ui.label("+");
                    if cap(ui, row.second) {
                        self.start(i, Some(row.first));
                    }
                    if modes.len() > 1 {
                        ComboBox::from_id_salt("priority")
                            .width(148.)
                            .selected_text(tr(modes
                                .get(usize::from(row.mode))
                                .copied()
                                .unwrap_or("Priority")))
                            .show_ui(ui, |ui| {
                                for (i, &label) in modes.iter().enumerate() {
                                    ui.selectable_value(&mut row.mode, i as u8, tr(label));
                                }
                            });
                    }
                    if ui.small_button(tr("Remove")).clicked() {
                        remove = Some(i);
                    }
                });
            });
        }
        if let Some(i) = remove {
            rule.rows.remove(i);
            self.cancel();
            if rule.rows.is_empty() {
                rule.enabled = false;
            }
        }
        if self.active() {
            ui.horizontal_wrapped(|ui| {
                let prompt = if let Some(first) = self.first {
                    trf!(
                        "{0}   +   Press the second key",
                        keys.get(&first).unwrap_or(&"?")
                    )
                } else {
                    tr("Press the first key").into()
                };
                ui.colored_label(GREEN, &prompt);
                ComboBox::from_id_salt("choose-pair-key")
                    .width(124.)
                    .selected_text(tr("Select key"))
                    .show_ui(ui, |ui| {
                        for (&id, &label) in keys {
                            if ui.selectable_label(false, label).clicked() {
                                self.release(rule, Some(id));
                                ui.close();
                                break;
                            }
                        }
                    });
                if ui.button(tr("Cancel")).clicked() {
                    self.cancel();
                }
            });
            if let Some(error) = self.error {
                caption(ui, notice(error));
            }
        } else if rule.rows.len() < limit && ui.button(tr("+ Add pair")).clicked() {
            self.start(rule.rows.len(), None);
        }
        if self.active() {
            self.frame = Some(ui.ctx().cumulative_frame_nr());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn capture_waits_for_the_second_release_and_preserves_the_previous_pair() {
        let mut rule = Rule {
            enabled: true,
            rows: vec![Row {
                first: 31,
                second: 33,
                mode: 2,
            }],
        };
        let mut c = Capture::default();
        c.start(1, None);
        c.release(&mut rule, Some(31));
        assert!(c.error.is_some());
        c.release(&mut rule, Some(18));
        c.release(&mut rule, Some(18));
        assert_eq!(rule.rows.len(), 1);
        c.release(&mut rule, Some(32));
        assert_eq!(
            rule.rows[1],
            Row {
                first: 18,
                second: 32,
                mode: 0
            }
        );
        c.start(0, None);
        c.release(&mut rule, Some(12));
        c.cancel();
        assert_eq!(
            rule.rows[0],
            Row {
                first: 31,
                second: 33,
                mode: 2
            }
        );
        c.start(0, Some(31));
        c.release(&mut rule, Some(34));
        assert_eq!(
            rule.rows[0],
            Row {
                first: 31,
                second: 34,
                mode: 2
            }
        );
    }
}
