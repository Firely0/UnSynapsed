//! Explicit wireless setup. Opening the dashboard never starts discovery.
use super::*;
mod dock;
mod hue;
pub(super) use hue::HueSettings;
mod lighting;
mod linked;
mod names;
mod projection;
mod room;
use crate::chroma::Feed;
use crate::pairing::{
    Inventory as Radios, KEYBOARDS, Kind, MICE, RECEIVERS, original, receivers, supports,
};

// Consent belongs to the running area or lamp, never to an IP address,
// a saved effect or a future connection. No worker request on toggle.
pub(super) fn link_switch(ui: &mut Ui, link: &wifi::GameLink, feed: Option<&Feed>) {
    let mut follow = link.enabled();
    let available = feed.is_some_and(Feed::listening);
    ui.add_enabled_ui(available || follow, |ui| {
        if field_switch(ui, &mut follow, tr("Follow Chroma Link during this stream")).changed() {
            link.follow(if follow { feed } else { None });
        }
    });
    if !available {
        if let Some(feed) = feed {
            caption(ui, notice(feed.status()));
        } else {
            caption(
                ui,
                tr("Turn on game lighting in Settings to use Chroma Link."),
            );
        }
    }
}

impl App {
    pub(super) fn room_feed(&self) -> Option<&Feed> {
        // Only the primary editor owns desktop preferences. All windows
        // receive its effective grant, including a failed-save opt-out.
        if self.devices.game_lighting
            && !self.hardware.lighting_disabled
            && self.devices.lighting_retry.is_none()
        {
            self.worker.chroma.get()
        } else {
            None
        }
    }

    pub(in crate::ui) fn streaming_link(&self) -> bool {
        self.wifi
            .hue
            .game_link()
            .is_some_and(wifi::GameLink::enabled)
            || self.wifi.room.streaming_link()
            || self
                .emote_stream
                .upgrade()
                .is_some_and(|link| link.enabled())
    }
}

#[derive(Default)]
pub(super) struct PairDialog {
    open: bool,
    pub receiver: u16,
    radios: Option<Radios>,
    // A row hint from the dock, never a removal request or approval.
    highlight: Option<(crate::catalog::units::Unit, u16)>,
    remove: Option<u16>,
    removing: bool,
    pub found: Option<(crate::worker::RequestId, Vec<u16>)>,
    checking: bool,
    pairing: Option<PairStage>,
    message: String,
    show_report: bool,
}
enum PairStage {
    Scanning,
    Confirmed,
}

impl PairDialog {
    pub(super) fn scanning(&self) -> bool {
        matches!(self.pairing, Some(PairStage::Scanning))
    }
    pub(super) fn busy(&self) -> bool {
        self.open || self.pairing.is_some() || self.checking || self.removing
    }
    pub fn open_for_connected(&mut self, browser: &hardware::Browser, pid: u16) {
        self.receiver_for(browser.pairing_receiver(pid).unwrap_or(0));
    }
    pub fn receiver_for(&mut self, receiver: u16) {
        *self = Self {
            open: true,
            receiver,
            ..Default::default()
        };
    }
    fn review_device(&mut self, receiver: crate::catalog::units::Unit, pid: u16) {
        self.receiver_for(receiver.pid);
        self.highlight = Some((receiver, pid));
    }
    pub fn checked(&mut self, result: Result<Radios, String>) {
        self.show_report = !result
            .as_ref()
            .is_ok_and(|r| r.receiver == self.receiver && r.known());
        if result.is_err() {
            self.highlight = None;
        }
        self.checking = false;
        self.radios = None;
        self.message = match result {
            Err(e) => e,
            Ok(r) if r.receiver != self.receiver => "Receiver changed. Check again.".into(),
            Ok(r) => {
                self.radios = Some(r);
                if !r.known() {
                    "The receiver reported an unknown pairing. Changes are disabled.".into()
                } else if r.available(Kind::Mouse) || r.available(Kind::Keyboard) {
                    "Scan for the device you want to add.".into()
                } else {
                    "All slots are occupied. If your device is listed, it is already paired.".into()
                }
            }
        };
    }
    // The explicit review belongs to one receiver arrival. A background
    // scan can revoke it but must never populate it or authorize actions.
    pub(super) fn retain_review(
        &mut self,
        browser: &hardware::Browser,
        next: Option<&crate::worker::Inventory>,
    ) {
        if !self.open || self.removing || (!self.checking && self.radios.is_none()) {
            return;
        }
        let id = self.receiver;
        if !next.is_some_and(|scan| {
            scan.usb.contains(&id)
                && browser
                    .arrivals
                    .get(&id)
                    .is_some_and(|unit| scan.arrivals.get(&id) == Some(unit))
                && self
                    .radios
                    .is_none_or(|slots| scan.receiver_slots.get(&id) == Some(&slots))
        }) {
            self.remove = None;
            self.checked(Err("Receiver changed. Check again.".into()));
        }
    }

