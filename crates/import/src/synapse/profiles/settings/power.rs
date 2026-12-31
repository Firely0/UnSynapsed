//! A source setting is not an authorization to run a full-screen rule.
//! Keep the original switch for review, independent of both saved rates.

use super::*;
use crate::catalog::polling;

// The profile editor writes numeric OFF/ON and tests for exactly 1 when
// loading a switch. Some device templates start with a boolean false.
pub(in crate::synapse::profiles) fn polling_state(d: &Value) -> Result<Option<bool>> {
    let Some(state) = d["inGamePollingRate"].get("state") else {
        return Ok(None);
    };
    if state == false || state == 0 {
        Ok(Some(false))
    } else if state == 1 {
        Ok(Some(true))
    } else {
        bail!("Unrecognized in-game polling state. Check Smart Polling before use.")
    }
}

pub(in crate::synapse::profiles) const ON: &str =
    "In-game switching was on in Synapse. Import did not start Smart Polling.";

impl Settings {
    pub(super) fn retain_polling_state(&mut self, d: &Value) {
        match polling_state(d) {
            Ok(Some(on)) => {
                self.local
                    .insert(polling::imported_switch(), Preference::Toggle(on));
            }
            Ok(None) => (),
            Err(_) => self.skipped += 1,
        }
    }

    pub(in crate::synapse::profiles) fn polling_note(&self, data: &Value) -> Option<String> {
        if !data["inGamePollingRate"].is_object() {
            return None;
        }
        if self.local.get(&polling::imported_switch()) == Some(&Preference::Toggle(true)) {
            return Some(ON.into());
        }
        if PRODUCTS[&self.model].family == "Mouse" {
            return polling_state(data).err().map(|e| e.to_string());
        }
        None
    }

