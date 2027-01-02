//! Prepare an assignment locally. Customize owns staging and applying it.
use super::*;
use crate::bindings::playback::Playback;
use crate::catalog::{PRODUCTS, Product};
use crate::product::{Assignment, Profiles, function_row::Row as FunctionRow};

mod maps;
mod unlink;
use unlink::{MouseLink, Removal};

pub(super) enum SavedInput<'a> {
    Dedicated,
    Catalog(&'a Product, Option<&'a crate::product::Input>, bool),
}

#[derive(Clone, Copy, PartialEq)]
enum DesktopPlayback {
    Unavailable,
    Optional,
    Required,
}
impl DesktopPlayback {
    fn for_input(p: &Product, input: Option<&crate::product::Input>) -> Self {
        match input {
            Some(b) if b.requires_macro_shortcut(p) => Self::Required,
            Some(b) if b.macro_shortcut(p) => Self::Optional,
            _ => Self::Unavailable,
        }
    }
    // A local key mapping plays events directly. It cannot inherit text,
    // clipboard or device access from a separately approved app shortcut.
    fn issue(self, review: &routes::Review, local: bool) -> Option<&str> {
        if local {
            review.mapping.as_ref().err().map(String::as_str)
        } else if self == Self::Unavailable {
            review.onboard.as_ref().err().map(String::as_str)
        } else if self == Self::Required || review.onboard.is_err() {
            review.desktop.as_ref().err().map(String::as_str)
        } else {
            None
        }
    }
}
fn picking_id() -> Id {
    Id::new("picking-key")
}
/// A selector is waiting for one key in this window.
pub(super) fn picking(ctx: &Context) -> bool {
    let frame = ctx.cumulative_frame_nr();
    ctx.data(|d| d.get_temp::<u64>(picking_id()))
        .is_some_and(|last| frame.saturating_sub(last) <= 1)
}
#[derive(Clone, Default)]
struct Choice {
    map: maps::Navigation,
    catalog: Option<u16>,
    input: Option<usize>,
    profile: Option<String>,
    shift: bool,
    button: u8,
    action: Binding,
    replace: bool,
    desktop: bool,
    press: Option<(u64, f64)>,
    hint: Option<&'static str>,
    removal: Option<Removal>,
}

// Saved profiles can outlive an input, or a bank can become reserved for
// firmware. Only unlink the exact assignment shown for review.
#[derive(Clone)]
struct OldAssignment {
    model: u16,
    profile: String,
    layer: usize,
    key: String,
    label: String,
    expected: Assignment,
}
impl OldAssignment {
    fn unlink(&self, library: &mut Library) -> bool {
        let Some(map) = library
            .products
            .get_mut(&self.model)
            .and_then(|p| p.entries.get_mut(&self.profile))
            .and_then(|l| l.get_mut(self.layer))
        else {
            return false;
        };
        if map.get(&self.key) != Some(&self.expected) {
            return false;
        }
        map.remove(&self.key);
        true
    }
}
pub(super) fn unique_input(
    product: &Product,
    shift: bool,
    usage: u8,
    row: FunctionRow,
) -> Option<usize> {
    if !matches!(product.family, "Keyboard" | "Laptop") {
        return None;
    }
    let mut candidates = product
        .layout()
        .buttons
        .iter()
        .enumerate()
        .filter(|(_, b)| {
            row.can_bind(product, b, shift)
                && crate::bindings::keycodes::keyboard_usage(&b.input).ok() == Some(usage)
        });
    let i = candidates.next()?.0;
    candidates.next().is_none().then_some(i)
}

impl Choice {
    fn choose_key(&mut self, ui: &mut Ui, product: &Product, row: FunctionRow) {
        if !matches!(product.family, "Keyboard" | "Laptop") {
            return;
        }
        let frame = ui.ctx().cumulative_frame_nr();
        let now = ui.input(|i| i.time);
        if let Some((last, deadline)) = self.press {
            if last + 1 < frame || now >= deadline || !ui.is_enabled() || !ui.input(|i| i.focused) {
                self.press = None;
            } else {
                self.press = Some((frame, deadline));
                ui.data_mut(|d| d.insert_temp(picking_id(), frame));
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(250));
                let key = ui.input(|input| {
                    input.events.iter().find_map(|event| {
                        if let Event::Key {
                            key,
                            physical_key,
                            pressed: true,
                            repeat: false,
                            modifiers,
                            ..
                        } = event
                            && !modifiers.alt
                            && !modifiers.command
                        {
                            return Some(physical_key.unwrap_or(*key));
                        }
                        None
                    })
                });
                if let Some(k) = key {
                    self.press = None;
                    if k != Key::Escape {
                        self.input = crate::recorder::usage(k)
                            .and_then(|id| unique_input(product, self.shift, id, row));
                        self.hint = Some(if self.input.is_some() {
                            "Check the highlighted key in Customize before saving."
                        } else {
                            "No unique assignment for that key. Choose the control from the list."
                        });
                    }
                }
            }
        }
        ui.horizontal_wrapped(|ui| {
            if self.press.is_some() {
                ui.label(
                    RichText::new(tr("Press one key in this window · Esc to cancel")).color(GREEN),
                );
                if small(ui, tr("Cancel")).clicked() {
                    self.press = None;
                }
            } else {
                if small(ui, tr("Select by pressing a key")).clicked() {
                    self.press = Some((frame, now + 10.));
                    self.hint = None;
                }
                if let Some(note) = self.hint {
                    caption(ui, notice(note));
                }
            }
        });
    }
}

#[derive(PartialEq, Eq)]
enum Tile {
    Idle,
    Edit,
    Remove,
}