    pub(super) fn inspected(
        &mut self,
        browser: &mut hardware::Browser,
        result: Result<Radios, String>,
    ) {
        if !self.checking {
            return;
        }
        if let Some((unit, pid)) = self.highlight {
            if browser.arrivals.get(&self.receiver) != Some(&unit) {
                self.checked(Err("Receiver changed. Check again.".into()));
                return;
            }
            if !matches!(&result, Ok(slots) if slots.receiver == self.receiver
                && slots.known() && slots.devices().any(|device| device.pid == pid))
            {
                self.highlight = None;
            }
        }
        self.checked(result);
        browser.receiver_slots.remove(&self.receiver);
        if let Some(slots) = self.radios {
            browser.receiver_slots.insert(self.receiver, slots);
        }
    }
    pub(super) fn removing(&self) -> Option<u16> {
        self.remove.filter(|_| self.removing)
    }
    pub fn unpaired(&mut self, result: Result<Radios, String>) {
        self.show_report = result.is_err();
        self.removing = false;
        self.remove = None;
        self.highlight = None;
        // The worker consumed the inspection when removing the device.
        self.radios = None;
        self.message = match result {
            Ok(_) => "Device unpaired. Check the receiver to start a new pairing.".into(),
            Err(e) => e,
        };
    }
    pub fn finished(&mut self, result: Result<u16, String>) {
        self.show_report = result.is_err();
        self.pairing = None;
        self.highlight = None;
        self.found = None;
        self.radios = None;
        self.message = match result {
            Ok(pid) => format!("Pairing verified for {}.", radio_name(pid)),
            Err(e) => e,
        };
    }
}
fn dialog(name: &'static str) -> Modal {
    Modal::new(Id::new(name)).frame(
        Frame::new()
            .inner_margin(22)
            .corner_radius(5)
            .fill(PANEL)
            .stroke(Stroke::new(1., EDGE)),
    )
}

// Paired slots report a connection PID; bundled product photos are indexed
// by the catalog's physical model, just like the dashboard. This is purely
// presentational: never substitute the model ID into a pairing or worker job.
fn paired_device_thumbnail(
    ui: &mut Ui,
    photos: &mut photos::Photos,
    artwork: &art::Artwork,
    pid: u16,
) {
    let (bounds, _) = ui.allocate_exact_size(Vec2::splat(36.), Sense::hover());
    let product = crate::catalog::PRODUCTS
        .get(&pid)
        .filter(|p| p.variant != "Shared");
    if product.is_some_and(|p| photos.draw(ui, p.model, bounds)) {
        return;
    }
    artwork.device_symbol(
        ui,
        product.map_or("Accessory", |p| p.family),
        bounds.center(),
        24.,
    );
}

fn radio_name(pid: u16) -> &'static str {
    MICE.iter()
        .chain(KEYBOARDS)
        .find(|m| m.0 == pid)
        .map_or(tr("Choose a device"), |m| m.1)
}

// Compatibility belongs to the model, including its cable and Bluetooth
// pages. These names must never become selectable connections on their own.
pub(super) fn compatible_receivers(ui: &mut Ui, model: u16) {
    if let Some(id) = crate::pairing::fixed_receiver(model) {
        caption(
            ui,
            trf!(
                "Compatible receivers · {0}",
                format_args!("USB 1532:{id:04X}")
            ),
        );
        return;
    }
    let radios = MICE.iter().chain(KEYBOARDS).filter(|(pid, _)| {
        crate::catalog::PRODUCTS
            .get(pid)
            .is_some_and(|p| p.model == model)
    });
    let names = RECEIVERS
        .iter()
        .filter(|(id, _)| radios.clone().any(|(pid, _)| supports(*id, *pid)))
        .map(|(id, name)| format!("{name} ({id:04X})"))
        .collect::<Vec<_>>();
    if !names.is_empty() {
        caption(ui, trf!("Compatible receivers · {0}", names.join(" · ")));
    }
    let originals = receivers()
        .filter(|(id, _)| original::host(*id) && radios.clone().any(|(pid, _)| supports(*id, *pid)))
        .map(|(id, name)| format!("{name} ({id:04X})"))
        .collect::<Vec<_>>();
    if !originals.is_empty() {
        ui.collapsing(tr("Compatible bundled receivers"), |ui| {
            for label in originals {
                caption(ui, label);
            }
        });
    }
}

use crate::wifi::{self, Candidate, Controls, Light, Request, Response, Setting};
use std::sync::mpsc::Receiver;
use zeroize::{Zeroize, Zeroizing};

