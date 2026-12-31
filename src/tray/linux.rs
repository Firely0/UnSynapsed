//! StatusNotifierItem uses the local desktop session bus. If the desktop
//! has no tray host, closing the window follows the normal quit path.
use super::{Item, desktop::Signals};
use crate::i18n::Language;
use ksni::{
    MenuItem,
    blocking::TrayMethods,
    menu::{CheckmarkItem, StandardItem, SubMenu},
};
use std::sync::{Arc, mpsc};

struct Indicator {
    actions: Arc<Signals>,
    language: Language,
    entries: Vec<Item>,
}
fn text(name: &str) -> String {
    name.replace('_', "__")
        .replace(['\r', '\n', '\t', '\0'], " ")
}
impl ksni::Tray for Indicator {
    fn id(&self) -> String {
        "unsynapsed".into()
    }
    fn title(&self) -> String {
        "UnSynapsed".into()
    }
    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        let icon = crate::ui::icon();
        let Some(src) = image::RgbaImage::from_raw(icon.width, icon.height, icon.rgba) else {
            return vec![];
        };
        [22, 32, 48]
            .into_iter()
            .map(|n| {
                let mut data =
                    image::imageops::resize(&src, n, n, image::imageops::FilterType::Lanczos3)
                        .into_raw();
                for rgba in data.chunks_exact_mut(4) {
                    rgba.rotate_right(1);
                }
                ksni::Icon {
                    width: n as i32,
                    height: n as i32,
                    data,
                }
            })
            .collect()
    }
    fn watcher_offline(&self, _reason: ksni::OfflineReason) -> bool {
        self.actions.available(false);
        true
    }
    fn watcher_online(&self) {
        self.actions.available(true);
    }
    fn activate(&mut self, _x: i32, _y: i32) {
        self.actions.show();
    }
    fn menu(&self) -> Vec<MenuItem<Self>> {
        let mut menu = vec![
            StandardItem {
                label: self.language.text("Show Window").into(),
                activate: Box::new(|s: &mut Self| s.actions.show()),
                ..Default::default()
            }
            .into(),
        ];
        for group in self.entries.chunk_by(Item::same_device) {
            if group[0].action == super::Action::StopAppMic {
                let item = group[0].clone();
                menu.push(
                    StandardItem {
                        label: text(&item.title),
                        activate: Box::new(move |s: &mut Self| s.actions.choose(item.clone())),
                        ..Default::default()
                    }
                    .into(),
                );
                continue;
            }
            let mut submenu = vec![];
            for row in group {
                let item = row.clone();
                let action = Box::new(move |s: &mut Self| s.actions.choose(item.clone()));
                let label = text(&row.title);
                if row.action != super::Action::Open {
                    submenu.push(
                        CheckmarkItem {
                            label,
                            checked: row.checked,
                            activate: action,
                            ..Default::default()
                        }
                        .into(),
                    );
                } else {
                    submenu.push(
                        StandardItem {
                            label,
                            activate: action,
                            ..Default::default()
                        }
                        .into(),
                    );
                }
            }
            menu.push(
                SubMenu {
                    label: text(&group[0].device),
                    submenu,
                    ..Default::default()
                }
                .into(),
            );
        }
        menu.push(MenuItem::Separator);
        menu.push(
            StandardItem {
                label: self.language.text("Exit").into(),
                activate: Box::new(|s: &mut Self| s.actions.exit()),
                ..Default::default()
            }
            .into(),
        );
        menu
    }
}

enum Message {
    Menu(Vec<Item>, Language),
    Notice(String, String),
}
pub(super) struct Platform(mpsc::Sender<Message>);
fn notify(title: &str, message: &str) -> zbus::Result<()> {
    // The session address was restricted to Unix sockets before the
    // tray started. The desktop service may be absent, e.g. under WSL.
    if std::env::var("DBUS_SESSION_BUS_ADDRESS")
        .ok()
        .is_some_and(|a| !local_bus(&a))
    {
        return Ok(());
    }
    let bus = zbus::blocking::connection::Builder::session()?
        .method_timeout(std::time::Duration::from_millis(600))
        .build()?;
    let actions: Vec<&str> = Vec::new();
    let hints = std::collections::HashMap::from([("transient", zbus::zvariant::Value::Bool(true))]);
    let body = message
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    bus.call_method(
        Some("org.freedesktop.Notifications"),
        "/org/freedesktop/Notifications",
        Some("org.freedesktop.Notifications"),
        "Notify",
        &("UnSynapsed", 0u32, "", title, body, actions, hints, 2500i32),
    )?;
    Ok(())
}
impl Platform {
    pub fn new(actions: Arc<Signals>) -> Option<Self> {
        // Never connect to TCP or command transports in a session address.
        if std::env::var("DBUS_SESSION_BUS_ADDRESS")
            .ok()
            .is_some_and(|a| !local_bus(&a))
        {
            return None;
        }
        let (tx, rx) = mpsc::channel::<Message>();
        let language = Language::current();
        std::thread::Builder::new()
            .name("desktop-menu".into())
            .spawn(move || {
                let icon = Indicator {
                    actions: actions.clone(),
                    language,
                    entries: vec![],
                };
                let Ok(handle) = icon.spawn() else {
                    return;
                };
                actions.available(true);
                while !handle.is_closed() {
                    match rx.recv_timeout(std::time::Duration::from_secs(1)) {
                        Ok(Message::Menu(rows, language)) => {
                            if handle
                                .update(|i| {
                                    i.language = language;
                                    i.entries = rows;
                                })
                                .is_none()
                            {
                                break;
                            }
                        }
                        Ok(Message::Notice(title, message)) => {
                            let _ = notify(&title, &message);
                        }
                        Err(mpsc::RecvTimeoutError::Disconnected) => {
                            handle.shutdown().wait();
                            break;
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                    }
                }
                actions.available(false);
            })
            .ok()?;
        Some(Self(tx))
    }
    pub fn set_items(&self, items: &[Item]) {
        let _ = self
            .0
            .send(Message::Menu(items.to_vec(), Language::current()));
    }
    pub fn notify(&self, title: &str, message: &str) {
        let _ = self.0.send(Message::Notice(title.into(), message.into()));
    }
}

fn local_bus(a: &str) -> bool {
    a.split(';')
        .all(|part| part.starts_with("unix:path=") || part.starts_with("unix:abstract="))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_session_bus_only_and_menu_labels_preserve_underscores() {
        assert!(local_bus("unix:path=/run/user/123/bus"));
        assert!(!local_bus("unix:path=/tmp/desktop;tcp:host=example.net"));
        assert_eq!(text("some_game\n2"), "some__game 2");
    }
}
