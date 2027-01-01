//! The stand has two physical sensor events. Rules are an optional local
//! service. They do not write firmware or start when a profile is imported.
use super::*;
use crate::catalog::onboard::local::{StandEvent, StandInput};
use crate::foreground::Target as Window;
use crate::product::Preference;
use config::{Action, BINDING, Kind, Rules, eligible, hash};
use std::{
    collections::VecDeque,
    sync::{Arc, Weak},
    time::Instant,
};

mod approval;
mod config;
mod monitor;
mod run;
mod view;
#[cfg(target_os = "linux")]
mod wayland;
pub(in crate::ui) use approval::Origin;
pub(in crate::ui) use config::Book;
const PID: u16 = StandInput::PID;
#[derive(Default)]
pub(super) struct State {
    binding: Option<String>,
    authority: Arc<()>,
    pub(super) playback: Option<Origin>,
    watcher: Option<monitor::Watch>,
    #[cfg(target_os = "linux")]
    input: Option<(String, crate::hotkeys::wayland::Sensor)>,
    audio: monitor::Audio,
    queue: VecDeque<Task>,
    shortcut_edit_at: Option<Instant>,
    message: String,
    editor: Option<view::Editor>,
}
impl State {
    pub(super) fn approval(&self) -> Weak<()> {
        Arc::downgrade(&self.authority)
    }
    fn clear_actions(&mut self) {
        self.queue.clear();
        self.playback = None;
        if Arc::weak_count(&self.authority) != 0 {
            self.authority = Arc::default();
        }
    }
    pub(super) fn discard_pending(&mut self) {
        self.clear_actions();
        if let Some(watcher) = &mut self.watcher {
            let _ = watcher.read(true);
        }
    }
    pub(super) fn links_changed(&mut self) {
        self.shortcut_edit_at = Some(Instant::now());
    }
    fn discard_old_shortcuts(&mut self) {
        // A sensor edge may still be in the channel when a link is
        // revoked and saved again. Use the original event time.
        if let Some(changed) = self.shortcut_edit_at {
            self.queue
                .retain(|t| t.kind != Kind::Shortcut || t.time.instant() > changed);
        }
    }
    pub(super) fn is_active(&self, id: &str) -> bool {
        self.binding.as_deref() == Some(id)
            && self
                .watcher
                .as_ref()
                .is_some_and(|w| w.ready && w.error.is_none())
    }
    pub(super) fn suspend(&mut self) {
        // Keep the previous audio output for Restore if the same rule
        // resumes. Discard the sensor and its events with the workspace.
        self.clear_actions();
        self.watcher = None;
        #[cfg(target_os = "linux")]
        {
            self.input = None;
        }
    }
    fn stop(&mut self) {
        self.suspend();
        self.binding = None;
        self.audio = Default::default();
        self.message.clear();
    }
}
struct Task {
    time: PressTime,
    event: StandEvent,
    window: Option<Window>,
    kind: Kind,
    action: Action,
}
impl App {
    pub(in crate::ui) fn disconnect_stand(&mut self, pid: u16) {
        if pid == PID {
            // The replacement can have the same product and rule. Drop the
            // old watcher, pending actions, approval and audio restore state.
            self.shortcuts.stand = State::default();
            self.recheck_local_source();
        }
    }
    fn stand_key(&self) -> Option<&str> {
        let profiles = self.library.products.get(&PID)?;
        let Preference::Choice(id) = profiles.preferences.get(&profiles.selected)?.get(BINDING)?
        else {
            return None;
        };
        Some(id)
    }
    pub(super) fn active_stand_id(&self) -> Option<&str> {
        if !self.hardware.connected.contains(&PID) || self.catalog_preview(PID) {
            return None;
        }
        let id = self.stand_key()?;
        self.stand_book()
            .0
            .get(id)?
            .0
            .iter()
            .any(|item| item.enabled)
            .then_some(id)
    }
    fn stand_rules(&self) -> Rules {
        self.stand_key()
            .and_then(|id| self.stand_book().0.get(id))
            .cloned()
            .unwrap_or_default()
    }
    fn store_stand(&mut self, rules: Rules) -> bool {
        let profile = self.library.products.get(&PID).map_or_else(
            || crate::product::Profiles::default().selected,
            |p| p.selected.clone(),
        );
        self.save_stand_rules(&profile, rules)
    }
    fn save_stand_rules(&mut self, profile: &str, rules: Rules) -> bool {
        if !rules.valid() {
            self.info("Choose an action for at least one side.");
            return false;
        }
        let mut next = self.library.clone();
        let profiles = next.products.entry(PID).or_default();
        let mut book = self.stand_book().clone();
        book.prune(profiles);
        let prefs = profiles.preferences.entry(profile.to_owned()).or_default();
        if rules.0.is_empty() {
            prefs.remove(BINDING);
        } else {
            let Some(id) = hash(&rules) else { return false };
            book.0.insert(id.clone(), rules);
            prefs.insert(BINDING.into(), Preference::Choice(id));
        }
        // Keep the previous rules until both the preferences and library save.
        // A failed library write can then still resolve the old binding.
        if !self.save_stand_book(book) || !self.update_library(next) {
            return false;
        }
        if self.library.products[&PID].selected == profile {
            self.shortcuts.stand.stop();
            self.shortcuts.stand.editor = None;
        }
        true
    }
    pub(super) fn poll_stand(&mut self, ctx: &Context, blocked: bool) {
        let current = self.active_stand_id().map(str::to_owned);
        let visible = self.page == Screen::Product && self.hardware.selected == Some(PID);
        let stand = &mut self.shortcuts.stand;
        #[cfg(target_os = "linux")]
        if stand.input.as_ref().is_some_and(|(profile, _)| {
            self.library
                .products
                .get(&PID)
                .is_none_or(|p| &p.selected != profile)
        }) {
            stand.input = None;
        }
        if !visible {
            stand.editor = None;
        }
        if stand.binding.is_some() && stand.binding != current {
            stand.stop()
        }
        stand.audio.poll(ctx);
        let Some(id) = current else { return };
        stand.binding = Some(id);
        let blocked = blocked
            || stand.editor.is_some()
            || self.stopped
            || self.closing
            || self.editor.game_take.is_some();
        let watcher = stand
            .watcher
            .get_or_insert_with(|| monitor::Watch::start(ctx.clone()));
        let next = watcher.read(blocked);
        #[cfg(target_os = "linux")]
        if watcher.error.is_some() {
            stand.input = None;
        }
        if blocked || watcher.error.is_some() {
            stand.clear_actions();
            return;
        }
        if let Some((time, event, window)) = next {
            let label = if event == StandEvent::Lift {
                tr("Headset lifted")
            } else {
                tr("Headset placed back")
            };
            let mut queue = self
                .stand_rules()
                .actions(event)
                .map(|(kind, action)| Task {
                    time,
                    event,
                    window: window.clone(),
                    kind,
                    action: action.clone(),
                })
                .collect::<Vec<_>>();
            // Run focus-sensitive operations first. Each item still checks
            // the foreground window that received the stand event.
            queue.sort_by_key(|q| match q.kind {
                Kind::Macro => 0,
                Kind::Shortcut => 1,
                Kind::Mic | Kind::Playback => 2,
                Kind::Game => 3,
                Kind::Chroma => 4,
            });
            let stand = &mut self.shortcuts.stand;
            stand.queue = queue.into();
            stand.message = label.into();
        }
        let stand = &mut self.shortcuts.stand;
        stand.discard_old_shortcuts();
        let Some(task) = stand.queue.front() else {
            return;
        };
        if !DevicePress::Stand(task.time).fresh() {
            stand.queue.clear();
            stand.message = "Device was busy. Try the action again.".into();
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(20));
        if task
            .kind
            .flow()
            .is_some_and(|flow| stand.audio.pending(flow))
            || (matches!(task.kind, Kind::Shortcut | Kind::Chroma) && self.pending.is_some())
        {
            return;
        }
        let task = stand.queue.pop_front().unwrap();
        if let Err(e) = self.perform_stand(ctx, task) {
            self.shortcuts.stand.message = format!("{e:#}");
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(in crate::ui) struct StandLink {
    pub pid: u16,
    pub profile: String,
    pub label: &'static str,
    original: String,
    side: usize,
}

impl App {
    pub(in crate::ui) fn unlink_stand_macro(&mut self, link: &StandLink, name: &str) -> bool {
        if self.stand_macro_links(name).contains(link)
            && let Some(mut rules) = self.stand_book().0.get(&link.original).cloned()
            && let Some(item) = rules.0.iter_mut().find(|r| r.kind == Kind::Macro)
        {
            item.events[link.side] = None;
            rules.0.retain(|i| i.events.iter().any(Option::is_some));
            return self.save_stand_rules(&link.profile, rules);
        }
        self.info("That stand assignment changed. Reopen Key Binds to review it.");
        false
    }
    pub(in crate::ui) fn stand_macro_links(&self, name: &str) -> Vec<StandLink> {
        let Some(profiles) = self.library.products.get(&PID) else {
            return vec![];
        };
        let mut links = vec![];
        for (profile, settings) in &profiles.preferences {
            if let Some(Preference::Choice(id)) = settings.get(BINDING)
                && let Some(r) = self.stand_book().0.get(id)
            {
                for item in &r.0 {
                    for (i, e) in item.events.iter().enumerate() {
                        if matches!(e,Some(Action::Macro(n,_))if n==name) {
                            links.push(StandLink {
                                pid: PID,
                                profile: profile.clone(),
                                original: id.clone(),
                                side: i,
                                label: if i == 0 {
                                    tr("Lifting a headset")
                                } else {
                                    tr("Placing a headset back")
                                },
                            });
                        }
                    }
                }
            }
        }
        links
    }
    pub(super) fn rename_stand_macro(&mut self, old: &str, new: &str) {
        self.edit_stand_actions(|event| {
            if let Some(Action::Macro(name, _)) = event
                && name == old
            {
                new.clone_into(name);
            }
        });
    }

    pub(in crate::ui) fn retarget_stand_scene(&mut self, old: &str, new: Option<&str>) {
        if self.stand_book().uses_scene(old) {
            self.edit_stand_actions(|event| retarget(event, old, new));
        }
    }

    fn edit_stand_actions(&mut self, edit: impl Fn(&mut Option<Action>)) {
        let mut next = self.library.clone();
        let Some(profiles) = next.products.get_mut(&PID) else {
            return;
        };
        let mut book = self.stand_book().clone();
        if !book.rewrite(profiles, edit) {
            return;
        }
        // Put both hashes on disk before changing profile references. If
        // either save fails, all existing profile IDs still resolve.
        if self.save_stand_book(book.clone()) && self.update_library(next) {
            self.shortcuts.stand.stop();
            self.shortcuts.stand.editor = None;
            if let Some(profiles) = self.library.products.get(&PID) {
                book.prune(profiles);
                self.save_stand_book(book);
            }
        }
    }
}

fn retarget(event: &mut Option<Action>, old: &str, new: Option<&str>) {
    if matches!(event, Some(Action::Scene(name)) if name == old) {
        *event = new.map(|name| Action::Scene(name.to_owned()));
    }
}

impl Book {
    pub(in crate::ui) fn macro_names(&self) -> impl Iterator<Item = &str> {
        self.0
            .values()
            .flat_map(|r| &r.0)
            .flat_map(|item| item.events.iter().flatten())
            .filter_map(|action| match action {
                Action::Macro(name, _) => Some(name.as_str()),
                _ => None,
            })
    }

    pub(in crate::ui) fn uses_scene(&self, name: &str) -> bool {
        self.0
            .values()
            .flat_map(|r| &r.0)
            .flat_map(|item| item.events.iter().flatten())
            .any(|action| matches!(action, Action::Scene(n) if n == name))
    }

    fn prune(&mut self, profiles: &crate::product::Profiles) {
        self.0.retain(|k, _| {
            profiles
                .preferences
                .values()
                .any(|p| matches!(p.get(BINDING),Some(Preference::Choice(id))if k==id))
        });
    }

    fn rewrite(
        &mut self,
        profiles: &mut crate::product::Profiles,
        edit: impl Fn(&mut Option<Action>),
    ) -> bool {
        let mut changed = false;
        for prefs in profiles.preferences.values_mut() {
            let Some(Preference::Choice(id)) = prefs.get_mut(BINDING) else {
                continue;
            };
            let Some(mut rules) = self.0.get(id).cloned() else {
                continue;
            };
            for item in &mut rules.0 {
                for event in &mut item.events {
                    edit(event);
                }
            }
            rules
                .0
                .retain(|item| item.events.iter().any(Option::is_some));
            if self.0.get(id) == Some(&rules) {
                continue;
            }
            if rules.0.is_empty() {
                prefs.remove(BINDING);
                changed = true;
            } else if let Some(updated) = hash(&rules)
                && *id != updated
            {
                self.0.insert(updated.clone(), rules);
                *id = updated;
                changed = true;
            }
        }
        changed
    }
}

#[test]
fn scene_edits_rekey_both_stand_events_without_losing_other_actions() {
    use config::Item;
    let mut book = Book::default();
    let mut set = crate::product::Profiles::default();
    let mut scene = Item::empty(Kind::Chroma);
    scene.events = [
        Some(Action::Scene("Night".into())),
        Some(Action::Scene("Night".into())),
    ];
    let mut other = Item::empty(Kind::Macro);
    other.events[1] = Some(Action::Macro("Night".into(), [2; 32]));
    let mut add = |profile: &str, rules: Rules| {
        let id = hash(&rules).unwrap();
        set.preferences
            .entry(profile.into())
            .or_default()
            .insert(BINDING.into(), Preference::Choice(id.clone()));
        book.0.insert(id, rules);
    };
    add("Default", Rules(vec![scene.clone()]));
    add("Desk", Rules(vec![scene.clone()]));
    add("Home", Rules(vec![scene, other.clone()]));
    assert!(book.valid());
    let originals = book.clone();
    assert!(book.rewrite(&mut set, |e| retarget(e, "Night", Some("Blue"))));
    assert!(book.valid() && originals.0.keys().all(|id| book.0.contains_key(id)));
    book.prune(&set);
    assert!(!book.uses_scene("Night") && book.uses_scene("Blue") && book.valid());
    assert_eq!(book.0.len(), 2);
    assert!(book.rewrite(&mut set, |e| retarget(e, "Blue", None)));
    book.prune(&set);
    assert!(book.valid() && !book.uses_scene("Blue"));
    assert_eq!(book.0.len(), 1);
    assert!(!set.preferences["Default"].contains_key(BINDING));
    assert!(!set.preferences["Desk"].contains_key(BINDING));
    let Preference::Choice(id) = &set.preferences["Home"][BINDING] else {
        panic!()
    };
    assert_eq!(book.0[id], Rules(vec![other]));
}
