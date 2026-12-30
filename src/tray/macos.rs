//! A native menu bar item bound to the eframe main thread. Each action
//! captures the exact choice the user saw, never an index into a later scan.
mod temperatures;
use super::{Item, desktop::Signals};
use crate::i18n::tr;
use objc2::{AnyThread, DefinedClass, MainThreadOnly, define_class, msg_send, rc::Retained, sel};
use objc2_app_kit::{NSImage, NSMenu, NSMenuItem, NSStatusBar, NSStatusItem};
use objc2_foundation::{MainThreadMarker, NSData, NSObject, NSSize, NSString};
use std::{
    cell::{Cell, RefCell},
    sync::Arc,
};

enum Action {
    Show,
    Choose(Item),
    Exit,
}
struct CallbackData {
    signals: Arc<Signals>,
    action: Action,
}
define_class!(
    // SAFETY: NSObject adds no subclassing preconditions and AppKit invokes
    // the target only on the main thread. There is no custom finalizer.
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[ivars = CallbackData]
    struct UnSynapsedStatusTarget;
    impl UnSynapsedStatusTarget {
        #[unsafe(method(chooseMenuItem:))]
        fn choose(&self, _sender: &NSMenuItem) {
            let data = self.ivars();
            match &data.action {
                Action::Show => data.signals.show(),
                Action::Exit => data.signals.exit(),
                Action::Choose(item) => data.signals.choose(item.clone()),
            }
        }
    }
);
pub(super) struct Platform {
    mtm: MainThreadMarker,
    status: Retained<NSStatusItem>,
    signals: Arc<Signals>,
    icon: Retained<NSImage>,
    callbacks: RefCell<Vec<Retained<UnSynapsedStatusTarget>>>,
    showing_notice: Cell<bool>,
    temperatures: Cell<temperatures::Pair>,
}
impl Platform {
    pub fn new(signals: Arc<Signals>) -> Option<Self> {
        let mtm = MainThreadMarker::new()?;
        let bytes = NSData::with_bytes(include_bytes!("../../assets/sidewinder.png"));
        let icon = NSImage::initWithData(NSImage::alloc(), &bytes)?;
        icon.setSize(NSSize::new(18., 18.));
        let bar = NSStatusBar::systemStatusBar();
        let status = bar.statusItemWithLength(26.);
        let Some(button) = status.button(mtm) else {
            bar.removeStatusItem(&status);
            return None;
        };
        button.setImage(Some(&icon));
        button.setToolTip(Some(&NSString::from_str("UnSynapsed")));
        let result = Self {
            mtm,
            status,
            signals,
            icon,
            callbacks: RefCell::default(),
            showing_notice: Cell::default(),
            temperatures: Cell::default(),
        };
        result.set_items(&[]);
        result.signals.available(true);
        Some(result)
    }
    pub fn notify(&self, title: &str, message: &str) {
        if let Some(b) = self.status.button(self.mtm) {
            // Keep feedback in the existing status item without requesting
            // notification permissions for a portable binary.
            self.status
                .setLength(objc2_app_kit::NSVariableStatusItemLength);
            let text = message
                .chars()
                .filter(|c| !c.is_control())
                .take(35)
                .collect::<String>();
            self.showing_notice.set(true);
            b.setImage(None);
            b.setImagePosition(objc2_app_kit::NSCellImagePosition::ImageLeft);
            b.setTitle(&NSString::from_str(&text));
            let label = NSString::from_str(&format!("{title} · {message}"));
            b.setToolTip(Some(&label));
            use objc2_app_kit::NSAccessibility;
            b.setAccessibilityLabel(Some(&label));
        }
    }
    pub fn clear_notice(&self) {
        self.showing_notice.set(false);
        self.paint_icon();
    }
    fn entry(&self, label: &str) -> Retained<NSMenuItem> {
        let entry = NSMenuItem::new(self.mtm);
        entry.setTitle(&NSString::from_str(
            &label.replace(['\0', '\n', '\r', '\t'], " "),
        ));
        entry
    }
    pub fn set_items(&self, items: &[Item]) {
        let mut targets = vec![];
        let mut add = |menu: &NSMenu, name: &str, action: Action, checked: bool| {
            let entry = self.entry(name);
            if checked {
                entry.setState(1);
            }
            let obj = UnSynapsedStatusTarget::alloc(self.mtm).set_ivars(CallbackData {
                signals: self.signals.clone(),
                action,
            });
            // SAFETY: NSObject's init takes no arguments. The selector has
            // exactly one NSMenuItem sender and a void return. Retain each
            // callback until its menu is detached from the status bar.
            let listener: Retained<UnSynapsedStatusTarget> = unsafe { msg_send![super(obj), init] };
            unsafe {
                entry.setTarget(Some(&listener));
                entry.setAction(Some(sel!(chooseMenuItem:)));
            }
            targets.push(listener);
            menu.addItem(&entry);
        };
        let menu = NSMenu::new(self.mtm);
        add(&menu, tr("Show Window"), Action::Show, false);
        for group in items.chunk_by(Item::same_device) {
            if group[0].action == super::Action::StopAppMic {
                add(
                    &menu,
                    &group[0].title,
                    Action::Choose(group[0].clone()),
                    false,
                );
                continue;
            }
            let submenu = NSMenu::new(self.mtm);
            for item in group {
                add(
                    &submenu,
                    &item.title,
                    Action::Choose(item.clone()),
                    item.checked,
                );
            }
            let entry = self.entry(&group[0].device);
            entry.setSubmenu(Some(&submenu));
            menu.addItem(&entry);
        }
        menu.addItem(&NSMenuItem::separatorItem(self.mtm));
        add(&menu, tr("Exit"), Action::Exit, false);
        self.status.setMenu(Some(&menu));
        self.callbacks.replace(targets);
    }
}
impl Drop for Platform {
    fn drop(&mut self) {
        self.status.setMenu(None);
        NSStatusBar::systemStatusBar().removeStatusItem(&self.status);
    }
}
