//! Presentation only. Device names, model and action IDs, user text and
//! storage keys never pass through a dictionary. Workers keep their original
//! diagnostics so the same CLI and support logs still work in every language.
use flate2::read::ZlibDecoder;
mod messages;
pub(crate) use messages::{input_caption, notice};
use std::{
    cell::Cell,
    collections::HashMap,
    fmt::{self, Write},
    io::Read,
    sync::OnceLock,
};

macro_rules! languages {
    ($($id:ident => ($code:literal, $name:literal, $flag:literal)),+ $(,)?) => {
        #[derive(Debug, Copy, Clone, Eq, PartialEq)]
        pub(crate) enum Language { $($id),+ }

        impl Language {
            pub(crate) const ALL: &[Self] = &[$(Self::$id),+];

            pub(crate) fn code(self) -> &'static str {
                match self { $(Self::$id => $code),+ }
            }
            pub(crate) fn name(self) -> &'static str {
                match self { $(Self::$id => $name),+ }
            }
            pub(crate) fn flag(self) -> &'static [u8] {
                match self { $(Self::$id => include_bytes!(concat!(
                    "../assets/languages/flags/", $flag, ".png"
                ))),+ }
            }
            fn rows(self) -> &'static [String] {
                match self { $(Self::$id => {
                    static ROWS: OnceLock<Vec<String>> = OnceLock::new();
                    ROWS.get_or_init(|| {
                        let data = include_bytes!(concat!(env!("OUT_DIR"), "/", $code, ".z"));
                        let mut text = String::new();
                        ZlibDecoder::new(&data[..]).read_to_string(&mut text).expect("bundled translations");
                        text.split('\0').map(str::to_owned).collect()
                    })
                }),+ }
            }
        }
    }
}

languages! {
    English => ("en", "English", "us"),
    French => ("fr", "Français", "fr"),
    Italian => ("it", "Italiano", "it"),
    German => ("de", "Deutsch", "de"),
    Spanish => ("es-ES", "Español (España)", "es"),
    Portuguese => ("pt-BR", "Português (Brasil)", "br"),
    Russian => ("ru", "Русский", "ru"),
    Polish => ("pl", "Polski", "pl"),
    Ukrainian => ("uk", "Українська", "ua"),
    Turkish => ("tr", "Türkçe", "tr"),
    Japanese => ("ja", "日本語", "jp"),
    Simplified => ("zh-CN", "简体中文", "cn"),
    Traditional => ("zh-TW", "繁體中文", "tw"),
    Korean => ("ko", "한국어", "kr"),
    Thai => ("th", "ภาษาไทย", "th"),
    Romanian => ("ro", "Română", "ro"),
}

// The window and its independent device editors share one UI thread. Send
// the chosen language explicitly to menus that run on another thread.
thread_local! {
    static CURRENT: Cell<Language> = const { Cell::new(Language::English) };
}

impl Language {
    pub(crate) fn current() -> Self {
        CURRENT.get()
    }
    pub(crate) fn activate(self) {
        CURRENT.set(self);
    }
    /// Format an alternate set of labels on this thread only. The selected
    /// language, settings and menus stay unchanged when the operation ends.
    pub(crate) fn labels<T>(self, render: impl FnOnce() -> T) -> T {
        struct Restore(Language);
        impl Drop for Restore {
            fn drop(&mut self) {
                self.0.activate();
            }
        }
        let _restore = Restore(CURRENT.replace(self));
        render()
    }
    pub(crate) fn from_code(code: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|l| l.code() == code)
    }
    pub(crate) fn detect() -> Self {
        Self::preferred(sys_locale::get_locales())
    }
    fn preferred(tags: impl IntoIterator<Item = impl AsRef<str>>) -> Self {
        tags.into_iter()
            .find_map(|tag| Self::matching(tag.as_ref()))
            .unwrap_or(Self::English)
    }
    fn matching(tag: &str) -> Option<Self> {
        let tag = tag.trim().split(['.', '@']).next()?.to_ascii_lowercase();
        let mut parts = tag.split(['-', '_']);
        let base = parts.next()?;
        if base == "zh" {
            let mut choice = Self::Simplified;
            for part in parts {
                match part {
                    "hans" | "chs" => return Some(Self::Simplified),
                    "hant" | "cht" => return Some(Self::Traditional),
                    "tw" | "hk" | "mo" => choice = Self::Traditional,
                    extension if extension.len() == 1 => break,
                    _ => {}
                }
            }
            return Some(choice);
        }
        Self::ALL
            .iter()
            .copied()
            .find(|language| language.code().split('-').next() == Some(base))
    }
    #[cfg(test)]
    pub(crate) fn characters(self) -> impl Iterator<Item = char> {
        self.name()
            .chars()
            .chain(self.rows().iter().flat_map(|row| row.chars()))
    }
    pub(crate) fn text(self, source: &str) -> &str {
        self.translation(source).unwrap_or(source)
    }
    fn translation(self, source: &str) -> Option<&'static str> {
        if self == Self::English {
            return None;
        }
        static KEYS: OnceLock<HashMap<&str, usize>> = OnceLock::new();
        let index = KEYS.get_or_init(|| {
            Self::English
                .rows()
                .iter()
                .enumerate()
                .map(|(n, key)| (key.as_str(), n))
                .collect()
        });
        index.get(source).map(|&n| self.rows()[n].as_str())
    }
}

