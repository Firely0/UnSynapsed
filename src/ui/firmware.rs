//! User-initiated lookups only. USB work stays on the serialized device
//! worker. A slow website must never stall a profile change or input release.
use super::*;
use crate::catalog::{
    PRODUCTS, Product,
    firmware::{
        Installed, Target, Version,
        publication::{self, Publication},
    },
};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

#[derive(Default)]
pub(super) struct State {
    target: Option<Target>,
    arrival: Option<crate::catalog::units::Unit>,
    incoming: Option<Receiver<Result<Publication, String>>>,
    reference: Option<Result<Publication, String>>,
    reading: Option<RequestId>,
    installed: Option<Result<Installed, String>>,
}

impl State {
    fn busy(&self) -> bool {
        self.incoming.is_some() || self.reading.is_some()
    }
    fn select(&mut self, target: Option<Target>, arrival: Option<crate::catalog::units::Unit>) {
        if self.target != target || self.arrival != arrival {
            *self = Self {
                target,
                arrival,
                ..Self::default()
            };
        }
    }
    fn request(&mut self, ctx: &Context, model: u16) {
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        self.installed = None;
        self.reference = None;
        match std::thread::Builder::new()
            .name("firmware-check".into())
            .spawn(move || {
                let _ = tx.send(publication::check(model).map_err(|e| e.to_string()));
                ctx.request_repaint();
            }) {
            Ok(_) => self.incoming = Some(rx),
            Err(e) => self.reference = Some(Err(e.to_string())),
        }
    }
    fn poll(&mut self) {
        if let Some(rx) = &self.incoming {
            self.reference = Some(match rx.try_recv() {
                Ok(result) => result,
                Err(TryRecvError::Disconnected) => Err("Firmware lookup stopped.".into()),
                Err(TryRecvError::Empty) => return,
            });
            self.incoming = None;
        }
    }
    pub(super) fn installed(
        &mut self,
        request: Option<RequestId>,
        target: Target,
        result: Result<Installed, String>,
    ) {
        if request.is_some() && self.reading == request && self.target == Some(target) {
            self.reading = None;
            self.installed = Some(result);
        }
    }
    pub(super) fn stopped(&mut self, reason: &str) {
        if self.reading.take().is_some() {
            self.installed = Some(Err(reason.into()));
        }
    }
}

fn target(browser: &hardware::Browser, pid: u16) -> Target {
    Target {
        pid,
        via: browser
            .dock_route(pid)
            .map(|r| r.pid)
            .or_else(|| browser.radios.get(&pid).copied()),
    }
}

// Dock-routed targets borrow the physical receiver's arrival, just as
// ordinary radio children do. A replacement at the same port is a new Unit.
fn arrival(browser: &hardware::Browser, target: Target) -> Option<crate::catalog::units::Unit> {
    browser.arrival(target.via.unwrap_or(target.pid))
}

fn support(p: &Product) -> String {
    let name = p
        .name
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("%20");
    format!("https://mysupport.razer.com/app/answers/list/kw/{name}%20firmware")
}

fn comparison(
    label: &str,
    current: Option<Version>,
    listed: Option<Version>,
    applicable: bool,
) -> Option<String> {
    Some(match (current, listed) {
        (Some(now), Some(new)) if now < new && applicable => {
            trf!("{0} {1}  ·  Update available {2}", label, now, new)
        }
        (Some(now), Some(new)) if now == new => {
            trf!("{0} {1}  ·  Matches Razer’s listing", label, now)
        }
        (Some(now), Some(new)) => trf!("{0} {1}  ·  Razer lists {2}", label, now, new),
        (Some(now), None) => format!("{label} {now}"),
        (None, Some(new)) => trf!(
            "{0}  ·  Razer lists {1}  ·  Installed version unknown",
            label,
            new
        ),
        (None, None) => return None,
    })
}

impl App {
    pub(super) fn retain_firmware_target(&mut self) {
        if let Some(previous) = self.firmware.target
            && (!self.hardware.connected_models().contains(&previous.pid)
                || target(&self.hardware, previous.pid) != previous
                || arrival(&self.hardware, previous) != self.firmware.arrival)
        {
            self.firmware.select(None, None);
        }
    }

    fn website_link(&mut self, ui: &mut Ui, title: &str, url: String) {
        if ui.link(title).on_hover_text(&url).clicked() {
            self.open_website(url);
        }
    }

