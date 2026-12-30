//! Localized catalog aliases and direct navigation. Index the static layout
//! once per language, then check the live card registry before scrolling.
use super::*;
use crate::i18n::search_key;
use std::cell::RefCell;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(in crate::ui) struct Hit {
    section: &'static str,
    card: Option<&'static str>,
}

impl Hit {
    fn heading(self) -> String {
        let tab = tr(self.section);
        match self.card {
            Some(name) => format!("{tab} · {}", tr(title(name))),
            None => tab.into(),
        }
    }

    /// Prefer an exact section or card over words in an unrelated option.
    /// Titles on the current connection keep their normal relative order.
    pub(in crate::ui) fn find(p: &Product, query: &str) -> Option<Self> {
        let term = search_key(query);
        if term.is_empty()
            || term.starts_with("0x")
            || crate::catalog::components::search(&term).is_some()
            || search_key(p.name).contains(&term)
        {
            return None;
        }
        let mut best = None;
        let mut rank = u8::MAX;
        visit(p, |hit, priority, word| {
            for label in [word, tr(word)] {
                let key = search_key(label);
                let score = priority
                    + if key == term {
                        0
                    } else if key.starts_with(&term) {
                        3
                    } else if key.contains(&term) {
                        6
                    } else {
                        continue;
                    };
                if score < rank {
                    rank = score;
                    best = Some(hit);
                }
            }
        });
        best
    }

    pub(in crate::ui) fn caption(self, ui: &mut Ui) {
        caption(ui, self.heading());
    }

    fn dedicated(self, default: Screen) -> Screen {
        match (default, self.section) {
            (Screen::Pairing, "Lighting") => Screen::DockLighting,
            (Screen::Customize, "Performance") => Screen::Performance,
            (Screen::Customize, "Scrolling") => Screen::Scrolling,
            (Screen::Customize, "Lighting") => Screen::Lighting,
            (Screen::Customize, "Power") => Screen::Power,
            (Screen::Customize, "Calibration") => Screen::Calibration,
            _ => default,
        }
    }
}

fn visit(p: &Product, mut emit: impl FnMut(Hit, u8, &str)) {
    const LOD: &[&str] = &[
        "LOD",
        "lift-off distance",
        "lift off distance",
        "liftoff distance",
        "lift-off range",
    ];
    if p.dedicated() && p.family == "Mouse" {
        for word in LOD {
            emit(
                Hit {
                    section: "Calibration",
                    card: None,
                },
                2,
                word,
            );
        }
    }
    for section in p.tabs() {
        emit(
            Hit {
                section,
                card: None,
            },
            0,
            section,
        );
        for group in registered(None, p, section) {
            let name = group.name;
            let hit = Hit {
                section,
                card: Some(name),
            };
            emit(hit, 1, name);
            if title(name) != name {
                emit(hit, 1, title(name));
            }
            if group_name(name) != name {
                emit(hit, 1, group_name(name));
            }
            let heading = name.to_ascii_uppercase();
            if tr(&heading) != heading {
                emit(hit, 1, &heading);
            }
            for field in group
                .fields
                .into_iter()
                .chain(group.model_fields.into_iter().map(|(_, f)| f))
            {
                emit(hit, 2, &field.label);
                for option in &field.options {
                    emit(hit, 2, option);
                }
            }
        }
        for &c in &p.controls {
            if c.tab_for(p.pid) == section {
                let hit = Hit {
                    section,
                    card: Some(hardware::control_group(c)),
                };
                emit(hit, 2, hardware::control_title(p.pid, c));
                emit(hit, 2, c.label());
                if let crate::catalog::Control::BluetoothEffect { mask, .. } = c {
                    emit(hit, 2, "Quick Effect");
                    for name in crate::catalog::presets::names(mask) {
                        emit(hit, 2, name);
                    }
                }
                if matches!(
                    c,
                    crate::catalog::Control::Surface
                        | crate::catalog::Control::SurfaceTracking
                        | crate::catalog::Control::Tracking
                ) {
                    for word in LOD {
                        emit(hit, 2, word);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;

thread_local! {
    static LABELS: RefCell<(Language,BTreeMap<u16,String>)> = const {
        RefCell::new((Language::English,BTreeMap::new()))
    };
}

pub(in crate::ui) fn matches_extra(p: &Product, term: &str) -> bool {
    LABELS.with_borrow_mut(|(language, index)| {
        if *language != Language::current() {
            index.clear();
            *language = Language::current();
        }
        index
            .entry(p.pid)
            .or_insert_with(|| {
                let mut words = String::new();
                visit(p, |_, _, word| {
                    words.push_str(&search_key(word));
                    words.push('\n');
                    let local = tr(word);
                    if local != word {
                        words.push_str(&search_key(local));
                        words.push('\n');
                    }
                });
                words
            })
            .contains(term)
    })
}

impl App {
    pub(in crate::ui) fn open_catalog_target(&mut self, pid: u16, target: Option<Hit>) {
        if let Some(default) = Screen::dedicated(pid) {
            self.go(target.map_or(default, |hit| hit.dedicated(default)));
            return;
        }
        self.open_product(pid);
        let Some(hit) = target.filter(|_| {
            self.page == Screen::Product && self.product.opened(pid) && !self.assignment_pending()
        }) else {
            return;
        };
        let p = &PRODUCTS[&pid];
        let Some(section) = p.tabs().iter().position(|s| *s == hit.section) else {
            return;
        };
        self.product.switch(section);
        if let Some(card) = hit.card {
            if hit.section == "Customize"
                && (controller::card_names(p).contains(&card)
                    || (card == "Switch Dead-Zone" && controller::inline_switches(p)))
            {
                self.product.layer = 0;
            }
            let name = groups(self, p, hit.section)
                .into_iter()
                .find(|g| group_name(g.name).eq_ignore_ascii_case(group_name(card)))
                .map(|g| g.name);
            if let Some(name) = name {
                self.product.reveal_setting = Some((hit.section, name));
            } else if DevicePanel::resolve(p, hit.section).is_none() {
                self.msg = trf!("{0} · Unavailable", hit.heading());
            }
        }
    }
}