fn assignment_tile(
    ui: &mut Ui,
    device: &str,
    profile: &str,
    label: &str,
    playback: &str,
    draw: impl FnOnce(&Ui, Rect),
) -> Tile {
    let (tile, response) = ui.allocate_exact_size(vec2(290., 230.), Sense::click());
    if !ui.is_rect_visible(tile) {
        return Tile::Idle;
    }
    ui.painter().rect_filled(tile, 5, PANEL);
    let c = tile.center();
    draw(
        ui,
        Rect::from_center_size(c - vec2(0., 38.), vec2(190., 128.)),
    );
    let painter = ui
        .painter()
        .with_clip_rect(tile.shrink(6.).intersect(ui.clip_rect()));
    for (y, s, size, color) in [
        (42., device.to_uppercase(), 14., INK),
        (61., trf!("Profile · {0}", profile), 12., SOFT),
        (79., label.to_owned(), 12., SOFT),
        (97., playback.to_owned(), 12., SOFT),
    ] {
        let ink = if response.hovered() { GREEN } else { color };
        let row = input_line(ui, &s, size, tile.width() - 22., ink);
        painter.galley(
            c + vec2(-row.size().x / 2., y - row.size().y / 2.),
            row,
            ink,
        );
    }
    let more = ui.place(
        Rect::from_min_size(tile.right_top() + vec2(-43., 7.), vec2(36., 28.)),
        Button::new(RichText::new("•••").color(INK)).frame(false),
    );
    let mut remove = false;
    let mut menu = |ui: &mut Ui| {
        if ui.button(tr("Remove Key Bind")).clicked() {
            remove = true;
            ui.close();
        }
    };
    Popup::menu(&more).show(&mut menu);
    response.context_menu(menu);
    if remove {
        return Tile::Remove;
    }
    if response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(format!("{device} · {profile}\n{label}\n{playback}"))
        .clicked()
    {
        Tile::Edit
    } else {
        Tile::Idle
    }
}

fn layer_choice(ui: &mut Ui, shift: &mut bool) {
    ui.vertical(|ui| {
        ui.label(tr("Layer"));
        let (r, _) = ui.allocate_exact_size(vec2(200., 34.), Sense::hover());
        let mut layer = usize::from(*shift);
        segments(
            ui,
            r,
            "bind-layer",
            &[tr("Standard"), "Hypershift"],
            &mut layer,
        );
        *shift = layer == 1;
    });
}

fn buttons(model: &Model) -> Vec<(u8, String)> {
    let mut list: Vec<_> = model
        .buttons
        .iter()
        .map(|&(k, s)| (k, tr(s).to_owned()))
        .collect();
    for &(base, n) in model.plates.iter().rev() {
        for key in base..base + n {
            list.push((
                key,
                trf!("{0}-button plate · {1}", n, plates::label(base, n, key)),
            ));
        }
    }
    list
}

impl App {
    // Describe the saved assignment, not an assertion about the active slot.
    // The separate On Mouse section is based on a real device read.
    pub(super) fn saved_playback(
        &self,
        name: &str,
        action: &Binding,
        source: SavedInput<'_>,
    ) -> String {
        if action.kind == ActionKind::Shortcut
            && let Some((_, label)) = self.macro_shortcut_labels(name).find(|(b, _)| b == action)
        {
            return format!("{} · {label}", tr("App shortcuts"));
        }
        let detail = editing::playback(action);
        if !action.kind.is_macro() {
            return detail;
        }
        if let SavedInput::Catalog(product, input, shift) = source {
            let Some(input) = input.filter(|b| b.accepts_macro(product, shift)) else {
                return trf!("Draft · {0}", detail);
            };
            if input.requires_macro_shortcut(product) {
                return trf!("Draft · {0}", detail);
            }
            if crate::catalog::onboard::inputs::route(product, input).is_some_and(|r| r.local())
                || crate::game_keys::assignments::available(product, input)
            {
                return format!("{} · {detail}", tr("Local playback"));
            }
            if !crate::device::MacroStorage::supported(product.pid) {
                return trf!("Draft · {0}", detail);
            }
        }
        if action.kind == ActionKind::MacroQueue {
            return trf!("Draft · {0}", detail);
        }
        trf!("For device · {0}", detail)
    }

    pub(super) fn macro_blocker(&self, name: &str) -> Option<String> {
        self.deletion_blocker(&[name].into())
    }
    /// Ignore calls between items in the same atomic deletion. A caller left
    /// behind, an assignment or a shortcut must still prevent the whole change.
    pub(super) fn deletion_blocker(&self, deleting: &BTreeSet<&str>) -> Option<String> {
        for &name in deleting {
            if let Some(stand) = self.stand_macro_links(name).first() {
                let (profile, label) = (&stand.profile, stand.label);
                return Some(trf!(
                    "“{0}” is assigned to {1} in headset stand profile “{2}”. Change that action in Customize before deleting this macro.",
                    name,
                    label,
                    profile
                ));
            }
            if let Some(trigger) = self.macro_trigger(name) {
                return Some(trf!(
                    "“{0}” is assigned to {1}. Remove or change that link in App Shortcuts before deleting the macro.",
                    name,
                    trigger
                ));
            }
        }
        for caller in self
            .library
            .macros
            .iter()
            .chain(self.dirty().then_some(&self.seq))
        {
            if !deleting.contains(caller.name.as_str())
                && let Some(name) = caller.steps.iter().find_map(|s| match s {
                    Step::Macro(n) | Step::LegacyMacro(n) if deleting.contains(n.as_str()) => {
                        Some(n)
                    }
                    _ => None,
                })
            {
                return Some(trf!(
                    "“{0}” calls “{1}”. Change that macro call and save it before deleting “{2}”.",
                    caller.name,
                    name,
                    name
                ));
            }
        }
        for (&id, profiles) in &self.library.products {
            for (profile, layers) in &profiles.entries {
                for (index, layer) in layers.iter().enumerate() {
                    if let Some((key, name)) = layer.iter().find_map(|(key, a)| {
                        a.name
                            .as_deref()
                            .filter(|n| deleting.contains(n))
                            .map(|n| (key, n))
                    }) {
                        let product = self.bind_product(id);
                        let device = product.map_or_else(
                            || tr("Device").to_owned(),
                            |p| profiles::editor_name(p.pid),
                        );
                        let label = product
                            .and_then(|p| {
                                p.layout()
                                    .buttons
                                    .iter()
                                    .find(|b| &b.id == key)
                                    .map(|b| input_location(p, b))
                            })
                            .unwrap_or_else(|| key.clone());
                        let layer = if index == 0 {
                            tr("Standard")
                        } else {
                            "Hypershift"
                        };
                        return Some(trf!(
                            "“{0}” is assigned in {1} · {2} · {3} · {4}. Open Key Binds to change or clear the saved assignment.",
                            name,
                            device,
                            profile,
                            layer,
                            label
                        ));
                    }
                }
            }
        }
        let draft_action = if self.online || self.assignment_profile().is_some() {
            tr("Save")
        } else {
            tr("Stage")
        };
        let saved = self
            .library
            .profiles
            .iter()
            .map(|p| (p, p.name.as_str(), tr("Save")));
        for (p, profile, action) in
            saved.chain([(&self.p, tr("Current Customize draft"), draft_action)])
        {
            if let Some((key, name)) = p
                .local_assignments()
                .find(|(_, n)| deleting.contains(n.as_str()))
            {
                let device = self.profile_device_name(p.target);
                let label = button_label(route(self.pid).model, key);
                let layer = if key >= 256 {
                    "Hypershift"
                } else {
                    tr("Standard")
                };
                return Some(trf!(
                    "“{0}” is assigned in {1} · {2} · {3} · {4}. Change the assignment in Customize and click {5} first.",
                    name,
                    device,
                    profile,
                    layer,
                    label,
                    action
                ));
            }
        }
        None
    }

