//! User-initiated lookups only. USB work stays on the serialized device
//! worker. A slow website must never stall a profile change or input release.
use super::*;
use crate::catalog::{
    PRODUCTS, Product,
    firmware::{
        Installed, Target, Version,
        publication::{self, Publication},
    },
    units::Unit,
};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

mod components;
mod features;
mod history;
use history::{Record, now};

#[derive(Default)]
pub(super) struct State {
    target: Option<Target>,
    unit: Option<Unit>,
    loaded: bool,
    incoming: Option<Receiver<Result<Record<Publication>, String>>>,
    reference: Option<Record<Publication>>,
    lookup_error: Option<String>,
    reading: Option<RequestId>,
    installed: Option<Record<Installed>>,
    read_error: Option<String>,
}

impl State {
    fn busy(&self) -> bool {
        self.incoming.is_some() || self.reading.is_some()
    }

    fn select(&mut self, browser: &hardware::Browser, target: Option<Target>) {
        let unit = target.and_then(|t| browser.arrivals.get(&t.transport()).copied());
        if self.target != target || self.unit != unit {
            *self = Self {
                target,
                unit,
                ..Self::default()
            };
        }
    }

    fn load_history(&mut self, model: u16) {
        if !self.loaded {
            self.loaded = true;
            self.reference = Record::listed(model);
            if let (Some(t), Some(u)) = (self.target, self.unit)
                && !u.bluetooth
            {
                self.installed = Record::installed(t, u);
            }
        }
    }

    fn request(&mut self, ctx: &Context, model: u16) {
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        self.lookup_error = None;
        if let Some(record) = &mut self.reference {
            record.live = false;
        }
        match std::thread::Builder::new()
            .name("firmware-check".into())
            .spawn(move || {
                let result = publication::check(model)
                    .map(|info| {
                        let record = Record::listing(model, info);
                        // A failed cache write must never discard a verified result.
                        let _ = record.remember();
                        record
                    })
                    .map_err(|e| e.to_string());
                let _ = tx.send(result);
                ctx.request_repaint();
            }) {
            Ok(_) => self.incoming = Some(rx),
            Err(e) => self.lookup_error = Some(e.to_string()),
        }
    }

    fn poll(&mut self) {
        if let Some(rx) = &self.incoming {
            match rx.try_recv() {
                Ok(Ok(info)) => self.reference = Some(info),
                Ok(Err(reason)) => self.lookup_error = Some(reason),
                Err(TryRecvError::Disconnected) => {
                    self.lookup_error = Some("Firmware lookup stopped.".into())
                }
                Err(TryRecvError::Empty) => return,
            }
            self.incoming = None;
        }
    }

    pub(super) fn installed(
        &mut self,
        request: Option<RequestId>,
        target: Target,
        result: Result<Installed, String>,
    ) {
        if request.is_none() || self.reading != request || self.target != Some(target) {
            return;
        }
        self.reading = None;
        match (result, self.unit) {
            (Ok(value), Some(unit)) => {
                let record = Record::reading(target, unit, value);
                if record.value != Installed::default() {
                    let _ = record.remember();
                }
                self.installed = Some(record);
                self.read_error = None;
            }
            (Err(reason), _) => self.read_failed(reason),
            (_, None) => self.read_failed("Reconnect the device and try again.".into()),
        }
    }

    fn read_failed(&mut self, reason: String) {
        if let Some(old) = &mut self.installed {
            old.live = false;
        }
        self.read_error = Some(reason);
    }

