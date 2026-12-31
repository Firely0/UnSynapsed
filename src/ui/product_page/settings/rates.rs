use super::*;
use crate::catalog::levels::rates::{Edit, Reply, Request, TITLE, choice, label, rates};
fn field() -> String {
    key("Mic", "Microphone", TITLE)
}
impl App {
    pub(in crate::ui) fn received_rate(
        &mut self,
        pid: u16,
        profile: Option<String>,
        result: Reply,
    ) {
        if let Some(name) = profile {
            match &result {
                Ok(set) if rates(pid).contains(&set.hz) => {
                    let mut next = self.library.clone();
                    let bank = next.products.entry(PRODUCTS[&pid].model).or_default();
                    if bank.entries.contains_key(&name) {
                        bank.preferences
                            .entry(name)
                            .or_default()
                            .insert(field(), Preference::Choice(choice(pid, set.hz)));
                        self.update_library(next);
                    } else {
                        self.msg =
                            "The microphone rate changed, but this profile is no longer available."
                                .into();
                    }
                }
                Err(e) => self.msg = e.clone(),
                _ => {}
            }
        }
        if self.hardware.selected == Some(pid) && self.hardware.connected.contains(&pid) {
            self.hardware.rates.1 = Some(result);
            if self.hardware.message == "Waiting for the device…" {
                self.hardware.message.clear();
            }
        }
    }
    pub(super) fn sample_rate(&mut self, ui: &mut Ui, p: &Product, form: &Form) {
        let pid = p.pid;
        let frame = ui.ctx().cumulative_frame_nr();
        if frame > self.hardware.rates.0 + 1 {
            self.hardware.rates.1 = None;
        }
        self.hardware.rates.0 = frame;
        let ready = self.pending.is_none() && self.confirmation.is_none() && ui.is_enabled();
        ui.label(tr(TITLE));
        let Some(result) = self.hardware.rates.1.as_ref() else {
            ui.spinner();
            if ready {
                self.send(Job::SampleRate(Request { pid, edit: None }, None));
            }
            return;
        };
        let device = match result {
            Ok(d) => d,
            Err(error) => {
                caption(ui, notice(error));
                if primary(ui, tr("Refresh sampling rate"), ready) {
                    self.hardware.rates.1 = None;
                } else {
                    self.audio_report_button(ui, pid, crate::ui::report::Audio::Rate);
                }
                return;
            }
        };
        let stored = form
            .get(&field())
            .and_then(|val| {
                rates(pid)
                    .iter()
                    .find(|&&v| matches!(val,Preference::Choice(s)if s==&choice(pid,v)))
            })
            .copied();
        let busy = self
            .surround
            .as_ref()
            .is_some_and(|session| session.route.pid == pid)
            || self
                .app_audio
                .values()
                .any(|session| session.route.pid == pid)
            || self.mixer.session.is_some();
        let busy = busy || self.product.mic_check.is_some();
        if busy && !device.supported.is_empty() {
            caption(
                ui,
                tr("Stop applications using this microphone before changing the sampling rate."),
            );
        }
        let choices = rates(pid);
        let labels: Vec<_> = choices.iter().copied().map(label).collect();
        let names: Vec<_> = labels.iter().map(String::as_str).collect();
        let current = choices
            .iter()
            .position(|&hz| hz == device.hz)
            .unwrap_or(usize::MAX);
        let selected = enabled_option_strip_click(ui, &names, current, |i| {
            ready && !busy && device.supported.contains(&choices[i])
        })
        .map(|i| choices[i])
        .filter(|&hz| hz != device.hz);
        let mut line = format!("{} · {}", device.name, label(device.hz));
        if let Some(h) = stored
            && h != device.hz
        {
            line.push_str(&format!(" · {}", trf!("Profile {0}", label(h))));
        }
        caption(ui, line);
        if device.supported.is_empty() {
            caption(
                ui,
                if cfg!(target_os = "linux") {
                    tr("Your audio server manages this device’s sampling rate.")
                } else {
                    tr("No alternate rates are available for the current device format.")
                },
            );
        }
        if let Some(next) = selected {
            let name = self
                .library
                .products
                .get(&p.model)
                .map(|set| set.selected.clone())
                .unwrap_or_else(|| crate::product::Profiles::default().selected);
            self.confirmation = Some(Job::SampleRate(
                Request {
                    pid,
                    edit: Some(Box::new(Edit {
                        before: device.clone(),
                        next,
                    })),
                },
                Some(name),
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::levels::rates::Format;
    use eframe::egui::RawInput;

    #[test]
    fn dsp_sampling_rate_requires_confirmation_on_the_named_endpoint() {
        for pid in [0x58e, 0x5a6] {
            let ctx = Context::default();
            let mut app = App::workspace(&ctx);
            let p = &PRODUCTS[&pid];
            app.hardware.selected = Some(pid);
            app.hardware.connected = vec![pid];
            let panels = groups(&app, p, "Mic");
            assert_eq!(
                panels
                    .iter()
                    .flat_map(|g| &g.fields)
                    .filter(|f| f.label == TITLE)
                    .count(),
                1
            );
            let format = Format {
                id: "exact-capture".into(),
                name: "Selected mic".into(),
                hz: 48_000,
                supported: vec![48_000, 96_000],
                signature: vec![1, 2],
            };
            let mut frame = |events| {
                app.hardware.rates = (ctx.cumulative_frame_nr(), Some(Ok(format.clone())));
                crate::ui::offscreen_frame(
                    &ctx,
                    RawInput {
                        events,
                        ..Default::default()
                    },
                    |ui| app.sample_rate(ui, p, &Form::default()),
                )
            };
            super::super::tests::click_label(&mut frame, "96 kHz");
            let Some(Job::SampleRate(request, Some(_))) = app.confirmation else {
                panic!("missing review")
            };
            assert_eq!(request.pid, pid);
            let edit = request.edit.unwrap();
            assert_eq!(edit.before, format);
            assert_eq!(edit.next, 96_000);
            assert!(app.pending.is_none());
        }
    }
}
