//! Card placement is shared by wired, receiver and Bluetooth routes. Only a
//! registered editor can put a control on screen. Layout metadata controls
//! order, column and the position of a switch, never device access.
use super::*;
use crate::launcher::properties::Pane;
#[cfg(test)]
use crate::panels::layout::CARDS;
pub(super) use crate::panels::layout::{Plan, plan};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Column {
    Left,
    Right,
    Wide,
    Center,
}
fn place(plan: &Plan, name: &str) -> Option<(Column, usize)> {
    [
        (Column::Wide, &plan.wide),
        (Column::Center, &plan.center),
        (Column::Left, &plan.left),
        (Column::Right, &plan.right),
    ]
    .into_iter()
    .find_map(|(c, names)| {
        names
            .iter()
            .position(|s| group_name(s).eq_ignore_ascii_case(group_name(name)))
            .map(|index| (c, index))
    })
}
// One measure for every card in a shared column. Wide rows and the
// page footer use the complete grid, not an unrelated maximum width.
fn page_measure(available: f32, two: bool, wide: bool) -> f32 {
    let available = (available - 32.).max(1.);
    if two && available >= CARD_GRID_BREAKPOINT || wide {
        available.min(2. * 520. + CARD_COLUMN_GAP)
    } else {
        available.min(520.)
    }
}

pub(super) fn page_width(p: &Product, section: &str, groups: &[Group], available: f32) -> f32 {
    let cols = Columns::new(plan(p.model, section), groups);
    let shared = shared_customize_grid(p, section)
        || (section == "Actuation"
            && (crate::catalog::onboard::actuation::supported(p.pid)
                || crate::game_keys::response::supported(p.pid)));
    page_measure(
        available,
        shared || (!cols.left.is_empty() && !cols.right.is_empty()),
        !cols.wide.is_empty() || (groups.is_empty() && !shared),
    )
}

fn shared_customize_grid(p: &Product, section: &str) -> bool {
    use crate::catalog::onboard::actuation::behavior;
    section == "Customize"
        && (super::super::controller::available(p)
            || (behavior::zones(p.pid)
                && (behavior::interrupts(p.pid) || crate::game_keys::interrupt::supported(p.pid))))
}

// Keep standalone links inside existing two-column Customize pages too.
fn inline_properties(p: &Product, section: &str, cols: &Columns<'_>) -> bool {
    shared_customize_grid(p, section)
        || (matches!(section, "Customize" | "Performance")
            && !cols.left.is_empty()
            && !cols.right.is_empty())
}

fn actions(name: &str) -> &'static [Pane] {
    use Pane::*;
    match name {
        "Mouse Properties" => &[Mouse],
        "Keyboard Properties" => &[Keyboard],
        "Sound Properties" => &[Sound],
        "Game Controller Properties" => &[Controller],
        "Mixer Settings" => &[Mixer],
        "Input Settings" => &[Keyboard, Controller],
        "External Display" | screens::MONITOR_RATE => &[Display],
        screens::RATE | screens::DISPLAY if cfg!(target_os = "macos") => &[Display],
        "Trackpad" if cfg!(target_os = "linux") => &[Trackpad],
        "Trackpad" => &[Trackpad, Mouse],
        "Color Profile" | "Laptop Color Profile" => &[Color],
        _ => &[],
    }
}
fn extras(model: u16, section: &str) -> impl Iterator<Item = &'static str> + '_ {
    plan(model, section)
        .into_iter()
        .flat_map(Plan::names)
        .filter(move |&name| {
            !actions(name).is_empty()
                || instructions::handles(model, section, name)
                || matches!(
                    name,
                    "Sensitivity Matcher" | "Mic Input Source" | screens::report::TITLE
                )
                || crate::catalog::game_audio::Field::for_title(name).is_some()
        })
}

const MATCHER: &str = "Sensitivity Matcher";

pub(super) fn unofficial_matcher(p: &Product) -> bool {
    p.family == "Mouse"
        && p.controls.iter().any(|c| {
            matches!(
                c,
                crate::catalog::Control::Dpi { .. } | crate::catalog::Control::Stages { .. }
            )
        })
        && !extras(p.model, "Performance").any(|name| name == MATCHER)
}

mod search;
pub(in crate::ui) use search::{Hit, matches_extra};