pub(crate) fn tr(source: &str) -> &str {
    Language::current().text(source)
}

/// Normalize the search key only. Keep numbers, punctuation, product names
/// and non-Latin writing intact, including symbols such as + and /.
pub(crate) fn search_key(text: &str) -> String {
    let key = text.trim().to_lowercase();
    if key.is_ascii() {
        return key;
    }
    key.replace("i\u{307}", "i")
        .replace(['\u{a0}', '\u{202f}'], " ")
        .replace(['\u{2010}', '\u{2011}', '\u{2013}'], "-")
}

pub(crate) fn uppercase(text: &str) -> String {
    if Language::current() != Language::Turkish || !text.contains('i') {
        return text.to_uppercase();
    }
    // Uppercase Turkish words with dotted İ, but keep brand names and
    // key legends in mixed headings (e.g. “Windows cihazı”) intact.
    let mut result = String::with_capacity(text.len());
    let separator = |c: char| !c.is_alphabetic() && c != '-';
    for word in text.split_inclusive(separator) {
        let literal = matches!(
            word.trim_end_matches(separator),
            "Windows"
                | "Linux"
                | "Wi-Fi"
                | "Rapid"
                | "Trigger"
                | "Shift"
                | "Win"
                | "Hypershift"
                | "HyperShift"
                | "Switchblade"
                | "SmartSwitch"
                | "Studio"
                | "Bridge"
                | "Motion"
                | "Philips"
                | "HyperPolling"
                | "Wireless"
        );
        for ch in word.chars() {
            if ch == 'i' && !literal {
                result.push('İ');
            } else {
                result.extend(ch.to_uppercase());
            }
        }
    }
    result
}

// Positional placeholders allow different word orders. Write arguments
// directly to the result so braces in a profile name never become holes.
pub(crate) fn render(mut template: &str, args: &[impl fmt::Display]) -> String {
    let mut result = String::with_capacity(template.len());
    while let Some((before, hole)) = template.split_once('{') {
        let Some((n, after)) = hole.split_once('}') else {
            break;
        };
        let Some(arg) = n.parse::<usize>().ok().and_then(|n| args.get(n)) else {
            break;
        };
        result.push_str(before);
        let start = result.len();
        write!(result, "{arg}").unwrap();
        template = if Language::current() == Language::Korean {
            korean_particle(&mut result, start, after)
        } else {
            after
        };
    }
    result.push_str(template);
    result
}