    pub(super) fn timer_fields(&mut self, d: &Value) {
        // Verified device-wide keyboard timers use whole minutes and a
        // separate enabled flag. The profile-template sleepModeInSeconds
        // and ledPowerSettings have no verified role in those setters.
        self.copy_fields(
            d,
            "Power",
            "Dim Lighting",
            &[
                ("Enabled", "/dimLighting/isEnabled"),
                ("Timeout", "/dimLighting/value"),
            ],
        );
        let power = d.get("powerSaving");
        let timeout = power.and_then(|v| v.get("value"));
        let invalid = power.is_some_and(|v| !v.is_object()) || timeout.is_some_and(Value::is_null);
        if invalid {
            self.skipped += 1;
        }
        for title in ["Wireless Power Saving", "Power Saving"] {
            self.property("Power", title, "Enabled", &d["powerSaving"]["isEnabled"]);
            if !invalid {
                self.property(
                    "Power",
                    title,
                    "Timeout",
                    timeout.unwrap_or(&d["powerSavingValue"]),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::timers::Field;
    use serde_json::json;

    #[test]
    fn changing_only_the_synapse_switch_keeps_both_transport_rates_and_no_permission() {
        let mut dual = 0;
        let mut radio_only = 0;
        for model in [
            0xbe, 0xc0, 0xc4, 0xcc, 0xd6, 0xdd, 0xde, 0xe2, 0xe5, 0xeb, 0xef, 0xb005, 0xb007,
            0xb00a,
        ] {
            let p = &PRODUCTS[&model];
            let mut d = json!({"pollingRate":125,"pollingRateWireless":500,
                "inGamePollingRate":{"wired":500,"wireless":1000,"state":0}});
            let mut off = Settings::read(p, &d);
            d["inGamePollingRate"]["state"] = json!(1);
            let mut on = Settings::read(p, &d);
            assert_eq!(off.connections, on.connections, "{model:04X}");
            assert_eq!(off.axes, on.axes);
            assert_eq!(
                off.local.remove(&polling::imported_switch()),
                Some(Preference::Toggle(false)),
                "{model:04X}"
            );
            assert_eq!(
                on.local.remove(&polling::imported_switch()),
                Some(Preference::Toggle(true))
            );
            assert_eq!(off.local, on.local);
            let mut wired = false;
            let mut wireless = false;
            for product in PRODUCTS.values().filter(|q| {
                q.model == model && matches!(q.variant, "Main" | "Receiver") && q.switching()
            }) {
                let pid = product.pid;
                let (desktop, game) = if product.mouse_receiver() {
                    wireless = true;
                    (500, 1000)
                } else {
                    wired = true;
                    (125, 500)
                };
                assert_eq!(
                    on.connections.get(&pid).and_then(|v| v.get("Polling")),
                    Some(&Setting::Polling(desktop)),
                    "{pid:04X}"
                );
                assert_eq!(
                    on.local[&polling::preference(pid)],
                    Preference::Number(game),
                    "{pid:04X}"
                );
            }
            assert!(wireless, "{model:04X}");
            if wired { dual += 1 } else { radio_only += 1 }
        }
        assert_eq!((dual, radio_only), (11, 3));
    }

    #[test]
    fn malformed_source_switch_never_enables_a_dedicated_or_catalog_rule() -> Result<()> {
        let mut d = fixtures::example();
        d["sidePanelMappings"] = json!({});
        d["inGamePollingRate"]["wireless"] = json!(500);
        let p = &PRODUCTS[&0xcc];
        for state in [
            json!(false),
            json!(0),
            json!(1),
            json!(true),
            json!(2),
            json!("1"),
            Value::Null,
        ] {
            d["inGamePollingRate"]["state"] = state.clone();
            let generic = Settings::read(p, &d);
            let mut notes = Vec::new();
            let mouse = parse_record(&d, Target::Mouse, &mut notes)?;
            assert_eq!(mouse.smart, state == 1);
            assert_eq!(mouse.game_hz, 500);
            assert_eq!(
                generic.local[&polling::preference(0xcd)],
                Preference::Number(500)
            );
            let valid = state == 0 || state == 1 || state == false;
            assert_eq!(
                generic.local.get(&polling::imported_switch()),
                valid.then_some(&Preference::Toggle(state == 1))
            );
            assert_eq!(
                notes.iter().any(|n| n.contains("Unrecognized in-game")),
                !valid
            );
            let message = generic.polling_note(&d);
            assert_eq!(message.as_deref() == Some(ON), state == 1);
            assert_eq!(message.is_some(), state == 1 || !valid);
        }
        d["inGamePollingRate"] = json!({"state":1,"wired":0,"wireless":999});
        assert!(
            !Settings::read(p, &d)
                .local
                .contains_key(&polling::imported_switch())
        );
        Ok(())
    }

    #[test]
    fn every_verified_timer_uses_its_minute_grid_and_ignores_template_only_fields() {
        let mut connections = 0;
        for p in PRODUCTS.values() {
            let timers: Vec<_> = p
                .controls
                .iter()
                .filter_map(|c| match c {
                    Control::Timer(Field::GlobalDim, _) => None,
                    Control::Timer(field, _) => Some(*field),
                    _ => None,
                })
                .collect();
            if timers.is_empty() {
                continue;
            }
            connections += 1;
            let mut data = json!({"powerSaving":{"isEnabled":false,"value":15},
                "dimLighting":{"isEnabled":false,"value":5},"powerSavingValue":2});
            let first = Settings::read(p, &data);
            for timer in timers {
                let expected = match timer {
                    Field::DimTime(_) => Setting::Sleep(300),
                    Field::SleepTime(_) => Setting::Sleep(900),
                    _ => Setting::Toggle(false),
                };
                assert_eq!(
                    first.connections[&p.pid].get(timer.label()),
                    Some(&expected),
                    "{:04X} {timer:?}",
                    p.pid
                );
            }
            for (field, value) in [
                ("sleepModeInSeconds", json!(120)),
                ("ledPowerSettings", json!({"idleState":1,"idleValue":300})),
                (
                    "ledPowerSettings",
                    json!({"idleState":0,"ileStateValue":12}),
                ),
            ] {
                data[field] = value;
                let changed = Settings::read(p, &data);
                assert_eq!(first.connections, changed.connections);
                assert_eq!(first.local, changed.local);
                assert_eq!(first.skipped, changed.skipped);
            }
        }
        assert!(connections >= 30);
    }

    #[test]
    fn old_timeout_is_only_a_fallback_for_an_absent_nested_value() {
        let p = &PRODUCTS[&0x2d7];
        let mut d = json!({"powerSaving":{"isEnabled":false},"powerSavingValue":10});
        let read = |d: &Value| Settings::read(p, d).connections[&p.pid].clone();
        assert_eq!(read(&d)["Sleep after"], Setting::Sleep(600));
        for value in [Value::Null, json!(0), json!(72), json!("invalid")] {
            d["powerSaving"]["value"] = value;
            let settings = read(&d);
            assert_eq!(
                settings["Enter sleep mode when idle"],
                Setting::Toggle(false)
            );
            assert!(!settings.contains_key("Sleep after"));
        }
        d["powerSaving"]["value"] = json!(5);
        assert_eq!(read(&d)["Sleep after"], Setting::Sleep(300));
    }
}
