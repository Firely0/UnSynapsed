//! The keyboard receives levels from an explicitly started desktop meter.
//! The receiver handles visualization in firmware. Both keep a title bitmap
//! in a shared flash slot, so background title changes need separate consent.
mod media;
use super::{HEIGHT, Picture, RECEIVER, supported};
use crate::catalog::levels::surround::spectrum::{Levels, Meter};
use anyhow::{Context, Result, ensure};
use media::Media;
pub(super) use media::Track;
pub type Paint = fn(u16, &str, usize) -> Result<Picture>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Settings {
    pub visualizer: bool,
    pub pattern: u8,
    pub media: bool,
    pub bottom: bool,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            visualizer: true,
            pattern: 0,
            media: false,
            bottom: false,
        }
    }
}
impl Settings {
    pub fn valid(self) -> bool {
        (self.visualizer || self.media) && self.pattern <= 2
    }
    pub(super) fn decode(packet: &[u8]) -> Result<Self> {
        let [5, v @ 0..=1, n @ 0..=2, m @ 0..=1, b @ 0..=1, ..] = packet else {
            anyhow::bail!("Unsupported Audio Meter response.")
        };
        Ok(Self {
            visualizer: *v != 0,
            pattern: *n,
            media: *m != 0,
            bottom: *b != 0,
        })
    }
    pub(super) fn params(self, pid: u16) -> Result<Vec<u8>> {
        ensure!(
            supported(pid) && self.valid(),
            "Choose media information or a visualizer."
        );
        let mut output = vec![
            5,
            u8::from(self.visualizer),
            self.pattern,
            u8::from(self.media),
            u8::from(self.bottom),
        ];
        if pid != RECEIVER {
            output.extend([0, 0]);
        }
        Ok(output)
    }
    pub fn height(self) -> u8 {
        HEIGHT as u8 - if self.media { 20 } else { 0 }
    }
    fn packet(self, levels: Levels) -> [u8; 33] {
        let mut values = [0; 33];
        values[0] = self.pattern;
        values[1..].copy_from_slice(&levels.bars(self.height()));
        values
    }
}
#[derive(Clone)]
pub struct Program {
    pub(super) pid: u16,
    pub(super) config: Settings,
    output: Option<Meter>,
    media: Option<Media>,
}
impl Program {
    /// Called only by the explicit preview action on the display page.
    pub fn new(pid: u16, config: Settings, paint: Paint) -> Result<Self> {
        config.params(pid)?;
        let height = if config.visualizer { 20 } else { HEIGHT };
        Ok(Self {
            pid,
            config,
            output: (config.visualizer && pid != RECEIVER)
                .then(Meter::start)
                .transpose()?,
            media: config
                .media
                .then(|| Media::start(pid, height, paint))
                .transpose()?,
        })
    }
    pub fn live(&self) -> bool {
        self.output.is_some() || self.media.is_some()
    }
    pub fn uses_meter(&self) -> bool {
        self.output.is_some()
    }
    pub(super) fn title(&self) -> Result<Option<Track>> {
        self.media
            .as_ref()
            .map(|m| m.current()?.context("Waiting for media information"))
            .transpose()
    }
    pub(super) fn levels(&self) -> Result<Option<[u8; 33]>> {
        self.output
            .as_ref()
            .map(|m| {
                Ok(self
                    .config
                    .packet(m.levels()?.context("Opening playback monitor")?))
            })
            .transpose()
    }
    /// While the default endpoint changes a running display may briefly
    /// have no fresh samples. Clear its bars without cancelling the session.
    pub(super) fn streaming_levels(&self) -> Result<Option<[u8; 33]>> {
        self.output
            .as_ref()
            .map(|m| Ok(self.config.packet(m.levels()?.unwrap_or_default())))
            .transpose()
    }
    pub fn preview(&self) -> Result<(Option<[u8; 33]>, Option<String>)> {
        Ok((self.levels()?, self.title()?.map(|v| v.text)))
    }
    pub fn confirmation(&self) -> String {
        let mut text = "Show Audio Meter on this display?".to_owned();
        if self.media.is_some() {
            text.push_str("\nUntil stopped, UnSynapsed will replace the shared track image in flash when the song changes. The last title and artist may remain visible after you exit.");
        }
        if self.uses_meter() {
            text.push_str(
                "\nThe visualizer follows the default playback device while UnSynapsed is running.",
            );
        }
        text
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn layouts_reserve_the_title_line_and_exclude_the_receiver_from_loopback() -> Result<()> {
        let mut s = Settings {
            media: true,
            pattern: 2,
            bottom: true,
            ..Default::default()
        };
        assert_eq!(s.params(691)?, [5, 1, 2, 1, 1, 0, 0]);
        assert_eq!(s.params(RECEIVER)?, [5, 1, 2, 1, 1]);
        assert_eq!(Settings::decode(&s.params(692)?)?, s);
        assert_eq!(s.height(), 44);
        assert_eq!(s.packet(Levels::default())[0], 2);
        s.media = false;
        assert_eq!(s.height(), 64);
        let p = Program::new(RECEIVER, s, |_, _, _| panic!("no media"))?;
        assert!(!p.live());
        assert_eq!(p.preview()?, (None, None));
        s.visualizer = false;
        assert!(s.params(691).is_err());
        assert!(Settings::decode(&[5, 1, 3, 1, 1]).is_err());
        assert!(Settings::decode(&[6, 1, 1, 1, 1]).is_err());
        Ok(())
    }
}