// Korean particles follow the final sound of a name or number. For foreign
// names with unknown pronunciation leave the translator's paired form in place.
// Only consume template text. The argument itself may contain the same syntax.
fn korean_particle<'a>(result: &mut String, start: usize, after: &'a str) -> &'a str {
    let (consonant, rieul) = match result[start..].trim_end().chars().next_back() {
        Some(c @ '가'..='힣') => {
            let tail = (c as u32 - '가' as u32) % 28;
            (tail != 0, tail == 8)
        }
        Some('1' | '7' | '8') => (true, true),
        Some('0' | '3' | '6') => (true, false),
        Some('2' | '4' | '5' | '9') => (false, false),
        _ => return after,
    };
    let text = after.strip_prefix(['’', '”']).unwrap_or(after);
    let closing = &after[..after.len() - text.len()];
    for (pair, final_sound, vowel) in [
        ("을(를)", "을", "를"),
        ("이(가)", "이", "가"),
        ("은(는)", "은", "는"),
        ("과(와)", "과", "와"),
        ("으로(로)", if rieul { "로" } else { "으로" }, "로"),
    ] {
        if let Some(rest) = text.strip_prefix(pair) {
            result.push_str(closing);
            result.push_str(if consonant { final_sound } else { vowel });
            return rest;
        }
    }
    after
}

macro_rules! trf {
    ($pattern:literal, $($arg:expr),+ $(,)?) => {
        $crate::i18n::render($crate::i18n::tr($pattern), &[$(&$arg as &dyn std::fmt::Display),+])
    };
}
pub(crate) use trf;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locale_priority_region_script_and_fallback() {
        for (tags, want) in [
            (&["nl-NL", "fr_CA.UTF-8", "en"][..], Language::French),
            (&["es-MX"], Language::Spanish),
            (&["ro-RO"], Language::Romanian),
            (&["pt_PT@euro"], Language::Portuguese),
            (&["uk-UA"], Language::Ukrainian),
            (&["zh_CN"], Language::Simplified),
            (&["zh-Hans-TW"], Language::Simplified),
            (&["zh_Hant_CN"], Language::Traditional),
            (&["zh-HK"], Language::Traditional),
            (&["zh-MO"], Language::Traditional),
            (&["zh-CN-u-rg-twzzzz"], Language::Simplified),
            (&["en-GB", "de-DE"], Language::English),
            (&["ar", "C.UTF-8"], Language::English),
            (&[], Language::English),
        ] {
            assert_eq!(Language::preferred(tags), want);
        }
        for &language in Language::ALL {
            assert_eq!(Language::matching(language.code()), Some(language));
        }
    }

    #[test]
    fn turkish_headings_distinguish_native_words_and_trademarks() {
        Language::Turkish.activate();
        assert_eq!(
            uppercase("Windows cihazı · Wi-Fi ışıkları"),
            "WINDOWS CİHAZI · WI-FI IŞIKLARI"
        );
        assert_eq!(
            uppercase("Rapid Trigger ve Shift, Linux"),
            "RAPID TRIGGER VE SHIFT, LINUX"
        );
        assert_eq!(tr("HYPERPOLLING WIRELESS"), "HYPERPOLLING WIRELESS");
        assert_eq!(tr("HYPERSHIFT"), "HYPERSHIFT");
        assert_eq!(tr("ADD WIFI DEVICE"), "WI-FI CİHAZI EKLE");
        Language::English.activate();
    }

    #[test]
    fn korean_particles_follow_the_value_without_touching_names() {
        Language::Korean.activate();
        let label = "‘{0}’을(를) 슬롯 {1}으로(로)";
        assert_eq!(render(label, &["게임", "1"]), "‘게임’을 슬롯 1로");
        assert_eq!(render(label, &["마우스", "3"]), "‘마우스’를 슬롯 3으로");
        assert_eq!(
            render(label, &["Save {0}", "2"]),
            "‘Save {0}’을(를) 슬롯 2로"
        );
        assert_eq!(
            render("{0}이(가) {1}과(와) {2}은(는)", &["1", "2", "앱"]),
            "1이 2와 앱은"
        );
        assert_eq!(
            render("“{0}”으로(로)", &["을(를)키보드"]),
            "“을(를)키보드”로"
        );
        assert_eq!(render("{0}으로(로)", &["설정 파일"]), "설정 파일로");
        assert_eq!(render("게임{0}을(를)", &[""]), "게임을(를)");
        Language::English.activate();
    }

    #[test]
    fn arguments_are_opaque_even_when_they_look_like_ui_strings_or_slots() {
        assert_eq!(render("{1} {0}", &[&"Save", &"🖱 {0}"]), "🖱 {0} Save");
        assert_eq!(Language::French.text("Settings"), "Paramètres");
        assert_eq!(Language::Japanese.text("Settings"), "設定");
    }
}
