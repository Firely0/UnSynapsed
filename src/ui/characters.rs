//! Character names come from the Unicode database. Index only characters
//! included in the existing desktop fonts, and verify active font coverage
//! before presenting a character. Text selection offsets are scalar indices.
use super::*;
use std::{ops::Range, sync::LazyLock};

const GROUPS: &[&str] = &[
    "Faces", "Nature", "Food", "Activity", "Travel", "Objects", "Symbols", "Arrows", "Math",
    "Latin", "Greek", "Cyrillic", "Other",
];
struct Symbol {
    ch: char,
    code: &'static str,
    group: &'static str,
    name: &'static str,
}
static SYMBOLS: LazyLock<Vec<Symbol>> = LazyLock::new(|| {
    include_str!("../../assets/characters.tsv")
        .lines()
        .filter(|s| !s.starts_with('#'))
        .map(|row| {
            let [code, group, name] = row
                .split('\t')
                .collect::<Vec<_>>()
                .try_into()
                .expect("character data");
            let ch = char::from_u32(u32::from_str_radix(code, 16).unwrap()).unwrap();
            Symbol {
                ch,
                code,
                group,
                name,
            }
        })
        .collect()
});

#[derive(Clone, Default)]
struct Panel {
    frame: u64,
    opened: bool,
    query: String,
    category: usize,
    caret: Option<Range<usize>>,
    notice: bool,
    tool_error: Option<String>,
}

#[derive(Clone, Copy)]
pub(super) enum Limit {
    Macro,
    Block,
}
impl Limit {
    fn fits(self, text: &str) -> bool {
        match self {
            Self::Macro => text.encode_utf16().count() <= 250,
            Self::Block => text.chars().count() <= 4096,
        }
    }
}

fn insert(text: &mut String, range: Range<usize>, ch: char, limit: Limit) -> Option<usize> {
    let offset = |i| text.char_indices().nth(i).map_or(text.len(), |v| v.0);
    let start = offset(range.start);
    let end = offset(range.end);
    let mut next = text.clone();
    next.replace_range(start..end, &ch.to_string());
    if !limit.fits(&next) {
        return None;
    }
    let caret = text[..start].chars().count() + 1;
    *text = next;
    Some(caret)
}

fn matches(item: &Symbol, group: usize, query: &str) -> bool {
    if query.is_empty() {
        return item.group == GROUPS[group];
    }
    let code = query.trim_start_matches("u+");
    (!code.is_empty() && item.code.eq_ignore_ascii_case(code))
        || query.starts_with(item.ch)
        || query
            .split_whitespace()
            .all(|word| item.name.contains(word))
}