    // A catalog profile is keyed by model. Its editor can be a different
    // connection, including Bluetooth for a dedicated USB mouse.
    pub(super) fn bind_product(&self, model: u16) -> Option<&'static Product> {
        self.hardware
            .profile_connection(model)
            .and_then(|pid| PRODUCTS.get(&pid))
    }

    fn bind_products(&self) -> Vec<&'static Product> {
        let mut products: Vec<_> = self
            .profile_models()
            .into_iter()
            .filter_map(|model| self.bind_product(model))
            .filter(|p| {
                p.can_assign()
                    && (p.layout().buttons.iter().any(|b| b.accepts_macro(p, false))
                        || self.library.products.get(&p.model).is_some_and(|set| {
                            set.assignments().any(|a| a.binding.kind.is_macro())
                        }))
            })
            .collect();
        products.sort_by_key(|p| p.name);
        products
    }

    fn link_playback(&self, b: &Binding) -> Binding {
        let mut a = Binding::new(ActionKind::MacroRepeat);
        self.desktop_method(b).unwrap_or_default().apply(&mut a);
        a
    }
    fn bind_playback(
        &self,
        ui: &mut Ui,
        draft: &mut Choice,
        review: &routes::Review,
        host: DesktopPlayback,
        local: bool,
        hold: bool,
    ) -> bool {
        ui.vertical(|ui| {
            ui.set_width(ui.available_width().clamp(200., 290.));
            self.playback_column(ui, draft, review, host, local, hold)
        })
        .inner
    }
    fn playback_column(
        &self,
        ui: &mut Ui,
        draft: &mut Choice,
        review: &routes::Review,
        host: DesktopPlayback,
        local: bool,
        hold: bool,
    ) -> bool {
        let required = host == DesktopPlayback::Required;
        let Some(name) = self.editor.saved.as_deref().filter(|_| !self.dirty()) else {
            caption(ui, tr("Save this macro in My Macros before assigning it."));
            return false;
        };
        if let Some(issue) = host.issue(review, local) {
            caption(ui, notice(issue));
            return false;
        }
        let available = !local
            && host != DesktopPlayback::Unavailable
            && review.desktop.is_ok()
            && self.allows_desktop_macro(name);
        if !local
            && !available
            && (required || review.onboard.is_err())
            && let Err(error) =
                crate::catalog::onboard::local::desktop::revision(name, &self.library.macros)
        {
            caption(ui, notice(format!("{error:#}")));
            return false;
        }
        if local {
            ui.colored_label(GREEN, tr("Local key remapping"));
            crate::ui::shortcuts::macro_notice(ui);
        }
        let queue = available || local;
        let mut method = Playback::from_binding(&draft.action);
        if let Some(Step::Part(first)) = self.seq.steps.first() {
            method = Playback::Once;
            if *first == MacroPart::Sequence {
                ui.colored_label(GREEN, tr("One command per press"));
            } else if !hold {
                caption(ui, tr("Choose a control that can be held."));
                return false;
            } else {
                ui.colored_label(GREEN, tr("Press, hold and release"));
            }
        } else {
            if !hold && matches!(method, Playback::Held | Playback::Toggle) {
                method = Playback::Once;
            }
            playback_editor(ui, &mut method, hold, hold, queue);
        }
        method.apply(&mut draft.action);
        if method == Playback::Queue {
            draft.desktop = !local && available;
            if !queue {
                caption(
                    ui,
                    tr("Choose an input with local playback or a different playback option."),
                );
                return false;
            }
            caption(ui, tr("Queue plays in UnSynapsed. Keep the app running."));
        } else {
            Self::desktop_option(
                ui,
                &mut draft.desktop,
                available,
                required || review.onboard.is_err(),
            );
        }
        if review.text {
            caption(ui, crate::ui::shortcuts::text_route(draft.desktop));
        }
        true
    }
    fn edit_failed_playback(&mut self, ui: &mut Ui) -> bool {
        if let Some(before) = self.hold_action(ui) {
            self.editor.remember(before);
            return true;
        }
        if ui.link(tr("Edit in My Macros")).clicked() {
            self.editor.view = 0;
            return true;
        }
        false
    }
    fn desktop_option(ui: &mut Ui, desktop: &mut bool, available: bool, required: bool) {
        if !available {
            *desktop = false;
            return;
        }
        if required {
            *desktop = true;
            ui.colored_label(GREEN, tr("Play in UnSynapsed"));
        } else {
            ui.checkbox(desktop, tr("Play in UnSynapsed"));
        }
        if *desktop {
            crate::ui::shortcuts::macro_notice(ui);
            caption(
                ui,
                tr("Keep the app running. Review the shortcut in Customize before saving."),
            );
        }
    }

    fn catalog_binding(&mut self, ui: &mut Ui, product: &Product, draft: &mut Choice) -> bool {
        use crate::catalog::onboard::inputs::{Route, route};
        let review = self.playback_routes();
        let fallback = Profiles::default();
        let profiles = self
            .library
            .products
            .get(&product.model)
            .unwrap_or(&fallback);
        draft.choose_key(
            ui,
            product,
            self.function_row(product, draft.profile.as_deref()),
        );
        let mut profile = draft
            .profile
            .clone()
            .unwrap_or_else(|| profiles.selected.clone());
        let name = &mut profile;
        let inputs = &product.layout().buttons;
        let mut valid_playback = false;
        ui.horizontal_wrapped(|ui| {
            ui.vertical(|ui| {
                ui.label(tr("Profile"));
                ComboBox::from_id_salt("bind-profile")
                    .width(210.)
                    .truncate()
                    .selected_text(name.as_str())
                    .show_ui(ui, |ui| {
                        for key in profiles.entries.keys() {
                            ui.selectable_value(name, key.clone(), key);
                        }
                    });
            });
            let row = self.function_row(product, Some(name));
            if inputs.iter().any(|b| row.can_bind(product, b, true)) {
                layer_choice(ui, &mut draft.shift);
            } else {
                draft.shift = false;
            }
            let available = |b: &crate::product::Input| {
                row.can_bind(product, b, draft.shift)
                    && !self.shift_key_at(product, b, draft.shift, Some(name))
            };
            draft.input = draft
                .input
                .filter(|&i| inputs.get(i).is_some_and(available));
            ui.vertical(|ui| {
                ui.label(tr("Assigned Key"));
                let selection = draft.input.and_then(|i| inputs.get(i)).map_or_else(
                    || tr("Choose a control").to_owned(),
                    |b| input_location(product, b),
                );
                ComboBox::from_id_salt("bind-input")
                    .width(245.)
                    .truncate()
                    .selected_text(selection)
                    .show_ui(ui, |ui| {
                        for (i, b) in inputs.iter().enumerate().filter(|(_, b)| available(b)) {
                            ui.selectable_value(
                                &mut draft.input,
                                Some(i),
                                input_location(product, b),
                            );
                        }
                    });
            });
            let input = draft.input.and_then(|i| inputs.get(i));
            let desktop_ok = DesktopPlayback::for_input(product, input);
            let local = input.is_some_and(|b| {
                route(product, b).is_some_and(Route::local)
                    || crate::game_keys::assignments::available(product, b)
            });
            let hold = input.is_none_or(|b| {
                !route(product, b).is_some_and(Route::pulse)
                    && !crate::game_keys::assignments::momentary(product, b)
                    && !matches!(b.input.as_str(), "ScrollUp" | "ScrollDown")
            });
            valid_playback =
                input.is_none() || self.bind_playback(ui, draft, &review, desktop_ok, local, hold);
        });
        if !valid_playback {
            return self.edit_failed_playback(ui);
        }
        if !profiles.entries.contains_key(name) {
            caption(
                ui,
                tr("Choose another profile. This saved profile is unavailable."),
            );
            return false;
        }
        if name != &profiles.selected {
            caption(ui, tr("Opening Customize will select this local profile."));
        }
        draft.profile = Some(name.clone());
        if primary(
            ui,
            tr("ASSIGN IN CUSTOMIZE"),
            draft.input.is_some() && valid_playback && draft.press.is_none(),
        ) && let Some(index) = draft.input
        {
            let mut binding = draft.action.clone();
            binding.value = 0;
            if draft.desktop {
                Playback::Once.apply(&mut binding);
            }
            let opened = self.open_product_assignment(
                product,
                name,
                index,
                draft.shift,
                Assignment {
                    binding,
                    name: self.editor.saved.clone(),
                },
            );
            if opened && draft.desktop {
                self.select_desktop_macro(
                    self.editor.saved.clone(),
                    Playback::from_binding(&draft.action),
                );
            }
            return opened;
        }
        false
    }
    pub(super) fn binds_view(&mut self, ui: &mut Ui, area: Rect) {
        let model = route(self.pid).model;
        let mouse = self.has_profile_target(Target::Mouse);
        let products = self.bind_products();
        let options = if mouse { buttons(model) } else { Vec::new() };
        let id = ui.id().with(("new-binding", self.pid, &self.editor.saved));
        let mut choice = ui.data_mut(|data| data.remove_temp::<Choice>(id));
        let after = std::mem::take(&mut self.editor.start_binding);
        let begin = Choice {
            catalog: if mouse {
                None
            } else {
                products.first().map(|p| p.model)
            },
            shift: mouse && self.shift,
            button: self.selected,
            action: Binding::new(ActionKind::MacroRepeat),
            ..Default::default()
        };
        if matches!(after, Some(BindingStart::PickDevice)) {
            let mut first = begin.clone();
            first.map.choose = products.len() + usize::from(mouse) > 1;
            choice = Some(first);
        } else if matches!(after, Some(BindingStart::Recorded)) {
            let mut first = begin.clone();
            let target = self.editor.take_target.take();
            let board = if let Some(t) = &target {
                products
                    .iter()
                    .find(|p| p.pid == t.pid && self.hardware.connected.contains(&p.pid))
            } else {
                products.iter().find(|p| {
                    matches!(p.family, "Keyboard" | "Laptop")
                        && self.hardware.connected.contains(&p.pid)
                })
            };
            if let Some(product) = board {
                first.catalog = Some(product.model);
                first.shift = false;
                let row = self.function_row(product, None);
                first.input = target
                    .and_then(|t| t.usage)
                    .and_then(|key| unique_input(product, false, key, row));
                if first.input.is_none() {
                    first.press =
                        Some((ui.ctx().cumulative_frame_nr(), ui.input(|i| i.time) + 10.));
                }
            } else if target.is_some() {
                self.info("The recording keyboard disconnected. Your macro is saved. Reconnect it before assigning a key.");
                return;
            }
            choice = Some(first);
        }
        let mut panel = child(ui, area.shrink2(vec2(24., 20.)), "key-binds");
        ScrollArea::vertical().id_salt("assignments").show(&mut panel, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(20., 20.);
                let (r, add) = ui.allocate_exact_size(vec2(290., 230.), Sense::click());
                let ink = if add.hovered() { GREEN } else { SOFT };
                let path = [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom(), r.left_top()];
                ui.painter().extend(Shape::dashed_line(
                    &path,
                    Stroke::new(2., if add.hovered() { GREEN } else { EDGE }),
                    7.,
                    5.,
                ));
                let c = r.center() - vec2(0., 32.);
                for d in [vec2(21., 0.), vec2(0., 21.)] {
                    ui.painter().line_segment([c - d, c + d], Stroke::new(3., ink));
                }
                text(
                    ui,
                    r.center() + vec2(0., 47.),
                    Align2::CENTER_CENTER,
                    tr("ADD KEY BIND"),
                    14.,
                    ink,
                );
                if add.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    let mut draft = begin;
                    draft.map.choose = products.len() + usize::from(mouse) > 1;
                    choice = Some(draft);
                }
                let Some(name) = self.editor.saved.as_ref() else {
                    return;
                };
                for stand in self.stand_macro_links(name) {
                    let pid = stand.pid;
                    let profile = &stand.profile;
                    let product = &PRODUCTS[&pid];
                    let tile = assignment_tile(
                        ui,
                        product.name,
                        profile,
                        stand.label,
                        &format!("{} · {}", tr("Local playback"), tr("Play once")),
                        |ui, rect| {
                            self.photos.draw(ui, pid, rect);
                        },
                    );
                    if tile == Tile::Remove {
                        choice = Some(Removal::Stand(stand).open());
                        continue;
                    }
                    if tile == Tile::Edit {
                        self.open_product(pid);
                        if self.page == Screen::Product && self.hardware.selected == Some(pid) {
                            self.preview_catalog_profile(product, profile);
                            self.open_section(0);
                        }
                        return;
                    }
                }
                for p in self.library.profiles.iter().filter(|p| p.target == Target::Mouse) {
                    for (&key, action) in &p.maps {
                        let desktop = self.desktop_macro_name(action) == Some(name.as_str());
                        if !desktop
                            && (!action.kind.is_macro()
                                || !self.editor.matches_slot(action.value)
                                || p.macro_names.get(&key) != Some(name))
                        {
                            continue;
                        }
                        let Some((button, label)) = options.iter().find(|(k, _)| *k == key as u8) else {
                            continue;
                        };
                        let layer = if key >= 256 { "Hypershift" } else { tr("Standard") };
                        let label = format!("{layer} · {label}");
                        let playback = self.saved_playback(name, action, SavedInput::Dedicated);
                        let tile = assignment_tile(ui, model.name, &p.name, &label, &playback, |ui, rect| {
                            self.artwork.draw(ui, "v3", rect.shrink2(vec2(49.5, 0.)))
                        });
                        if tile == Tile::Remove {
                            choice = Some(
                                Removal::Mouse(MouseLink {
                                    profile: p.name.clone(),
                                    label,
                                    key,
                                    expected: Assignment {
                                        binding: action.clone(),
                                        name: p.macro_names.get(&key).cloned(),
                                    },
                                })
                                .open(),
                            );
                        } else if tile == Tile::Edit {
                            choice = Some(Choice {
                                profile: (p.name != self.profile_label(Target::Mouse)).then(|| p.name.clone()),
                                shift: key >= 256,
                                button: *button,
                                desktop,
                                action: if desktop { self.link_playback(action) } else { action.clone() },
                                ..Default::default()
                            });
                        }
                    }
                }
                for &product in &products {
                    let Some(set) = self.library.products.get(&product.model) else {
                        continue;
                    };
                    for (profile, layers) in &set.entries {
                        for (layer, bindings) in layers.iter().enumerate() {
                            for (key, action) in bindings {
                                let desktop = self.desktop_macro_name(&action.binding) == Some(name.as_str());
                                if !desktop && (action.name.as_ref() != Some(name) || !action.binding.kind.is_macro()) {
                                    continue;
                                }
                                let input = product.layout().buttons.iter().enumerate().find(|(_, b)| &b.id == key);
                                let mode = if layer == 1 { "Hypershift" } else { tr("Standard") };
                                let label = input.map_or_else(
                                    || format!("{mode} · {key}"),
                                    |(_, b)| format!("{mode} · {}", input_location(product,b)),
                                );
                                let source = SavedInput::Catalog(product, input.map(|(_, b)| b), layer == 1);
                                let playback = self.saved_playback(name, &action.binding, source);
                                let tile = assignment_tile(ui, &profiles::editor_name(product.pid), profile, &label, &playback, |ui, rect| {
                                    if !self.photos.draw(ui, product.model, rect) {
                                        self.artwork.device_symbol(ui, product.family, rect.center(), 60.);
                                    }
                                });
                                if tile != Tile::Idle {
                                    let row = self.function_row(product, Some(profile));
                                    let Some((index, _)) = input.filter(|(_, b)| {
                                        tile == Tile::Edit
                                            && row.can_bind(product, b, layer == 1)
                                            && !self.shift_key_at(product, b, layer == 1, Some(profile))
                                    }) else {
                                        choice = Some(
                                            Removal::Catalog(OldAssignment {
                                                model: product.model,
                                                profile: profile.clone(),
                                                layer,
                                                key: key.clone(),
                                                label,
                                                expected: action.clone(),
                                            })
                                            .open(),
                                        );
                                        continue;
                                    };
                                    choice = Some(Choice {
                                        catalog: Some(product.model),
                                        input: Some(index),
                                        profile: Some(profile.clone()),
                                        shift: layer == 1,
                                        desktop,
                                        action: if desktop {
                                            self.link_playback(&action.binding)
                                        } else {
                                            action.binding.clone()
                                        },
                                        ..Default::default()
                                    });
                                }
                            }
                        }
                    }
                }
            });
            ui.add_space(16.);
            if let Some(draft) = &mut choice {
                let mut close = false;
                let ctx = ui.ctx().clone();
                let screen = ctx.content_rect().size();
                let response = Modal::new(id.with("dialog"))
                    .frame(Frame::new().fill(BG).inner_margin(16).stroke(Stroke::new(1., EDGE)))
                    .show(&ctx, |ui| {
                        if let Some(old) = &draft.removal {
                            ui.set_width((screen.x - 64.).clamp(270., 490.));
                            close = self.review_removal(ui, old);
                            return;
                        }
                        ui.set_width((screen.x - 64.).clamp(270., 1200.));
                        let height = (screen.y - 84.).max(160.);
                        ScrollArea::vertical()
                            .id_salt(("device-map", draft.map.choose, draft.catalog))
                            .min_scrolled_height(height)
                            .max_height(height)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    if !draft.map.choose
                                        && products.len() + usize::from(mouse) > 1
                                        && ui.button(tr("‹ Devices")).clicked()
                                    {
                                        draft.map.choose = true;
                                    }
                                    heading(ui, tr("Assign macro to your devices"));
                                    close = ui.button(tr("Cancel")).clicked();
                                });
                                if !mouse && products.is_empty() {
                                    caption(
                                        ui,
                                        tr("Connect an assignable device or create a local profile in Devices & Modules."),
                                    );
                                    if command(ui, tr("Devices & Modules")).clicked() {
                                        self.go(Screen::Devices);
                                        close = true;
                                    }
                                    return;
                                }
                                if draft.map.choose {
                                    self.binding_devices(ui, draft, &products, mouse);
                                    return;
                                }
                                let mut selected = draft.catalog;
                                let label = match selected {
                                    None if mouse => model.name.to_owned(),
                                    _ => products
                                        .iter()
                                        .find(|p| Some(p.model) == selected)
                                        .map_or_else(|| tr("Choose a device").to_owned(), |p| profiles::editor_name(p.pid)),
                                };
                                ui.horizontal(|ui| {
                                    ui.label(tr("Device"));
                                    ComboBox::from_id_salt("bind-device")
                                        .width(300.)
                                        .truncate()
                                        .selected_text(label)
                                        .show_ui(ui, |ui| {
                                            if mouse {
                                                ui.selectable_value(&mut selected, None, model.name);
                                            }
                                            for p in &products {
                                                ui.selectable_value(&mut selected, Some(p.model), profiles::editor_name(p.pid));
                                            }
                                        });
                                });
                                draft.device(selected, self.selected);
                                if let Some(id) = draft.catalog {
                                    if let Some(product) = products.iter().find(|p| p.model == id) {
                                        close |= self.catalog_binding(ui, product, draft);
                                        if !close {
                                            self.binding_map(ui, draft, Some(product));
                                        }
                                    }
                                    return;
                                }
                                if !mouse {
                                    return;
                                }
                                self.mouse_macro_assignment(ui, draft, model, &options, &mut close);
                                if !close {
                                    self.binding_map(ui, draft, None);
                                }
                            });
                    });
                if close || response.should_close() {
                    choice = None;
                }
            }
            card(ui, |ui| self.bind_details(ui));
        });
        if let Some(draft) = choice {
            ui.data_mut(|data| data.insert_temp(id, draft));
        }
    }
    fn mouse_macro_assignment(
        &mut self,
        ui: &mut Ui,
        draft: &mut Choice,
        model: &Model,
        options: &[(u8, String)],
        close: &mut bool,
    ) {
        let review = self.playback_routes();
        let mut valid_playback = false;
        ui.horizontal_wrapped(|ui| {
            ui.vertical(|ui| {
                ui.label(tr("Profile"));
                let current = self.profile_label(Target::Mouse);
                ComboBox::from_id_salt("bind-profile")
                    .width(210.)
                    .truncate()
                    .selected_text(draft.profile.as_deref().unwrap_or(current))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut draft.profile,
                            None,
                            trf!("{0} (current)", current),
                        );
                        for p in self
                            .library
                            .profiles
                            .iter()
                            .filter(|p| p.target == Target::Mouse && p.name != current)
                        {
                            ui.selectable_value(&mut draft.profile, Some(p.name.clone()), &p.name);
                        }
                    });
            });
            layer_choice(ui, &mut draft.shift);
            ui.vertical(|ui| {
                ui.label(tr("Assigned Key"));
                let profile = draft
                    .profile
                    .as_ref()
                    .and_then(|name| {
                        self.library
                            .profiles
                            .iter()
                            .find(|p| p.target == Target::Mouse && p.name == *name)
                    })
                    .unwrap_or(&self.p);
                let allowed = |k| self.mouse_macro_key(profile, k, draft.shift);
                if !allowed(draft.button) {
                    draft.button = options.iter().find(|(k, _)| allowed(*k)).map_or(0, |o| o.0);
                }
                ComboBox::from_id_salt("bind-button")
                    .width(208.)
                    .truncate()
                    .selected_text(
                        options
                            .iter()
                            .find(|(k, _)| *k == draft.button)
                            .map_or("", |(_, s)| s.as_str()),
                    )
                    .show_ui(ui, |ui| {
                        for (k, s) in options {
                            if allowed(*k) {
                                ui.selectable_value(&mut draft.button, *k, s);
                            }
                        }
                    });
            });
            let key = u16::from(draft.button) + 256 * u16::from(draft.shift);
            valid_playback = self.bind_playback(
                ui,
                draft,
                &review,
                if assignment::mouse_kind(key, ActionKind::Shortcut) {
                    DesktopPlayback::Optional
                } else {
                    DesktopPlayback::Unavailable
                },
                false,
                !matches!(draft.button, 9 | 10),
            );
        });
        if !valid_playback {
            *close |= self.edit_failed_playback(ui);
            return;
        }
        let profile = draft.profile.as_ref().map_or(Some(&self.p), |name| {
            self.library
                .profiles
                .iter()
                .find(|p| p.target == Target::Mouse && p.name == *name)
        });
        let Some(profile) = profile else {
            caption(
                ui,
                tr("Choose another profile. This saved profile is unavailable."),
            );
            return;
        };
        if profile != &self.p
            && !self.library.profiles.contains(&self.p)
            && !self.matches_restored_mouse()
        {
            ui.checkbox(
                &mut draft.replace,
                tr("Replace unsaved Customize changes with the selected profile"),
            );
            if !draft.replace {
                return;
            }
        }
        if !draft.desktop
            && let Err(error) = self.seq.encode_in(&self.library.macros)
        {
            caption(ui, notice(error.to_string()));
            return;
        }
        if primary(
            ui,
            tr("ASSIGN IN CUSTOMIZE"),
            self.mouse_macro_key(profile, draft.button, draft.shift),
        ) {
            self.set_editor(profile.clone());
            self.go(Screen::Customize);
            self.plate = model
                .plates
                .iter()
                .position(|&(base, n)| (base..base + n).contains(&draft.button))
                .unwrap_or(model.plates.len());
            self.shift = draft.shift;
            self.select_button(draft.button);
            self.action = draft.action.clone();
            self.action.value = 0;
            self.local_macro = self.editor.saved.clone();
            self.desk.assignment = true;
            if draft.desktop {
                Playback::Once.apply(&mut self.action);
                self.select_desktop_macro(
                    self.editor.saved.clone(),
                    Playback::from_binding(&draft.action),
                );
            }
            *close = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deletion_identifies_local_uses_even_when_an_onboard_slot_has_the_same_name() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let mut b = Binding::new(ActionKind::MacroRepeat);
        b.value = 0;
        let mut p = Profile {
            name: "Game".into(),
            ..Default::default()
        };
        p.maps.insert(321, b.clone());
        p.macro_names.insert(321, "Jump".into());
        app.library.profiles.push(p.clone());
        let reason = app.macro_blocker("Jump").unwrap();
        assert!(reason.contains("Game · Hypershift · 12-button plate · 2"));
        app.library.profiles[0].maps.get_mut(&321).unwrap().value = 7;
        assert!(app.macro_blocker("Jump").is_none());
        app.p = p;
        assert!(
            app.macro_blocker("Jump")
                .unwrap()
                .contains("Current Customize draft")
        );
        app.p = Profile::default();
        let set = app.library.products.entry(NAGA_V2).or_default();
        set.entries.get_mut("Default").unwrap()[0].insert(
            "Side".into(),
            Assignment {
                binding: b,
                name: Some("Jump".into()),
            },
        );
        assert!(
            app.macro_blocker("Jump")
                .unwrap()
                .contains("Default · Standard")
        );
        app.library.products.clear();
        for call in [Step::Macro("Jump".into()), Step::LegacyMacro("Jump".into())] {
            app.library.macros = vec![Sequence {
                name: "Caller".into(),
                steps: vec![call],
            }];
            assert!(app.macro_blocker("Jump").unwrap().contains("Caller"));
        }
    }
}

