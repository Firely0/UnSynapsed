//! Desktop macro actions. An index in another app's profile or scene
//! list is not an identity in this library. Retain the source fields for
//! review until the user picks a specific local target.
use crate::{
    model::Slot,
    studio::{Output, Program},
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scene {
    pub target: Output,
    pub name: String,
    pub revision: [u8; 32],
}
impl Scene {
    pub fn action(&self) -> Action {
        Action::Lighting {
            target: self.target,
            name: self.name.clone(),
            revision: self.revision,
        }
    }
}

/// Only the local review identifies the executable and device. A backup or
/// macro export must never become a source of executable permissions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Local {
    pub model: u16,
    pub name: String,
    pub program: [u8; 32],
    pub approval: [u8; 32],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene: Option<Scene>,
}

impl Local {
    /// Keep only the editable suggestion after a rename, workspace change
    /// or transfer. Deletion also clears the suggested profile name.
    pub fn unapproved(&self, name: Option<&str>) -> Action {
        let mut source = serde_json::json!({"targetModel": self.model});
        if let Some(name) = name {
            source["localProfile"] = name.into();
        }
        if let Some(scene) = &self.scene {
            source["localLighting"] = scene.name.clone().into();
        }
        Action::Choose {
            lighting: false,
            source,
        }
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.model != 0
                && !self.name.trim().is_empty()
                && self.name.len() <= 512
                && !self.name.chars().any(char::is_control)
                && self.program != [0; 32]
                && self.approval != [0; 32]
                && self
                    .scene
                    .as_ref()
                    .is_none_or(|s| s.action().validate().is_ok()),
            "Invalid device or lighting switch."
        );
        Ok(())
    }
}

/// Keep user-facing names across local file exchange. Neither the program,
/// the reviewed physical device nor permission to run a scene travels.
pub fn clear_local_approvals(macros: &mut [super::Sequence]) -> bool {
    let mut changed = false;
    for step in macros.iter_mut().flat_map(|m| &mut m.steps) {
        if let super::Step::Switch(action) = step
            && let Action::Local(local) = action.as_ref()
        {
            **action = local.unapproved(Some(&local.name));
            changed = true;
        }
    }
    changed
}

pub const REVIEW_LOCAL: &str =
    "Select the application and approve local profile shortcuts again after import.";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    Choose {
        lighting: bool,
        source: serde_json::Value,
    },
    Profile {
        model: u16,
        name: String,
        slot: Slot,
        /// A numbered Bluetooth choice must match both the reviewed connection
        /// and the saved USB bank. An older USB choice grants no Bluetooth access.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bluetooth: Option<u16>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scene: Option<Scene>,
    },
    Local(Box<Local>),
    Navigate {
        model: u16,
        backward: bool,
        wrap: bool,
    },
    Lighting {
        target: Output,
        name: String,
        revision: [u8; 32],
    },
}
pub fn scene_revision(p: &Program) -> Result<[u8; 32]> {
    use ring::digest::{SHA256, digest};
    let mut encoding = Vec::new();
    match p {
        Program::Catalog(_) | Program::Zones(_) => anyhow::bail!("Choose a saved Studio scene"),
        Program::Preset(v) => serde_json::to_writer(&mut encoding, v)?,
        Program::Layers(t) => serde_json::to_writer(&mut encoding, t)?,
    }
    Ok(digest(&SHA256, &encoding).as_ref().try_into()?)
}
impl Action {
    pub fn scene(&self) -> Option<&Scene> {
        match self {
            Self::Profile { scene, .. } => scene.as_ref(),
            Self::Local(local) => local.scene.as_ref(),
            _ => None,
        }
    }
    pub fn lighting(&self) -> bool {
        matches!(
            self,
            Self::Choose { lighting: true, .. } | Self::Lighting { .. }
        )
    }
    pub fn label(&self) -> String {
        match self {
            Self::Choose { lighting: true, .. } => "Select a lighting scene".into(),
            Self::Choose {
                lighting: false, ..
            } => "Select a device profile".into(),
            Self::Profile {
                name,
                scene: Some(s),
                ..
            } => format!("Switch profile · {name} + {}", s.name),
            Self::Profile { name, .. } => format!("Switch profile · {name}"),
            Self::Local(local) => match &local.scene {
                Some(s) => format!("Switch profile · {} + {}", local.name, s.name),
                None => format!("Switch profile · {}", local.name),
            },
            Self::Lighting { name, .. } => format!("Switch lighting · {name}"),
            Self::Navigate { backward, wrap, .. } => match (backward, wrap) {
                (true, true) => "Cycle down profile",
                (false, true) => "Cycle up profile",
                (true, false) => "Previous profile",
                (false, false) => "Next profile",
            }
            .into(),
        }
    }
    pub fn validate(&self) -> Result<()> {
        let name_ok =
            |s: &str| !s.trim().is_empty() && s.len() <= 512 && !s.chars().any(char::is_control);
        ensure!(
            match self {
                Self::Choose { source, .. } =>
                    source.is_null()
                        || (source.is_object() && serde_json::to_vec(source)?.len() <= 4096),
                Self::Profile {
                    model,
                    slot,
                    name,
                    bluetooth,
                    scene,
                } =>
                    *model != 0
                        && slot.id != 0
                        && slot.label.len() <= 512
                        && bluetooth.is_none_or(|pid| {
                            slot.identifies_bank()
                                && crate::catalog::onboard::bluetooth(pid)
                                && crate::catalog::PRODUCTS
                                    .get(&pid)
                                    .is_some_and(|p| p.model == *model)
                        })
                        && name_ok(name)
                        && scene.as_ref().is_none_or(|s| s.action().validate().is_ok()),
                Self::Local(local) => local.validate().is_ok(),
                Self::Navigate { model, .. } => *model != 0,
                Self::Lighting {
                    target,
                    name,
                    revision,
                } => !matches!(target, Output::Product(0)) && name_ok(name) && *revision != [0; 32],
            },
            "Invalid device or lighting switch."
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::games::Game;

    #[test]
    fn local_switches_identify_the_exact_program_without_exposing_its_path() -> Result<()> {
        let mut game = Game::new_link();
        assert_eq!(game.shortcut_id(), None);
        game.program = Some("player.exe".into());
        assert_eq!(game.shortcut_id(), None);
        let path = std::env::temp_dir().join("Private").join("player.exe");
        game.program = Some(path.clone());
        let mut local = Local {
            model: 23,
            name: "Game".into(),
            program: game.shortcut_id().unwrap(),
            approval: [2; 32],
            scene: None,
        };
        game.program = Some(std::env::temp_dir().join("Elsewhere").join("player.exe"));
        assert_ne!(game.shortcut_id(), Some(local.program));
        game.program = Some(path);
        game.removed = true;
        assert_eq!(game.shortcut_id(), None);
        let action = Action::Local(Box::new(local.clone()));
        action.validate()?;
        let wire = serde_json::to_string(&action)?;
        assert!(!wire.contains("Private"));
        assert_eq!(serde_json::from_str::<Action>(&wire)?, action);
        local.approval = [0; 32];
        assert!(Action::Local(Box::new(local)).validate().is_err());
        Ok(())
    }
}
