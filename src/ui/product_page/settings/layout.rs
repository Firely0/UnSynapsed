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

// Device search includes the local tools and instructions that aren't
// ordinary firmware fields. Use the same registration as the visible cards.
pub(in crate::ui) fn matches_extra(p: &Product, query: &str) -> bool {
    static INDEX: std::sync::LazyLock<BTreeMap<u16, String>> = std::sync::LazyLock::new(|| {
        PRODUCTS
            .values()
            .map(|p| {
                let mut words = p
                    .tabs()
                    .into_iter()
                    .flat_map(|tab| extras(p.model, tab))
                    .collect::<Vec<_>>();
                if pairing_card(p, "Customize") {
                    words.push(PAIRING);
                }
                if crate::game_keys::software_snap_tap(p) {
                    words.push(crate::game_keys::PANEL);
                }
                if crate::catalog::gaming::software(p) {
                    words.push(crate::catalog::gaming::TITLE);
                }
                (p.pid, words.join("\n").to_lowercase())
            })
            .collect()
    });
    INDEX.get(&p.pid).is_some_and(|s| s.contains(query))
        || (unofficial_matcher(p) && "sensitivity matcher".contains(query))
}

pub(super) const PAIRING: &str = "HyperSpeed Multi-Device Pairing";

// The layout determines placement. Availability comes from the radio
// compatibility registry, independently of the presence of a scroll wheel.
pub(super) fn pairing_card(p: &Product, section: &str) -> bool {
    section == "Customize"
        && !p.bluetooth
        && p.has_hardware()
        && plan(p.model, section).is_some_and(|layout| layout.names().any(|name| name == PAIRING))
        && crate::pairing::MICE
            .iter()
            .chain(crate::pairing::KEYBOARDS)
            .any(|&(radio, _)| {
                PRODUCTS
                    .get(&radio)
                    .is_some_and(|device| device.model == p.model)
                    && crate::pairing::RECEIVERS
                        .iter()
                        .any(|&(receiver, _)| crate::pairing::supports(receiver, radio))
            })
}