pub(super) const PAIRING: &str = "HyperSpeed Multi-Device Pairing";
pub(super) const PRODUCTIVITY: &str = "Multi-Device Pairing";

pub(super) fn pairing_name(p: &Product) -> &'static str {
    if matches!(p.model, 0x009a | 0x0277) {
        PRODUCTIVITY
    } else {
        PAIRING
    }
}

// The layout determines placement. Availability comes from the radio
// compatibility registry, independently of the presence of a scroll wheel.
pub(super) fn pairing_card(p: &Product, section: &str) -> bool {
    section == "Customize"
        && !p.bluetooth
        && p.has_hardware()
        && plan(p.model, section)
            .is_some_and(|layout| layout.names().any(|name| name == pairing_name(p)))
        && crate::pairing::MICE
            .iter()
            .chain(crate::pairing::KEYBOARDS)
            .any(|&(radio, _)| {
                PRODUCTS
                    .get(&radio)
                    .is_some_and(|device| device.model == p.model)
                    && (crate::pairing::original::host(radio)
                        || crate::pairing::receivers()
                            .any(|&(receiver, _)| crate::pairing::supports(receiver, radio)))
            })
}

pub(super) fn supplement(p: &Product, section: &str, groups: &mut Vec<Group>) {
    if pairing_card(p, section) && !groups.iter().any(|g| g.name == pairing_name(p)) {
        groups.push(Group {
            name: pairing_name(p),
            hardware: None,
            fields: vec![],
            model_fields: vec![],
        });
    }
    if section == "Performance"
        && unofficial_matcher(p)
        && !groups.iter().any(|g| g.name.eq_ignore_ascii_case(MATCHER))
    {
        groups.push(Group {
            name: MATCHER,
            hardware: None,
            fields: vec![],
            model_fields: vec![],
        });
    }
    for name in extras(p.model, section) {
        if groups.iter().any(|g| g.name.eq_ignore_ascii_case(name)) {
            continue;
        }
        groups.push(Group {
            name,
            hardware: None,
            fields: Vec::new(),
            model_fields: Vec::new(),
        });
    }
}
pub(super) fn has_pane(model: u16, section: &str, name: &str) -> bool {
    !actions(name).is_empty()
        && (plan(model, section).is_some_and(|plan| place(plan, name).is_some())
            || screens::laptop_rate(model) == Some(name))
}
// Standalone system links belong after the editable settings. Mixed cards
// (for example a volume control with a mixer link) keep their original place.
fn property_only(p: &Product, section: &str, g: &Group) -> bool {
    has_pane(p.model, section, g.name)
        && g.fields.is_empty()
        && g.model_fields.is_empty()
        && g.hardware.is_none()
        && !screens::handles(p.pid, g.name)
}
fn title(name: &str) -> &str {
    match name {
        "Mixer Settings" | "Input Settings" if cfg!(windows) => "Windows Properties",
        "Mixer Settings" => "Sound Settings",
        _ => name,
    }
}
impl App {
    fn preferences_links(&mut self, ui: &mut Ui, pid: u16, name: &str) {
        let panes = actions(name);
        ui.add_space(8.);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 20.;
            let (r, _) = ui.allocate_exact_size(Vec2::splat(44.), Sense::hover());
            self.properties_icon(ui, r.center());
            ui.vertical(|ui| {
                if panes.len() == 1 {
                    ui.add_space(10.);
                }
                for &pane in panes {
                    let label = if name == "Trackpad" && pane == Pane::Mouse {
                        "Open Device Settings"
                    } else {
                        pane.label()
                    };
                    if ui
                        .link(RichText::new(tr(label)).size(14.).color(INK).underline())
                        .clicked()
                        && let Err(e) = pane.open()
                    {
                        self.info(format!("Could not open settings. {e}"));
                    }
                }
            });
        });
        if name == "Mouse Properties" {
            self.mouse_status_rows(ui, pid);
        }
    }

    fn render_card(
        &mut self,
        ui: &mut Ui,
        p: &Product,
        section: &str,
        g: &Group,
        form: &mut Form,
        live: bool,
    ) {
        if self.product.reveal_setting == Some((section, g.name)) {
            ui.scroll_to_cursor(Some(Align::Min));
            self.product.reveal_setting = None;
        }
        if section == "Customize"
            && g.name == "Switch Dead-Zone"
            && self.inline_controller_switches(p)
        {
            self.switch_panel(ui, p, true, true);
            return;
        }
        let has = has_pane(p.model, section, g.name);
        let only_link =
            has && g.fields.is_empty() && g.hardware.is_none() && !screens::handles(p.pid, g.name);
        let tip = match (section, g.name) {
            (_, "LED Indicator") if g.hardware == Some("LED Indicator") => Some(""),
            ("Power", "Low Battery Warning Display") => Some(""),
            ("Power", "Dim Lighting") => Some(tr("Dim lighting when idle")),
            ("Power", "Wireless Power Saving") => Some(tr(
                "Set the idle timeout before the device enters sleep mode.",
            )),
            ("Power", "Low Power Mode") => {
                Some(tr("Set the battery threshold for low power mode."))
            }
            ("Calibration", "Smart Tracking") => {
                Some(tr("Adjust tracking distance and saved model preferences."))
            }
            ("Customize", "Scroll Wheel") => Some(tr(
                "Adjust scrolling mode, Smart-Reel and scroll acceleration.",
            )),
            ("Customize", PAIRING | PRODUCTIVITY) => {
                Some(tr("Open the pairing utility for compatible devices."))
            }
            ("Performance", "Sensitivity") if p.family == "Mouse" => Some(tr(
                "Select a DPI stage. Hover over a row for axis settings where available.",
            )),
            (_, _) if g.hardware == Some("Polling Rate") && p.switching() => Some(tr(
                "Choose a rate supported by this connection. Confirm before starting Smart Polling.",
            )),
            ("Performance", "Mouse Properties") => Some(tr("Open system mouse settings.")),
            ("Performance", "Sensitivity Matcher") if unofficial_matcher(p) => Some(tr(
                "Calibrate against another mouse or apply a saved calibration. Not officially supported by Razer on this device. UnSynapsed uses existing DPI controls.",
            )),
            ("Performance", "Sensitivity Matcher") => Some(tr(
                "Calibrate against another mouse or apply a saved calibration.",
            )),
            ("Lighting", "Brightness") => {
                Some(tr("Adjust the lighting brightness for supported zones."))
            }
            ("Lighting", "Effects") if crate::catalog::speakers::v2::lighting(p.pid) => Some(tr(
                "Keep UnSynapsed open to stream colors. Stop to return to the built-in cycle. Colors cannot be read back. Close other RGB apps first.",
            )),
            ("Lighting", "Effects") if crate::studio::quick::handles(p.pid) => Some(tr(
                "Live effects run while UnSynapsed is open. Stop to restore the previous lighting.",
            )),
            ("Lighting", "Effects") if crate::catalog::scenes::candidate(p.pid) => Some(tr(
                "Live effects run while UnSynapsed is open. Stop to restore the previous lighting.",
            )),
            ("Lighting", "Effects") => Some(tr(
                "Choose a quick effect or edit individual lighting zones.",
            )),
            ("Lighting", "Switch Off Lighting") if adaptive::unavailable(p.pid, g) => {
                Some(adaptive::unavailable_note())
            }
            ("Lighting" | "Customize", "Switch Off Lighting") => Some(tr(
                "Configure lighting rules for display power and inactivity.",
            )),
            ("Lighting", "Smart Dimming")
                if g.hardware.is_some()
                    && crate::catalog::smart_dimming::official_native(p.pid) =>
            {
                Some(tr(
                    "Native firmware dimming during wireless mouse movement.",
                ))
            }
            ("Lighting", "Smart Dimming")
                if g.hardware.is_some()
                    && crate::catalog::smart_dimming::unofficial_native(p.pid) =>
            {
                Some(tr(EXPERIMENTAL_NATIVE_DIMMING))
            }
            ("Lighting", "Smart Dimming")
                if crate::catalog::scenes::adaptive::unofficial_dimming(p.pid) =>
            {
                Some(tr(
                    "Reduce lighting during wireless mouse movement. Not officially supported by Razer on this device. UnSynapsed provides software-based dimming while running.",
                ))
            }
            ("Lighting", "Smart Dimming") => Some(tr(POINTER_DIMMING)),
            ("OLED", "Home Screen Display") => {
                Some(tr("Choose the home screen shown after inactivity."))
            }
            ("OLED", "OLED Brightness") => {
                Some(tr("This function applies to the entire OLED display."))
            }
            ("OLED", "OLED Language") => Some(tr("Read or change the display menu language.")),
            ("OLED", "Time to Home Screen") => Some(tr("Show the home screen after (seconds)")),
            ("OLED", "Dim OLED Display") => Some(tr("Dim the display after (minutes)")),
            ("OLED", "Screen Saver" | "Screen Timeout Options") => {
                Some(tr("Choose what appears after the OLED display dims."))
            }
            _ => None,
        };
        let card_id = ui.id().with((p.pid, section, g.name, "profile-card"));
        // A card-level menu is always available to native controls in the
        // card, whether or not the card also has descriptive help.
        hardware::begin_card_profiles(ui, card_id);
        let rendered = card_frame(ui, CARD_PADDING, |ui| {
            begin_card_header(ui);
            if only_link {
                heading(ui, tr(title(g.name)));
            } else if section != "Customize" || !self.controller_card(ui, p, g.name) {
                self.render_group(ui, p, section, g, form, live);
            }
            if g.name == "Volume"
                && crate::catalog::levels::outputs::pages::volume_mixer(p.model, section)
            {
                ui.add_space(4.);
                if command(
                    ui,
                    if p.model == 1442 {
                        tr("System Volume Mixer")
                    } else {
                        tr("Volume Mixer")
                    },
                )
                .clicked()
                    && let Err(e) = Pane::Mixer.open()
                {
                    self.info(format!("Could not open the volume mixer. {e}"));
                }
            }
            if has {
                self.preferences_links(ui, p.pid, g.name);
            }
            if let Some((name, problem)) = &form.report
                && *name == g.name
            {
                ui.add_space(6.);
                caption(ui, problem);
                ui.horizontal_wrapped(|ui| {
                    let lighting = section == "Lighting"
                        && p.controls
                            .iter()
                            .any(|c| matches!(c, crate::catalog::Control::Chroma(_)));
                    let ready = !lighting
                        || self.scene_ready()
                            && self.inventory_available()
                            && self.hardware.selected == Some(p.pid)
                            && self.hardware.arrival(p.pid).is_some()
                            && self.hardware.allows_lighting(p.pid)
                            && !self.hardware.pending_read(p.pid)
                            && !self.catalog_preview(p.pid);
                    if self.hardware.connected.contains(&p.pid)
                        && primary(ui, tr("Read controls"), ready && self.pending.is_none())
                    {
                        self.send(Job::Inspect(p.pid));
                    }
                    self.device_report_button(ui, Some(p.pid));
                });
            }
            finish_card_header(ui)
        });
        // One consistent help position, even for cards with specialized tips.
        let corner_tip = match g.name {
            name if name.eq_ignore_ascii_case("Gaming Mode") => {
                let mut tip = tr(AUTO_GAMING_MODE).to_owned();
                if cfg!(windows) && crate::catalog::gaming::hybrid::test_connection(p.pid) {
                    tip.push('\n');
                    tip.push_str(tr("Alt+Tab and Alt+F4 pass through unless selected for blocking. Uses the native Gaming Mode indicator; optional blocking affects all keyboards."));
                }
                Some(tip)
            }
            "Snap Tap" => Some(tr("Prioritize the latest pressed key. Set up Local key playback for a game. Gaming Mode can additionally gate Snap Tap.").to_owned()),
            _ => None,
        };
        let fly_tip = if g.name == "On-the-fly Sensitivity" {
            Some(format!(
                "{}\n{}\n{}\n{}",
                tr("Hold the assigned mouse button and scroll to adjust DPI."),
                tr("Live adjustment only"),
                tr(crate::ui::shortcuts::sensitivity::WHEEL_SCOPE),
                trf!(
                    "Select a mouse button in {0}, choose {1} from the action list, and save the assignment.",
                    tr("Customize"),
                    tr("On-the-fly Sensitivity")
                ),
            ))
        } else {
            None
        };
        let polling_tip = tip.filter(|_| g.hardware == Some("Polling Rate") && p.switching())
            .map(|tip| format!("{tip}\n{}", tr("Use a separate polling rate for full-screen apps while UnSynapsed is running.")));
        let tip = corner_tip
            .as_deref()
            .or(fly_tip.as_deref())
            .or(polling_tip.as_deref())
            .or(tip)
            .unwrap_or("");
        hardware::end_card_profiles(
            ui,
            card_id,
            pos2(
                rendered.response.rect.right() - f32::from(CARD_PADDING) - 10.,
                rendered.inner.unwrap_or(
                    rendered.response.rect.top()
                        + f32::from(CARD_PADDING)
                        + CARD_HEADER_HEIGHT / 2.,
                ),
            ),
            tip,
        );
        ui.add_space((CARD_GAP - ui.spacing().item_spacing.y).max(0.));
    }
    #[cfg(windows)]
    pub(super) fn aligned_lighting_owner(
        &mut self,
        ui: &mut Ui,
        p: &Product,
        groups: &[Group],
    ) -> bool {
        let width = page_width(p, "Lighting", groups, ui.available_width());
        let mut blocked = false;
        strip(ui, width, |ui| {
            blocked = self.device_lighting_owner(ui, p.pid, CARD_PADDING);
        });
        blocked
    }

    pub(super) fn render_columns(
        &mut self,
        ui: &mut Ui,
        p: &Product,
        section: &str,
        groups: &[Group],
        form: &mut Form,
        live: bool,
    ) {
        let mut cols = Columns::new(plan(p.model, section), groups);
        let paired = !cols.left.is_empty() && !cols.right.is_empty();
        let inline = inline_properties(p, section, &cols);
        for col in [
            &mut cols.left,
            &mut cols.right,
            &mut cols.center,
            &mut cols.wide,
        ] {
            col.retain(|g| !property_only(p, section, g));
        }
        if section == "Customize" {
            cols.arrange_controller();
            cols.arrange_snap_tap();
        }
        if inline {
            for g in groups.iter().filter(|g| property_only(p, section, g)) {
                cols.append_property(g);
            }
        }
        let full = ui.available_width();
        let two = full >= CARD_GRID_BREAKPOINT
            && (shared_customize_grid(p, section)
                || paired
                || (!cols.left.is_empty() && !cols.right.is_empty()));
        let column = card_column_width(full, two);
        let scope = self.card_scope(p);
        let mut render = |ui: &mut Ui, groups: &[&Group]| {
            for &g in groups {
                ui.push_id((scope, section, g.name), |ui| {
                    self.render_card(ui, p, section, g, form, live);
                });
            }
        };
        render(ui, &cols.wide);
        if !cols.center.is_empty() {
            strip(ui, column, |ui| render(ui, &cols.center));
        }
        if two {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = CARD_COLUMN_GAP;
                for col in [&cols.left, &cols.right] {
                    ui.vertical(|ui| {
                        ui.set_width(column);
                        render(ui, col);
                    });
                }
            });
        } else {
            render(ui, &cols.left);
            render(ui, &cols.right);
        }
    }

    pub(super) fn render_property_cards(
        &mut self,
        ui: &mut Ui,
        p: &Product,
        section: &str,
        groups: &[Group],
        form: &mut Form,
        live: bool,
    ) {
        if inline_properties(p, section, &Columns::new(plan(p.model, section), groups)) {
            return;
        }
        let properties: Vec<_> = groups
            .iter()
            .filter(|g| property_only(p, section, g))
            .collect();
        if properties.is_empty() {
            return;
        }
        let full = ui.available_width();
        let two = full >= CARD_GRID_BREAKPOINT;
        let column = card_column_width(full, two);
        let scope = self.card_scope(p);
        let mut render = |ui: &mut Ui, g: &Group| {
            ui.push_id((scope, section, g.name), |ui| {
                self.render_card(ui, p, section, g, form, live);
            });
        };
        for row in properties.chunks(if two { 2 } else { 1 }) {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = CARD_COLUMN_GAP;
                for &g in row {
                    ui.vertical(|ui| {
                        ui.set_width(column);
                        render(ui, g);
                    });
                }
            });
        }
    }
}
fn strip(ui: &mut Ui, width: f32, show: impl FnOnce(&mut Ui)) {
    let indent = ((ui.available_width() - width) / 2.).max(0.);
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.;
        ui.add_space(indent);
        ui.vertical(|ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing.x = 10.;
            show(ui);
        });
    });
}
// Stable layout estimates avoid moving interactive cards between frames.
fn column_weight(groups: &[&Group]) -> usize {
    groups.iter().map(|g| match g.name {
        "Gaming Mode" | "Snap Tap" => 250,
        "On-the-fly Sensitivity" => 350,
        "Sensitivity Matcher" => 100,
        "Gamepad Tester" | "Thumbstick Mapping" | "Polling Rate" => 210,
        "Gamepad Input Customization" | "Quick Remapping" => 160,
        "Switch Dead-Zone" => 110,
        "Keyboard Properties" | "Game Controller Properties" | "Input Settings" => 115,
        _ => 150,
    } + 18).sum()
}
#[derive(Default)]
struct Columns<'a> {
    left: Vec<&'a Group>,
    right: Vec<&'a Group>,
    wide: Vec<&'a Group>,
    center: Vec<&'a Group>,
}
impl<'a> Columns<'a> {
    fn append_property(&mut self, g: &'a Group) {
        if column_weight(&self.left) < column_weight(&self.right) {
            self.left.push(g);
        } else {
            self.right.push(g);
        }
    }

