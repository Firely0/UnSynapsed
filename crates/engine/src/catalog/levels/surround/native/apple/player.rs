//! The explicit picker only considers clients currently playing to the
//! chosen device. Never enumerate launched apps, obtain executable paths
//! or use a name, bundle or PID as authority to follow a replacement.
//! <https://developer.apple.com/documentation/coreaudio/audiohardwareprocess>
//! <https://developer.apple.com/documentation/appkit/nsrunningapplication/processidentifier>
//! <https://developer.apple.com/documentation/coreaudio/catapdescription/init(processes:deviceuid:stream:)>
use super::*;
use objc2::rc::{Retained, autoreleasepool};
use objc2_app_kit::{NSApplicationActivationPolicy, NSRunningApplication};
use std::collections::BTreeMap;

const UNSUPPORTED: &str =
    "Choose a physical playback source with one supported 2 to 8 channel stream.";
pub(super) const CHANGED: &str =
    "The selected app or its audio output changed. Find playing apps again.";

pub(super) fn physical(transport: u32) -> bool {
    matches!(
        transport,
        hal::kAudioDeviceTransportTypeBuiltIn
            | hal::kAudioDeviceTransportTypeUSB
            | hal::kAudioDeviceTransportTypeThunderbolt
            | hal::kAudioDeviceTransportTypeHDMI
            | hal::kAudioDeviceTransportTypeDisplayPort
            | hal::kAudioDeviceTransportTypePCI
            | hal::kAudioDeviceTransportTypeFireWire
    )
}

fn eligible(transport: u32, outputs: &[u32], selected: &Source) -> bool {
    physical(transport)
        && selected.input.is_tap()
        && selected.output != 0
        && outputs == [selected.output]
        && selected.purpose == Purpose::Player
        && usize::from(selected.map.channels()) == selected.map.stride
}

pub(super) fn inspect(id: &str) -> Result<Source> {
    let s = source(id, Purpose::Player)?;
    let outputs = words(s.device, hal::kAudioDevicePropertyStreams, OUTPUT).context(CHANGED)?;
    // SAFETY: DeviceTransportType returns a UInt32.
    let transport = unsafe { property::<u32>(s.device, hal::kAudioDevicePropertyTransportType) };
    ensure!(
        eligible(transport.context(CHANGED)?, &outputs, &s),
        UNSUPPORTED
    );
    Ok(s)
}

pub(in crate::catalog::levels::surround) fn player_source(id: &str) -> bool {
    inspect(id).is_ok()
}

fn application(pid: i32) -> Option<Retained<NSRunningApplication>> {
    if pid <= 0 || pid as u32 == std::process::id() {
        return None;
    }
    let app = NSRunningApplication::runningApplicationWithProcessIdentifier(pid)?;
    (app.processIdentifier() == pid
        && !app.isTerminated()
        && app.activationPolicy() == NSApplicationActivationPolicy::Regular)
        .then_some(app)
}

