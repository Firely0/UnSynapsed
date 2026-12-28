use super::*;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::ui) struct Block {
    name: String,
    pub(super) body: String,
}
impl Block {
    pub(super) fn valid(&self) -> bool {
        !self.name.trim().is_empty()
            && self.name.chars().count() <= 48
            && !self.name.chars().any(char::is_control)
            && !self.body.is_empty()
            && self.body.chars().count() <= 4096
            && !self.body.contains('\0')
    }
    pub(super) fn label(&self) -> String {
        if self.name.is_empty() {
            tr("Text Function").into()
        } else {
            trf!("Text · {0}", self.name)
        }
    }
    pub(super) fn paste(
        &self,
        owner: &mut Option<arboard::Clipboard>,
        expected: Option<&playback::Target>,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(self.valid(), "Review this text block in App Shortcuts.");
        playback::paste(&self.body, owner, expected)
    }
    pub(super) fn editor(&mut self, ui: &mut Ui) {
        let width = ui.available_width().clamp(100., 470.);
        ui.add(
            TextEdit::singleline(&mut self.name)
                .char_limit(48)
                .desired_width(width)
                .hint_text(tr("Name this text block")),
        );
        characters::field(ui, &mut self.body, characters::Limit::Block, width);
        caption(
            ui,
            tr(
                "Each press replaces the clipboard and pastes into the active application. Text is stored in local settings. Avoid passwords and secrets.",
            ),
        );
    }
    pub(super) fn allowed(&self, key: Chord, links: &[Link]) -> bool {
        key.valid()
            && key.mods == 0
            && self.valid()
            && !links
                .iter()
                .any(|l| l.enabled && l.chord == playback::PASTE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_text_shortcut_cannot_install_over_the_paste_chord() {
        let text = Block {
            name: "Reply".into(),
            body: "Привіт!\nこんにちは".into(),
        };
        assert!(text.valid());
        let mut link = Link {
            chord: Chord {
                usage: 104,
                mods: 0,
            },
            enabled: true,
            action: Destination::Text(text),
        };
        let paste = Link {
            chord: playback::PASTE,
            enabled: true,
            action: Destination::Cycle {
                model: WIRED,
                backward: false,
            },
        };
        assert!(Link::valid(std::slice::from_ref(&link)));
        assert!(!Link::valid(&[link.clone(), paste]));
        link.chord.mods = 1;
        assert!(!Link::valid(&[link]));
    }
}