#[test]
fn queued_macros_on_device_only_buttons_stay_drafts_and_slot_links_are_targets() {
    let app = App::workspace(&Context::default());
    let bind = |kind| Binding {
        value: 0,
        ..Binding::new(kind)
    };
    let queue = bind(ActionKind::MacroQueue);
    assert_eq!(
        app.saved_playback("Save", &queue, SavedInput::Dedicated),
        "Draft · Queue · local name"
    );
    let mut held = bind(ActionKind::MacroHeld);
    assert_eq!(
        app.saved_playback("Save", &held, SavedInput::Dedicated),
        "For device · While held · local name"
    );
    held.value = 7;
    assert_eq!(
        app.saved_playback("Save", &held, SavedInput::Dedicated),
        "For device · While held · onboard slot 7"
    );
    let ble = &PRODUCTS[&switching::NAGA_BLE];
    let input = ble
        .layout()
        .buttons
        .iter()
        .find(|b| b.accepts_macro(ble, false))
        .unwrap();
    held.value = 0;
    assert_eq!(
        app.saved_playback("Save", &held, SavedInput::Catalog(ble, Some(input), false)),
        "Draft · While held · local name"
    );
    assert_eq!(
        app.saved_playback("Save", &held, SavedInput::Catalog(ble, None, true)),
        "Draft · While held · local name"
    );
}