    pub(super) fn stopped(&mut self, reason: &str) {
        if self.reading.take().is_some() {
            self.read_failed(reason.into());
        } else if let Some(previous) = &mut self.installed {
            // An idle worker can fail after a successful read, including
            // while a manual website request is still in flight.
            previous.live = false;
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

fn prerequisites_met(browser: &hardware::Browser, required: &[u16]) -> bool {
    required.is_empty()
        || required.iter().any(|id| {
            browser.connected.contains(id)
                && !browser.radios.contains_key(id)
                && browser
                    .arrivals
                    .get(id)
                    .is_some_and(|unit| unit.pid == *id && !unit.bluetooth)
        })
}

fn article(id: u32) -> String {
    format!("https://mysupport.razer.com/app/answers/detail/a_id/{id}")
}

// Support publishes some guides separately from the connected product's
// Synapse listing. A USB identity cannot confirm the printed model number.
// Keep these manual links out of Publication and every version comparison.
fn support_guide(model: u16) -> Option<(&'static str, u32)> {
    match model {
        0x0085 => Some(("RZ01-0316", 4554)),   // Basilisk V2
        0x0091 => Some(("RZ01-03580", 4540)),  // Viper 8KHz
        0x028d => Some(("RZ03-0468x", 13898)), // BlackWidow V4 Pro
        0x051c => Some(("RZ04-02680", 1640)),  // Nari
        0x0c01 => Some(("RZ02-025001", 1637)), // Goliathus Chroma
        _ => None,
    }
}

fn support(p: &Product) -> String {
    // Verified model support pages with downloads or firmware notes.
    // Keep the generic search for editions without a precise article.
    let page = match p.model {
        0x0084 => Some(3717),  // DeathAdder V2
        0x00b6 => Some(20158), // DeathAdder V3 Pro
        0x00de => Some(20579), // Viper V3 Pro SE
        0x0543 => Some(5726),  // Seiren V2 X
        0x056b => Some(14265), // Kraken V4
        0x0e03 => Some(3558),  // Kiyo
        0x0e05 => Some(4104),  // Kiyo Pro
        _ => None,
    };
    if let Some(id) = page {
        return article(id);
    }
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
    comparable: bool,
) -> Option<String> {
    Some(match (current, listed) {
        (Some(now), Some(new)) if now < new && comparable => {
            trf!("{0} {1}  ·  Update available {2}", label, now, new)
        }
        (Some(now), Some(new)) if now == new && comparable => {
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
    fn firmware_readable(&self, selected: Target) -> bool {
        !self.stopped
            && !self.hardware.inventory_failed()
            && selected.readable()
            && self.firmware.target == Some(selected)
            && target(&self.hardware, selected.pid) == selected
            && self.hardware.connected_models().contains(&selected.pid)
            && self.firmware.unit.is_some_and(|unit| {
                !unit.bluetooth
                    && unit.pid == selected.transport()
                    && self.hardware.arrivals.get(&unit.pid) == Some(&unit)
                    && self
                        .devices
                        .current
                        .is_none_or(|(active, _)| active == unit)
            })
    }

    pub(super) fn retain_firmware_target(&mut self) {
        let retained = self.firmware.target.filter(|previous| {
            self.hardware.connected_models().contains(&previous.pid)
                && target(&self.hardware, previous.pid) == *previous
        });
        self.firmware.select(&self.hardware, retained);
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
                    .truncate()
                    .selected_text(label(p))
                    .show_ui(ui, |ui| {
                        for p in &products {
                            ui.selectable_value(&mut pid, p.pid, label(p));
                        }
                    });
            });
            let p = &PRODUCTS[&pid];
            let selected = target(&self.hardware, pid);
            self.firmware.select(&self.hardware, Some(selected));
            self.firmware.load_history(p.model);
            self.firmware.poll();
            let available = publication::available(p.model);
            if available {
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
                    tr(
                        "Check BIOS, embedded controller and GPU firmware (VBIOS) updates separately on Razer Support.",
                    ),
                );
            }
            let guide = self.show_firmware_versions(ui, selected);
            ui.separator();
            let wait = publication::cooldown_remaining(p.model);
            let ready = !self.firmware.busy() && self.pending.is_none() && !self.pair.busy();
            let readable = self.firmware_readable(selected);
            let check = if available {
                let label = if wait > 0 {
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_secs(1));
                    format!("{} ({})", tr("Check firmware"), trf!("{0} sec", wait))
                } else {
                    tr("Check firmware").to_owned()
                };
                let enabled = ready && wait == 0;
                ui.add_enabled(
                    enabled,
                    Raised(
                        Button::new(RichText::new(label).color(if enabled { BG } else { INK }))
                            .fill(if enabled { GREEN } else { TILE })
                            .min_size(vec2(ui.available_width(), 32.))
                            .wrap(),
                        false,
                    ),
                )
                .clicked()
            } else {
                false
            };
            let read = ui
                .add_enabled(
                    ready && readable,
                    Button::new(tr("Read installed firmware"))
                        .min_size(vec2(ui.available_width(), 28.))
                        .wrap(),
                )
                .clicked();
            if check {
                self.firmware.request(ui.ctx(), p.model);
            }
            if read || (check && readable) {
                if let Some(previous) = &mut self.firmware.installed {
                    previous.live = false;
                }
                self.firmware.read_error = None;
                match self.submit(Job::Firmware(selected)) {
                    Ok(id) => self.firmware.reading = Some(id),
                    Err(_) => self
                        .firmware
                        .read_failed("Reconnect the device and try again.".into()),
                }
            }
            if self.firmware.busy() {
                caption(ui, tr("Checking firmware…"));
            }
            if self.stopped {
                caption(
                    ui,
                    tr("Device worker stopped. Reopen UnSynapsed to reconnect."),
                );
            } else if !selected.readable() {
                caption(ui, tr("This connection does not report firmware"));
            } else if !readable {
                caption(ui, tr("Reconnect the device and try again."));
            }
            let link = guide
                .map(|url| (tr("Razer firmware updater guide").to_owned(), url))
                .or_else(|| {
                    support_guide(p.model).map(|(number, id)| {
                        (trf!("Razer guide for model {0} only", number), article(id))
                    })
                });
            if let Some((label, url)) = link {
                self.website_link(ui, &label, url);
                caption(
                    ui,
                    tr("Confirm your exact model and connection on Razer’s page before updating."),
                );
            }
            self.website_link(ui, tr("Razer Support"), support(p));
        });
    }

