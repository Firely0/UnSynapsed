//! Bind the pending decision to this drawer. Never replay a pointer click
//! after an alert. Save goes through the same validation and upload consent
//! as the ordinary footer. The destination is followed only after success.
use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::ui) enum Leave {
    Close,
    Exit,
    MouseButton(u8),
    MouseView(usize, bool),
    Input(usize),
    View(usize, usize),
    Page(Screen),
    Studio(crate::studio::Output),
    Ambient(crate::ui::studio::AmbientEntry),
    LightingFiles(Vec<std::path::PathBuf>),
    CloseTab(String),
    ConfigureMacro(Option<String>),
    Device(u16),
    Physical(super::super::units::Destination),
    #[cfg(target_os = "linux")]
    Raptor(crate::catalog::display::Target),
    Section(usize),
    Back(bool),
    MouseProfile(Option<String>, bool),
    ProductProfile(u16, String, bool),
    ProfileAction(crate::ui::profiles::menu::Request),
}
struct Draft {
    key: Id,
    original: Binding,
    name: Option<String>,
}
// A physical switch is asynchronous. Keep the drawer's destination
// independent of the live editor until the user finishes or cancels.
struct MouseEdit {
    pid: u16,
    slot: Option<Slot>,
    key: u16,
    profile: Option<String>,
    binding: Option<Binding>,
    macro_name: Option<String>,
    preview: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::ui) enum MouseTarget<'a> {
    Current,
    Local(&'a str),
    Stale,
}

