//! Review the same profiles and transitive macro graph that will cross
//! the workspace boundary. No paths to source files or raw actions here.
use super::*;

#[cfg(test)]
mod tests;

/// Device artwork is part of a visual profile. Application filters and
/// operating-system audio endpoints require a choice on each side.
#[derive(Clone, Copy)]
pub struct Sharing {
    pub app_lists: bool,
    pub audio_devices: bool,
    pub artwork: bool,
}

impl Default for Sharing {
    fn default() -> Self {
        Self {
            app_lists: false,
            audio_devices: false,
            artwork: true,
        }
    }
}

#[derive(Default)]
pub struct Contents {
    pub assignments: [usize; 2],
    pub omitted: usize,
    pub polling: BTreeSet<String>,
    pub wheel: BTreeSet<String>,
    pub audio_devices: bool,
    pub artwork: bool,
    pub macros: Vec<MacroInfo>,
}

pub struct MacroInfo {
    pub name: String,
    pub folder: Vec<String>,
    pub direct: bool,
    pub steps: usize,
    pub delays: usize,
    pub text: bool,
    pub launch: bool,
    pub website: bool,
    pub command: bool,
}

impl Item {
    pub(super) fn apply_sharing(&mut self, sharing: &Sharing) {
        match self {
            Item::Device(p) => {
                if !sharing.app_lists && !p.games.is_empty() {
                    p.games.clear();
                    // Without a filter this rule would match every game.
                    p.smart = false;
                }
            }
            Item::Controls(c) => {
                if !sharing.app_lists
                    && c.preferences
                        .values()
                        .any(|v| matches!(v, Preference::Wheel(w) if !w.apps.is_empty()))
                {
                    let key = crate::wheel::option("Browser Detection");
                    c.preferences.retain(|k, _| !k.eq_ignore_ascii_case(&key));
                }
                c.preferences.retain(|_, value| {
                    match value {
                        Preference::Wheel(w) if !sharing.app_lists && !w.apps.is_empty() => {
                            w.apps.clear();
                        }
                        Preference::AudioMixer(console) if !sharing.audio_devices => {
                            // Keep channel levels, effects and the mixing
                            // matrix. Reconnect endpoints on the destination.
                            console.sources.fill(None);
                            console.destinations.fill(None);
                        }
                        Preference::SpeakerPair(_) => return sharing.audio_devices,
                        Preference::Switchblade(_) | Preference::Emote(_) => {
                            return sharing.artwork;
                        }
                        _ => {}
                    }
                    true
                });
            }
        }
    }
}

impl Contents {
    fn assignment(&mut self, layer: usize, include: bool) {
        if include {
            self.assignments[layer] += 1;
        } else {
            self.omitted += 1;
        }
    }

    fn inspect(&mut self, item: &Item, row: &Choice, omit: &BTreeSet<&str>) {
        match item {
            Item::Device(p) => {
                if !p.games.is_empty() {
                    self.polling.insert(p.games.clone());
                }
                for key in p.maps.keys() {
                    let keep = p
                        .macro_names
                        .get(key)
                        .is_none_or(|n| !omit.contains(n.as_str()));
                    self.assignment(usize::from(key & 0x100 != 0), keep);
                }
            }
            Item::Controls(c) => {
                for value in c.preferences.values() {
                    match value {
                        Preference::Wheel(w) => self.wheel.extend(w.apps.iter().cloned()),
                        Preference::AudioMixer(console) => {
                            self.audio_devices |= console.sources.iter().any(Option::is_some)
                                || console.destinations.iter().any(Option::is_some);
                        }
                        Preference::SpeakerPair(_) => self.audio_devices = true,
                        Preference::Emote(_) | Preference::Switchblade(_) => self.artwork = true,
                        _ => {}
                    }
                }
                for (layer, buttons) in c.buttons.iter().enumerate() {
                    for (key, a) in buttons {
                        let keep = a.name.as_deref().is_none_or(|n| !omit.contains(n))
                            && (layer != 0
                                || crate::bindings::keymaps::Action::from_binding(&a.binding)
                                    .is_none_or(|action| row.keep_switch(key, action)));
                        self.assignment(layer, keep);
                    }
                }
            }
        }
    }
}

impl Portable {
    pub(in crate::profile_file) fn contents(&self, options: &Options) -> Result<Contents> {
        let mut review = Contents::default();
        let mut names = BTreeSet::new();
        for (item, row) in self
            .profiles
            .iter()
            .zip(&options.rows)
            .filter(|(_, r)| r.enabled)
        {
            let omit = row.omissions();
            review.inspect(item, row, &omit);
            names.extend(item.references().into_iter().filter(|n| !omit.contains(n)));
        }
        for m in self.resolve(names.iter().copied())? {
            let mut entry = MacroInfo {
                name: m.name.clone(),
                folder: self
                    .folders
                    .entries
                    .get(&m.name)
                    .cloned()
                    .unwrap_or_default(),
                direct: names.contains(m.name.as_str()),
                steps: m.steps.len(),
                delays: 0,
                text: false,
                launch: false,
                website: false,
                command: false,
            };
            for step in &m.steps {
                match step {
                    Step::Delay(_) | Step::RandomDelay(..) => entry.delays += 1,
                    Step::Text(_) => entry.text = true,
                    Step::Launch { website: true, .. } => entry.website = true,
                    Step::Launch { website: false, .. } => entry.launch = true,
                    Step::RunCommand(_) => entry.command = true,
                    _ => {}
                }
            }
            review.macros.push(entry);
        }
        Ok(review)
    }
}