fn draw(ui: &mut Ui, state: &mut Panel, width: f32) -> Option<char> {
    ui.horizontal_wrapped(|ui| {
        ComboBox::from_id_salt("character-category")
            .selected_text(tr(GROUPS[state.category]))
            .width(107.)
            .show_ui(ui, |ui| {
                for (i, &g) in GROUPS.iter().enumerate() {
                    if ui.selectable_value(&mut state.category, i, tr(g)).clicked() {
                        state.query.clear();
                    }
                }
            });
        if small(ui, tr("Clear")).clicked() {
            state.query.clear();
        }
    });
    ui.add(
        TextEdit::singleline(&mut state.query)
            .hint_text(tr("Name or U+ code"))
            .desired_width(width)
            .char_limit(64),
    );
    let query = state.query.trim().to_lowercase();
    let font = FontId::proportional(19.);
    let entries = ui.fonts_mut(|fonts| {
        // has_glyph can reject an entire font when it also supplies the fallback character.
        let mut face = fonts.fonts.font(&font.family);
        let coverage = face.characters();
        SYMBOLS
            .iter()
            .filter(|s| matches(s, state.category, &query) && coverage.contains_key(&s.ch))
            .collect::<Vec<_>>()
    });
    if entries.is_empty() {
        caption(ui, tr("No matching characters"));
        return None;
    }
    let mut pick = None;
    let columns = ((width - 10.) / 30.).floor().max(2.) as usize;
    let rows = entries.len().div_ceil(columns);
    ScrollArea::vertical()
        .id_salt(("chars", state.category, &query))
        .max_height(132.)
        .max_width(width)
        .auto_shrink([false, true])
        .show_rows(ui, 30., rows, |ui, r| {
            ui.spacing_mut().item_spacing.x = 0.;
            for i in r {
                ui.horizontal(|ui| {
                    for item in entries.iter().skip(i * columns).take(columns) {
                        let (b, r) = ui.allocate_exact_size(vec2(30., 30.), Sense::click());
                        if r.hovered() {
                            ui.painter().rect_filled(b, 3, SELECTED);
                        }
                        ui.painter().text(
                            b.center(),
                            Align2::CENTER_CENTER,
                            item.ch,
                            font.clone(),
                            INK,
                        );
                        if r.on_hover_text(format!("{}   U+{}", item.name, item.code))
                            .on_hover_cursor(CursorIcon::PointingHand)
                            .clicked()
                        {
                            pick = Some(item.ch);
                        }
                    }
                });
            }
        });
    pick
}
pub(super) fn field(ui: &mut Ui, text: &mut String, limit: Limit, width: f32) {
    let id = ui.make_persistent_id("characters");
    let mut state = ui.data(|m| m.get_temp::<Panel>(id)).unwrap_or_default();
    let frame = ui.ctx().cumulative_frame_nr();
    if frame.saturating_sub(state.frame) > 1 {
        state = Panel::default();
    }
    state.frame = frame;
    let mut output = match limit {
        Limit::Macro => TextEdit::multiline(text)
            .desired_rows(5)
            .hint_text(tr("Enter Text")),
        Limit::Block => TextEdit::multiline(text)
            .desired_rows(4)
            .char_limit(4096)
            .hint_text(tr("Enter text to paste")),
    }
    .desired_width(width)
    .show(ui);
    // egui collapses its selection after focus leaves. Preserve the last
    // focused range through the click that opens the picker and its search.
    if output.response.has_focus() || output.response.changed() {
        state.caret = output.state.cursor.char_range().map(|r| {
            let v = r.as_sorted_char_range();
            v.start.0..v.end.0
        });
        state.notice = false;
    }
    ui.horizontal_wrapped(|ui| {
        let title = if state.opened {
            tr("Hide symbols")
        } else {
            tr("Emoji & symbols")
        };
        if small(ui, title).clicked() {
            state.opened = !state.opened;
            if state.opened
                && state.caret.is_none()
                && let Some(range) = output.state.cursor.char_range()
            {
                let v = range.as_sorted_char_range();
                state.caret = Some(v.start.0..v.end.0);
            }
        }
        static AVAILABLE: LazyLock<bool> =
            LazyLock::new(crate::launcher::properties::has_character_map);
        if *AVAILABLE {
            let name = if cfg!(target_os = "macos") {
                tr("Character Viewer")
            } else {
                tr("Character Map")
            };
            if small(ui, name)
                .on_hover_text(trf!("Launch {0}", name))
                .clicked()
            {
                output.response.request_focus();
                state.tool_error = crate::launcher::properties::open_character_map()
                    .err()
                    .map(|e| format!("{e}"));
            }
        }
        let n = match limit {
            Limit::Macro => format!("{} / 250", text.encode_utf16().count()),
            Limit::Block => format!("{} / 4096", text.chars().count()),
        };
        if limit.fits(text) {
            caption(ui, n);
        } else {
            ui.colored_label(Color32::LIGHT_RED, n);
        }
    });
    if let Some(problem) = &state.tool_error {
        caption(ui, notice(problem));
    }
    if state.opened {
        if let Some(ch) = draw(ui, &mut state, width) {
            let selection = state.caret.clone().unwrap_or_else(|| {
                let end = text.chars().count();
                end..end
            });
            if let Some(index) = insert(text, selection, ch, limit) {
                output
                    .state
                    .cursor
                    .set_char_range(Some(text::CCursorRange::one(text::CCursor::new(index))));
                output.state.store(ui.ctx(), output.response.id);
                output.response.request_focus();
                state.caret = Some(index..index);
                state.notice = false;
            } else {
                state.notice = true;
            }
        }
        if state.notice {
            caption(ui, tr("Select text to replace or make more room."));
        }
    }
    ui.data_mut(|m| m.insert_temp(id, state));
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn replacement_uses_scalar_caret_and_obeys_the_macro_utf16_limit() {
        let mut s = "a😀β".to_owned();
        assert_eq!(insert(&mut s, 1..2, '❤', Limit::Macro), Some(2));
        assert_eq!(s, "a❤β");
        let mut s = "x".repeat(249);
        assert_eq!(insert(&mut s, 249..249, '😄', Limit::Macro), None);
        assert_eq!(s.len(), 249);
        assert_eq!(insert(&mut s, 248..249, '😄', Limit::Macro), Some(249));
        assert_eq!(s.encode_utf16().count(), 250);
        assert_eq!(insert(&mut s, 249..249, 'λ', Limit::Block), Some(250));
    }
    #[test]
    fn categories_and_names_search_the_bundled_character_list() {
        assert!(
            SYMBOLS
                .iter()
                .all(|s| GROUPS.contains(&s.group) && !s.ch.is_control())
        );
        for pat in ["thumbs up", "u+1f44d", "👍"] {
            assert!(SYMBOLS.iter().any(|s| s.ch == '👍' && matches(s, 2, pat)));
        }
        assert!(SYMBOLS.windows(2).all(|pair| pair[0].ch < pair[1].ch));
    }
}
