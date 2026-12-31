//! Keep host rules, stored selectors and live controls separate, including
//! when the same receiver returns both rates in one reading.
use super::*;
use crate::{
    catalog::{Change, Control, Readback, Value, polling, restore, saved::setting_key},
    product::Preference,
    ui::hardware::{control_title, control_value, editor_settings, reading},
};

fn approval(pid: u16, c: Control, v: restore::Target) -> String {
    match v {
        restore::Target::Setting(value)
        | restore::Target::Speaker(restore::SpeakerEq::Bands(value)) => reading(pid, c, value),
        restore::Target::Speaker(restore::SpeakerEq::Preset(bank)) => tr(bank.label()).to_owned(),
        restore::Target::Equalizer { enabled, preset } => enabled
            .map(Value::Toggle)
            .into_iter()
            .chain(preset.map(Value::BandEq))
            .map(control_value)
            .collect::<Vec<_>>()
            .join(" · "),
    }
}

fn preference(p: &Preference) -> String {
    match p {
        Preference::Toggle(on) => control_value(Value::Toggle(*on)),
        Preference::Choice(s) => tr(s).to_owned(),
        Preference::Number(n) => n.to_string(),
        Preference::Color([r, g, b]) => format!("#{r:02X}{g:02X}{b:02X}"),
        // Complex editors keep their own detailed breakdown. Never dump
        // serialized paths, identifiers, bindings or indexes into this view.
        _ => String::new(),
    }
}

fn pref_title(key: &str) -> Option<String> {
    let [_, title, field] = key.split('\u{1f}').collect::<Vec<_>>()[..] else {
        return None;
    };
    let group = if title == "Synapse Override" {
        "UnSynapsed Override"
    } else {
        title
    };
    if field.starts_with("Full-Screen Polling Rate (") {
        return Some(tr("Full-Screen Polling Rate").into());
    }
    if field.is_empty() || group == field {
        return Some(tr(group).into());
    }
    Some(format!("{} · {}", tr(group), tr(field)))
}

impl Row {
    fn observe(&mut self, pid: u16, c: Control, live: Value, saved: Option<Value>) {
        let value = reading(pid, c, live);
        if live.app_rule() {
            self.app = Some(value);
        } else if c.reads_stored_profile(pid) || matches!(live, Value::StoredEq(_)) {
            self.onboard = Some(value);
        } else {
            self.device = Some(value);
            if let Some((_, hz)) = c.saved_polling() {
                self.onboard = Some(reading(pid, c, Value::Polling(hz)));
            }
        }
        if let Some(next) = saved {
            let comparison = Change {
                pid,
                control: c,
                previous: live,
                next,
            };
            self.different = !matches!(
                comparison.readback(&vec![(c, Ok(live))]),
                Readback::Confirmed | Readback::AppRule
            );
        }
    }
}

