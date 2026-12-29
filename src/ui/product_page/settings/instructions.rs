//! Physical gestures are tied to the selected product. These diagrams are
//! available offline, without routing a media command or starting pairing.
use super::*;

pub(in crate::ui::product_page) type Selection = Option<Guide>;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::ui::product_page) enum Guide {
    Power,
    SmartSwitch,
    Speaker,
    Chair,
    MultiFunction,
}
pub(super) fn has_shortcut_links(p: &Product, section: &str) -> bool {
    section == "Sound" && !Guide::pages(p.model).is_empty()
}

impl Guide {
    fn pages(model: u16) -> &'static [Self] {
        use Guide::*;
        match model {
            1427 => &[SmartSwitch, Power],
            1398 | 1401 | 2638 | 2641 | 4124 | 4126 => &[SmartSwitch],
            1444 | 1459 => &[Power],
            1451 | 1453 => &[Speaker],
            1462 | 1465 => &[MultiFunction],
            3942 => &[Chair],
            _ => &[],
        }
    }
    fn title(self) -> &'static str {
        match self {
            Self::SmartSwitch => "SmartSwitch Shortcuts",
            Self::Speaker => "Speaker Shortcuts",
            Self::Chair => "Control Panel Shortcuts",
            Self::Power => "Power Button Shortcuts",
            Self::MultiFunction => "Multi-Function Button Shortcuts",
        }
    }
    fn link(self, model: u16) -> &'static str {
        match self {
            Self::SmartSwitch => "View SmartSwitch Shortcuts",
            Self::Power if model != 1444 => "View Power Button Shortcuts",
            _ => "View Shortcuts",
        }
    }
}
pub(super) fn handles(model: u16, section: &str, name: &str) -> bool {
    matches!(
        (model, section, name),
        (
            691 | 708 | 716 | 717 | 724 | 727 | 756,
            "Power",
            "Activate Power Saving Mode"
        ) | (1312, "Sound", "Volume Level")
            | (3942 | 3949, "Power", "Power Source")
            | (
                crate::catalog::speakers::v2::PRO | 3942,
                "Sound",
                "Input Source"
            )
    )
}

fn figure(ui: &mut Ui, art: &mut photos::Photos, id: u16, w: f32, h: f32) {
    let scale = (ui.available_width() / w).min(1.);
    let (rect, _) = ui.allocate_exact_size(vec2(w, h) * scale, Sense::hover());
    art.draw(ui, id, rect);
}
fn sleep_keys(ui: &mut Ui, art: &mut photos::Photos, k: u16) {
    if matches!(k, 691 | 717 | 756) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("FN").monospace().strong());
            ui.label("+");
            ui.label(
                RichText::new(if k == 756 { tr("BACKSPACE") } else { "ESC" })
                    .monospace()
                    .strong(),
            );
        });
        ui.add_space(10.);
    } else {
        ui.vertical_centered(|ui| figure(ui, art, k, 176., 111.));
    }
    if matches!(k, 691 | 717) {
        ui.label(tr("Press Fn + Esc to toggle Power Saving Mode."));
        if k == 691 {
            caption(
                ui,
                tr("This turns off lighting and the Command Dial, and limits polling to 1,000 Hz."),
            );
        }
    } else {
        let keys = if k == 756 {
            "Fn + Backspace"
        } else {
            tr("the battery level key")
        };
        ui.label(trf!(
            "Hold {0} for 3 seconds to toggle Power Saving Mode.",
            keys
        ));
        caption(
            ui,
            tr(
                "Lighting turns off, only the active Bluetooth profile remains available and polling is limited to 250 Hz.",
            ),
        );
    }
}