#[test]
fn device_target_tiles_translate_without_changing_the_profile_name() {
    let mut input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(320., 270.))),
        ..Default::default()
    };
    input
        .viewports
        .get_mut(&ViewportId::ROOT)
        .unwrap()
        .native_pixels_per_point = Some(1.5);
    let app = App::workspace(&Context::default());
    let held = Binding {
        value: 0,
        ..Binding::new(ActionKind::MacroHeld)
    };
    for &language in Language::ALL {
        language.activate();
        let ctx = Context::default();
        let playback = app.saved_playback("Save", &held, SavedInput::Dedicated);
        if language != Language::English {
            assert!(!playback.starts_with("For device · "), "{playback}");
        }
        let frame = crate::ui::offscreen_frame(&ctx, input.clone(), |ui| {
            assignment_tile(
                ui,
                PRODUCTS[&WIRED].name,
                "Save",
                tr("Standard"),
                &playback,
                |_, _| {},
            );
        });
        let mut text = Vec::new();
        for s in frame.shapes {
            if let Shape::Text(t) = s.shape {
                let bounds = t.galley.rect.translate(t.pos.to_vec2());
                assert!(bounds.left() >= 0. && bounds.right() <= 320., "{playback}");
                text.push(t.galley.text().to_owned());
            }
        }
        assert!(text.contains(&trf!("Profile · {0}", "Save")));
        assert!(text.contains(&playback), "{playback}");
    }
    Language::English.activate();
}