// Allow one extra character past the protocol maximum. A pasted passphrase
// that's too long must fail validation, never turn into a valid truncated key.
const ENTRY_CHARS: usize = 64;

fn empty_password() -> Zeroizing<String> {
    Zeroizing::new(String::with_capacity(ENTRY_CHARS * 4))
}

fn password_field(ui: &mut Ui, password: &mut String) -> Id {
    let mut field = TextEdit::singleline(password)
        .id_salt("key-light-passphrase")
        .password(true)
        .char_limit(ENTRY_CHARS)
        .desired_width(340.)
        .hint_text(tr("Wi-Fi passphrase"))
        .show(ui);
    // Masking hides the text but egui still snapshots it for Undo. Drop that
    // history every frame. This cannot scrub temporary input or OS buffers.
    field.state.clear_undoer();
    field.state.store(ui.ctx(), field.response.id);
    field.response.id
}

#[test]
fn passphrase_paste_is_bounded_and_not_recoverable_by_undo() {
    let ctx = Context::default();
    let mut password = empty_password();
    let original = password.as_ptr();
    let mut id = Id::NULL;
    for events in [vec![], vec![Event::Paste("x".repeat(512))]] {
        crate::ui::offscreen_frame(
            &ctx,
            RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                id = password_field(ui, &mut password);
                ui.memory_mut(|m| m.request_focus(id));
            },
        );
    }
    assert_eq!(password.len(), ENTRY_CHARS);
    assert_eq!(password.as_ptr(), original);
    let history = TextEdit::load_state(&ctx, id).unwrap().undoer();
    assert!(!history.has_undo(&Default::default()));
    assert!(!history.is_in_flux());
}

pub(super) struct WifiDialog {
    pub hue: hue::HueDialog,
    room: room::Room,
    live_page: Option<Light>,
    pub open: bool,
    setup: bool,
    pub lights: wifi::Lights,
    names: names::Names,
    links: linked::Links,
    load_error: bool,
    selected: Option<Light>,
    controls: Option<Controls>,
    preview: Option<Setting>,
    discovered: Vec<Candidate>,
    address: String,
    identified: Option<Light>,
    ssid: String,
    password: Zeroizing<String>,
    confirmed: bool,
    message: String,
    pending: Option<Receiver<Result<Response, String>>>,
}