    pub(super) fn firmware_card(&mut self, parent: &mut Ui) {
        card(parent, |ui| {
            heading(ui, tr("Device firmware"));
            let products: Vec<_> = self
                .hardware
                .connected_models()
                .into_iter()
                .filter_map(|pid| PRODUCTS.get(&pid))
                .filter(|p| !matches!(p.variant, "Shared") && p.family != "Hue")
                .collect();
            let Some(p) = products
                .iter()
                .copied()
                .find(|p| self.firmware.target.is_some_and(|t| t.pid == p.pid))
                .or_else(|| products.first().copied())
            else {
                caption(
                    ui,
                    if self.devices.cards.is_empty() {
                        tr("Connect a device to check its firmware.")
                    } else {
                        tr(
                            "Open a numbered device from the dashboard, then return to Settings to check its firmware.",
                        )
                    },
                );
                return;
            };
            let mut pid = p.pid;
            let number = self.devices.current.map(|(_, number)| number);
            let label = |p: &Product| match number {
                Some(n) => format!("{} ({n}) · {:04X}", p.name, p.pid),
                None => format!("{} · {:04X}", p.name, p.pid),
            };
            ui.add_enabled_ui(!self.firmware.busy(), |ui| {
                ComboBox::from_id_salt("firmware-product")
                    .width(ui.available_width())
                    .selected_text(label(p))
                    .show_ui(ui, |ui| {
                        for p in &products {
                            ui.selectable_value(&mut pid, p.pid, label(p));
                        }
                    });
            });
            let p = &PRODUCTS[&pid];
            let selected = target(&self.hardware, pid);
            self.firmware
                .select(Some(selected), arrival(&self.hardware, selected));
            self.firmware.poll();
            let published = PRODUCTS
                .get(&p.model)
                .is_some_and(|base| base.variant == "Main");
            if published {
                caption(
                    ui,
                    tr(
                        "Checking sends the model ID to Razer. Use Razer’s updater to install firmware.",
                    ),
                );
            } else {
                caption(
                    ui,
                    tr("Use Razer Support to check for firmware for this model."),
                );
            }
            if p.family == "Laptop" {
                caption(
                    ui,
                    tr("Check BIOS and embedded controller updates separately on Razer Support."),
                );
            }
            ui.horizontal_wrapped(|ui| {
                if published
                    && primary(
                        ui,
                        tr("Check firmware"),
                        !self.firmware.busy() && self.pending.is_none() && !self.pair.busy(),
                    )
                {
                    self.firmware.request(ui.ctx(), p.model);
                    if selected.readable() {
                        if !self.stopped
                            && let Ok(id) = self.submit(Job::Firmware(selected))
                        {
                            self.firmware.reading = Some(id);
                        } else {
                            self.firmware.installed =
                                Some(Err("Reconnect the device and try again.".into()));
                        }
                    }
                }
                self.website_link(ui, tr("Razer Support"), support(p));
            });
            if self.firmware.busy() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    caption(ui, tr("Checking firmware…"));
                });
                return;
            }
            let Some(reference) = &self.firmware.reference else {
                return;
            };
            let current = match &self.firmware.installed {
                Some(Ok(versions)) => Some(versions),
                Some(Err(reason)) => {
                    caption(
                        ui,
                        trf!("Couldn’t read the installed version. {0}", notice(reason)),
                    );
                    None
                }
                None => None,
            };
            let published = match reference {
                Ok(info) => {
                    if info.device.is_none() && info.receiver.is_none() {
                        caption(
                            ui,
                            tr(
                                "Razer’s Synapse listing has no firmware version for this model. Check Razer Support.",
                            ),
                        );
                    }
                    Some(info)
                }
                Err(reason) => {
                    caption(
                        ui,
                        trf!("Couldn’t check Razer’s listing. {0}", notice(reason)),
                    );
                    None
                }
            };
            let needs = published.map_or(&[][..], |v| v.requires.as_slice());
            let applicable =
                needs.is_empty() || needs.iter().any(|id| self.hardware.connected.contains(id));
            if !applicable {
                let devices = needs
                    .iter()
                    .map(|id| {
                        PRODUCTS
                            .get(id)
                            .map_or_else(|| format!("USB {id:04X}"), |p| p.name.to_owned())
                    })
                    .collect::<Vec<_>>()
                    .join(&format!(" {} ", tr("or")));
                caption(
                    ui,
                    trf!("Razer lists this version for use with {0}.", devices),
                );
            }
            if let Some(line) = comparison(
                tr(selected.device_label()),
                current.and_then(|i| i.device),
                published.and_then(|p| p.device),
                applicable,
            ) {
                ui.label(line);
            }
            if let Some(line) = comparison(
                tr("Receiver"),
                current.and_then(|i| i.receiver),
                published
                    .filter(|_| selected.has_receiver())
                    .and_then(|p| p.receiver),
                applicable,
            ) {
                ui.label(line);
            }
            if applicable && let Some(link) = published.and_then(|p| p.guide.clone()) {
                self.website_link(ui, tr("Razer firmware updater guide"), link);
                caption(
                    ui,
                    tr("Confirm your exact model and connection on Razer’s page before updating."),
                );
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comparison_requires_a_known_version_and_matching_prerequisites() {
        let a = Version::reported([1, 9, 0, 0]);
        let b = Version::reported([1, 10, 0, 0]);
        assert!(
            comparison("Device", a, b, true)
                .unwrap()
                .contains("Update available 1.10.0.0")
        );
        for (now, listing, applicable) in [
            (b, a, true),
            (a, a, true),
            (a, b, false),
            (None, b, true),
            (b, None, true),
        ] {
            let text = comparison("Receiver", now, listing, applicable).unwrap();
            assert!(text.starts_with("Receiver"));
            assert!(!text.contains("Update available"));
        }
        assert!(comparison("Device", None, None, true).is_none());
    }

    #[test]
    fn a_new_check_rejects_late_reads_and_publications_on_the_same_port() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let pid = 0xa8;
        app.hardware.discovered(Ok(vec![pid]));
        let direct = target(&app.hardware, pid);
        app.firmware
            .select(Some(direct), arrival(&app.hardware, direct));
        // Get two request IDs from the idle worker without any hardware I/O.
        let old = app.worker.submit(Job::StopBrowser).unwrap();
        app.firmware.reading = Some(old);
        let (tx, rx) = channel();
        app.firmware.incoming = Some(rx);
        app.hardware.discovered(Ok(vec![]));
        app.retain_firmware_target();
        assert!(!app.firmware.busy());
        assert!(tx.send(Ok(Publication::default())).is_err());
        app.hardware.discovered(Ok(vec![pid]));
        app.firmware
            .select(Some(direct), arrival(&app.hardware, direct));
        let current = app.worker.submit(Job::StopBrowser).unwrap();
        app.firmware.reading = Some(current);
        app.firmware.installed(Some(old), direct, Err("old".into()));
        assert!(app.firmware.busy() && app.firmware.installed.is_none());
        let via = Target {
            pid,
            via: Some(0xa4),
        };
        app.firmware
            .installed(Some(current), via, Err("other route".into()));
        assert!(app.firmware.busy() && app.firmware.installed.is_none());
        app.firmware
            .installed(Some(current), direct, Ok(Installed::default()));
        assert!(!app.firmware.busy());
        assert_eq!(app.firmware.installed, Some(Ok(Installed::default())));
        app.hardware.radios.insert(pid, 0xa4);
        app.retain_firmware_target();
        assert!(app.firmware.installed.is_none());
    }