    // Keep Snap Tap beside Gaming Mode when a separate polling card exists.
    // Preserve the original layout for devices without either capability.
    fn arrange_snap_tap(&mut self) {
        let is_polling = |g: &Group| group_name(g.name) == "Polling Rate";
        if !self.left.iter().chain(&self.right).any(|g| is_polling(g)) {
            return;
        }
        let Some(snap) = self
            .left
            .iter()
            .chain(&self.right)
            .find(|g| g.name == "Snap Tap")
            .copied()
        else {
            return;
        };
        self.left.retain(|g| g.name != "Snap Tap");
        self.right.retain(|g| g.name != "Snap Tap");
        for col in [&mut self.left, &mut self.right] {
            if let Some(index) = col.iter().rposition(|g| is_polling(g)) {
                col.insert(index + 1, snap);
                break;
            }
        }
    }

    fn arrange_controller(&mut self) {
        let names = [
            "Quick Remapping",
            "Gamepad Tester",
            "Gamepad Input Customization",
            "Switch Dead-Zone",
            "Gaming Mode",
            "Polling Rate",
            "Snap Tap",
            "Thumbstick Input Mode",
            "Thumbstick Mapping",
        ];
        if !self
            .left
            .iter()
            .chain(&self.right)
            .chain(&self.center)
            .chain(&self.wide)
            .any(|g| g.name == "Gamepad Tester")
        {
            return;
        }
        let mut fixed = [None; 9];
        for col in [
            &mut self.left,
            &mut self.right,
            &mut self.center,
            &mut self.wide,
        ] {
            col.retain(|g| {
                if let Some(i) = names.iter().position(|name| *name == group_name(g.name)) {
                    fixed[i] = Some(*g);
                    false
                } else {
                    true
                }
            });
        }
        let rest = std::mem::take(&mut self.left)
            .into_iter()
            .chain(std::mem::take(&mut self.right))
            .collect::<Vec<_>>();
        self.left.extend(
            [fixed[0], fixed[2], fixed[4], fixed[7]]
                .into_iter()
                .flatten(),
        );
        self.right.extend(
            [fixed[1], fixed[5], fixed[6], fixed[8]]
                .into_iter()
                .flatten(),
        );
        // Keep related cards together; distribute remaining device-specific cards.
        if let Some(zone) = fixed[3] {
            self.left.insert(0, zone);
        }
        for g in rest {
            if g.name == "Macro & Keystroke Interruption" && fixed[3].is_some() {
                self.right.insert(0, g);
            } else if column_weight(&self.left) <= column_weight(&self.right) {
                self.left.push(g);
            } else {
                self.right.push(g);
            }
        }
    }

