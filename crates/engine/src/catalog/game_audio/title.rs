//! Original per-title curves only. A transferable copy has no target,
//! device selector, process path, playback grant or master volume.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Style {
    Immersive,
    Competitive,
}
impl Style {
    pub const ALL: [Self; 2] = [Self::Immersive, Self::Competitive];

    pub fn label(self) -> &'static str {
        match self {
            Self::Immersive => "Immersive",
            Self::Competitive => "Competitive",
        }
    }
}

#[derive(Default, Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Curves {
    pub name: String,
    pub immersive: [i8; 10],
    pub competitive: [i8; 10],
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Archive {
    format: String,
    curves: Curves,
}

impl Curves {
    pub const NAME_LIMIT: usize = 64;
    pub const TEXT_LIMIT: usize = 2048;
    const FORMAT: &'static str = "UnSynapsed.TitleEQ/1";

    pub fn bands_mut(&mut self, style: Style) -> &mut [i8; 10] {
        match style {
            Style::Immersive => &mut self.immersive,
            Style::Competitive => &mut self.competitive,
        }
    }
    pub fn valid(&self) -> bool {
        !self.name.is_empty() && self.name.trim() == self.name && self.name.chars().count() <= Self::NAME_LIMIT
            && !self.name.chars().any(|ch| ch.is_control() || matches!(ch, '/' | '\\' | ':' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
            && self.immersive.iter().chain(&self.competitive).all(|v| (-12..=12).contains(v))
    }

    pub fn export(&self) -> Option<String> {
        self.valid().then(|| {
            serde_json::to_string(&Archive {
                format: Self::FORMAT.into(),
                curves: self.clone(),
            })
            .ok()
        })?
    }

    pub fn import(text: &str) -> Option<Self> {
        if text.len() > Self::TEXT_LIMIT {
            return None;
        }
        let archive: Archive = serde_json::from_str(text).ok()?;
        (archive.format == Self::FORMAT && archive.curves.valid()).then_some(archive.curves)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn round_trip_keeps_distinct_bands_and_rejects_extras_or_invalid_values() {
        let mut pair = Curves {
            name: "Finals".into(),
            immersive: [12; 10],
            competitive: [-12; 10],
        };
        pair.bands_mut(Style::Immersive)[0] = 3;
        let json = pair.export().unwrap();
        assert_eq!(Curves::import(&json), Some(pair.clone()));
        for broken in [
            json.replace("EQ/1", "EQ/2"),
            json.replace("12", "13"),
            json.replace("-12", "-13"),
            json.replace("3,12,", "3,"),
            json.replace("3,12,", "3,0,12,"),
            json.replace("3,12,", "3.1,12,"),
            json.replacen('{', r#"{"start":true,"#, 1),
            json.replace(r#""name":"#, r#""pid":1328,"name":"#),
            json.replace(r#""name":"#, r#""name":"Extras","name":"#),
            format!("{json}{}", " ".repeat(Curves::TEXT_LIMIT)),
        ] {
            assert!(Curves::import(&broken).is_none(), "{broken}");
        }
        for name in [
            "",
            " leading",
            "trailing ",
            r"C:\Programs\Game",
            "a/b",
            "a\n",
            "\u{202e}bad",
            &"a".repeat(65),
        ] {
            pair.name = name.into();
            assert!(pair.export().is_none(), "{name:?}");
        }
    }
}
