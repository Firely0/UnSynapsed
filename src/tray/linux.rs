//! StatusNotifierItem uses the local desktop session bus. If the desktop
//! has no tray host, closing the window follows the normal quit path.
use super::{Action, Item, desktop::Signals};
use crate::i18n::Language;
use ksni::{
    MenuItem, TrayMethods,
    menu::{CheckmarkItem, StandardItem, Submenu},
};
use std::{
    sync::{Arc, LazyLock},
    time::Duration,
};
use tokio::{sync::mpsc, time::timeout};

struct Indicator {
    actions: Arc<Signals>,
    language: Language,
    entries: Vec<Item>,
}
fn text(name: &str) -> String {
    name.replace('_', "__")
        .replace(['\r', '\n', '\t', '\0'], " ")
}
// The same three sizes are used for every menu and status check.
fn tray_icons() -> Vec<ksni::Icon> {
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
impl ksni::Tray for Indicator {
    fn id(&self) -> String {
        "unsynapsed".into()
    }
    fn title(&self) -> String {
        "UnSynapsed".into()
    }
    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        static ICONS: LazyLock<Vec<ksni::Icon>> = LazyLock::new(tray_icons);
        ICONS.clone()
    }
    fn tray_unavailable(&self, _reason: ksni::Error) -> bool {
        self.actions.available(false);
        true
    }
    fn tray_available(&self) {
        self.actions.available(true);
    }
    fn activate(&mut self, _x: i32, _y: i32, _token: Option<String>) {
        self.actions.show();
    }
    fn menu(&self) -> Vec<MenuItem<Self>> {
        let mut menu = vec![
            StandardItem {
                label: self.language.text("Show Window").into(),
                activate: Box::new(|s: &mut Self, _| s.actions.show()),
                ..Default::default()
            }
            .into(),
        ];
        for group in self.entries.chunk_by(Item::same_device) {
            if group[0].action == Action::StopAppMic {
                let item = group[0].clone();
                menu.push(
                    StandardItem {
                        label: text(&item.title),
                        activate: Box::new(move |s: &mut Self, _| s.actions.choose(item.clone())),
                        ..Default::default()
                    }
                    .into(),
                );
                continue;
            }
            let mut submenu = vec![];
            for row in group {
                let item = row.clone();
                let action = Box::new(move |s: &mut Self, _| s.actions.choose(item.clone()));
                let label = text(&row.title);
                if row.action != Action::Open {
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
                Submenu {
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
                activate: Box::new(|s: &mut Self, _| s.actions.exit()),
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
pub(super) struct Platform(mpsc::UnboundedSender<Message>);
async fn notify(title: &str, message: &str) -> zbus::Result<()> {
    // The session address was restricted to Unix sockets before the
    // tray started. The desktop service may be absent, e.g. under WSL.
    if std::env::var("DBUS_SESSION_BUS_ADDRESS")
        .ok()
        .is_some_and(|a| !local_bus(&a))
    {
        return Ok(());
    }
    let bus = zbus::connection::Builder::session()
        .method_timeout(Duration::from_millis(600))
        .build()
        .await?;
    let actions: Vec<&str> = Vec::new();
    let hints = std::collections::HashMap::from([("transient", zbus::Variant::Bool(true))]);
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
    )
    .await?;
    Ok(())
}

fn needs_new_ids(previous: &[Item], next: &[Item]) -> bool {
    if previous.is_empty() || next.is_empty() {
        return false;
    }
    previous.len() != next.len()
        || previous.iter().zip(next).any(|(old, new)| {
            if old.action == Action::StopAppMic {
                return new.action != Action::StopAppMic;
            }
            !old.same_choice(new)
        })
}

// ksni can reuse IDs by position even when the callbacks changed. Retire
// those IDs in a separate, acknowledged update so a delayed click cannot
// select a different device or a newer revision of the same profile.
async fn refresh(
    handle: &ksni::Handle<Indicator>,
    menu: Option<(Vec<Item>, Language)>,
) -> Option<()> {
    let pending = handle
        .update(|i| {
            let (rows, language) = menu?;
            i.language = language;
            if needs_new_ids(&i.entries, &rows) {
                i.entries.retain(|r| r.action == Action::StopAppMic);
                Some(rows)
            } else {
                i.entries = rows;
                None
            }
        })
        .await?;
    if let Some(rows) = pending {
        handle.update(|i| i.entries = rows).await?;
    }
    Some(())
}

// Keep menu callbacks off the UI thread. The desktop may start late or
// stop responding with the window hidden. In either case the user needs
// a visible window until the panel can actually reach us.
async fn serve(icon: Indicator, mut rx: mpsc::UnboundedReceiver<Message>) {
    const BUDGET: Duration = Duration::from_secs(3);
    let actions = icon.actions.clone();
    let registration = icon.assume_sni_available(true).spawn();
    let Ok(Ok(handle)) = timeout(BUDGET, registration).await else {
        return;
    };
    actions.registered();
    while !handle.is_stopped() {
        let menu = match timeout(Duration::from_secs(1), rx.recv()).await {
            Ok(Some(Message::Menu(rows, language))) => Some((rows, language)),
            Ok(Some(Message::Notice(title, message))) => {
                let _ = timeout(Duration::from_millis(1200), notify(&title, &message)).await;
                None
            }
            Ok(None) => {
                let _ = timeout(BUDGET, handle.shutdown()).await;
                break;
            }
            Err(_) => None,
        };
        // A watcher can stop answering a host change while the handle
        // still looks connected. While hidden, require the tray task to
        // acknowledge even an unchanged menu. A timeout reveals the window.
        if menu.is_none() && !actions.hidden() {
            continue;
        }
        if !matches!(timeout(BUDGET, refresh(&handle, menu)).await, Ok(Some(()))) {
            break;
        }
    }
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
        let (tx, rx) = mpsc::unbounded_channel();
        let icon = Indicator {
            actions: actions.clone(),
            language: Language::current(),
            entries: vec![],
        };
        std::thread::Builder::new()
            .name("desktop-menu".into())
            .spawn(move || {
                if let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    runtime.block_on(serve(icon, rx));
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
    fn menu_ids_follow_actions_even_when_the_shape_and_labels_match() {
        use crate::catalog::units::Unit;
        let row = Item {
            device: "Keyboard".into(),
            pid: 1,
            unit: None,
            arrival: Some(Unit::new(1, b"first", 1)),
            child: None,
            generation: 1,
            connection: 1,
            title: "Work".into(),
            action: Action::Local {
                name: "Work".into(),
                revision: [1; 32],
            },
            checked: false,
        };
        let old = std::slice::from_ref(&row);
        let mut other = row.clone();
        other.arrival = Some(Unit::new(1, b"second", 2));
        let refresh = |next| needs_new_ids(old, &[next]);

        assert!(refresh(other.clone()));
        assert!(refresh(Item {
            generation: 2,
            ..row.clone()
        }));
        assert!(refresh(Item {
            action: Action::Local {
                name: "Work".into(),
                revision: [2; 32]
            },
            ..row.clone()
        }));
        assert!(needs_new_ids(
            &[row.clone(), other.clone()],
            &[other, row.clone()]
        ));
        assert!(!refresh(Item {
            device: "Keyboard · 70%".into(),
            checked: true,
            ..row.clone()
        }));

        let stop = Item {
            action: Action::StopAppMic,
            arrival: None,
            ..row.clone()
        };
        let current = [stop, row];
        assert!(!needs_new_ids(&current, &current));
        assert!(!needs_new_ids(&[], &current));
        assert!(!needs_new_ids(&current, &[]));
    }

    #[test]
    fn local_session_bus_only_and_menu_labels_preserve_underscores() {
        assert!(local_bus("unix:path=/run/user/123/bus"));
        assert!(!local_bus("unix:path=/tmp/desktop;tcp:host=example.net"));
        assert_eq!(text("some_game\n2"), "some__game 2");
    }
}