impl App {
    pub(super) fn device_instructions(&mut self, ui: &mut Ui, p: &Product, name: &str) {
        let model = p.model;
        ui.add_space(8.);
        match name {
            "Volume Level" => {
                use crate::catalog::levels::{Flow, binding};
                if self.hardware.selected == Some(p.pid)
                    && self.hardware.connected.contains(&p.pid)
                    && !self.catalog_preview(p.pid)
                    && let Some(b) = binding(p, Flow::Playback).filter(|b| b.group == name)
                {
                    let ready =
                        self.confirmation.is_none() && self.pending.is_none() && ui.is_enabled();
                    let shown = self
                        .hardware
                        .mixer
                        .show(ui, p.pid, b, ready, (None, None), false);
                    self.channel_report_button(ui, p.pid, Flow::Playback);
                    if ready && let Some(request) = shown.request {
                        self.send(Job::SystemAudio(request));
                    }
                    ui.separator();
                }
                ui.label(tr("Use the USB Audio Controller’s buttons for volume and its wheels for bass and Game/Chat balance."));
                caption(
                    ui,
                    tr(
                        "Connect through the USB Audio Controller to adjust sidetone on the Mic tab. A 3.5 mm connection alone has no USB controls.",
                    ),
                );
                ui.add_space(12.);
                let width = ui.available_width();
                let gap = ui.spacing().item_spacing.x;
                let image = (width - 2. * (gap + 72.)).min(174.);
                if image < 76. {
                    ui.vertical_centered(|ui| {
                        figure(ui, &mut self.illustrations, model, 174., 270.);
                    });
                    return;
                }
                let height = image * 270. / 174.;
                ui.allocate_ui_with_layout(
                    vec2(width, height),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        let span = vec2((width - image) / 2. - gap, height);
                        ui.add_sized(span, Label::new(tr("Volume")).wrap());
                        figure(ui, &mut self.illustrations, model, image, height);
                        ui.add_sized(span, Label::new(tr("Game/Chat Balance")).wrap());
                    },
                );
            }
            "Activate Power Saving Mode" => sleep_keys(ui, &mut self.illustrations, model),
            "Power Source" => {
                let watts = if model == 3942 { 45 } else { 27 };
                ui.label(trf!("Use a USB-C power bank or adapter with Power Delivery 2.0 or later and at least {0} W output.", watts));
            }
            "Input Source" if model == crate::catalog::speakers::v2::PRO => {
                ui.label(tr(
                    "In Audio mode, press the Pod’s Source button once to switch between PC and Bluetooth.",
                ));
                caption(ui, tr("Device settings are unavailable over Bluetooth."));
            }
            "Input Source" => {
                ui.label(tr(
                    "Double-press SmartSwitch to switch between 2.4 GHz and Bluetooth.",
                ));
                if ui.link(tr("Show me how")).clicked() {
                    self.product.shortcuts = Some(Guide::Chair);
                }
                caption(ui, tr("Device settings are unavailable over Bluetooth."));
            }
            _ => {}
        }
    }

    pub(super) fn shortcut_links(&mut self, ui: &mut Ui, p: &Product, section: &str) {
        let guides = Guide::pages(p.model);
        if guides.is_empty() || section != "Sound" {
            return;
        }
        ui.with_layout(
            Layout::right_to_left(Align::Center).with_main_wrap(true),
            |ui| {
                for &guide in guides.iter().rev() {
                    if ui.link(tr(guide.link(p.model))).clicked() {
                        self.product.shortcuts = Some(guide);
                    }
                }
            },
        );
        ui.add_space(10.);
    }

    pub(super) fn mix_shortcut(&mut self, ui: &mut Ui, model: u16) {
        if Guide::pages(model).contains(&Guide::SmartSwitch) && ui.link(tr("Show me how")).clicked()
        {
            self.product.shortcuts = Some(Guide::SmartSwitch);
        }
    }

    pub(super) fn shortcuts_window(&mut self, ctx: &Context, p: &Product) {
        let Some(guide) = self.product.shortcuts else {
            return;
        };
        if !Guide::pages(p.model).contains(&guide) {
            self.product.shortcuts = None;
            return;
        }
        let mut close = false;
        let mut eq = false;
        let modal = Modal::new(Id::new(("gesture-guide", p.model)))
            .frame(Frame::popup(&ctx.global_style()).inner_margin(22))
            .show(ctx, |ui| {
                let size = ctx.content_rect().size();
                ui.set_width((size.x - 68.).clamp(248., 660.));
                ui.set_max_height((size.y - 70.).max(156.));
                ui.horizontal(|ui| {
                    heading(ui, tr(guide.title()));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        close = ui.button("×").on_hover_text(tr("Close")).clicked();
                    });
                });
                ScrollArea::vertical()
                    .max_height((size.y - 140.).max(150.))
                    .show(ui, |ui| {
                        draw(ui, &mut self.illustrations, guide, p.model);
                        if guide == Guide::SmartSwitch {
                            ui.add_space(8.);
                            eq = ui.link(tr("Customize EQ presets")).clicked();
                        }
                    });
            });
        if close || eq || modal.should_close() {
            self.product.shortcuts = None;
        }
        if eq && let Some(tab) = p.tabs().iter().position(|&t| t == "Sound") {
            self.open_section(tab);
        }
    }
}