impl Default for WifiDialog {
    fn default() -> Self {
        let list = wifi::load();
        let message = list.as_ref().err().map_or_else(String::new, |e| {
            format!("Cannot load saved lights. Saving disabled. {e:#}")
        });
        Self {
            open: false,
            hue: Default::default(),
            room: Default::default(),
            live_page: None,
            setup: false,
            load_error: list.is_err(),
            lights: list.unwrap_or_default(),
            names: Default::default(),
            links: Default::default(),
            selected: None,
            controls: None,
            preview: None,
            discovered: Vec::new(),
            address: String::new(),
            identified: None,
            ssid: String::new(),
            password: empty_password(),
            confirmed: false,
            message,
            pending: None,
        }
    }
}
impl WifiDialog {
    pub(super) fn busy(&self) -> bool {
        self.pending.is_some() || self.hue.busy() || self.room.busy()
    }
    pub fn select(&mut self, ctx: &Context, light: Light) {
        self.open = true;
        if self.pending.is_some() {
            return;
        }
        self.setup = false;
        self.clear_setup();
        self.selected = Some(light);
        self.preview = None;
        self.controls = None;
        if !self.room.active(light) {
            self.start(ctx, Request::Read(light));
        }
    }
    fn start(&mut self, ctx: &Context, job: Request) {
        if self.pending.is_some() {
            return;
        }
        self.preview = None;
        let job = match self.links.route(&self.lights, job) {
            Ok(job) => job,
            Err(e) => {
                self.message = e.to_string();
                return;
            }
        };
        self.message = match job {
            Request::Discover => "Searching this network for Razer lights…",
            Request::Join(..) => "Sending settings to the Key Light…",
            Request::ReviewKeys(_) => "Checking ownership…",
            Request::Apply(..) | Request::Rename(..) | Request::ApplyKeys(_) => {
                "Applying and reading back…"
            }
            _ => "Waiting for the light…",
        }
        .into();
        let ctx = ctx.clone();
        let (send, receive) = std::sync::mpsc::channel();
        self.pending = Some(receive);
        std::thread::spawn(move || {
            let _ = send.send(job.run().map_err(|e| format!("{e:#}")));
            ctx.request_repaint();
        });
    }
    fn writable(&mut self) -> bool {
        if self.load_error {
            self.message = "Cannot overwrite an unreadable light list.".into();
            return false;
        }
        true
    }
    fn save(&mut self, list: wifi::Lights) -> bool {
        if !self.writable() {
            return false;
        }
        let result = wifi::save(&list, &self.lights);
        self.saved(list, result)
    }
    fn saved(&mut self, list: wifi::Lights, result: anyhow::Result<()>) -> bool {
        match result {
            Ok(()) => {
                self.lights = list;
                true
            }
            Err(e) => {
                self.message = format!("Cannot save Wi-Fi lights. {e:#}");
                false
            }
        }
    }
    fn receive(&mut self) -> Option<Light> {
        use std::sync::mpsc::TryRecvError;
        let rx = self.pending.as_ref()?;
        let result = match rx.try_recv() {
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err("Wi-Fi worker stopped".into()),
            Ok(result) => result,
        };
        self.pending = None;
        match result {
            Err(e) => {
                self.message = e;
                self.controls = None;
                self.clear_setup();
            }
            Ok(Response::Found(found)) => {
                self.message = if found.is_empty() {
                    "No lights found. Check the network or enter the light’s private IPv4 address."
                        .into()
                } else {
                    "Select a light to verify its identity and add it.".into()
                };
                self.discovered = found;
            }
            Ok(Response::Added(light)) => return Some(light),
            Ok(Response::Identified(l)) => {
                self.message = format!("Identification sent to {} · {}.", l.name(), l.suffix())
            }
            Ok(Response::NetworkName(light, name, changed)) => {
                self.receive_network_name(light, name, changed);
            }
            Ok(Response::ReviewedKeys(review)) => self.reviewed_keys(review),
            Ok(Response::AppliedKeys(results)) => self.applied_keys(results),
            Ok(Response::Setup(l)) => {
                self.identified = Some(l);
                self.message = "Check which light flashed before continuing.".into();
            }
            Ok(Response::Joined) => {
                self.setup = false;
                self.clear_setup();
                self.message = "Settings accepted. Rejoin your home Wi-Fi, then select Search to add the light.".into();
            }
            Ok(Response::Read(light, controls, applied)) => {
                self.selected = Some(light);
                self.controls = Some(controls);
                self.message = if applied {
                    "Change verified on the light."
                } else {
                    "Read from the light."
                }
                .into();
            }
        }
        None
    }
    fn provision(&mut self, ui: &mut Ui, job: &mut Option<Request>) {
        ui.label(tr("Use the system Wi-Fi menu to join your Key Light Chroma’s setup network, then identify it here."));
        caption(
            ui,
            tr(
                "For Aether lights, complete Matter setup on your home network first. Then use Find lights.",
            ),
        );
        ui.add_space(8.);
        if command(ui, tr("Identify Key Light")).clicked() {
            self.clear_setup();
            *job = Some(Request::IdentifySetup);
        }
        if let Some(light) = self.identified {
            ui.checkbox(
                &mut self.confirmed,
                trf!(
                    "My Key Light · {0} flashed and I trust this setup network",
                    light.suffix()
                ),
            );
            caption(
                ui,
                tr(
                    "The light’s setup protocol sends your passphrase directly over this network without encryption. UnSynapsed never saves it.",
                ),
            );
            ui.add_enabled_ui(self.confirmed, |ui| {
                ui.add(
                    TextEdit::singleline(&mut self.ssid)
                        .desired_width(340.)
                        .hint_text(tr("Home Wi-Fi name")),
                );
                password_field(ui, &mut self.password);
                let valid =
                    (8..=63).contains(&self.password.len()) && !self.password.contains('\0');
                if !self.password.is_empty() && !valid {
                    caption(ui, tr("Enter an 8 to 63 byte Wi-Fi passphrase."));
                }
                if primary(ui, tr("Connect light"), !self.ssid.is_empty() && valid) {
                    *job = Some(Request::Join(
                        light,
                        self.ssid.clone(),
                        std::mem::replace(&mut self.password, empty_password()),
                    ));
                }
            });
        }
    }
    fn find(&mut self, ui: &mut Ui, job: &mut Option<Request>, forget: &mut Option<Light>) {
        self.room_screen_status(ui);
        ui.label(tr(
            "Connect your computer and the light to the same local network.",
        ));
        caption(
            ui,
            tr(
                "Search uses local multicast for Key Light Chroma and Aether lighting. Only selected devices are contacted.",
            ),
        );
        ui.horizontal(|ui| {
            if primary(ui, tr("Search"), true) {
                self.discovered.clear();
                *job = Some(Request::Discover);
            }
            ui.add(
                TextEdit::singleline(&mut self.address)
                    .desired_width(172.)
                    .hint_text(tr("Private IPv4 address")),
            );
            if command(ui, tr("Add by IP")).clicked() {
                match self.address.trim().parse() {
                    Ok(ip) => *job = Some(Request::Add(ip)),
                    Err(_) => self.message = "Enter the light’s numeric IPv4 address.".into(),
                }
            }
        });
        for c in &self.discovered {
            ui.horizontal(|ui| {
                let name = c.pid.map_or(tr("Unverified lighting service"), |p| {
                    crate::catalog::PRODUCTS[&p].name
                });
                ui.label(format!("{name}   {}", c.ip));
                if command(ui, tr("Verify and add")).clicked() {
                    *job = Some(Request::Add(c.ip));
                }
            });
        }
        if !self.lights.is_empty() {
            ui.add_space(9.);
            overline(ui, tr("MY LIGHTS"));
            ui.horizontal_wrapped(|ui| {
                for &l in self.lights.iter() {
                    if ui
                        .selectable_label(self.selected == Some(l), self.lights.title(l))
                        .clicked()
                    {
                        self.selected = Some(l);
                        self.controls = None;
                        self.preview = None;
                        if !self.room.active(l) {
                            *job = Some(Request::Read(l));
                        }
                        self.message.clear();
                    }
                }
            });
        }
        if let Some(l) = self.selected {
            self.local_name(ui, l);
            if crate::catalog::room_lights::supports_stream(l.pid) {
                room::wave_hint(ui, l.pid);
                if command(ui, tr("Open live effects")).clicked() {
                    self.live_page = Some(l);
                    self.open = false;
                    self.clear_setup();
                    return;
                }
            }
            if self.room.active(l) {
                ui.label(tr("UnSynapsed override is active on the device page."));
                if command(ui, tr("Stop override")).clicked() {
                    self.room.stop_light(l);
                }
                return;
            }
            self.network_name(ui, l, job);
            ui.horizontal_wrapped(|ui| {
                ui.label(l.ip.to_string());
                let available = l.pid != wifi::KEY_LIGHT
                    || self
                        .controls
                        .as_ref()
                        .is_some_and(|c| c.key_access == wifi::KeyAccess::Free);
                if ui
                    .add_enabled_ui(available, |ui| command(ui, tr("Identify")))
                    .inner
                    .clicked()
                {
                    *job = Some(Request::Identify(l));
                }
                if command(ui, tr("Read settings")).clicked() {
                    *job = Some(Request::Read(l));
                }
                if command(ui, tr("Forget locally")).clicked() {
                    *forget = Some(l);
                }
            });
            if forget.is_some() {
                return;
            }
            let ready = self.linked_keys(ui, l, job);
            if ready
                && let Some(c) = &self.controls
                && let Some(s) = lighting::edit(ui, l.pid, c, &mut self.preview)
                && job.is_none()
            {
                *job = Some(Request::Apply(l, s));
            }
        }
    }
    fn clear_setup(&mut self) {
        self.names = Default::default();
        self.links.close();
        self.preview = None;
        self.password.zeroize();
        self.password = empty_password();
        self.ssid.clear();
        self.identified = None;
        self.confirmed = false;
    }
    fn show(&mut self, ctx: &Context) -> Option<Light> {
        if !self.open {
            return None;
        }
        let mut job = None;
        let mut forget = None;
        let busy = self.pending.is_some();
        let m = dialog("wifi-setup").show(ctx, |ui| {
            ui.set_width(516.);
            heading(ui, tr("Add WiFi Device"));
            ui.add_enabled_ui(!busy, |ui| {
                ui.horizontal(|ui| {
                    let old = self.setup;
                    ui.selectable_value(&mut self.setup, false, tr("Find lights"));
                    ui.selectable_value(&mut self.setup, true, tr("Set up Key Light"));
                    if command(ui, "Philips Hue").clicked() {
                        self.open = false;
                        self.clear_setup();
                        self.setup = false;
                        self.hue.open = true;
                    }
                    if self.setup != old {
                        self.clear_setup();
                        self.message.clear();
                    }
                });
                ui.separator();
                ScrollArea::vertical()
                    .max_height((ctx.content_rect().height() - 235.).max(170.))
                    .show(ui, |ui| {
                        if self.setup {
                            self.provision(ui, &mut job);
                        } else {
                            self.find(ui, &mut job, &mut forget);
                        }
                    });
            });
            ui.add_space(12.);
            if busy {
                ui.spinner();
            }
            if !self.message.is_empty() {
                ui.label(notice(&self.message));
            }
            ui.add_space(6.);
            command(ui, tr("Close")).clicked()
        });
        if m.should_close() || m.inner {
            self.open = false;
            self.clear_setup();
            self.setup = false;
        } else if forget.is_some() {
            return forget;
        } else if let Some(job) = job {
            self.start(ctx, job);
        }
        None
    }
}