    fn new(reference: Option<&Plan>, groups: &'a [Group]) -> Self {
        let mut result = Self::default();
        let mut ranked = groups
            .iter()
            .map(|g| (reference.and_then(|layout| place(layout, g.name)), g))
            .collect::<Vec<_>>();
        ranked.sort_by_key(|(order, _)| order.map_or(usize::MAX, |(_, i)| i));
        for (placement, g) in ranked {
            match placement.map(|x| x.0) {
                Some(Column::Wide) => result.wide.push(g),
                Some(Column::Center) => result.center.push(g),
                Some(Column::Left) => result.left.push(g),
                None if result.left.len() <= result.right.len() => result.left.push(g),
                Some(Column::Right) | None => result.right.push(g),
            }
        }
        // Keep the optional live DPI card immediately before Mouse Properties,
        // in the same column, for every device that exposes both cards.
        if let Some(fly) = groups.iter().find(|g| g.name == "On-the-fly Sensitivity")
            && groups.iter().any(|g| g.name == "Mouse Properties")
        {
            for column in [
                &mut result.left,
                &mut result.right,
                &mut result.wide,
                &mut result.center,
            ] {
                column.retain(|g| g.name != fly.name);
            }
            for column in [
                &mut result.left,
                &mut result.right,
                &mut result.wide,
                &mut result.center,
            ] {
                if let Some(index) = column.iter().position(|g| g.name == "Mouse Properties") {
                    column.insert(index, fly);
                    break;
                }
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shared_grid_uses_equal_columns_and_aligned_wide_rows() {
        let grid = page_measure(1252., true, false);
        assert_eq!(grid, 1060.);
        assert_eq!((grid - CARD_COLUMN_GAP) / 2., 520.);
        assert_eq!(page_measure(912., true, false), 880.);
        assert_eq!(page_measure(872., true, false), 520.);
        assert_eq!(page_measure(352., false, false), 320.);
        assert_eq!(page_measure(872., false, true), 840.);
        assert_eq!(page_measure(1252., false, true), grid);
    }

    #[test]
    fn keypad_customize_uses_the_shared_page_measure() {
        for model in [555, 580, 747] {
            let p = &PRODUCTS[&model];
            let groups = ["Keyboard Properties", "Game Controller Properties"].map(|name| Group {
                name,
                hardware: None,
                fields: vec![],
                model_fields: vec![],
            });
            assert_eq!(page_width(p, "Customize", &groups, 1252.), 1060.);
            assert_eq!(page_width(p, "Customize", &groups, 872.), 520.);
        }
    }

    #[test]
    fn device_columns_follow_the_source_and_every_card_survives() {
        let mut seen = std::collections::BTreeSet::new();
        for data in CARDS.iter() {
            assert!(data.names().next().is_some());
            for &model in &data.models {
                assert!(PRODUCTS.contains_key(&model));
                assert!(
                    seen.insert((model, &data.tab)),
                    "Duplicate model section {model} {}",
                    data.tab
                );
                for s in &data.switches {
                    assert!(place(data, s).is_some());
                }
            }
        }
        let mouse = plan(190, "Performance").unwrap();
        assert_eq!(place(mouse, "Wired Polling Rate"), Some((Column::Right, 0)));
        assert_eq!(
            place(mouse, "Sensitivity Matcher"),
            Some((Column::Right, 1))
        );
        let mut inputs = vec![];
        for name in ["Snap Tap", "Gaming Mode", "Keyboard Properties", "Extra"] {
            inputs.push(Group {
                name,
                hardware: None,
                fields: vec![],
                model_fields: vec![],
            });
        }
        let sorted = Columns::new(plan(515, "customize"), &inputs);
        assert_eq!(
            sorted.left.iter().map(|g| g.name).collect::<Vec<_>>(),
            ["Gaming Mode", "Snap Tap"]
        );
        assert_eq!(
            sorted.right.iter().map(|g| g.name).collect::<Vec<_>>(),
            ["Keyboard Properties", "Extra"]
        );
        let desktop = plan(190, "Performance").unwrap();
        assert_eq!(place(desktop, "Mouse Properties"), Some((Column::Left, 1)));
        assert_eq!(
            place(desktop, "Sensitivity Matcher"),
            Some((Column::Right, 1))
        );
        assert!(has_pane(719, "Customize", "Input Settings"));
        assert!(has_pane(563, "Customize", "Trackpad"));
        assert!(!has_pane(515, "Customize", "Trackpad"));
    }

    #[test]
    fn controller_cards_share_columns_with_regular_settings() {
        let groups = [
            "Quick Remapping",
            "Gamepad Tester",
            "Gamepad Input Customization",
            "Switch Dead-Zone",
            "Gaming Mode",
            "Polling Rate",
        ]
        .map(|name| Group {
            name,
            hardware: None,
            fields: vec![],
            model_fields: vec![],
        });
        let mut cols = Columns::new(None, &groups);
        cols.arrange_controller();
        assert_eq!(
            cols.left.iter().map(|g| g.name).collect::<Vec<_>>(),
            [
                "Switch Dead-Zone",
                "Quick Remapping",
                "Gamepad Input Customization",
                "Gaming Mode"
            ]
        );
        assert_eq!(
            cols.right.iter().map(|g| g.name).collect::<Vec<_>>(),
            ["Gamepad Tester", "Polling Rate"]
        );
    }

    #[test]
    fn properties_fill_shorter_keyboard_column() {
        let groups = [
            "Gaming Mode",
            "Snap Tap",
            "Polling Rate",
            "Keyboard Properties",
        ]
        .map(|name| Group {
            name,
            hardware: None,
            fields: vec![],
            model_fields: vec![],
        });
        let mut cols = Columns::default();
        cols.left.extend([&groups[0], &groups[1]]);
        cols.right.push(&groups[2]);
        cols.arrange_snap_tap();
        cols.append_property(&groups[3]);
        assert_eq!(
            cols.right.iter().map(|g| g.name).collect::<Vec<_>>(),
            ["Polling Rate", "Snap Tap"]
        );
        assert_eq!(
            cols.left.iter().map(|g| g.name).collect::<Vec<_>>(),
            ["Gaming Mode", "Keyboard Properties"]
        );
    }

    #[test]
    fn standalone_properties_do_not_consume_functional_slots() {
        let p = &PRODUCTS[&555];
        let group = Group {
            name: "Keyboard Properties",
            hardware: None,
            fields: vec![],
            model_fields: vec![],
        };
        assert!(property_only(p, "Customize", &group));
        let mixed = Group {
            hardware: Some("Polling Rate"),
            ..group
        };
        assert!(!property_only(p, "Customize", &mixed));
    }

    #[test]
    fn on_the_fly_precedes_mouse_properties() {
        let groups =
            ["Sensitivity", "Mouse Properties", "On-the-fly Sensitivity"].map(|name| Group {
                name,
                hardware: None,
                fields: vec![],
                model_fields: vec![],
            });
        let cols = Columns::new(plan(190, "Performance"), &groups);
        assert_eq!(
            cols.left.iter().map(|g| g.name).collect::<Vec<_>>(),
            ["Sensitivity", "On-the-fly Sensitivity", "Mouse Properties"]
        );
    }

    #[test]
    fn unofficial_matcher_reuses_dpi_capability_and_is_searchable() {
        assert!(!unofficial_matcher(&PRODUCTS[&190]));
        let mut count = 0;
        for p in PRODUCTS.values().filter(|p| unofficial_matcher(p)) {
            count += 1;
            assert!(p.tabs().contains(&"Performance"));
            assert!(matches_extra(p, "sensitivity matcher"));
            let mut groups = vec![];
            supplement(p, "Performance", &mut groups);
            supplement(p, "Performance", &mut groups);
            assert_eq!(groups.iter().filter(|g| g.name == MATCHER).count(), 1);
            let mut lighting = vec![];
            supplement(p, "Lighting", &mut lighting);
            assert!(!lighting.iter().any(|g| g.name == MATCHER));
        }
        assert!(count > 0);
    }

    #[test]
    fn snap_tap_and_gaming_mode_are_searchable_without_a_layout() {
        // Legacy keypads may gain button layouts independently of search.
        let keypad = &PRODUCTS[&0x0113];
        assert!(matches_extra(keypad, "snap tap"));
        assert!(matches_extra(keypad, "gaming mode"));
        for p in PRODUCTS.values() {
            assert_eq!(
                p.matches_setting("snap tap") || matches_extra(p, "snap tap"),
                crate::game_keys::software_keyboard(p),
                "{:04X}",
                p.pid
            );
            if crate::catalog::gaming::software(p) {
                assert!(matches_extra(p, "gaming mode"), "{:04X}", p.pid);
            }
        }
    }

    #[test]
    fn report_is_searchable_only_on_models_with_the_factory_view() {
        let models = PRODUCTS
            .values()
            .filter(|p| matches_extra(p, "laptop display calibration"))
            .map(|p| p.model)
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(models, [694, 695, 696, 709, 710, 711, 736, 737].into());
        assert!(matches_extra(&PRODUCTS[&190], "sensitivity matcher"));
    }
}