#[test]
fn nommo_pro_explains_the_physical_source_switch_without_reading_or_writing() {
    use crate::catalog::speakers::v2::{PRO, V2, X};
    use crate::i18n::Language;
    let ctx = Context::default();
    let mut app = App::workspace(&ctx);
    let original = Language::current();
    for pid in [V2, X] {
        assert!(
            groups(&app, &PRODUCTS[&pid], "Sound")
                .iter()
                .any(|card| card.hardware == Some("Input Source"))
        );
    }
    for pid in [PRO, 0x55b] {
        let product = &PRODUCTS[&pid];
        let cards = groups(&app, product, "Sound");
        let mut sources = cards.iter().filter(|card| card.name == "Input Source");
        let card = sources.next().unwrap();
        assert!(card.hardware.is_none() && sources.next().is_none());
        for &language in Language::ALL {
            language.activate();
            configure_fonts(&ctx);
            let label = tr(
                "In Audio mode, press the Pod’s Source button once to switch between PC and Bluetooth.",
            );
            if language == Language::Japanese {
                assert!(label.contains("ソースボタン"));
            }
            let mut form = Form::default();
            let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                ui.set_width(240.);
                app.render_group(ui, product, "Sound", card, &mut form, true);
            });
            assert!(
                frame
                    .shapes
                    .iter()
                    .any(|s| matches!(&s.shape, Shape::Text(t)
                if t.galley.text() == label && t.galley.size().x <= 241.)),
                "{pid:04X} {language:?}"
            );
            assert!(form.draft.is_empty());
            assert!(app.pending.is_none() && app.confirmation.is_none());
        }
    }
    original.activate();
}

fn line(ui: &mut Ui, data: &[&str], title: bool) {
    ui.columns(data.len(), |columns| {
        for (col, &cell) in columns.iter_mut().zip(data) {
            col.add(
                Label::new(if title {
                    RichText::new(crate::i18n::uppercase(tr(cell)))
                        .size(13.)
                        .color(GREEN)
                } else {
                    RichText::new(tr(cell))
                })
                .wrap(),
            );
        }
    });
}
fn table<const N: usize>(ui: &mut Ui, titles: [&str; N], rows: &[[&str; N]]) {
    ui.add_space(14.);
    line(ui, &titles, true);
    for row in rows {
        ui.add_space(5.);
        ui.separator();
        ui.add_space(5.);
        line(ui, row, false);
    }
    ui.add_space(12.);
}