impl App {
    fn pair_dialog(&mut self, ctx: &Context) {
        if !self.pair.open || self.report.showing() {
            return;
        }
        let d = &mut self.pair;
        let mut job = None;
        let mut preview = false;
        let mut firmware_help = false;
        let m = dialog("pair-mouse").show(ctx, |ui| {
            ui.set_width(510.);
            heading(ui, tr("HyperSpeed Pairing Utility"));
            ui.add_enabled_ui(self.pending.is_none() && d.remove.is_none(), |ui| {
                let prev_receiver = d.receiver;
                let receiver_name = receivers().find(|r| r.0 == d.receiver).map_or(tr("Choose a receiver"), |r| r.1);
                Grid::new("pair-settings").spacing(vec2(14., 8.)).show(ui, |ui| {
                    ui.label(tr("Receiver"));
                    ComboBox::from_id_salt("receiver")
                        .width(380.)
                        .selected_text(receiver_name)
                        .show_ui(ui, |ui| {
                            for &(id, name) in receivers().filter(|(id, _)| {
                                !original::host(*id) || self.hardware.connected.contains(id)
                                    && !self.hardware.radios.contains_key(id)
                            }) {
                                ui.selectable_value(&mut d.receiver, id, name);
                            }
                        });
                    ui.end_row();
                    if d.receiver != prev_receiver {
                        d.receiver_for(d.receiver);
                    }
                });
            });
            ui.add_space(10.);
            if original::host(d.receiver) {
                caption(ui, tr("You can add one compatible device. The original device stays paired. If the check fails, check the receiver firmware."));
            }
            if d.receiver == crate::pairing::HYPERPOLLING {
                if let Some(kind) = d.radios.and_then(|slots| slots.hyperpolling_mode()) {
                    caption(ui, match kind {
                        Kind::Mouse => tr("Mouse firmware. One mouse can be paired."),
                        Kind::Keyboard => tr("Keyboard firmware. One keyboard can be paired."),
                    });
                }
                firmware_help = ui.link(tr("Switching firmware in Razer Synapse")).clicked();
            }
            if let Some(radios) = d.radios {
                overline(ui, tr("PAIRED DEVICES"));
                for device in radios.devices() {
                    ui.horizontal_wrapped(|ui| {
                        let primary = original::host(d.receiver) && d.receiver == device.pid;
                        let label = if primary || supports(d.receiver, device.pid) {
                            radio_name(device.pid).to_owned()
                        } else {
                            trf!("Radio {0}", format_args!("{:04X}", device.pid))
                        };
                        if primary || supports(d.receiver, device.pid) {
                            paired_device_thumbnail(ui, &mut self.photos, &self.artwork, device.pid);
                        }
                        if d.highlight.is_some_and(|(_, pid)| pid == device.pid) {
                            ui.label(RichText::new(label).strong().color(GREEN));
                        } else {
                            ui.label(label);
                        }
                        caption(ui, if device.awake { tr("Awake") } else { tr("Asleep") });
                        if primary {
                            caption(ui, tr("Original device"));
                        } else if radios.known() && d.remove.is_none() && self.pending.is_none() && small(ui, tr("Unpair…")).clicked() {
                            d.remove = Some(device.pid);
                        }
                    });
                    if device.awake && radios.known()
                        && let Some(other) = self.hardware.competing_connection(d.receiver, device.pid)
                    {
                        dock::conflict(ui, other);
                    }
                }
                if radios.devices().next().is_none() {
                    caption(ui, tr("No paired devices."));
                }
                ui.separator();
            }
            if d.removing {
                ui.spinner();
                ui.label(tr("Checking the receiver after unpairing…"));
                return;
            }
            if let Some(pid) = d.remove {
                heading(ui, tr("Unpair device?"));
                ui.label(trf!("Disconnect {0} from this receiver? To reconnect it you’ll need to pair it again.", radio_name(pid)));
                caption(
                    ui,
                    tr("Have another keyboard or mouse available. Your local profiles stay saved."),
                );
                ui.horizontal(|ui| {
                    if command(ui, tr("Cancel")).clicked() {
                        d.remove = None;
                    }
                    if primary(ui, tr("Unpair device"), self.pending.is_none()) {
                        d.removing = true;
                        job = Some(Job::Unpair(d.receiver, pid));
                    }
                });
                return;
            }
            if d.pairing.is_none() && !d.checking {
                ui.label(tr("1   Connect the receiver by USB and close other Razer software."));
                ui.label(tr("2   Unplug the new device's cable and original receiver."));
                ui.label(tr("3   Select 2.4 GHz mode. Check the receiver, then scan."));
                caption(ui, tr("Bluetooth pairing is separate. Keep other devices of the same model off."));
                ui.separator();
            }
            if let Some((id, devices)) = &d.found {
                heading(ui, tr("Compatible devices"));
                caption(ui, tr("Only pair a device you recognize."));
                caption(ui, tr("Pairing may replace the connection to the previous receiver."));
                let mut choice = None;
                for &pid in devices {
                    ui.horizontal_wrapped(|ui| {
                        if primary(ui, tr("Pair device"), true) {
                            choice = Some(pid);
                        }
                        paired_device_thumbnail(ui, &mut self.photos, &self.artwork, pid);
                        ui.label(radio_name(pid));
                    });
                }
                if let Some(pid) = choice {
                    if self.worker.submit(Job::ConfirmPair(*id, d.receiver, pid)).is_ok() {
                        d.pairing = Some(PairStage::Confirmed);
                        d.found = None;
                    } else {
                        d.finished(Err("Device worker stopped".into()));
                    }
                }
            } else if d.pairing.is_some() || d.checking {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(if d.scanning() {
                        tr("Wake the device near the receiver. Press a button to make it discoverable…")
                    } else {
                        tr("Checking the receiver…")
                    });
                });
                if matches!(d.pairing, Some(PairStage::Confirmed)) {
                    caption(ui, tr("Stopping the check cannot undo a pairing already sent."));
                }
            } else if matches!(d.receiver, DOCK | crate::pairing::DOCK_PRO)
                && d.radios.is_some_and(|r| r.available(Kind::Mouse) && !r.available(Kind::Keyboard))
            {
                ui.label(trf!(
                    "Charging alone doesn’t pair the mouse. Choose “{0}”, then press a mouse button near the dock.",
                    tr("Scan for mouse")
                ));
            } else if !d.message.is_empty() {
                ui.label(notice(&d.message));
            }
            ui.add_space(8.);
            ui.horizontal_wrapped(|ui| {
                if d.pairing.is_some() {
                    if command(ui, tr("Stop waiting")).clicked() && self.worker.submit(Job::StopPairing).is_err() {
                        d.finished(Err("Device worker stopped".into()));
                    }
                } else if !d.checking {
                    if primary(ui, tr("Check receiver"), d.receiver != 0 && self.pending.is_none()) {
                        d.message.clear();
                        d.checking = true;
                        d.radios = None;
                        job = Some(Job::InspectDock(d.receiver));
                    }
                    if let Some(radios) = d.radios {
                        for (kind, scan) in [(Kind::Mouse, tr("Scan for mouse")), (Kind::Keyboard, tr("Scan for keyboard"))] {
                            if radios.available(kind)
                                && primary(ui, scan, self.pending.is_none())
                            {
                                d.pairing = Some(PairStage::Scanning);
                                d.radios = None;
                                job = Some(Job::Pair(d.receiver, kind));
                            }
                        }
                    }
                    if d.receiver != 0 && d.show_report {
                        preview = command(ui, tr("Copy device report")).clicked();
                    }
                    if command(ui, tr("Close")).clicked() {
                        d.open = false;
                    }
                }
            });
        });
        if m.should_close() && d.pairing.is_none() && !d.checking && !d.removing {
            d.open = false;
        }
        if preview {
            self.preview_receiver_report(self.pair.receiver);
        }
        if firmware_help {
            self.open_website("https://www.razer.com/newsroom/product-news/4000-hz-hyperpolling-expands-blackwidow".into());
        }
        if let Some(job) = job {
            self.send(job);
            if self.pending.is_none() {
                self.pair.checking = false;
                self.pair.removing = false;
                self.pair.remove = None;
                self.pair.finished(Err(self.msg.clone()));
            }
        }
    }
    fn update_lights(&mut self, light: Light, edit: fn(&mut wifi::Lights, Light)) -> bool {
        if self.wifi.pending.is_some() || !self.wifi.writable() {
            return false;
        }
        if self.wifi.room.active(light) {
            self.wifi.message = "UnSynapsed override is active on the device page.".into();
            return false;
        }
        let previous = self.wifi.lights.clone();
        let mut next = previous.clone();
        edit(&mut next, light);
        let result = wifi::save_after(&next, &previous, |l| self.discard_room_options(l));
        if !self.wifi.saved(next, result) {
            return false;
        }
        self.wifi.room.reset_view();
        self.wifi.live_page = None;
        self.wifi.links = Default::default();
        true
    }

    pub(super) fn poll_wifi(&mut self, ctx: &Context) {
        if let Some(l) = self.wifi.receive()
            && self.update_lights(l, wifi::Lights::remember)
        {
            self.wifi.select(ctx, l);
            self.wifi.address.clear();
            self.wifi.discovered.clear();
            self.wifi.message = format!("Added {} to Wi-Fi lights.", l.name());
        }
        self.wifi.hue.receive(ctx);
        self.wifi.poll_room(ctx);
    }

    pub(super) fn wireless_dialogs(&mut self, ctx: &Context) {
        self.pair_dialog(ctx);
        if let Some(l) = self.wifi.show(ctx)
            && self.wifi.selected == Some(l)
            && self.wifi.lights.contains(&l)
            && self.update_lights(l, wifi::Lights::forget)
        {
            self.wifi.selected = None;
            self.wifi.controls = None;
            self.wifi.clear_setup();
            self.wifi.message = "Removed from this computer.".into();
        }
        if let Some(light) = self.wifi.live_page.take()
            && self.wifi.selected == Some(light)
            && self.wifi.lights.contains(&light)
            && self.wifi.pending.is_none()
        {
            self.open_light(ctx, light);
            self.wifi.open_live(light);
        }
        if self.wifi.hue.open {
            let mut hue = std::mem::take(&mut self.wifi.hue);
            let mut scenes = std::mem::take(&mut self.wifi.room.scenes);
            hue.show(
                ctx,
                self.timelines(),
                self.room_feed(),
                &mut scenes,
                self.library.products.get(&crate::product::hue::MODEL),
            );
            self.wifi.room.scenes = scenes;
            self.wifi.hue = hue;
        }
        if self.wifi.hue.presets_dirty && !ctx.input(|i| i.pointer.primary_down()) {
            self.wifi.hue.presets_dirty = false;
            self.wifi.hue.save_failed = !self.save_hue_settings();
        }
    }
}