#[test]
fn saved_bindings_distinguish_host_only_triggers_local_inputs_and_device_actions() {
    let app = App::workspace(&Context::default());
    let binding = Binding {
        value: 0,
        ..Binding::new(ActionKind::MacroHeld)
    };
    let mut routes = [false; 4];
    for product in PRODUCTS
        .values()
        .filter(|p| p.can_assign() && !p.dedicated())
    {
        for input in product
            .layout()
            .buttons
            .iter()
            .filter(|b| b.accepts_macro(product, false))
        {
            let label = app.saved_playback(
                "Side",
                &binding,
                SavedInput::Catalog(product, Some(input), false),
            );
            if input.requires_macro_shortcut(product) {
                assert!(label.starts_with("Draft · "), "{label}");
                routes[0] = true;
            } else if crate::game_keys::assignments::available(product, input)
                || crate::catalog::onboard::inputs::route(product, input)
                    .is_some_and(|route| route.local())
            {
                assert!(label.starts_with("Local playback · "), "{label}");
                routes[1] = true;
            } else if crate::device::MacroStorage::supported(product.pid) {
                assert_eq!(label, trf!("For device · {0}", editing::playback(&binding)));
                routes[2] = true;
            } else {
                assert!(label.starts_with("Draft · "), "{label}");
                routes[3] = true;
            }
        }
    }
    assert_eq!(routes, [true; 4]);
}

