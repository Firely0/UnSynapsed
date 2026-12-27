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

const CACHE_SECONDS: u64 = 24 * 60 * 60;

#[derive(serde::Serialize, serde::Deserialize)]
struct CachedPublication {
    checked: u64,
    publication: Publication,
}

fn now_seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn cache_path(model: u16) -> anyhow::Result<std::path::PathBuf> {
    Ok(crate::storage::directory()?.join(format!("firmware-{model:04x}.json")))
}

fn load_cache(model: u16) -> Option<CachedPublication> {
    let bytes = crate::storage::read_optional(&cache_path(model).ok()?).ok()??;
    serde_json::from_slice(&bytes).ok()
}

fn save_cache(model: u16, entry: &CachedPublication) -> anyhow::Result<()> {
    let path = cache_path(model)?;
    let _lock = crate::storage::lock(&path)?;
    let original = crate::storage::read_optional(&path)?;
    crate::storage::persist_checked(&path, original.as_deref(), entry)
}

// A persisted reading is historical, not proof of the currently attached firmware.
#[derive(serde::Serialize, serde::Deserialize)]
struct CachedInstalled {
    checked: u64,
    device: Option<Version>,
    receiver: Option<Version>,
    stream: Option<[u8; 3]>,
}

fn installed_path(target: Target, unit: Unit) -> anyhow::Result<std::path::PathBuf> {
    Ok(crate::storage::directory()?.join(format!(
        "firmware-installed-{:04x}-{:04x}-{}.json",
        target.pid,
        target.transport(),
        unit.persistent().folder()
    )))
}

fn load_installed(target: Target, unit: Unit) -> Option<CachedInstalled> {
    let bytes = crate::storage::read_optional(&installed_path(target, unit).ok()?).ok()??;
    serde_json::from_slice(&bytes).ok()
}

fn save_installed(target: Target, unit: Unit, entry: &CachedInstalled) -> anyhow::Result<()> {
    let path = installed_path(target, unit)?;
    let _lock = crate::storage::lock(&path)?;
    let original = crate::storage::read_optional(&path)?;
    crate::storage::persist_checked(&path, original.as_deref(), entry)
}

fn remaining(checked: u64, now: u64) -> u64 {
    if checked > now {
        return 0;
    }
    CACHE_SECONDS.saturating_sub(now - checked)
}

#[derive(Default)]
pub(super) struct State {
    target: Option<Target>,
    checked: Option<u64>,
    cache_model: Option<u16>,
    unit: Option<Unit>,
    incoming: Option<Receiver<Result<Publication, String>>>,
    reference: Option<Result<Publication, String>>,
    lookup_error: Option<String>,
    reading: Option<RequestId>,
    installed: Option<Result<Installed, String>>,
    historical: Option<CachedInstalled>,
    installed_cache: Vec<(Target, Unit, Installed)>,
}

