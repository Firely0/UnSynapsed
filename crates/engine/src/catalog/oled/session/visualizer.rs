//! Media writes are separate from the volatile spectrum. Recheck the title
//! slot before each transfer, including after another controller took over.
use super::super::audio::{Program, Settings, Track};
use super::*;
use std::time::{Duration, Instant};
const TITLE: [u8; 2] = [7, 0];
type Id = [u8; 20];
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub(super) struct State {
    id: Id,
    config: Option<Settings>,
}
impl State {
    pub(super) fn read(port: &mut impl Port, pid: u16) -> Result<Self> {
        let config = if pid != RECEIVER {
            Some(Settings::decode(&port.control(130, 7, &[5])?)?)
        } else {
            None
        };
        Ok(Self {
            id: identifier_at(port, TITLE)?,
            config,
        })
    }
    pub(super) fn config(self) -> Option<Settings> {
        self.config
    }
    pub(super) fn matches(self, plan: &Program, id: Id) -> bool {
        self.id == id && self.config.is_none_or(|s| s == plan.config)
    }
}
fn image(
    port: &mut impl Port,
    pid: u16,
    plan: &Program,
    track: &Track,
    expected: Id,
    progress: &Progress,
) -> Result<Id> {
    ensure!(
        plan.pid == pid && plan.config.media,
        "Unexpected media image"
    );
    let height = if plan.config.visualizer {
        20
    } else {
        super::super::HEIGHT
    };
    let id = track.art.identifier();
    ensure!(
        identifier_at(port, TITLE)? == expected,
        "The media image changed outside UnSynapsed."
    );
    if id != expected {
        let upload = Upload::title(pid, height, &track.art)?;
        upload.send(|p| port.packet(p), |n| progress.step(n))?;
    }
    verify_at(port, TITLE, &track.art)?;
    Ok(id)
}
pub(super) fn install(
    port: &mut impl Port,
    pid: u16,
    plan: &Program,
    before: &View,
    progress: &Progress,
) -> Result<Id> {
    ensure!(
        plan.pid == pid && before.pid == pid,
        "The audio display changed."
    );
    let mut id = before.audio.context("Read the audio display first")?.id;
    let params = plan.config.params(pid)?;
    let levels = plan.levels()?;
    if let Some(track) = plan.title()? {
        id = image(port, pid, plan, &track, id, progress)?;
    }
    port.control(2, params.len() as u8, &params)?;
    activate(port, pid, 5)?;
    if let Some(packet) = levels {
        port.control(10, 33, &packet)?;
    }
    Ok(id)
}

pub(super) struct Stream {
    plan: Program,
    checked: State,
    pub(super) port: Option<Screen>,
    pub(super) next: Instant,
    check: Instant,
    last_write: Instant,
    previous: Option<[u8; 33]>,
}
impl Stream {
    pub(super) fn start(plan: Program, checked: State, port: Screen) -> Self {
        let now = Instant::now();
        Self {
            plan,
            checked,
            port: Some(port),
            next: now,
            check: now,
            last_write: now,
            previous: None,
        }
    }
    pub(super) fn tick(&mut self, now: Instant) -> Result<()> {
        if now < self.next {
            return Ok(());
        }
        let pid = self.plan.pid;
        let opened = self.port.is_none();
        if opened {
            self.port = Some(Screen::open(pid)?);
        }
        let port = self.port.as_mut().context("Display disconnected")?;
        let new_title = self.plan.title()?.filter(|t| {
            self.checked.id != t.art.identifier()
                && now.saturating_duration_since(t.since)
                    >= Duration::from_secs(if t.text.is_empty() { 12 } else { 2 })
                && now.saturating_duration_since(self.last_write) >= Duration::from_secs(10)
        });
        if opened || new_title.is_some() || now >= self.check {
            ensure!(
                current(port, pid)? == 5,
                "A different screen is now active."
            );
            if opened || new_title.is_some() {
                ensure!(
                    State::read(port, pid)? == self.checked,
                    "Audio display settings changed."
                );
            }
            self.check = now + Duration::from_secs(1);
        }
        if let Some(track) = new_title {
            self.checked.id = image(
                port,
                pid,
                &self.plan,
                &track,
                self.checked.id,
                &Progress::default(),
            )?;
            self.last_write = Instant::now();
        }
        let levels = self.plan.streaming_levels()?;
        if let Some(frame) = levels
            && (levels != self.previous || opened)
        {
            port.control(10, 33, &frame)?;
            self.previous = levels;
        }
        self.next = Instant::now()
            + if self.plan.uses_meter() {
                Duration::from_millis(40)
            } else {
                Duration::from_secs(1)
            };
        Ok(())
    }
}
