//! Single-chord preset controls use the same registry and conflict rules
//! as Global Shortcuts. A shortcut can select existing routes but never
//! opens an audio capture device.
use super::*;
use crate::catalog::levels::surround::broadcast::Bank;
impl Link {
    pub(in crate::ui) fn mixer_is_present(&self, bank: &Bank) -> bool {
        !matches!(self.action,Destination::Mixer(id) if !bank.presets.contains_key(&id))
    }
}
impl App {
    pub(super) fn mixer_shortcut_name(&self, id: u32) -> String {
        self.mixer_presets()
            .presets
            .get(&id)
            .map(|p| trf!("Stream Mixer · {0}", p.name))
            .unwrap_or_else(|| tr("Mixer preset unavailable").into())
    }
    pub(super) fn mixer_available(&self) -> bool {
        self.hardware
            .connected
            .iter()
            .any(|&pid| crate::catalog::levels::surround::broadcast::supported(pid))
    }
    pub(in crate::ui) fn preset_shortcut(&mut self, ui: &mut Ui, action: Destination) {
        let link = self.global_links().iter().find(|l| {
            l.action == action
                || matches!((&l.action, &action),
                (Destination::CameraView(a), Destination::CameraView(b)) if a.same_slot(b))
        });
        let current = link.map(|l| l.chord);
        let label = match link {
            Some(l) if !l.enabled || l.action != action => trf!("{0} · Off", l.chord.label()),
            Some(l) => l.chord.label(),
            None => tr("Enter shortcut key").into(),
        };
        let mut next = self.global_links().to_vec();
        let mut changed = false;
        if let Some((usage, mods)) = keyboard::global_field(ui, &label, |usage, mods| {
            Chord { usage, mods }.valid() && crate::catalog::onboard::local::supports_key(usage)
        }) {
            let chord = Chord { usage, mods };
            if next
                .iter()
                .any(|l| Some(l.chord) != current && l.chord == chord)
                || (chord == playback::PASTE
                    && next
                        .iter()
                        .any(|l| l.enabled && matches!(l.action, Destination::Text(_))))
            {
                self.info("That shortcut is already in use.");
                return;
            }
            if let Some(l) = next.iter_mut().find(|l| Some(l.chord) == current) {
                l.chord = chord;
                l.enabled = true;
                l.action = action;
            } else {
                next.push(Link {
                    chord,
                    enabled: true,
                    action,
                });
            }
            changed = true;
        }
        if let Some(key) = current {
            if small(ui, tr("Clear"))
                .on_hover_text(tr("Remove this preset shortcut"))
                .clicked()
            {
                next.retain(|l| l.chord != key);
                changed = true;
            }
            if let Some(e) = self.shortcuts.registry.errors.get(&key) {
                ui.colored_label(Color32::LIGHT_RED, notice(e));
            }
        }
        if changed {
            if !Link::valid(&next) {
                self.info("Check the shortcut or make space under Global Shortcuts.");
            } else if self.save_global_links(next) {
                self.shortcuts.sequences.clear();
                self.shortcuts.editing = None;
            }
        }
    }
}
