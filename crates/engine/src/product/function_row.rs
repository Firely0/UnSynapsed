//! Physical function-row keys have two separate assignments. The primary
//! setting changes the writable side of that pair, never the stored maps.
use super::{Assignment, Input, Preference, Product, Profiles, defaults, preference_key};
use crate::catalog::{Control, Value};

const LABEL: &str = "Function Key Primary";

#[derive(Debug, Copy, Clone, Default, Eq, PartialEq)]
pub struct Row {
    available: bool,
    pub multimedia: bool,
}

pub fn supported(model: u16) -> bool {
    crate::panels::for_tab(model, "Customize")
        .iter()
        .any(|g| g.title == LABEL)
}
/// These Blade generations publish the same eleven AppEngine defaults.
/// Later Blades with a real Fn selector must keep using their controller.
/// Presence of a layout alone never opts another keyboard into shortcuts.
pub fn software_media(p: &Product) -> bool {
    static MODELS: std::sync::LazyLock<std::collections::BTreeSet<u16>> =
        std::sync::LazyLock::new(|| {
            crate::catalog::PRODUCTS
                .values()
                .filter(|p| software_layout(p))
                .map(|p| p.pid)
                .collect()
        });
    MODELS.contains(&p.pid)
}
fn software_layout(p: &Product) -> bool {
    // Pro Type Ultra maps the primary row in the app. It doesn't register
    // the hardware swap used by Pro Type Ergo, despite the similar name.
    if p.model == 0x0277 {
        return matches!(p.pid, 0x0277 | 0x027b) && !p.bluetooth && supported(p.model);
    }
    p.family == "Laptop"
        && p.pid == p.model
        && !p.bluetooth
        && !p
            .controls
            .iter()
            .any(|c| matches!(c, Control::FunctionRow { .. }))
        && supported(p.model)
        && (2..=11).all(|n| {
            let key = format!("KEY_F{n}");
            defaults::binding(p.model, &key, false).is_some_and(|v| {
                v.kind == crate::bindings::ActionKind::Shortcut && v.value == 57 + n && v.mods == 0
            }) && defaults::binding(p.model, &key, true).is_some()
        })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Media {
    Consumer(u16),
    Desktop(DesktopKey),
    Project,
    Screen(bool),
    Keyboard(crate::catalog::backlight::Action),
}

// These are fixed primary-row keys, never general macro or import actions.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DesktopKey {
    Mail,
    Refresh,
    Calculator,
    Computer,
}

pub fn media_shortcut(model: u16, usage: u8) -> Option<Media> {
    use crate::bindings::ActionKind::{Media as Consumer, NativeDefault, Shortcut};
    use crate::catalog::backlight::Action;
    if model == 0x0277 {
        use DesktopKey::*;
        return Some(match usage {
            58 => Media::Consumer(0xe2),
            59 => Media::Consumer(0xea),
            60 => Media::Consumer(0xe9),
            61 => Media::Desktop(Mail),
            62 => Media::Desktop(Refresh),
            63 => Media::Consumer(0xb6),
            64 => Media::Consumer(0xcd),
            65 => Media::Consumer(0xb5),
            66 => Media::Desktop(Calculator),
            67 => Media::Desktop(Computer),
            // F12 cannot be registered on Windows. Leave both brightness
            // keys together on the keyboard instead of allowing only dim.
            _ => return None,
        });
    }
    // Some catalog layouts reserve F1 for the system and omit its
    // editable entry. The Blade multimedia row always starts with Mute.
    if usage == 58 {
        return Some(Media::Consumer(0xe2));
    }
    if !(59..=68).contains(&usage) {
        return None;
    }
    let b = defaults::binding(model, &format!("KEY_F{}", usage - 57), true)?;
    match (b.kind, b.value, b.mods) {
        (Consumer, v @ (0xe2 | 0xe9 | 0xea | 0xb6 | 0xcd | 0xb5), 0) => Some(Media::Consumer(v)),
        (Shortcut, 19, 8) => Some(Media::Project),
        (Consumer, value @ (111 | 112), 0) => Some(Media::Screen(value == 111)),
        (NativeDefault, 0x1108, 0) => Some(Media::Keyboard(Action::Up)),
        (NativeDefault, 0x1109, 0) => Some(Media::Keyboard(Action::Down)),
        _ => None,
    }
}

fn number(id: &str) -> Option<usize> {
    id.strip_prefix("KEY_F")?
        .parse::<usize>()
        .ok()
        .filter(|&n| (1..=12).contains(&n))
}
pub fn alternate(p: &Product, key: &Input) -> bool {
    number(&key.id).is_some() && supported(p.model) && key.layer_editable(p, false)
}