fn label(text: &str) -> Option<String> {
    let text = text.trim();
    (!text.is_empty() && text.chars().count() <= 96
        && !text.chars().any(|c| c.is_control() ||
        matches!(c,'/' | '\\' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')))
        .then(||text.to_owned())
}

fn same_instance<T: PartialEq>(
    chosen: &T,
    current: Option<&T>,
    object: u32,
    live: Option<(u32, direct::Activity)>,
) -> Option<direct::Activity> {
    let (id, state) = live?;
    (object != 0 && current == Some(chosen) && id == object).then_some(state)
}

/// One live incarnation. No persistence, path, automatic rediscovery
/// or fallback to a different process with the same display name.
#[derive(Clone, PartialEq, Eq)]
pub struct Player {
    name: String,
    id: String,
    source: Source,
    app: Retained<NSRunningApplication>,
    object: u32,
}

impl Player {
    pub fn name(&self) -> &str {
        &self.name
    }

    fn resolve(id: &str, source: &Source, object: u32) -> Option<Self> {
        // SAFETY: ProcessPropertyPID returns a single pid_t.
        let pid = unsafe { property::<i32>(object, hal::kAudioProcessPropertyPID) }?;
        if direct::process(pid, source.device, true) != Some((object, direct::Activity::Playing)) {
            return None;
        }
        let app = application(pid)?;
        let name = label(&app.localizedName()?.to_string())?;
        Some(Self {
            name,
            id: id.to_owned(),
            source: source.clone(),
            app,
            object,
        })
    }

    pub(super) fn verify(&self, id: &str, selected: &Source) -> Result<u32> {
        let (object, state) = self.status(id, selected)?;
        ensure!(state == direct::Activity::Playing, CHANGED);
        Ok(object)
    }

    pub(super) fn status(&self, id: &str, selected: &Source) -> Result<(u32, direct::Activity)> {
        ensure!(id == self.id && selected == &self.source, CHANGED);
        let pid = self.app.processIdentifier();
        // NSRunningApplication equality checks the instance, including
        // when a PID is reused. Check the HAL object independently,
        // even when the player temporarily stops rendering.
        let live = direct::process(pid, selected.device, true);
        let state = same_instance(&*self.app, application(pid).as_deref(), self.object, live)
            .context(CHANGED)?;
        ensure!(!self.app.isTerminated(), CHANGED);
        Ok((self.object, state))
    }
}

fn unique<T>(entries: impl Iterator<Item = (String, T)>) -> Vec<T> {
    let mut names = BTreeMap::new();
    for (name, item) in entries {
        names
            .entry(name.to_lowercase())
            .and_modify(|slot| *slot = None)
            .or_insert(Some(item));
    }
    names.into_values().flatten().collect()
}

pub(in crate::catalog::levels::surround) fn players(id: &str) -> Result<Vec<Player>> {
    let selected = inspect(id)?;
    let objects = words(
        hal::kAudioObjectSystemObject as u32,
        hal::kAudioHardwarePropertyProcessObjectList,
        GLOBAL,
    )
    .context(CHANGED)?;
    ensure!(objects.len() <= 1024, CHANGED);
    Ok(unique(objects.into_iter().filter_map(|object| {
        let item = autoreleasepool(|_| Player::resolve(id, &selected, object))?;
        Some((item.name.clone(), item))
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hal_object_alone_cannot_authorize_a_relaunched_player() {
        let original = ("Player", 123, 1);
        let relaunched = ("Player", 123, 2);
        for state in [direct::Activity::Playing, direct::Activity::Idle] {
            let live = Some((7, state));
            assert_eq!(
                same_instance(&original, Some(&original), 7, live),
                Some(state)
            );
            assert_eq!(same_instance(&original, Some(&relaunched), 7, live), None);
            assert_eq!(same_instance(&original, Some(&original), 8, live), None);
            assert_eq!(same_instance(&original, None, 7, live), None);
            assert_eq!(
                same_instance(&original, Some(&original), 0, Some((0, state))),
                None
            );
        }
        assert_eq!(same_instance(&original, Some(&original), 7, None), None);
    }

    #[test]
    fn include_only_sources_need_one_unambiguous_physical_output() {
        let mut selected = Source {
            purpose: Purpose::Player,
            device: 2,
            output: 9,
            input: Input::PlaybackTap,
            rate: 48000,
            map: Map::example(8),
        };
        let hdmi = hal::kAudioDeviceTransportTypeHDMI;
        assert!(!eligible(
            hal::kAudioDeviceTransportTypeAggregate,
            &[9],
            &selected
        ));
        assert!(!eligible(
            hal::kAudioDeviceTransportTypeVirtual,
            &[9],
            &selected
        ));
        assert!(!eligible(hdmi, &[9, 10], &selected));
        for n in (2..=8).chain([12]) {
            selected.map = Map::example(n);
            assert!(eligible(hdmi, &[9], &selected));
        }
        selected.purpose = Purpose::Legacy;
        assert!(!eligible(hdmi, &[9], &selected));
        selected.purpose = Purpose::Player;
        selected.input = Input::BlackHole(10);
        assert!(!eligible(hdmi, &[9], &selected));
    }

    #[test]
    fn reject_misleading_or_ambiguous_names_without_showing_process_ids() {
        for text in [
            "",
            "     ",
            "Player\nSystem",
            "\u{202e}Hidden",
            "A\u{200b}pp",
        ] {
            assert!(label(text).is_none());
        }
        assert!(label(&"x".repeat(97)).is_none());
        assert_eq!(label(" 音楽 ").as_deref(), Some("音楽"));
        let candidates = [
            ("Zulu", 1),
            ("Ambiguous", 2),
            ("Alpha", 3),
            ("ambiguous", 4),
            ("Ambiguous", 5),
        ];
        assert_eq!(
            unique(candidates.into_iter().map(|(name, n)| (name.to_owned(), n))),
            [3, 1]
        );
    }
}
