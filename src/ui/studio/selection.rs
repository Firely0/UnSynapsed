//! The Pod and Switch Lighting use the same saved room scenes. Resolve the
//! output set at press time so a departed device cannot retain a stale job.
use super::*;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(in crate::ui) enum Choose {
    Up,
    Down,
    Specific(String),
}
impl Choose {
    pub(in crate::ui) fn label(&self) -> String {
        match self {
            Self::Up => tr("Cycle up lighting effects").into(),
            Self::Down => tr("Cycle down lighting effects").into(),
            Self::Specific(s) => trf!("All compatible devices · {0}", s),
        }
    }
    fn select(&self, names: &[&str], current: Option<&str>) -> Option<usize> {
        if names.is_empty() {
            return None;
        }
        let active = current.and_then(|s| names.iter().position(|&n| n == s));
        Some(match self {
            Self::Specific(s) => names.iter().position(|&n| s == n)?,
            Self::Up => (active.unwrap_or(0) + names.len() - 1) % names.len(),
            Self::Down => active.map_or(0, |i| (i + 1) % names.len()),
        })
    }
}

impl App {
    /// Use the same target resolution for the editor and dispatch.
    /// Only explicitly approved overrides can add a room-only timeline.
    pub(in crate::ui) fn shortcut_scene(
        &self,
        choice: &Choose,
        include_lights: bool,
        light_title: Option<&str>,
    ) -> Option<(String, BTreeMap<Output, Program>)> {
        let room = self.room_scenes();
        let outputs = self
            .scene_outputs()
            .into_iter()
            .filter(|&o| self.can_play_target(o) && self.scene_route(o).is_some())
            .collect::<Vec<_>>();
        let options = room
            .iter()
            .filter(|(_, program)| {
                outputs.iter().any(|&o| self.scene_supported(program, o))
                    || include_lights
                        && matches!(program,Program::Layers(t) if crate::wifi::room::compatible(t))
            })
            .map(|(name, _)| name.as_str())
            .collect::<Vec<_>>();
        let current = self.studio.current.values().rev().find(|r| {
            options.contains(&r.title.as_str())
                && r.targets.iter().any(|(t, p)| {
                    outputs.contains(t)
                        && room.get(&r.title) == Some(p)
                        && r.routes
                            .get(t)
                            .copied()
                            .is_some_and(|route| self.scene_route(*t) == Some(route))
                })
        });
        let index = choice.select(&options, current.map(|r| r.title.as_str()).or(light_title))?;
        let title = options[index];
        let program = &room[title];
        let targets = outputs
            .into_iter()
            .filter(|&t| self.scene_supported(program, t))
            .map(|t| (t, program.clone()))
            .collect();
        Some((title.into(), targets))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scene_order_wraps_and_specific_never_picks_a_different_entry() {
        let opts = ["Blue", "Green", "Red"];
        assert_eq!(Choose::Up.select(&opts, None), Some(2));
        assert_eq!(Choose::Up.select(&opts, Some("Blue")), Some(2));
        assert_eq!(Choose::Up.select(&opts, Some("Red")), Some(1));
        assert_eq!(Choose::Down.select(&opts, Some("Red")), Some(0));
        assert_eq!(Choose::Down.select(&opts, None), Some(0));
        assert_eq!(
            Choose::Specific("Green".into()).select(&opts, None),
            Some(1)
        );
        assert_eq!(Choose::Specific("Amber".into()).select(&opts, None), None);
        assert_eq!(Choose::Up.select(&[], None), None);
    }
}