    #[test]
    fn replacement_on_same_route_invalidates_firmware_results() {
        use crate::catalog::units::Unit;
        use crate::model::{DOCK, WIRED};
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        for (pid, via) in [(0xa8, None), (0xa8, Some(0xa4)), (WIRED, Some(DOCK))] {
            if via == Some(DOCK) {
                app.hardware.discovered(Ok(vec![DOCK]));
                app.hardware.paired_routes.insert(DOCK);
            } else {
                app.hardware.discovered(Ok(vec![pid]));
            }
            if let Some(receiver) = via.filter(|&via| via != DOCK) {
                app.hardware.radios.insert(pid, receiver);
            }
            let selected = target(&app.hardware, pid);
            let physical = via.unwrap_or(pid);
            assert_eq!(selected.via, via);
            assert_eq!(Job::Firmware(selected).arrival_pid(), Some(physical));
            app.hardware
                .arrivals
                .insert(physical, Unit::new(physical, b"port", 1));
            app.firmware
                .select(Some(selected), arrival(&app.hardware, selected));
            let old = app.worker.submit(Job::StopBrowser).unwrap();
            app.firmware.reading = Some(old);
            app.firmware.installed = Some(Ok(Installed::default()));
            let (tx, rx) = channel();
            app.firmware.incoming = Some(rx);
            app.retain_firmware_target();
            assert!(app.firmware.busy());
            app.hardware
                .arrivals
                .insert(physical, Unit::new(physical, b"port", 2));
            app.retain_firmware_target();
            assert!(app.firmware.target.is_none());
            assert!(app.firmware.installed.is_none());
            assert!(!app.firmware.busy());
            assert!(tx.send(Ok(Publication::default())).is_err());
            app.firmware
                .select(Some(selected), arrival(&app.hardware, selected));
            app.firmware
                .installed(Some(old), selected, Ok(Installed::default()));
            assert!(app.firmware.installed.is_none());
        }
    }

    #[test]
    fn opening_device_firmware_does_not_check_online_or_start_a_device_read() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        for pid in [0x57c, 0x101e, 0x2c6, 0xf52, 0xe8] {
            app.hardware.discovered(Ok(vec![pid]));
            ctx.run_ui(RawInput::default(), |ui| app.firmware_card(ui))
                .drop_without_applying_deltas();
            assert_eq!(app.firmware.target, Some(Target { pid, via: None }));
            assert!(!app.firmware.busy() && app.firmware.reference.is_none());
            assert!(app.firmware.installed.is_none());
            assert!(
                support(&PRODUCTS[&pid])
                    .starts_with("https://mysupport.razer.com/app/answers/list/kw/")
            );
        }
    }
}