pub(super) fn supplement(p: &Product, section: &str, groups: &mut Vec<Group>) {
    if pairing_card(p, section) && !groups.iter().any(|g| g.name == PAIRING) {
        groups.push(Group {
            name: PAIRING,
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
        let has = has_pane(p.model, section, g.name);
        let only_link =
            has && g.fields.is_empty() && g.hardware.is_none() && !screens::handles(p.pid, g.name);
        let inset = ((ui.available_width() - 430.) / 4.).clamp(18., 40.) as i8;
        let compact_power = section == "Power"
            && matches!(
                g.name,
                "Wireless Power Saving"
                    | "Low Power Mode"
                    | "Dim Lighting"
                    | "Low Battery Warning Display"
            );
        let padding = Margin::symmetric(
            inset,
            if g.hardware == Some("LED Indicator") {
                16
            } else if compact_power || section == "OLED" || g.name == "Scroll Wheel" {
                24
            } else {
                30
            },
        );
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
            ("Customize", PAIRING) => Some(tr("Open the pairing utility for compatible devices.")),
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
            ("Lighting", "Switch Off Lighting") => Some(tr(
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
        if tip.is_some() {
            hardware::begin_card_profiles(ui, card_id);
        }
        let rendered = Frame::new()
            .fill(PANEL)
            .corner_radius(5)
            .inner_margin(padding)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                if only_link {
                    heading(ui, tr(title(g.name)));
                } else {
                    self.render_group(ui, p, section, g, form, live);
                }
                if g.name == "Volume"
                    && crate::catalog::levels::outputs::pages::volume_mixer(p.model, section)
                {
                    ui.add_space(6.);
                    if ui
                        .link(if p.model == 1442 {
                            tr("System Volume Mixer")
                        } else {
                            tr("Volume Mixer")
                        })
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
                        if self.hardware.connected.contains(&p.pid)
                            && primary(ui, tr("Read controls"), self.pending.is_none())
                        {
                            self.send(Job::Inspect(p.pid));
                        }
                        self.device_report_button(ui, Some(p.pid));
                    });
                }
            });
        if let Some(tip) = tip {
            let polling_tip = (g.hardware == Some("Polling Rate") && p.switching()).then(|| {
                format!("{tip}\n{}", tr("Use a separate polling rate for full-screen apps while UnSynapsed is running."))
            });
            hardware::end_card_profiles(
                ui,
                card_id,
                rendered.response.rect.right_top()
                    + if tip.is_empty() && g.hardware != Some("LED Indicator") {
                        vec2(-f32::from(inset) - 10., 33.)
                    } else {
                        vec2(-17., 17.)
                    },
                polling_tip.as_deref().unwrap_or(tip),
            );
        }
        // Keep these tooltips separate from the existing profile menu.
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
        if g.name == "On-the-fly Sensitivity" {
            let tip = format!(
                "{}\n{}\n{}\n{}",
                tr("Hold the assigned mouse button and scroll to adjust DPI."),
                tr("Live adjustment only"),
                tr(crate::ui::shortcuts::sensitivity::WHEEL_SCOPE),
                trf!(
                    "Select a mouse button in {0}, choose {1} from the action list, and save the assignment.",
                    tr("Customize"),
                    tr("On-the-fly Sensitivity")
                ),
            );
            help(
                ui,
                rendered.response.rect.right_top() + vec2(-17., 17.),
                &tip,
            );
        }
        if let Some(tip) = corner_tip {
            help(
                ui,
                rendered.response.rect.right_top() + vec2(-17., 17.),
                &tip,
            );
        }
        ui.add_space((20. - ui.spacing().item_spacing.y).max(0.));
    }
    #[cfg(windows)]
    pub(super) fn aligned_lighting_owner(
        &mut self,
        ui: &mut Ui,
        p: &Product,
        groups: &[Group],
    ) -> bool {
        let available = ui.available_width();
        let left = ((available - 1220.) / 2.).max(16.);
        let full = available - 2. * left;
        let cols = Columns::new(plan(p.model, "Lighting"), groups);
        let two = full >= 880. && !cols.left.is_empty() && !cols.right.is_empty();
        let width = if two || !cols.wide.is_empty() {
            full
        } else {
            full.min(600.)
        };
        let column_width = if two { (full - 20.) * 0.5 } else { width };
        let inset = ((column_width - 430.) / 4.).clamp(18., 40.) as i8;
        let mut blocked = false;
        strip(ui, width, |ui| {
            blocked = self.device_lighting_owner(ui, p.pid, inset);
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
        let cols = Columns::new(plan(p.model, section), groups);
        let full = ui.available_width();
        let two = full >= 880. && !cols.left.is_empty() && !cols.right.is_empty();
        let width = if two {
            (full - 20.) * 0.5
        } else {
            full.min(600.)
        };
        let scope = self.card_scope(p);
        let mut render = |ui: &mut Ui, column: &[&Group]| {
            for &g in column {
                ui.push_id((scope, section, g.name), |ui| {
                    self.render_card(ui, p, section, g, form, live)
                });
            }
        };
        render(ui, &cols.wide);
        if !cols.center.is_empty() {
            strip(ui, full.min(600.), |ui| render(ui, &cols.center));
        }
        if two {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 20.;
                for col in [&cols.left, &cols.right] {
                    ui.vertical(|ui| {
                        ui.set_width(width);
                        ui.spacing_mut().item_spacing.x = 10.;
                        render(ui, col)
                    });
                }
            });
        } else if !cols.left.is_empty() || !cols.right.is_empty() {
            strip(ui, width, |ui| {
                render(ui, &cols.left);
                render(ui, &cols.right);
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
#[derive(Default)]
struct Columns<'a> {
    left: Vec<&'a Group>,
    right: Vec<&'a Group>,
    wide: Vec<&'a Group>,
    center: Vec<&'a Group>,
}
impl<'a> Columns<'a> {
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