#[derive(Default)]
pub(in crate::ui) struct Changes {
    mouse: Option<MouseEdit>,
    source: Option<Draft>,
    dirty: bool,
    destination: Option<Leave>,
    submit: bool,
    confirm_shift: bool,
    approved_shift: bool,
    pub(in crate::ui) saved: bool,
    valid: bool,
}
impl Changes {
    pub(in crate::ui) fn begin(&mut self, key: Id, value: &Binding, name: Option<&str>) {
        if self.source.as_ref().is_none_or(|s| s.key != key) {
            *self = Self {
                source: Some(Draft {
                    key,
                    original: value.clone(),
                    name: name.map(str::to_owned),
                }),
                ..Default::default()
            };
        }
    }
    pub(in crate::ui) fn note(
        &mut self,
        value: &Binding,
        name: Option<&str>,
        extra: bool,
        valid: bool,
    ) {
        self.dirty = extra
            || self
                .source
                .as_ref()
                .is_some_and(|s| s.original != *value || s.name.as_deref() != name);
        self.valid = valid;
    }
    pub(in crate::ui) fn requested(&mut self, clicked: bool, valid: bool, shift: bool) -> bool {
        if !valid || (!clicked && !self.submit) {
            return false;
        }
        if shift
            && self
                .source
                .as_ref()
                .is_some_and(|s| s.original.kind != ActionKind::HyperShift)
            && !std::mem::take(&mut self.approved_shift)
        {
            self.confirm_shift = true;
            self.submit = false;
            return false;
        }
        true
    }
    pub(in crate::ui) fn asking(&self) -> bool {
        self.confirm_shift || self.destination.is_some()
    }
    pub(in crate::ui) fn confirming_exit(&self) -> bool {
        matches!(self.destination, Some(Leave::Exit))
    }
    pub(in crate::ui) fn can_save(&self) -> bool {
        self.valid
    }
    fn defer(&mut self, to: Leave) -> bool {
        if !self.dirty {
            return false;
        }
        if self.destination.is_none() {
            self.destination = Some(to);
        }
        true
    }
}
impl App {
    pub(in crate::ui) fn pin_mouse_draft(&mut self) {
        if !self.desk.assignment || !self.assignment_pending() || self.desk.changes.mouse.is_some()
        {
            return;
        }
        let key = u16::from(self.selected) + 256 * u16::from(self.shift);
        let profile = self.editing_profile(Target::Mouse);
        let saved = self
            .library
            .profiles
            .iter()
            .find(|p| p.target == Target::Mouse && Some(p.name.as_str()) == profile);
        self.desk.changes.mouse = Some(MouseEdit {
            pid: self.pid,
            slot: self.current_mouse_slot(),
            key,
            profile: profile.map(str::to_owned),
            binding: saved.and_then(|p| p.maps.get(&key).cloned()),
            macro_name: saved.and_then(|p| p.macro_names.get(&key).cloned()),
            preview: self.mouse_preview(),
        });
    }
    pub(in crate::ui) fn pinned_drawer(&self) -> bool {
        self.desk.assignment && self.desk.changes.mouse.is_some()
    }
    pub(in crate::ui) fn button_target(&self, key: u16) -> MouseTarget<'_> {
        let Some(m) = self
            .desk
            .changes
            .mouse
            .as_ref()
            .filter(|_| self.desk.assignment)
        else {
            return MouseTarget::Current;
        };
        if key != m.key {
            return MouseTarget::Stale;
        }
        if let Some(name) = m.profile.as_deref()
            && !self.library.profiles.iter().any(|p| {
                p.target == Target::Mouse
                    && p.name == name
                    && p.maps.get(&key) == m.binding.as_ref()
                    && p.macro_names.get(&key) == m.macro_name.as_ref()
            })
        {
            return MouseTarget::Stale;
        }
        if self.pid == m.pid
            && m.slot.is_some()
            && self.current_mouse_slot() == m.slot
            && self.editing_profile(Target::Mouse) == m.profile.as_deref()
            && self.mouse_preview() == m.preview
        {
            return MouseTarget::Current;
        }
        m.profile
            .as_deref()
            .map_or(MouseTarget::Stale, MouseTarget::Local)
    }
    pub(in crate::ui) fn select_after_read(&mut self) {
        // The other family of devices shares the shortcut editor and
        // search state. A mouse update cannot reset their open drawer.
        if !self.pinned_drawer() && !self.product.assigning() {
            self.select_button(self.selected);
        }
    }
    pub(in crate::ui) fn defer_assignment(&mut self, to: Leave) -> bool {
        if self.shortcuts.pending_content() {
            self.desk.changes.dirty = true;
        }
        self.assignment_open() && self.desk.changes.defer(to)
    }
    pub(in crate::ui) fn assignment_pending(&self) -> bool {
        self.assignment_open()
            && (self.desk.changes.dirty
                || self.shortcuts.pending_content()
                || self.desk.changes.asking())
    }
    fn assignment_open(&self) -> bool {
        self.page == Screen::Customize && self.desk.assignment
            || self.page == Screen::Product && self.product.assigning()
    }
    pub(in crate::ui) fn close_binding(&mut self) {
        self.desk.assignment = false;
        self.product.close_assignment();
        self.reset_assignment_link();
        self.desk.navigator = Default::default();
        self.desk.changes = Default::default();
    }
    fn follow_assignment(&mut self, to: Leave) {
        self.close_binding();
        match to {
            Leave::Close => {}
            Leave::ProfileAction(action) => self.profile_action(action),
            Leave::Exit => self.exit_after_io = true,
            Leave::Page(page) => self.go(page),
            Leave::Studio(target) => self.open_studio(target),
            Leave::Ambient(entry) => self.follow_ambient_entry(entry),
            Leave::LightingFiles(paths) => self.drop_lighting(&paths),
            Leave::CloseTab(key) => self.close_active_tab(key),
            Leave::ConfigureMacro(name) => self.configure_macro(name),
            Leave::Device(pid) => self.open_product(pid),
            Leave::Physical(target) => self.change_device(target),
            #[cfg(target_os = "linux")]
            Leave::Raptor(target) => self.switch_raptor(target, None),
            Leave::Back(forward) => self.jump(forward),
            Leave::MouseButton(id) => self.edit_mouse_button(id),
            Leave::MouseView(plate, shift) => {
                self.plate = plate;
                self.shift = shift;
            }
            Leave::Section(idx) => self.open_section(idx),
            Leave::Input(i) => self.edit_product_button(i),
            Leave::View(i, layer) => self.product.change_view(i, layer),
            Leave::MouseProfile(name, preview) => {
                let choice = match name {
                    None => None,
                    Some(name) => {
                        let Some(i) = self
                            .library
                            .profiles
                            .iter()
                            .position(|p| p.target == Target::Mouse && p.name == name)
                        else {
                            return;
                        };
                        Some(i)
                    }
                };
                self.choose_profile_item(Target::Mouse, choice, preview);
            }
            Leave::ProductProfile(pid, name, preview) => {
                if let Some(p) = crate::catalog::PRODUCTS
                    .get(&pid)
                    .filter(|_| self.product.opened(pid))
                {
                    if preview {
                        self.preview_catalog_profile(p, &name);
                    } else {
                        self.select_catalog_profile(p, &name);
                    }
                }
            }
        }
    }
    pub(in crate::ui) fn assignment_decision(&mut self, ctx: &Context) {
        let open = self.assignment_open();
        let guard = &mut self.desk.changes;
        if guard.submit {
            let dest = guard.destination.take();
            guard.submit = false;
            guard.approved_shift = false;
            if guard.saved
                && !open
                && let Some(to) = dest
            {
                self.follow_assignment(to);
                ctx.request_repaint();
            }
            return;
        }
        if !open {
            *guard = Default::default();
            return;
        }
        if !guard.asking() {
            return;
        }
        if self.desk.message.is_some() || self.onboard.is_some() {
            return;
        }
        let ready = guard.can_save() && !self.shortcuts.unfinished();
        if guard.confirm_shift {
            let mut accept = false;
            let modal = Modal::new(Id::new("save-hypershift")).show(ctx, |ui| {
                ui.set_width(412.);
                heading(ui, tr("HYPERSHIFT"));
                ui.label(tr("This button will activate Hypershift. Its secondary assignment will be unavailable while the button is used as the modifier."));
                ui.add_space(14.);
                ui.horizontal(|ui| {
                    let back = command(ui, tr("CANCEL")).clicked();
                    accept = primary(ui, tr("SAVE"), ready);
                    back
                })
                .inner
            });
            if modal.inner || modal.should_close() {
                guard.confirm_shift = false;
                guard.destination = None;
            } else if accept && ready {
                guard.confirm_shift = false;
                guard.approved_shift = true;
                guard.submit = true;
                guard.saved = false;
                ctx.request_repaint();
            }
            return;
        }
        let can_keep_draft = !ready
            && self.page == Screen::Product
            && self.load_error.is_none()
            && self.product.editing_macro_shortcut()
            && self
                .shortcuts
                .unapproved_macro(&self.product.draft.binding)
                .is_some();
        let mut discard = false;
        let mut keep = false;
        let mut save = false;
        let modal = Modal::new(Id::new("save-assignment-draft")).show(ctx, |ui| {
            ui.set_width(429.);
            ui.horizontal(|ui| {
                heading(ui, tr("UNSAVED CHANGES"));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    keep = ui.button("×").on_hover_text(tr("Keep editing")).clicked();
                });
            });
            ui.add_space(8.);
            ui.label(tr("Save your changes to this button assignment?"));
            if can_keep_draft {
                caption(
                    ui,
                    tr("Choose Keep Editing, then Save Draft to keep the macro without activating its shortcut."),
                );
            } else if !ready {
                caption(
                    ui,
                    tr("Finish the assignment before saving, or discard these changes."),
                );
            }
            ui.add_space(18.);
            ui.horizontal(|ui| {
                discard = command(ui, tr("DON’T SAVE")).clicked();
                keep |= command(ui, tr("KEEP EDITING")).clicked();
                save = primary(ui, tr("SAVE"), ready);
            });
        });
        if discard {
            if let Some(to) = guard.destination.take() {
                self.follow_assignment(to);
            }
        } else if keep || modal.should_close() {
            guard.destination = None;
        } else if save && ready {
            guard.submit = true;
            guard.saved = false;
            self.desk.navigator = Default::default();
            ctx.request_repaint();
        }
    }
}