impl Report {
    pub(super) fn catalog(&mut self, app: &App, owner: &Owner, attached: bool) {
        let pid = owner.pid;
        let p = &PRODUCTS[&pid];
        let profiles = app.library.products.get(&p.model);
        let mut settings = profiles.map(|s| editor_settings(s, p)).unwrap_or_default();
        let (profile, shared) = if attached {
            app.restore_review(pid)
        } else {
            (None, None)
        };
        if self.current
            && let Some(slot) = owner.slot.as_ref()
        {
            self.capacity = app.reviewed_capacity(pid, slot);
        }
        let readings = if self.current {
            app.hardware.readings.as_slice()
        } else {
            &[]
        };
        let mut seen = BTreeSet::new();
        // Dynamic zone and receiver rows carry details unavailable in the
        // built-in control list. Never synthesize a live row from the latter.
        for c in readings
            .iter()
            .map(|r| r.0)
            .chain(p.controls.iter().copied())
        {
            let key = setting_key(c);
            if !seen.insert(key.clone()) || c.read_only() {
                continue;
            }
            let observed = readings.iter().find(|r| r.0 == c);
            let saved = settings.remove(&key);
            let mut row = Row::named(tr(control_title(pid, c)));
            row.firmware = restore::firmware_setting(p.model, c);
            row.saved = saved.map(|v| reading(pid, c, v));
            row.pending = app.mismatched_control(pid) == Some(c);
            let tunneled = app.hardware.radios.contains_key(&pid) && c.original_receiver_only();
            if !tunneled {
                if let Some(v) = shared.as_ref().and_then(|r| r.approved_setting(c)) {
                    row.reconnect = Some(format!("{} · {}", tr("Shared"), approval(pid, c, v)));
                } else if let Some(v) = profile.as_ref().and_then(|r| r.approved_setting(c)) {
                    row.reconnect = Some(approval(pid, c, v));
                }
            }
            if c.live_only_for(pid) && saved.is_none() && row.reconnect.is_none() {
                continue;
            }
            let draft = match observed {
                Some((_, Ok(live), edit)) if c != Control::StreamBrightness && !tunneled => {
                    row.observe(pid, c, *live, saved);
                    edit.filter(|v| v != live)
                }
                Some(_) => {
                    // In particular, StreamBrightness may be acknowledged
                    // without any GET. Never present that as a reading.
                    row.pending |= saved.is_some() || row.reconnect.is_some();
                    None
                }
                None => app.hardware.profile_draft(pid, &owner.name, &key),
            };
            row.draft = draft
                .filter(|v| Some(*v) != saved)
                .map(|v| reading(pid, c, v));
            self.push(row);
        }
        // Preserve local values for disconnected dynamic zones. Their
        // presence alone cannot establish a device reading or approval.
        for (key, v) in settings {
            let title = if let Some(zone) = key.strip_prefix("zone-") {
                format!("{} · {zone}", tr("Brightness"))
            } else if let Some(zone) = key.strip_prefix("effect-") {
                format!("{} · {zone}", tr("Effect"))
            } else {
                tr(&key).to_owned()
            };
            let mut row = Row::named(title);
            row.saved = Some(control_value(v));
            self.push(row);
        }

        let saved = profiles.and_then(|s| s.preferences.get(&owner.name));
        let draft = app.profile_preference_edits(p.model, &owner.name);
        let rate = polling::preference(pid);
        let battery = attached && app.approved_dock_battery(pid).is_some();
        for key in saved
            .into_iter()
            .chain(draft)
            .flat_map(|p| p.keys())
            .collect::<BTreeSet<_>>()
        {
            let Some(title) = pref_title(key) else {
                continue;
            };
            let mut row = Row::named(title);
            let value = saved.and_then(|s| s.get(key));
            row.saved = value.map(preference);
            row.draft = draft
                .and_then(|s| s.get(key))
                .filter(|v| Some(*v) != value)
                .map(preference);
            if *key == rate
                && let Some(rule) = profile.as_ref().and_then(|r| r.rules.polling)
            {
                row.reconnect = Some(control_value(Value::Polling(rule.fullscreen)));
            }
            if battery
                && *key == crate::product::preference_key("Lighting", "Effects", "Quick Effect")
            {
                row.reconnect = Some(tr("Battery Level").into());
            }
            self.push(row);
        }
        let mut assignments = Row::named(tr("Button assignments"));
        if let Some(layers) = profiles.and_then(|s| s.entries.get(&owner.name)) {
            let n = layers[0].len() + layers[1].len();
            assignments.saved = (n > 0).then(|| n.to_string());
        }
        if let Some(r) = profile {
            let count = r.approved_buttons();
            assignments.reconnect = (count > 0).then(|| count.to_string());
            if r.rules.lighting.is_some() {
                let mut row = Row::named(tr("Lighting rules"));
                row.reconnect = Some(String::new());
                self.push(row);
            }
        }
        self.push(assignments);
    }
}