impl Row {
    pub fn for_profile(
        p: &Product,
        selected: Option<(&Profiles, &str)>,
        live: Option<bool>,
    ) -> Self {
        if !supported(p.model) {
            return Self::default();
        }
        let saved = selected.and_then(|(profiles, name)| {
            let routes = profiles.settings.get(name);
            if let Some(Value::Toggle(f)) = routes
                .and_then(|r| r.get(&p.pid))
                .and_then(|v| v.get(LABEL))
            {
                return Some(*f);
            }
            if let Some(Preference::Choice(s)) = profiles
                .preferences
                .get(name)
                .and_then(|v| v.get(&preference_key("Customize", LABEL, LABEL)))
            {
                match s.as_str() {
                    "Function Keys" => return Some(true),
                    "Multimedia Keys" => return Some(false),
                    _ => {}
                }
            }
            None
        });
        let media_default = p
            .controls
            .iter()
            .any(|c| matches!(c, Control::FunctionRow { selector: None, .. }));
        Self {
            available: true,
            multimedia: !saved.or(live).unwrap_or(!media_default),
        }
    }
    pub fn editable(self, p: &Product, b: &Input, shift: bool) -> bool {
        if self.available && number(&b.id).is_some() {
            self.multimedia == shift && b.layer_editable(p, false)
        } else {
            b.layer_editable(p, shift)
        }
    }
    pub fn can_bind(self, p: &Product, b: &Input, shift: bool) -> bool {
        self.editable(p, b, shift) && b.accepts_macro(p, self.base_layer(&b.id, shift))
    }
    /// The defaults table keeps standard and shifted bindings in firmware
    /// order. A few boards ship with the consumer row in the standard bank.
    fn base_layer(self, id: &str, shift: bool) -> bool {
        if self.available && number(id).is_some() {
            false
        } else {
            shift
        }
    }
    pub fn factory(self, p: &Product, b: &Input, shift: bool) -> Option<Assignment> {
        if self.available
            && let Some(n) = number(&b.id)
        {
            if self.multimedia != shift {
                return None;
            }
            let mut binding = crate::bindings::Binding::new(crate::bindings::ActionKind::Shortcut);
            binding.value = 57 + n as u16;
            Some(Assignment {
                binding,
                name: None,
            })
        } else {
            defaults::assignment(p, &b.id, shift)
        }
    }
    pub fn original(self, p: &Product, b: &Input, shift: bool, a: &Assignment) -> bool {
        if self.available && number(&b.id).is_some() {
            self.multimedia != shift
                || self.factory(p, b, shift).as_ref().is_some_and(|v| {
                    a.name.is_none() && v.binding.encode().ok() == a.binding.encode().ok()
                })
        } else {
            defaults::is_original(p, &b.id, shift, a)
        }
    }
    pub fn media(self, p: &Product, b: &Input, shift: bool) -> Option<&'static str> {
        if !self.available || self.multimedia == shift {
            return None;
        }
        let n = number(&b.id)?;
        let labels = match p.model {
            0x277 => [
                "Mute Volume",
                "Volume Down",
                "Volume Up",
                "Mail",
                "Refresh",
                "Previous Track",
                "Play/Pause",
                "Next Track",
                "Calculator",
                "This PC",
                "Keyboard Brightness Down",
                "Keyboard Brightness Up",
            ],
            0x2c4 => [
                "Display Brightness Down",
                "Display Brightness Up",
                "Task View",
                "Search",
                "Voice Typing",
                "Emoji",
                "Menu",
                "Calculator",
                "Mute Microphone",
                "Lock Computer",
                "Keyboard Brightness Down",
                "Keyboard Brightness Up",
            ],
            0x2cd => [
                "Bluetooth 1",
                "Bluetooth 2",
                "Bluetooth 3",
                "Cycle Apps",
                "Mute Volume",
                "Volume Down",
                "Volume Up",
                "Display Brightness Down",
                "Display Brightness Up",
                "Keyboard Brightness Down",
                "Keyboard Brightness Up",
                "Print Screen",
            ],
            _ => [
                "Mute Volume",
                "Volume Down",
                "Volume Up",
                "Toggle Output",
                "Previous Track",
                "Play/Pause",
                "Next Track",
                "Display Brightness Down",
                "Display Brightness Up",
                "Keyboard Brightness Down",
                "Keyboard Brightness Up",
                "Print Screen",
            ],
        };
        Some(labels[n - 1])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::PRODUCTS;
    #[test]
    fn only_one_bank_is_editable_and_existing_assignments_never_move() {
        let mut models = 0;
        for p in PRODUCTS
            .values()
            .filter(|p| p.pid == p.model && supported(p.model))
        {
            models += 1;
            let mut profiles = Profiles::default();
            let name = profiles.selected.clone();
            let pref = preference_key("Customize", LABEL, LABEL);
            for multimedia in [true, false] {
                profiles
                    .preferences
                    .entry(name.clone())
                    .or_default()
                    .insert(
                        pref.clone(),
                        Preference::Choice(
                            (if multimedia {
                                "Multimedia Keys"
                            } else {
                                "Function Keys"
                            })
                            .into(),
                        ),
                    );
                let row = Row::for_profile(p, Some((&profiles, &name)), Some(multimedia));
                assert_eq!(row.multimedia, multimedia);
                for b in &p.layout().buttons {
                    if let Some(n) = number(&b.id) {
                        assert_eq!(row.editable(p, b, multimedia), b.layer_editable(p, false));
                        assert!(!row.editable(p, b, !multimedia));
                        assert!(row.media(p, b, !multimedia).is_some());
                        assert!(row.factory(p, b, !multimedia).is_none());
                        let original = row.factory(p, b, multimedia).unwrap();
                        assert_eq!(usize::from(original.binding.value), 57 + n);
                        assert!(row.original(p, b, multimedia, &original));
                    } else {
                        for shift in [false, true] {
                            assert_eq!(row.editable(p, b, shift), b.layer_editable(p, shift));
                        }
                    }
                }
            }
        }
        assert_eq!(models, 44)
    }
    #[test]
    fn legacy_blades_use_the_media_row_only_without_a_device_selector() {
        use crate::catalog::backlight::Action;
        let mut count = 0;
        for p in PRODUCTS
            .values()
            .filter(|p| software_media(p) && p.family == "Laptop")
        {
            count += 1;
            assert_eq!(p.family, "Laptop");
            assert!(
                !p.controls
                    .iter()
                    .any(|c| matches!(c, Control::FunctionRow { .. }))
            );
            let actions = (58..=68)
                .map(|k| media_shortcut(p.model, k))
                .collect::<Option<Vec<_>>>()
                .unwrap();
            assert_eq!(
                actions,
                [
                    Media::Consumer(226),
                    Media::Consumer(234),
                    Media::Consumer(233),
                    Media::Project,
                    Media::Consumer(182),
                    Media::Consumer(205),
                    Media::Consumer(181),
                    Media::Screen(false),
                    Media::Screen(true),
                    Media::Keyboard(Action::Down),
                    Media::Keyboard(Action::Up)
                ]
            );
            assert_eq!(media_shortcut(p.model, 69), None);
        }
        assert_eq!(count, 36);
        for pid in [0x29f, 0x2b7] {
            assert!(software_media(&PRODUCTS[&pid]));
        }
        for pid in [0x2c6, 0x2e0, 0x278, 0x228] {
            assert!(!software_media(&PRODUCTS[&pid]));
        }
    }