    fn show_firmware_versions(&self, ui: &mut Ui, selected: Target) -> Option<String> {
        let state = &self.firmware;
        if let Some(reason) = &state.lookup_error {
            caption(
                ui,
                trf!("Couldn’t check Razer’s listing. {0}", notice(reason)),
            );
        }
        if let Some(reason) = &state.read_error {
            caption(
                ui,
                trf!("Couldn’t read the installed version. {0}", notice(reason)),
            );
        }
        let listing = state.reference.as_ref().map(|r| &r.value);
        let read = state.installed.as_ref().map(|r| &r.value);
        if listing.is_some_and(|p| {
            p.device.is_none()
                && p.receiver.is_none()
                && !p.unsupported_device
                && !p.unsupported_receiver
        }) {
            caption(
                ui,
                tr(
                    "Razer’s Synapse listing has no firmware version for this model. Check Razer Support.",
                ),
            );
        }
        let needs = listing.map_or(&[][..], |p| p.requires.as_slice());
        let applicable = prerequisites_met(&self.hardware, needs);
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
        // An old or failed lookup only provides historical version numbers.
        let timestamp = now();
        let fresh_listing = state
            .reference
            .as_ref()
            .filter(|r| r.current(timestamp) && applicable && state.lookup_error.is_none())
            .map(|r| &r.value);
        let guide = fresh_listing.and_then(|r| r.guide.clone());
        let current = self.firmware_readable(selected)
            && !state.busy()
            && state.read_error.is_none()
            && state
                .installed
                .as_ref()
                .is_some_and(|r| r.current(timestamp));
        for row in components::rows(selected, read, listing, current && guide.is_some()) {
            if let Some(line) = row.line {
                ui.label(line);
            }
            for note in row.notes {
                caption(ui, note);
            }
        }
        if selected.via.is_some() {
            caption(ui, tr("Check the shared receiver separately."));
        }
        for note in features::notes(
            selected,
            self.hardware.shared_dock,
            read.filter(|_| current).and_then(|r| r.device),
            fresh_listing,
        ) {
            caption(ui, note);
        }
        if state.lookup_error.is_none()
            && state.reference.as_ref().is_some_and(|r| {
                r.current(timestamp)
                    && r.value.guide.is_none()
                    && (r.value.device.is_some() || r.value.receiver.is_some())
            })
        {
            caption(
                ui,
                tr(
                    "No verified updater guide for this listing. Check your exact model on Razer Support.",
                ),
            );
        }
        if let Some(r) = &state.installed {
            caption(
                ui,
                trf!(
                    "Last read · {0} min ago",
                    timestamp.saturating_sub(r.checked) / 60
                ),
            );
        }
        if let Some(r) = &state.reference {
            caption(
                ui,
                trf!(
                    "Last checked · {0} min ago",
                    timestamp.saturating_sub(r.checked) / 60
                ),
            );
        }
        if state
            .installed
            .as_ref()
            .is_some_and(|r| !r.current(timestamp))
            || state
                .reference
                .as_ref()
                .is_some_and(|r| !r.current(timestamp))
        {
            caption(
                ui,
                tr("Showing saved firmware information. Check again to verify."),
            );
        }
        if read.is_some() || listing.is_some() {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs(60));
        }
        guide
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
        for version in [a, b] {
            let text = comparison("Device", version, b, false).unwrap();
            assert!(text.contains("Razer lists 1.10.0.0"));
            assert!(!text.contains("Matches") && !text.contains("Update available"));
        }
    }

    #[test]
    fn a_new_check_rejects_late_reads_and_publications_on_the_same_port() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let pid = 0xa8;
        app.hardware.discovered(Ok(vec![pid]));
        let direct = target(&app.hardware, pid);
        app.hardware
            .arrivals
            .insert(pid, Unit::new(pid, b"first port", 1));
        app.firmware.select(&app.hardware, Some(direct));
        // Get two request IDs from the idle worker without any hardware I/O.
        let old = app.worker.submit(Job::StopBrowser).unwrap();
        app.firmware.reading = Some(old);
        let (tx, rx) = channel();
        app.firmware.incoming = Some(rx);
        app.hardware.discovered(Ok(vec![]));
        app.retain_firmware_target();
        assert!(!app.firmware.busy());
        assert!(
            tx.send(Ok(Record::listing(0xa7, Publication::default())))
                .is_err()
        );
        app.hardware.discovered(Ok(vec![pid]));
        app.firmware.select(&app.hardware, Some(direct));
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
        assert_eq!(
            app.firmware.installed.as_ref().unwrap().value,
            Installed::default()
        );
        app.hardware.radios.insert(pid, 0xa4);
        app.retain_firmware_target();
        assert!(app.firmware.installed.is_none());
    }

    #[test]
    fn replacement_on_the_same_port_discards_pending_and_completed_versions() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        for via in [None, Some(0xa4)] {
            let pid = 0xa8;
            let master = via.unwrap_or(pid);
            app.hardware.discovered(Ok(vec![pid, master]));
            app.hardware.radios = via.map(|v| (pid, v)).into_iter().collect();
            let unit = |arrival| Unit::new(master, b"same port", arrival);
            app.hardware.arrivals.insert(master, unit(1));
            let selected = target(&app.hardware, pid);
            app.firmware.select(&app.hardware, Some(selected));
            assert_eq!(app.firmware.unit, Some(unit(1)));
            app.firmware.installed = Some(Record::reading(
                selected,
                app.firmware.unit.unwrap(),
                Installed::default(),
            ));
            app.firmware.reference = Some(Record::listing(selected.pid, Publication::default()));
            app.retain_firmware_target();
            assert!(app.firmware.installed.is_some() && app.firmware.reference.is_some());
            app.hardware.arrivals.insert(master, unit(2));
            app.retain_firmware_target();
            assert!(app.firmware.installed.is_none() && app.firmware.reference.is_none());
            let old = app.worker.submit(Job::StopBrowser).unwrap();
            app.firmware.reading = Some(old);
            let (tx, rx) = channel();
            app.firmware.incoming = Some(rx);
            app.hardware.arrivals.remove(&master);
            app.retain_firmware_target();
            app.firmware
                .installed(Some(old), selected, Ok(Installed::default()));
            assert!(app.firmware.installed.is_none() && !app.firmware.busy());
            assert!(
                tx.send(Ok(Record::listing(0xa7, Publication::default())))
                    .is_err()
            );
        }
    }

    #[test]
    fn dock_route_replacement_discards_pending_and_completed_versions() {
        use crate::model::{DOCK, WIRED};
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        app.hardware.discovered(Ok(vec![DOCK]));
        app.hardware.paired_routes.insert(DOCK);
        let selected = target(&app.hardware, WIRED);
        assert_eq!(selected.via, Some(DOCK));
        assert_eq!(Job::Firmware(selected).arrival_pid(), Some(DOCK));
        app.hardware
            .arrivals
            .insert(DOCK, Unit::new(DOCK, b"dock", 1));
        app.firmware.select(&app.hardware, Some(selected));
        let old = app.worker.submit(Job::StopBrowser).unwrap();
        app.firmware.reading = Some(old);
        app.firmware.installed = Some(Record::reading(
            selected,
            app.firmware.unit.unwrap(),
            Installed::default(),
        ));
        app.firmware.reference = Some(Record::listing(selected.pid, Publication::default()));
        let (tx, rx) = channel();
        app.firmware.incoming = Some(rx);
        app.retain_firmware_target();
        assert!(app.firmware.busy());
        app.hardware
            .arrivals
            .insert(DOCK, Unit::new(DOCK, b"dock", 2));
        app.retain_firmware_target();
        assert!(app.firmware.installed.is_none() && app.firmware.reference.is_none());
        assert!(!app.firmware.busy());
        assert!(
            tx.send(Ok(Record::listing(0xa7, Publication::default())))
                .is_err()
        );
        app.firmware
            .installed(Some(old), selected, Ok(Installed::default()));
        assert!(app.firmware.installed.is_none());
    }

    #[test]
    fn hyperflux_requirement_needs_a_real_direct_connection() {
        let mut browser = hardware::Browser::default();
        let pad = 0xcf;
        browser.discovered(Ok(vec![0xaa, pad]));
        assert!(prerequisites_met(&browser, &[]));
        assert!(!prerequisites_met(&browser, &[pad]));
        browser.arrivals.insert(pad, Unit::paired(pad, b"pad"));
        assert!(!prerequisites_met(&browser, &[pad]));
        browser.arrivals.insert(pad, Unit::new(pad, b"pad", 1));
        assert!(prerequisites_met(&browser, &[pad]));
        browser.radios.insert(pad, 0xa4);
        assert!(!prerequisites_met(&browser, &[pad]));
    }

    #[test]
    fn support_articles_are_specific_to_the_base_model_and_edition() {
        for (pid, id) in [
            (0x84, 3717),
            (0xb6, 20158),
            (0xde, 20579),
            (0x543, 5726),
            (0x56b, 14265),
            (0xe03, 3558),
            (0xe05, 4104),
        ] {
            assert_eq!(
                support(&PRODUCTS[&pid]),
                format!("https://mysupport.razer.com/app/answers/detail/a_id/{id}")
            );
        }
        for pid in [0x7c, 0xc2, 0xc0, 0x542, 0x567, 0xe06, 0xe08] {
            assert!(support(&PRODUCTS[&pid]).contains("/list/kw/"));
        }
    }

    #[test]
    fn support_only_guides_are_labeled_by_model_before_any_lookup() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        for (pid, sku, id) in [
            (0x0085, "RZ01-0316", 4554),
            (0x0091, "RZ01-03580", 4540),
            (0x028d, "RZ03-0468x", 13898),
            (0x051c, "RZ04-02680", 1640),
            (0x0c01, "RZ02-025001", 1637),
        ] {
            assert_eq!(support_guide(pid), Some((sku, id)));
            app.hardware.discovered(Ok(vec![pid]));
            let frame = offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(384., 860.))),
                    ..Default::default()
                },
                |ui| app.firmware_card(ui),
            );
            let has = |text: &str| {
                frame
                    .shapes
                    .iter()
                    .any(|s| matches!(&s.shape, Shape::Text(t) if t.galley.text().contains(text)))
            };
            assert!(has(sku), "{pid:04X}");
            assert!(!has("Update available") && !app.firmware.busy());
            assert!(app.firmware.reference.is_none());
        }
        for pid in [0x0c02, 0x0c06, 0x02b3, 0x051a, 0x00de, 0x00f1, 0x1025] {
            assert!(support_guide(pid).is_none());
        }
    }

    #[test]
    fn missed_refresh_keeps_numbers_but_never_claims_an_update() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let t = Target {
            pid: 0xa7,
            via: None,
        };
        let u = Unit::new(t.pid, b"test", 1);
        app.hardware.discovered(Ok(vec![t.pid]));
        app.hardware.arrivals.insert(t.pid, u);
        app.firmware.select(&app.hardware, Some(t));
        app.firmware.loaded = true;
        let draw = |app: &mut App| {
            let frame = offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(416., 880.))),
                    ..Default::default()
                },
                |ui| app.firmware_card(ui),
            );
            frame
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    Shape::Text(t) => Some(t.galley.text()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join(" ")
        };
        let reading = || {
            Record::reading(
                t,
                u,
                Installed {
                    device: Version::reported([1, 0, 0, 1]),
                    ..Default::default()
                },
            )
        };
        app.firmware.installed = Some(reading());
        app.firmware.reference = Some(Record::listing(
            t.pid,
            Publication {
                device: Version::reported([1, 0, 0, 2]),
                guide: Some("https://mysupport.razer.com/app/answers/detail/a_id/15091".into()),
                ..Default::default()
            },
        ));
        let live = draw(&mut app);
        assert!(
            live.contains("Update available")
                && live.contains("Checking sends the model ID to Razer")
        );
        assert!(
            live.contains("Read installed firmware")
                && live.contains("Razer firmware updater guide")
        );
        let guide = app.firmware.reference.as_mut().unwrap().value.guide.take();
        let informational = draw(&mut app);
        assert!(informational.contains("No verified updater guide"));
        assert!(!informational.contains("Update available"));
        app.firmware.reference.as_mut().unwrap().value.guide = guide;
        let request = app.worker.submit(Job::StopBrowser).unwrap();
        app.firmware.reading = Some(request);
        app.firmware
            .installed(Some(request), t, Err("Failed to read".into()));
        let failed = draw(&mut app);
        assert!(
            failed.contains("Failed to read")
                && failed.contains("1.0.0.1")
                && failed.contains("Showing saved")
        );
        assert!(!failed.contains("Update available"));
        app.firmware.read_error = None;
        app.firmware.installed = Some(reading());
        app.firmware.reference.as_mut().unwrap().live = false;
        let cached = draw(&mut app);
        assert!(cached.contains("1.0.0.2") && !cached.contains("Update available"));
        assert!(!cached.contains("Razer firmware updater guide") && !app.firmware.busy());

        let (tx, rx) = channel();
        app.firmware.incoming = Some(rx);
        app.worker_stopped();
        assert!(!app.firmware.installed.as_ref().unwrap().live);
        assert!(app.firmware.read_error.is_none());
        let mut fresh = app.firmware.reference.take().unwrap();
        fresh.live = true;
        assert!(tx.send(Ok(fresh)).is_ok());
        let stopped = draw(&mut app);
        assert!(stopped.contains("Device worker stopped") && stopped.contains("Showing saved"));
        assert!(!stopped.contains("Update available") && !stopped.contains("Matches Razer"));
        assert!(!app.firmware_readable(t));

        // Restoring transport access alone cannot upgrade history to a live read.
        app.stopped = false;
        assert!(app.firmware_readable(t));
        assert!(!draw(&mut app).contains("Update available"));
        app.firmware.installed = Some(reading());
        assert!(draw(&mut app).contains("Update available"));
        app.hardware
            .arrivals
            .insert(t.pid, Unit::new(t.pid, b"test", 2));
        assert!(!app.firmware_readable(t));
        app.hardware.arrivals.insert(t.pid, u);
        app.firmware.reading = Some(request);
        app.worker_stopped();
        app.firmware
            .installed(Some(request), t, Ok(Installed::default()));
        assert!(app.firmware.read_error.is_some());
        assert_eq!(
            app.firmware.installed.as_ref().unwrap().value,
            reading().value
        );
        assert!(!app.firmware.installed.as_ref().unwrap().live);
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
            assert!(
                !app.firmware.busy() && !app.firmware.reference.as_ref().is_some_and(|r| r.live)
            );
            assert!(app.firmware.installed.is_none());
            assert!(
                support(&PRODUCTS[&pid])
                    .starts_with("https://mysupport.razer.com/app/answers/list/kw/")
            );
        }
    }
}