#[test]
fn compatible_desktop_text_does_not_authorize_a_local_key_mapping_or_the_reverse() {
    let mut app = App::workspace(&Context::default());
    let mut child = Sequence {
        name: "Child".into(),
        steps: vec![Step::Text("☺".into())],
    };
    app.seq = Sequence {
        name: "Root".into(),
        steps: vec![Step::Macro(child.name.clone()), Step::HorizontalWheel(true)],
    };
    app.library.macros.push(child.clone());
    let desktop = app.playback_routes();
    assert!(desktop.text && desktop.summary().contains("App shortcuts"));
    assert!(DesktopPlayback::Required.issue(&desktop, false).is_none());
    assert!(DesktopPlayback::Optional.issue(&desktop, false).is_none());
    assert!(
        DesktopPlayback::Unavailable
            .issue(&desktop, false)
            .is_some()
    );
    assert!(
        DesktopPlayback::Optional
            .issue(&desktop, true)
            .unwrap()
            .contains("Child · Row 1")
    );
    child.steps = vec![Step::Text("z".repeat(251))];
    app.library.macros[0] = child;
    app.macro_library_changed();
    let mapping = app.playback_routes();
    assert!(mapping.text && mapping.summary().contains("Local key remapping"));
    assert!(DesktopPlayback::Required.issue(&mapping, false).is_some());
    assert!(DesktopPlayback::Optional.issue(&mapping, true).is_none());
    app.seq.steps.pop();
    let onboard = app.playback_routes();
    assert!(onboard.onboard.is_ok() && onboard.desktop.is_err());
    assert!(DesktopPlayback::Optional.issue(&onboard, false).is_none());
    assert!(app.global_links().is_empty() && app.pending.is_none());
}