    #[test]
    fn pro_type_ultra_shortcuts_follow_its_own_row_and_leave_brightness_alone() {
        use DesktopKey::*;
        let mut ids: Vec<_> = PRODUCTS
            .values()
            .filter(|p| software_media(p) && p.family != "Laptop")
            .map(|p| p.pid)
            .collect();
        ids.sort_unstable();
        assert_eq!(ids, [0x0277, 0x027b]);
        for pid in ids {
            let p = &PRODUCTS[&pid];
            assert!(
                !p.controls
                    .iter()
                    .any(|c| matches!(c, Control::FunctionRow { .. }))
            );
            assert_eq!(
                (0..=u8::MAX)
                    .filter_map(|key| media_shortcut(p.model, key).map(|m| (key, m)))
                    .collect::<Vec<_>>(),
                [
                    (58, Media::Consumer(0xe2)),
                    (59, Media::Consumer(0xea)),
                    (60, Media::Consumer(0xe9)),
                    (61, Media::Desktop(Mail)),
                    (62, Media::Desktop(Refresh)),
                    (63, Media::Consumer(0xb6)),
                    (64, Media::Consumer(0xcd)),
                    (65, Media::Consumer(0xb5)),
                    (66, Media::Desktop(Calculator)),
                    (67, Media::Desktop(Computer)),
                ]
            );
        }
    }

    #[test]
    fn route_setting_beats_the_old_imported_preference() {
        let p = &PRODUCTS[&0x2c7];
        let mut profiles = Profiles::default();
        let name = profiles.selected.clone();
        assert!(!Row::for_profile(p, None, None).multimedia);
        assert!(Row::for_profile(p, None, Some(false)).multimedia);
        profiles
            .settings
            .entry(name.clone())
            .or_default()
            .entry(p.pid)
            .or_default()
            .insert(LABEL.into(), Value::Toggle(true));
        profiles
            .preferences
            .entry(name.clone())
            .or_default()
            .insert(
                preference_key("Customize", LABEL, LABEL),
                Preference::Choice("Multimedia Keys".into()),
            );
        assert!(!Row::for_profile(p, Some((&profiles, &name)), Some(false)).multimedia);
    }
}