impl State {
    fn busy(&self) -> bool {
        self.incoming.is_some() || self.reading.is_some()
    }
    fn select(&mut self, browser: &hardware::Browser, target: Option<Target>) {
        let unit = target.and_then(|t| browser.arrivals.get(&t.transport()).copied());
        if self.target != target || self.unit != unit {
            let mut installed_cache = std::mem::take(&mut self.installed_cache);
            installed_cache.retain(|(t, u, _)| browser.arrivals.get(&t.transport()) == Some(u));
            if let (Some(t), Some(u), Some(Ok(value))) =
                (self.target, self.unit, self.installed.take())
                && browser.arrivals.get(&t.transport()) == Some(&u)
            {
                installed_cache.retain(|(key, arrival, _)| *key != t || *arrival != u);
                installed_cache.push((t, u, value));
            }
            let installed = target.zip(unit).and_then(|(t, u)| {
                let index = installed_cache
                    .iter()
                    .position(|(key, arrival, _)| *key == t && *arrival == u)?;
                Some(Ok(installed_cache.swap_remove(index).2))
            });
            *self = Self {
                target,
                unit,
                installed,
                installed_cache,
                historical: target.zip(unit).and_then(|(t, u)| load_installed(t, u)),
                ..Self::default()
            };
        }
    }
    fn request(&mut self, ctx: &Context, model: u16) {
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        self.cache_model = Some(model);
        self.lookup_error = None;
        match std::thread::Builder::new()
            .name("firmware-check".into())
            .spawn(move || {
                let result = publication::check(model).map_err(|e| e.to_string());
                if let Ok(info) = &result {
                    // Persist even if the settings page has been closed.
                    if let Ok(bytes) = serde_json::to_vec(info)
                        && let Ok(publication) = serde_json::from_slice(&bytes)
                    {
                        let _ = save_cache(
                            model,
                            &CachedPublication {
                                checked: now_seconds(),
                                publication,
                            },
                        );
                    }
                }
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
                Ok(Ok(info)) => {
                    self.checked = Some(now_seconds());
                    self.reference = Some(Ok(info));
                    self.lookup_error = None;
                }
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
        if request.is_some() && self.reading == request && self.target == Some(target) {
            self.reading = None;
            if let (Some(unit), Ok(value)) = (self.unit, &result)
                && (value.device.is_some() || value.receiver.is_some() || value.stream.is_some())
            {
                let entry = CachedInstalled {
                    checked: now_seconds(),
                    device: value.device,
                    receiver: value.receiver,
                    stream: value.stream,
                };
                let _ = save_installed(target, unit, &entry);
                self.historical = Some(entry);
            }
            // A failed refresh must not erase a successful read for this arrival.
            if result.is_ok() || !matches!(&self.installed, Some(Ok(_))) {
                self.installed = Some(result);
            }
        }
    }
    pub(super) fn stopped(&mut self, reason: &str) {
        if self.reading.take().is_some() && !matches!(&self.installed, Some(Ok(_))) {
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

fn support(p: &Product) -> String {
    // Verified model support pages with downloads or firmware notes.
    // Keep the generic search for editions without a precise article.
    let article = match p.model {
        0x0084 => Some(3717),  // DeathAdder V2
        0x00b6 => Some(20158), // DeathAdder V3 Pro
        0x00de => Some(20579), // Viper V3 Pro SE
        0x0543 => Some(5726),  // Seiren V2 X
        0x056b => Some(14265), // Kraken V4
        0x0e03 => Some(3558),  // Kiyo
        0x0e05 => Some(4104),  // Kiyo Pro
        _ => None,
    };
    if let Some(id) = article {
        return format!("https://mysupport.razer.com/app/answers/detail/a_id/{id}");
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
            self.firmware.poll();
            if self.firmware.cache_model != Some(p.model) {
                self.firmware.cache_model = Some(p.model);
                if let Some(entry) = load_cache(p.model) {
                    self.firmware.checked = Some(entry.checked);
                    self.firmware.reference = Some(Ok(entry.publication));
                }
            }
            let wait = self
                .firmware
                .checked
                .map_or(0, |t| remaining(t, now_seconds()));
            let cooldown = publication::cooldown_remaining(p.model);
            if cooldown > 0 {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_secs(1));
            }
            let online_available = publication::available(p.model);
            if let Some(reason) = &self.firmware.lookup_error {
                caption(
                    ui,
                    trf!("Couldn’t check Razer’s listing. {0}", notice(reason)),
                );
            }
            if self.firmware.busy() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    caption(ui, tr("Checking firmware…"));
                });
            }
            let empty = Ok(Publication::default());
            let reference = self.firmware.reference.as_ref().unwrap_or(&empty);
            let historical = self.firmware.historical.as_ref().map(|entry| Installed {
                device: entry.device,
                receiver: entry.receiver,
                stream: entry.stream,
            });
            let live = matches!(&self.firmware.installed, Some(Ok(_)));
            let current = match &self.firmware.installed {
                Some(Ok(versions)) => Some(versions),
                Some(Err(reason)) => {
                    caption(
                        ui,
                        trf!("Couldn’t read the installed version. {0}", notice(reason)),
                    );
                    historical.as_ref()
                }
                None => historical.as_ref(),
            };
            let published = match reference {
                Ok(info) => {
                    if self.firmware.reference.is_some()
                        && info.device.is_none()
                        && info.receiver.is_none()
                    {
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
            let version_text =
                |v: Option<Version>| v.map_or_else(|| tr("Unknown").to_owned(), |v| v.to_string());
            let current_text = current
                .and_then(|i| i.stream)
                .map(|[a, b, c]| format!("{a}.{b}.{c}"))
                .unwrap_or_else(|| version_text(current.and_then(|i| i.device)));
            let latest_text = version_text(published.and_then(|p| p.device));
            for (label, value) in [
                (tr("Current firmware"), current_text),
                (tr("Latest listed firmware"), latest_text),
            ] {
                ui.horizontal(|ui| {
                    ui.label(label);
                    ui.with_layout(
                        eframe::egui::Layout::right_to_left(eframe::egui::Align::Center),
                        |ui| {
                            ui.label(RichText::new(value).strong());
                        },
                    );
                });
            }
            if let Some(entry) = &self.firmware.historical {
                let age = now_seconds().saturating_sub(entry.checked) / 60;
                let label = if age == 0 {
                    "Last read: Just now".to_owned()
                } else {
                    format!("Last read: {age} min ago")
                };
                ui.label(if live {
                    label
                } else {
                    format!("{label} · Cached — read again to verify")
                });
            }
            let needs = published.map_or(&[][..], |v| v.requires.as_slice());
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
            // The same updater is sometimes listed under unrelated models.
            // Show both numbers without a verdict unless the article is
            // pinned to this model and its connection requirements are met.
            let guide = published
                .filter(|_| applicable)
                .and_then(|p| p.guide.clone());
            if live
                && applicable
                && current.and_then(|i| i.stream).is_none()
                && let (Some(now), Some(latest)) = (
                    current.and_then(|i| i.device),
                    published.and_then(|p| p.device),
                )
            {
                if guide.is_some() {
                    if now == latest {
                        ui.colored_label(GREEN, "Firmware is up to date");
                    } else if now < latest {
                        ui.colored_label(Color32::from_rgb(235, 160, 65), "Update available");
                    } else {
                        ui.colored_label(GREEN, "Installed firmware is newer");
                    }
                } else if now > latest {
                    caption(ui, "Installed version is higher than the listed version");
                }
            }
            if let Some(line) = comparison(
                tr("Receiver"),
                current.and_then(|i| i.receiver),
                published
                    .filter(|_| selected.has_receiver())
                    .and_then(|p| p.receiver),
                live && guide.is_some(),
            ) {
                ui.label(line);
            }
            ui.separator();
            ui.vertical(|ui| {
                let mut read_requested = false;
                if online_available && {
                    let enabled = !self.firmware.busy()
                        && self.pending.is_none()
                        && !self.pair.busy()
                        && cooldown == 0;
                    let width = ui.available_width();
                    ui.add_enabled(
                        enabled,
                        Raised(
                            Button::new(
                                RichText::new(if cooldown > 0 {
                                    format!("{} ({cooldown}s)", tr("Check firmware"))
                                } else {
                                    tr("Check firmware").to_owned()
                                })
                                .color(if enabled {
                                    BG
                                } else {
                                    INK
                                }),
                            )
                            .fill(if enabled { GREEN } else { TILE })
                            .min_size(vec2(width, 32.)),
                            false,
                        ),
                    )
                    .clicked()
                } {
                    self.firmware.request(ui.ctx(), p.model);
                    read_requested = true;
                }
                let width = ui.available_width();
                let read_clicked = ui
                    .add_enabled(
                        selected.readable()
                            && !self.firmware.busy()
                            && self.pending.is_none()
                            && !self.pair.busy(),
                        Button::new(tr("Read installed firmware")).min_size(vec2(width, 28.)),
                    )
                    .clicked();
                if selected.readable() && (read_requested || read_clicked) {
                    {
                        if !self.stopped
                            && self.firmware.unit.is_some_and(|u| !u.bluetooth)
                            && let Ok(id) = self.submit(Job::Firmware(selected))
                        {
                            self.firmware.reading = Some(id);
                        } else {
                            if !matches!(&self.firmware.installed, Some(Ok(_))) {
                                self.firmware.installed =
                                    Some(Err("Reconnect the device and try again.".into()));
                            }
                        }
                    }
                }
            });
            ui.horizontal_wrapped(|ui| {
                if let Some(checked) = self.firmware.checked {
                    let age = now_seconds().saturating_sub(checked) / 60;
                    let label = if age == 0 {
                        "Last checked: Just now".to_owned()
                    } else {
                        format!("Last checked: {age} min ago")
                    };
                    ui.label(label).on_hover_text(if wait > 0 {
                        "Cached result · Within 24 hours"
                    } else {
                        "Cached result · Refresh recommended"
                    });
                }
                self.website_link(ui, tr("Razer Support"), guide.unwrap_or_else(|| support(p)));
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn firmware_cache_expires_after_one_day() {
        assert_eq!(remaining(100, 100), 86400);
        assert_eq!(remaining(100, 86499), 1);
        assert_eq!(remaining(100, 86500), 0);
        assert_eq!(remaining(100, 99), 0);
    }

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
        app.firmware.select(&app.hardware, Some(direct));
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
        assert_eq!(app.firmware.installed, Some(Ok(Installed::default())));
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
            app.firmware.installed = Some(Ok(Installed::default()));
            app.firmware.reference = Some(Ok(Publication::default()));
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
            assert!(tx.send(Ok(Publication::default())).is_err());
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
        app.firmware.installed = Some(Ok(Installed::default()));
        app.firmware.reference = Some(Ok(Publication::default()));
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
        assert!(tx.send(Ok(Publication::default())).is_err());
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