#[test]
fn only_a_unique_enabled_physical_key_can_be_picked_by_press() {
    let keyboard = &PRODUCTS[&599];
    let index = unique_input(keyboard, false, 4, FunctionRow::default()).unwrap();
    assert_eq!(keyboard.layout().buttons[index].input, "KEY_A");
    assert!(unique_input(keyboard, false, 0, FunctionRow::default()).is_none());
    assert!(unique_input(&PRODUCTS[&0xa7], false, 30, FunctionRow::default()).is_none());
}

#[test]
fn unavailable_hypershift_macro_is_only_cleared_if_the_same_assignment_still_exists() {
    let mut lib = Library::default();
    let mut binding = Binding::new(ActionKind::MacroHeld);
    binding.value = 0;
    let assignment = Assignment {
        name: Some("Jump".into()),
        binding,
    };
    let record = OldAssignment {
        model: 0x203,
        profile: "Default".into(),
        layer: 1,
        key: "DKM_M_01".into(),
        label: "M1".into(),
        expected: assignment.clone(),
    };
    let set = lib.products.entry(record.model).or_default();
    for layer in set.entries.get_mut(&record.profile).unwrap() {
        layer.insert(record.key.clone(), assignment.clone());
    }
    let mut updated = lib.clone();
    updated
        .products
        .get_mut(&record.model)
        .unwrap()
        .entries
        .get_mut(&record.profile)
        .unwrap()[1]
        .get_mut(&record.key)
        .unwrap()
        .name = Some("Sprint".into());
    let copy = updated.clone();
    assert!(!record.unlink(&mut updated));
    assert!(copy == updated);
    assert!(record.unlink(&mut lib));
    let layers = &lib.products[&record.model].entries[&record.profile];
    assert!(layers[1].is_empty());
    assert_eq!(layers[0][&record.key], assignment);
}
