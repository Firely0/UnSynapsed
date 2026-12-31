//! Import review uses the desktop's current panel snapshots only. Starting
//! playback still requires a fresh check of the physical arrival and layout.
use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Reason {
    Disconnected,
    Layout,
    Unavailable,
}

#[derive(Debug, Eq, PartialEq)]
pub(super) struct Issue(Output, Reason);
impl Issue {
    pub(super) fn label(&self) -> String {
        let reason = match self.1 {
            Reason::Disconnected => tr("Disconnected"),
            Reason::Layout => tr("No matching layouts"),
            Reason::Unavailable => tr("Unavailable"),
        };
        format!("{} · {reason}", output_name(self.0))
    }
}

pub(super) fn review(
    entries: &mut [Entry],
    check: impl Fn(&Timeline, Output) -> Option<Reason>,
) -> Vec<Vec<Issue>> {
    entries
        .iter_mut()
        .map(|entry| {
            let Some(t) = &entry.data else {
                return Vec::new();
            };
            // Static offline-only targets already have a warning from the
            // exchange reader. Keep every original layer for explicit import.
            let targets = t
                .layers
                .iter()
                .filter(|l| l.enabled() && !l.preview_only())
                .filter_map(|l| l.target)
                .collect::<BTreeSet<_>>();
            let issues = targets
                .into_iter()
                .filter_map(|out| check(t, out).map(|why| Issue(out, why)))
                .collect::<Vec<_>>();
            if !issues.is_empty() {
                entry.selected = false;
            }
            issues
        })
        .collect()
}

impl App {
    pub(super) fn import_target(&self, t: &Timeline, out: Output) -> Option<Reason> {
        let connected = self.inventory_available()
            && match out {
                Output::Mouse | Output::Dock => {
                    let route = crate::model::route(self.pid);
                    self.online
                        && self.snap.slot != 0
                        && (out != Output::Dock || route.paired().is_some())
                        && (route.paired().is_none()
                            || self.hardware.paired_routes.contains(&route.id))
                        && self.hardware.lighting_arrival(route.pid).is_some()
                }
                Output::Product(model) => {
                    self.hardware.profile_connection(model).is_some_and(|pid| {
                        self.hardware.connected.contains(&pid)
                            && self.hardware.lighting_arrival(pid).is_some()
                    })
                }
            };
        if !connected {
            return Some(Reason::Disconnected);
        }
        if !self.can_play_target(out) {
            return Some(Reason::Unavailable);
        }
        let selected = t.selected(out);
        if self.scene_supported(&crate::ui::studio::saved_playback(&selected), out) {
            return None;
        }
        if let Output::Product(model) = out
            && let Some(expected) = selected.matrix_layout()
            && !self
                .prepared_panel(model)
                .and_then(|p| p.lighting_map())
                .is_some_and(|(id, frames)| {
                    frames && crate::studio::layout::same_frame_map(model, expected, id)
                })
        {
            return Some(Reason::Layout);
        }
        Some(Reason::Unavailable)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disconnected_or_mismatched_targets_keep_the_complete_timeline_for_manual_import() {
        let layer = |id| {
            let mut layer = Layer::new(crate::studio::Kind::Static, 1000);
            layer.target = Some(Output::Product(id));
            layer
        };
        let t = Timeline {
            layers: vec![layer(0x021e), layer(0x025d), layer(0x021e), layer(0x025e)],
            ..Default::default()
        };
        let mut entries = [true, false].map(|selected| Entry {
            title: "Mixed".into(),
            data: Some(t.clone()),
            notes: Default::default(),
            selected,
        });
        let issues = review(&mut entries, |_, out| match out {
            Output::Product(0x021e) => Some(Reason::Layout),
            Output::Product(0x025d) => Some(Reason::Disconnected),
            _ => None,
        });
        assert_eq!(
            issues[0],
            [
                Issue(Output::Product(0x021e), Reason::Layout),
                Issue(Output::Product(0x025d), Reason::Disconnected),
            ]
        );
        assert!(
            entries
                .iter()
                .all(|entry| !entry.selected && entry.data.as_ref() == Some(&t))
        );
        entries[0].selected = true;
        let (merged, names) = merge(&Preferences::default(), &entries);
        assert_eq!(names, ["Mixed"]);
        assert_eq!(merged.timelines["Mixed"], t);
        let resolved = review(&mut entries, |_, _| None);
        assert!(resolved.iter().all(Vec::is_empty));
        assert!(entries[0].selected && !entries[1].selected);
    }
}
