//! One explicit session on one laptop. The displayed status is distinct
//! from a reviewed setting or a local keyboard assignment.
use super::*;
use crate::catalog::system::{
    indicators::{self, Command, Snapshot, Status, TITLE},
    panel::{Pad, Setting},
};

const FOLLOW: &str = "Follow changes to laptop settings until sleep, disconnection or exit.";
const TRACK: &str = "The keyboard indicator follows the touchpad setting.";
const MUTE: &str = "Show speaker and microphone mute status on the keyboard";
const AUDIO: &str =
    "Reads mute status for the default speaker and microphone. No audio is captured.";

fn rows(values: Snapshot) -> Vec<String> {
    let mut lines = Vec::new();
    let toggle = |v: bool| if v { "Enabled" } else { "Disabled" };
    let muted = |v: bool| if v { "Muted" } else { "Unmuted" };
    for (name, value) in [
        (
            "Function Key Primary",
            values.function.map(|v| {
                if v {
                    "Function keys"
                } else {
                    "Multimedia Keys"
                }
            }),
        ),
        ("Gaming Mode", values.gaming.map(toggle)),
        ("Performance Modes", values.mode),
        ("One full charge", values.charge.map(toggle)),
        ("Vapor Chamber Lighting", values.vapor.map(toggle)),
        ("Trackpad", values.pad.map(|v| Setting::Trackpad(v).label())),
        ("Speaker", values.mute.speaker.map(muted)),
        ("Microphone", values.mute.mic.map(muted)),
    ] {
        if let Some(value) = value {
            lines.push(format!("{} · {}", tr(name), tr(value)));
        }
    }
    if let Some(rate) = values.rate {
        lines.push(format!("{} · {}", tr("Refresh Rate"), screens::hz(rate)));
    }
    lines
}

fn current(app: &App, status: Status) -> bool {
    let unit = status.device;
    app.hardware.arrival(unit.pid) == Some(unit) && app.hardware.connected.contains(&unit.pid)
}
impl App {
    pub(in crate::ui) fn indicator_confirmation(command: Command) -> String {
        let Command::Start { device, audio, .. } = command else {
            return String::new();
        };
        let mut lines = vec![PRODUCTS[&device.pid].name.to_owned(), tr(FOLLOW).to_owned()];
        if indicators::pad_light(device.pid) {
            lines.push(tr(TRACK).into());
        }
        if audio {
            lines.push(tr(MUTE).into());
            lines.push(tr(AUDIO).into());
        }
        lines.join("\n")
    }

    pub(in crate::ui) fn receive_indicators(&mut self, reply: Result<Option<Status>, String>) {
        let previous = self.hardware.indicators.take();
        self.hardware.indicator_audio = None;
        if let Some(status) = previous
            && !matches!(reply, Ok(Some(next)) if next.device == status.device && current(self, next))
        {
            self.notify_laptop(status.device.pid, None);
        }
        match reply {
            Ok(Some(status)) if current(self, status) => {
                self.hardware.indicators = Some(status);
                if let Some(old) = previous.filter(|p| p.device == status.device) {
                    let lines = rows(status.values.changes(old.values));
                    if !lines.is_empty() {
                        let change = lines.join(" · ");
                        self.notify_laptop(status.device.pid, Some(change.clone()));
                        if self.hardware.selected == Some(status.device.pid) {
                            self.hardware.message = change;
                        }
                    }
                }
            }
            Ok(Some(_)) => self.hardware.message = tr(indicators::STOPPED).into(),
            Ok(None) => self.hardware.message.clear(),
            Err(e) => self.hardware.message = notice(&e),
        }
    }