#[cfg(test)]
#[test]
fn room_link_switch_needs_a_live_host_and_an_explicit_click_each_stream() {
    use crate::chroma::testing::{send, with_server};
    let ctx = Context::default();
    style::configure(&ctx);
    let lamp = wifi::GameLink::default();
    let draw = |feed: Option<&Feed>, events| {
        offscreen_frame(
            &ctx,
            RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                link_switch(ui, &lamp, feed);
            },
        )
    };
    let pos = pos2(16., 13.);
    let click = || {
        let mut events = vec![Event::PointerMoved(pos)];
        events.extend([true, false].map(|pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        }));
        events
    };
    draw(None, vec![]);
    draw(None, click());
    assert!(!lamp.enabled());
    with_server(|feed, port| {
        let _ = send(port, "GET", "/razer/chromasdk", &serde_json::Value::Null);
        draw(Some(feed), vec![]);
        assert!(!lamp.enabled());
        draw(Some(feed), click());
        assert!(lamp.enabled());
        assert!(!wifi::GameLink::default().enabled());
        draw(Some(feed), click());
        assert!(!lamp.enabled());
    });
}

#[cfg(test)]
#[test]
fn room_link_controls_fit_the_narrow_hue_panel_in_every_language() {
    let ctx = Context::default();
    style::configure(&ctx);
    for &language in Language::ALL {
        language.activate();
        configure_fonts(&ctx);
        let mut input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(285., 300.))),
            ..Default::default()
        };
        input
            .viewports
            .get_mut(&ViewportId::ROOT)
            .unwrap()
            .native_pixels_per_point = Some(1.5);
        let frame = offscreen_frame(&ctx, input, |ui| {
            link_switch(ui, &wifi::GameLink::default(), None)
        });
        for key in [
            "Follow Chroma Link during this stream",
            "Turn on game lighting in Settings to use Chroma Link.",
        ] {
            let label = tr(key);
            if language != Language::English {
                assert_ne!(label, key, "{language:?}");
            }
            let fits = frame.shapes.iter().any(|s| {
                matches!(&s.shape, Shape::Text(t)
                    if t.galley.text() == label
                        && s.clip_rect.expand(1.).contains_rect(t.visual_bounding_rect()))
            });
            assert!(fits, "{} {key}", language.code());
        }
    }
}

#[cfg(test)]
#[test]
fn an_accepted_exit_waits_for_wireless_teardown_without_reopening_draft_prompts() {
    let ctx = Context::default();
    let mut app = App::workspace(&ctx);
    app.seq.steps.push(Step::Delay(100));
    let (_tx, rx) = std::sync::mpsc::channel();
    app.wifi.pending = Some(rx);
    let _ = ctx.run_logic(&RawInput::default(), |ctx| app.finish_exit(ctx));
    assert!(!app.closing && app.exit_after_io);
    let _ = ctx.run_logic(&RawInput::default(), |ctx| app.poll_tray(ctx));
    assert!(!app.closing && app.exit_after_io);
    app.wifi.pending = None;
    let _ = ctx.run_logic(&RawInput::default(), |ctx| app.poll_tray(ctx));
    assert!(app.closing && !app.exit_after_io);
}