#[cfg(test)]
mod lighting_navigation {
    use super::*;
    use crate::studio::Output;

    fn editing() -> App {
        let mut app = App::workspace(&Context::default());
        app.page = Screen::Customize;
        app.desk.assignment = true;
        app.desk.changes.note(&app.action, None, true, true);
        assert!(app.assignment_pending());
        app
    }

    #[test]
    fn lighting_file_drop_waits_for_the_open_assignment() {
        let mut app = editing();
        let path = std::path::PathBuf::from("first.ChromaEffects");
        app.drop_lighting(std::slice::from_ref(&path));
        let files = [path.clone(), "second.ChromaEffects".into()];
        app.drop_lighting(&files);
        assert_eq!(
            app.desk.changes.destination,
            Some(Leave::LightingFiles(vec![path]))
        );
        assert!(app.desk.changes.asking());
        assert!(!app.studio_modal_open());
        assert!(app.page == Screen::Customize);

        // Keep Editing clears the destination without opening a second modal.
        app.desk.changes.destination = None;
        assert!(app.assignment_pending() && !app.studio_modal_open());
        app.drop_lighting(&files);
        assert_eq!(
            app.desk.changes.destination,
            Some(Leave::LightingFiles(files.to_vec()))
        );
        let destination = app.desk.changes.destination.take().unwrap();
        app.follow_assignment(destination);
        assert!(app.page == Screen::GamerRoom);
        assert!(app.studio_modal_open() && !app.assignment_pending());
        assert!(app.pending.is_none());
    }

    #[test]
    fn deferred_ambient_entry_does_not_follow_a_replacement_dock() {
        use crate::catalog::units::Unit;
        let mut app = editing();
        app.pid = DOCK;
        app.online = true;
        app.snap.slot = 1;
        let pid = route(DOCK).pid;
        app.hardware.connected = vec![pid];
        app.hardware
            .arrivals
            .insert(pid, Unit::new(pid, b"dock", 1));
        app.hardware.paired_routes.insert(DOCK);
        let entry = app.ambient_entry(Output::Dock, pid).unwrap();
        app.follow_ambient_entry(entry);
        assert!(app.page == Screen::Customize);
        let destination = app.desk.changes.destination.take().unwrap();
        assert_eq!(destination, Leave::Ambient(entry));
        app.hardware
            .arrivals
            .insert(pid, Unit::new(pid, b"dock", 2));
        app.follow_assignment(destination);
        assert!(app.page == Screen::Customize && !app.studio_modal_open());
        assert!(app.pending.is_none());
    }

    #[test]
    fn open_studio_preserves_the_requested_target_after_an_assignment() {
        let mut app = editing();
        app.open_studio(Output::Dock);
        assert!(app.desk.changes.asking());
        assert!(app.page == Screen::Customize);
        assert!(app.ambient_draft().layers[0].target.is_none());
        let destination = app.desk.changes.destination.take().unwrap();
        app.follow_assignment(destination);
        assert!(app.page == Screen::GamerRoom);
        assert_eq!(app.ambient_draft().layers[0].target, Some(Output::Dock));
        assert!(app.pending.is_none());
    }
}