fn draw(ui: &mut Ui, art: &mut photos::Photos, guide: Guide, k: u16) {
    use Guide::*;
    ui.vertical_centered(|ui| match guide {
        Chair | Speaker => {
            ui.columns(if guide == Speaker { 3 } else { 4 }, |cols| {
                let icons = if guide == Speaker {
                    [1451, 1453]
                } else {
                    [3942, 3949]
                };
                for (col, id) in cols[1..].iter_mut().zip(icons) {
                    col.vertical_centered(|ui| {
                        if guide == Speaker {
                            figure(ui, art, id, 94., 60.)
                        } else {
                            figure(ui, art, id, 32., 32.)
                        }
                    });
                }
            });
        }
        SmartSwitch if k != 1427 => {
            figure(ui, art, 1398, 80., 80.);
            figure(ui, art, 1401, 660., 90.);
        }
        _ => {
            let (id, w, h) = match (k, guide) {
                (1427, SmartSwitch) => (1427, 200., 90.),
                (1427, Power) => (1428, 180., 90.),
                (1459, Power) => (1459, 460., 90.),
                (1444, Power) => (1444, 156., 88.),
                (1462, MultiFunction) => (1462, 660., 90.),
                _ => (k, 80., 80.),
            };
            figure(ui, art, id, w, h);
        }
    });
    let calls = ["Press", "Default", "Incoming call", "During call"];
    let media = ["Single press", "Play / Pause", "Accept call", "End call"];
    let power = [
        "Hold 2 seconds",
        "Power on / off",
        "Power on / off",
        "Power on / off",
    ];
    match guide {
        Power => {
            let mut rows = vec![
                media,
                [
                    "Double press",
                    if k == 1459 {
                        "Cycle audio sources"
                    } else {
                        "Next track"
                    },
                    "Reject call",
                    "Switch calls (3-way calls)",
                ],
            ];
            if k != 1459 {
                rows.push(["Triple press", "Previous track", "—", "—"]);
            }
            rows.push(power);
            if k == 1444 {
                rows.push(["Hold 5 seconds", "Bluetooth pairing", "—", "—"]);
            }
            table(ui, calls, &rows);
            caption(
                ui,
                tr("Call shortcuts require a connected Bluetooth mobile device."),
            );
        }
        MultiFunction if k == 1462 => {
            table(
                ui,
                [tr("Press"), tr("Action")],
                &[
                    [tr("Single press"), tr("Cycle Chroma effects")],
                    [tr("Double press"), tr("Enable / disable Chroma")],
                ],
            );
        }
        MultiFunction => {
            table(
                ui,
                calls,
                &[
                    media,
                    [
                        tr("Double press"),
                        tr("ANC on / Ambient / Off"),
                        tr("ANC on / Ambient / Off"),
                        tr("ANC on / Ambient / Off"),
                    ],
                    [
                        tr("Triple press"),
                        tr("Cycle audio EQ"),
                        tr("Cycle audio EQ"),
                        tr("Cycle audio EQ"),
                    ],
                    [
                        tr("Hold 2 seconds"),
                        tr("Mute / unmute mic"),
                        tr("Mute / unmute mic"),
                        tr("Mute / unmute mic"),
                    ],
                    [
                        tr("Double press and hold 2 seconds"),
                        tr("Cycle Chroma effects"),
                        "—",
                        tr("Cycle Chroma effects"),
                    ],
                ],
            );
            caption(ui, tr("Call shortcuts can vary by connected device."));
        }
        SmartSwitch => {
            table(
                ui,
                ["SmartSwitch", tr("Action")],
                &[
                    [tr("Single press"), tr("Cycle onboard EQ presets")],
                    [
                        tr("Double press"),
                        tr("Cycle HyperSpeed Wireless, Bluetooth and simultaneous audio"),
                    ],
                    [tr("Hold 5 seconds"), tr("Bluetooth pairing")],
                ],
            );
            caption(
                ui,
                tr(
                    "Simultaneous audio keeps the game audible during Bluetooth calls. Device settings are unavailable in Bluetooth-only mode.",
                ),
            );
        }
        Chair => {
            table(
                ui,
                [tr("Press"), "SmartSwitch", tr("Preset"), tr("Adjustments")],
                &[
                    [
                        tr("Single press"),
                        tr("Cycle Audio, Chroma or Sensa HD"),
                        tr("Cycle presets for this mode"),
                        tr("Adjust level for this mode"),
                    ],
                    [
                        tr("Double press"),
                        tr("Switch 2.4 GHz / Bluetooth"),
                        "—",
                        "—",
                    ],
                    [tr("Hold 5 seconds"), tr("Bluetooth pairing"), "—", "—"],
                ],
            );
            caption(ui, tr("Device settings are unavailable over Bluetooth."));
        }
        Speaker => {
            table(
                ui,
                [
                    tr("Press"),
                    tr("Volume / Power wheel"),
                    tr("Audio source button"),
                ],
                &[
                    [
                        tr("Single press"),
                        tr("Play / Pause"),
                        tr("Cycle audio sources"),
                    ],
                    [tr("Double press"), tr("Mute / unmute speakers"), "—"],
                    [
                        tr("Hold 2 seconds"),
                        tr("Power on / off"),
                        tr("Bluetooth pairing"),
                    ],
                ],
            );
            caption(ui, tr("Device settings are unavailable over Bluetooth."));
        }
    }
}