    pub(super) fn indicator_card(&mut self, ui: &mut Ui, p: &Product) {
        let pid = p.pid;
        if !indicators::supported(pid) {
            return;
        }
        heading(ui, tr(TITLE));
        if let Some(status) = self.hardware.indicators {
            if current(self, status) && status.device.pid == pid {
                for line in rows(status.values) {
                    ui.label(line);
                }
                if status.audio
                    && (status.values.mute.speaker.is_none() || status.values.mute.mic.is_none())
                {
                    caption(ui, tr(indicators::AUDIO_UNAVAILABLE));
                }
                if indicators::pad_light(pid)
                    && matches!(status.values.pad, None | Some(Pad::External))
                {
                    caption(ui, format!("{} · {}", tr("Trackpad"), tr("Unavailable")));
                }
            }
            if self.pending.is_none() && command(ui, tr("Stop")).clicked() {
                self.send(Job::Indicators(Command::Stop));
            }
            return;
        }
        caption(ui, tr(FOLLOW));
        let Some(device) = self.hardware.arrival(pid).filter(|unit| {
            !unit.bluetooth
                && unit.pid == pid
                && self.hardware.connected.contains(&pid)
                && self.hardware.selected == Some(pid)
                && self
                    .hardware
                    .display_rows()
                    .iter()
                    .any(|(_, v, _)| v.is_ok())
        }) else {
            caption(ui, tr("Read controls first"));
            return;
        };
        if indicators::pad_light(pid) {
            caption(ui, tr(TRACK));
        }
        let mut audio =
            indicators::mute_lights(pid) && self.hardware.indicator_audio == Some(device);
        if indicators::mute_lights(pid) {
            if ui.checkbox(&mut audio, tr(MUTE)).changed() {
                self.hardware.indicator_audio = audio.then_some(device);
            }
            if audio {
                caption(ui, tr(AUDIO));
            }
        }
        let Some(generation) = self.input_generation() else {
            return;
        };
        let action = Command::Start {
            device,
            audio,
            generation,
        };
        if action.lights() && !self.hardware.allows_lighting(pid) {
            caption(ui, tr(crate::catalog::scenes::MANAGEMENT_DISABLED));
        } else if primary(ui, tr("Start"), self.pending.is_none()) {
            self.confirmation = Some(Job::Indicators(action));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{self, units::Unit};

    #[test]
    fn laptop_shortcuts_are_explicit_and_microphone_status_has_separate_consent() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        for (&pid, p) in PRODUCTS.iter() {
            let target = indicators::supported(pid);
            if p.family != "Laptop" {
                assert!(!target);
                continue;
            }
            assert_eq!(
                groups(&app, p, "Customize")
                    .iter()
                    .filter(|group| group.name == TITLE)
                    .count(),
                usize::from(target)
            );
            if !target {
                continue;
            }
            assert!(layout::matches_extra(p, "laptop shortcuts"));
            let device = Unit::new(pid, b"laptop", 7);
            app.hardware.selected = Some(pid);
            app.hardware.connected = vec![pid];
            app.hardware.arrivals.insert(pid, device);
            app.hardware.readings = vec![(
                catalog::Control::Laptop(catalog::system::panel::Field::Trackpad),
                Ok(catalog::Value::Laptop(Setting::Trackpad(Pad::Enabled))),
                None,
            )];
            let _ = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                app.indicator_card(ui, p)
            });
            assert!(app.pending.is_none() && app.confirmation.is_none());
            assert!(app.hardware.indicators.is_none() && app.hardware.indicator_audio.is_none());
            for audio in [false, true] {
                if audio && !indicators::mute_lights(pid) {
                    continue;
                }
                let start = Command::Start {
                    device,
                    audio,
                    generation: 1,
                };
                let text = App::indicator_confirmation(start);
                assert!(text.contains(tr(FOLLOW)));
                assert_eq!(text.contains(tr(TRACK)), indicators::pad_light(pid));
                assert_eq!(text.contains(tr(MUTE)), audio);
                assert_eq!(text.contains(tr(AUDIO)), audio);
            }
        }
    }

    #[test]
    fn duplicate_laptop_events_never_replay_a_shortcut_or_replace_a_draft() {
        let mut app = App::workspace(&Context::default());
        let pid = 0x02e1;
        let device = Unit::new(pid, b"internal", 1);
        app.hardware.arrivals.insert(pid, device);
        app.hardware.selected = Some(pid);
        app.hardware.connected = vec![pid];
        app.hardware.readings = vec![(
            catalog::Control::BladeGame,
            Ok(catalog::Value::Toggle(false)),
            Some(catalog::Value::Toggle(true)),
        )];
        let before = app.hardware.readings.clone();
        let mut status = Status {
            device,
            audio: true,
            values: Snapshot {
                function: Some(false),
                gaming: Some(false),
                ..Default::default()
            },
        };
        app.hardware.message = "before".into();
        app.receive_indicators(Ok(Some(status)));
        assert_eq!(app.hardware.message, "before");
        status.values.function = Some(true);
        status.values.gaming = Some(true);
        app.receive_indicators(Ok(Some(status)));
        assert!(app.hardware.message.contains(tr("Gaming Mode")));
        assert!(app.hardware.message.contains(tr("Function keys")));
        app.hardware.message = "after".into();
        app.receive_indicators(Ok(Some(status)));
        assert_eq!(app.hardware.message, "after");
        app.hardware
            .arrivals
            .insert(pid, Unit::new(pid, b"internal", 2));
        app.receive_indicators(Ok(Some(status)));
        assert!(app.hardware.indicators.is_none());
        assert_eq!(app.hardware.readings, before);
        assert!(app.pending.is_none() && app.confirmation.is_none());
    }
}
