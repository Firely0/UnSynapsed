//! Local-only file selection shared by shortcut, game and artwork editors.
use super::*;
use std::{
    path::{Path, PathBuf},
    sync::mpsc,
};

#[cfg(windows)]
mod dialog;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Program,
    Launch,
    Cover,
    Emote,
    Display,
    Report,
    Running,
    Profiles,
    Lighting,
    Animation,
    Backup,
    LegacyProfiles,
    Macros,
    Folder,
    /// Resolve symlinks to match the observed executable path.
    ApplicationFolder,
}
impl Kind {
    fn is_folder(self) -> bool {
        matches!(self, Self::Folder | Self::ApplicationFolder)
    }

    fn title(self) -> &'static str {
        match self {
            Self::Program | Self::Launch => tr("Choose an application"),
            Self::Cover => tr("Choose cover artwork"),
            Self::Display | Self::Emote => tr("Choose an image"),
            Self::Report => tr("Open calibration report"),
            Self::Profiles | Self::LegacyProfiles => tr("Open a profile"),
            Self::Animation => tr("Open a Chroma animation"),
            Self::Lighting => tr("Open lighting effects"),
            Self::Backup => tr("Preview restore"),
            Self::Macros => tr("Open a macro file"),
            Self::Folder | Self::ApplicationFolder => tr("Choose a folder"),
            Self::Running => tr("Running programs"),
        }
    }

    fn extensions(self) -> &'static [&'static str] {
        match self {
            Self::Report => &["csv"],
            Self::Display => &["jpg", "jpeg", "png", "bmp"],
            Self::Emote => &["png", "gif"],
            Self::Cover => &["jpg", "jpeg", "png"],
            #[cfg(windows)]
            Self::Program => &["exe"],
            #[cfg(windows)]
            Self::Launch => &["exe", "lnk"],
            #[cfg(not(windows))]
            Self::Program | Self::Launch => &[],
            Self::Profiles => &["synapse4", "unsynapsed"],
            Self::Animation => &["chroma"],
            Self::Lighting => &["ChromaEffects", "unsynapsed-lighting"],
            Self::Backup => &[crate::profile_file::backup::EXTENSION],
            Self::LegacyProfiles => &["razersynapse", "synapse3", "xml"],
            Self::Macros => crate::synapse::sources::EXTENSIONS,
            Self::Folder | Self::ApplicationFolder | Self::Running => &[],
        }
    }

    pub fn accepts(self, path: &Path) -> bool {
        let types = self.extensions();
        !self.is_folder()
            && (types.is_empty()
                || path
                    .extension()
                    .is_some_and(|ext| types.iter().any(|kind| ext.eq_ignore_ascii_case(kind))))
    }

    fn folder(self, origin: Option<&Path>) -> Option<PathBuf> {
        if let Some(path) = origin.filter(|p| local(p)) {
            // On macOS a selected .app is a directory on disk but a file
            // to the open panel. Reopen its parent like any other program.
            let app = cfg!(target_os = "macos")
                && path
                    .extension()
                    .is_some_and(|s| s.eq_ignore_ascii_case("app"));
            if !app && path.is_dir() {
                return Some(path.to_owned());
            }
            if let Some(dir) = path.parent().filter(|p| p.is_dir()) {
                return Some(dir.to_owned());
            }
        }
        let dirs = directories::UserDirs::new()?;
        let start = match self {
            Self::Cover | Self::Emote | Self::Display => dirs.picture_dir(),
            Self::Program | Self::Launch => {
                #[cfg(target_os = "macos")]
                return Some(PathBuf::from("/Applications"));
                #[cfg(not(target_os = "macos"))]
                return None;
            }
            _ => dirs.download_dir(),
        };
        start.filter(|p| local(p) && p.is_dir()).map(Path::to_owned)
    }
}

#[cfg(not(windows))]
fn pick(mode: Kind, start: Option<PathBuf>) -> anyhow::Result<Option<PathBuf>> {
    let mut dialog = rfd::FileDialog::new().set_title(mode.title());
    if let Some(dir) = start {
        dialog = dialog.set_directory(dir);
    }
    Ok(if mode.is_folder() {
        dialog.pick_folder()
    } else {
        if !mode.extensions().is_empty() {
            dialog = dialog.add_filter(mode.title(), mode.extensions());
        }
        dialog.pick_file()
    })
}

type Selection = anyhow::Result<Option<PathBuf>>;

fn validate(mode: Kind, selected: Option<PathBuf>) -> Selection {
    let Some(path) = selected else {
        return Ok(None);
    };
    anyhow::ensure!(local(&path), "Choose an item on a local drive.");
    anyhow::ensure!(
        path.to_str().is_some(),
        "The selected path contains unsupported characters."
    );
    if mode.is_folder() {
        anyhow::ensure!(path.is_dir(), "Choose an existing folder.");
        if mode == Kind::ApplicationFolder {
            // This runs on the picker thread. Leave paths chosen for other
            // purposes, including import and export, exactly as selected.
            return Ok(Some(path.canonicalize()?));
        }
    } else {
        anyhow::ensure!(mode.accepts(&path), "Unsupported file type.");
        let bundle = cfg!(target_os = "macos")
            && matches!(mode, Kind::Program | Kind::Launch)
            && path
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("app"))
            && path.is_dir();
        anyhow::ensure!(bundle || path.is_file(), "Choose an existing file.");
    }
    Ok(Some(path))
}

#[derive(Default)]
pub(super) enum Browser {
    #[default]
    Closed,
    Native(Kind, mpsc::Receiver<Selection>),
    Running {
        files: Vec<String>,
        query: String,
    },
    Error(Kind, String),
}

/// Paths copied from a file manager can include surrounding quotes.
pub(super) fn input_path(text: &str) -> &Path {
    // Native pickers return the exact absolute path. On Unix, trailing
    // spaces and double quotes are legal filename characters. Stripping
    // either could send an export to another existing folder.
    let exact = Path::new(text);
    if exact.is_absolute() {
        return exact;
    }
    let pasted = text.trim();
    Path::new(
        pasted
            .strip_prefix('"')
            .and_then(|p| p.strip_suffix('"'))
            .unwrap_or(pasted),
    )
}

impl Browser {
    pub fn path_row(&mut self, ui: &mut Ui, text: &mut String, mode: Kind, hint: &str) -> bool {
        let label = if self.kind().is_some() {
            tr("Cancel")
        } else {
            tr("Browse…")
        };
        // Reserve the translated button's real width. When the hint and
        // button cannot fit together, wrap the button below the editor.
        let measure = |s: &str, style: TextStyle| {
            ui.painter()
                .layout_no_wrap(s.into(), style.resolve(ui.style()), INK)
                .size()
                .x
                .ceil()
        };
        let reserve = measure(label, TextStyle::Button)
            + 2. * ui.spacing().button_padding.x
            + ui.spacing().item_spacing.x
            + 2.;
        let width = ui.available_width() - reserve;
        let width = if width >= (measure(tr(hint), TextStyle::Body) + 14.).max(80.) {
            width
        } else {
            ui.available_width()
        };
        let changed = ui
            .horizontal_wrapped(|ui| {
                let changed = path_field(ui, text, hint, width).changed();
                if command(ui, label).clicked() {
                    self.toggle(mode, Some(input_path(text)));
                }
                changed
            })
            .inner;
        self.update_path(ui, text, changed)
    }

    pub fn import_row(&mut self, ui: &mut Ui, text: &mut String) -> bool {
        self.source_row(
            ui,
            text,
            &[
                (Kind::Macros, tr("Choose file…")),
                (Kind::Folder, tr("Choose folder…")),
            ],
        )
    }

    pub fn setup_row(&mut self, ui: &mut Ui, text: &mut String) -> bool {
        self.source_row(
            ui,
            text,
            &[
                (Kind::Profiles, tr("Open a profile")),
                (Kind::Macros, tr("Open a macro file")),
                (Kind::Folder, tr("Choose folder…")),
            ],
        )
    }

    fn source_row(&mut self, ui: &mut Ui, text: &mut String, choices: &[(Kind, &str)]) -> bool {
        let changed =
            path_field(ui, text, tr("Local file or folder"), ui.available_width()).changed();
        ui.horizontal_wrapped(|ui| {
            for &(mode, label) in choices {
                if command(
                    ui,
                    if self.kind() == Some(mode) {
                        tr("Cancel")
                    } else {
                        label
                    },
                )
                .clicked()
                {
                    self.toggle(mode, Some(input_path(text)));
                }
            }
        });
        self.update_path(ui, text, changed)
    }

    fn update_path(&mut self, ui: &mut Ui, text: &mut String, edited: bool) -> bool {
        if edited {
            self.close();
            return true;
        }
        match self.show(ui) {
            Some(path) => {
                *text = path.display().to_string();
                true
            }
            None => false,
        }
    }

    pub fn kind(&self) -> Option<Kind> {
        match self {
            Self::Closed => None,
            Self::Native(kind, _) | Self::Error(kind, _) => Some(*kind),
            Self::Running { .. } => Some(Kind::Running),
        }
    }
    pub fn close(&mut self) {
        // Dropping the receiver also invalidates a late result when this
        // editor closes, a different target is dropped, or a new picker opens.
        *self = Self::Closed;
    }
    pub fn toggle(&mut self, mode: Kind, origin: Option<&Path>) {
        if self.kind() == Some(mode) {
            self.close();
        } else if mode == Kind::Running {
            self.running();
        } else {
            self.open(mode, origin.map(Path::to_owned));
        }
    }
    pub fn programs_in(&mut self, folder: PathBuf) {
        self.open(Kind::Program, Some(folder));
    }
    fn open(&mut self, mode: Kind, origin: Option<PathBuf>) {
        // The dialog may remain open while devices update or the user plays.
        // Keep the UI, device worker and global shortcuts responsive.
        #[cfg(windows)]
        let owner = dialog::owner();
        let language = Language::current();
        let (tx, rx) = mpsc::channel();
        *self = match std::thread::Builder::new()
            .name("file-dialog".into())
            .spawn(move || {
                language.activate();
                let start = mode.folder(origin.as_deref());
                #[cfg(windows)]
                let result = dialog::pick(mode, start, owner);
                #[cfg(not(windows))]
                let result = pick(mode, start);
                let _ = tx.send(result.and_then(|selected| validate(mode, selected)));
            }) {
            Ok(_) => Self::Native(mode, rx),
            Err(e) => Self::Error(mode, e.to_string()),
        };
    }

    fn running(&mut self) {
        *self = match crate::games::running_programs() {
            Ok(files) => Self::Running {
                files,
                query: String::new(),
            },
            Err(e) => Self::Error(Kind::Running, e.to_string()),
        };
    }

    pub fn show(&mut self, ui: &mut Ui) -> Option<PathBuf> {
        match self {
            Self::Closed => None,
            Self::Native(kind, rx) => {
                let result = match rx.try_recv() {
                    Ok(result) => result,
                    Err(mpsc::TryRecvError::Empty) => {
                        ui.ctx().request_repaint_after(Duration::from_millis(100));
                        return None;
                    }
                    Err(mpsc::TryRecvError::Disconnected) => {
                        Err(anyhow::anyhow!("The file dialog closed unexpectedly."))
                    }
                };
                match result {
                    Ok(path) => {
                        self.close();
                        path
                    }
                    Err(error) => {
                        *self = Self::Error(*kind, error.to_string());
                        ui.ctx().request_repaint();
                        None
                    }
                }
            }
            Self::Error(_, message) => {
                ui.colored_label(Color32::LIGHT_RED, notice(message));
                None
            }
            Self::Running { files, query } => {
                if small(ui, tr("Refresh list")).clicked() {
                    self.running();
                    return None;
                }
                ui.add(
                    TextEdit::singleline(query)
                        .hint_text(tr("Search running programs"))
                        .desired_width(ui.available_width()),
                );
                let query = query.to_lowercase();
                let rows: Vec<_> = files
                    .iter()
                    .filter(|s| s.to_lowercase().contains(&query))
                    .collect();
                let mut pick = None;
                ScrollArea::vertical()
                    .id_salt("running-programs")
                    .max_height(144.)
                    .show_rows(ui, 22., rows.len(), |ui, range| {
                        for i in range {
                            let name = rows[i];
                            if ui
                                .add_sized(
                                    [ui.available_width(), 22.],
                                    Button::selectable(false, name.as_str()).truncate(),
                                )
                                .on_hover_text(name)
                                .clicked()
                            {
                                pick = Some(PathBuf::from(name));
                            }
                        }
                    });
                if pick.is_some() {
                    self.close();
                }
                pick
            }
        }
    }
}

pub(super) use crate::storage::local;

/// Always expose the destination end of long paths. Clicking returns to the
/// unabridged editable path, including when the whole path is pasted.
pub(super) fn path_field(ui: &mut Ui, value: &mut String, hint: &str, width: f32) -> Response {
    let id = ui.make_persistent_id(("file-path", hint));
    let font = TextStyle::Body.resolve(ui.style());
    let fits = |s: &str| {
        ui.painter()
            .layout_no_wrap(s.into(), font.clone(), INK)
            .size()
            .x
            + 14.
            <= width
    };
    if value.is_empty() || ui.memory(|m| m.has_focus(id)) || fits(value) {
        return ui.add(
            TextEdit::singleline(value)
                .id(id)
                .hint_text(tr(hint))
                .desired_width(width),
        );
    }
    let suffix = abbreviate(value, fits);
    // Keep one real editor in the keyboard focus order, even when abbreviated.
    let response = ui.add(
        TextEdit::singleline(value)
            .id(id)
            .text_color(Color32::TRANSPARENT)
            .desired_width(width),
    );
    ui.painter()
        .with_clip_rect(response.rect.intersect(ui.clip_rect()))
        .text(
            response.rect.left_center() + vec2(5., 0.),
            Align2::LEFT_CENTER,
            suffix,
            font,
            INK,
        );
    if response.gained_focus() {
        let mut state = TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
        state
            .cursor
            .set_char_range(Some(text::CCursorRange::one(text::CCursor::new(
                value.chars().count(),
            ))));
        state.store(ui.ctx(), id);
        ui.ctx().request_repaint();
    }
    response.on_hover_text(&*value)
}
fn abbreviate(s: &str, fits: impl Fn(&str) -> bool) -> String {
    let mut lo = 0;
    let mut hi = s.len();
    while lo < hi {
        let mid = (lo + hi) / 2;
        if fits(&format!("…{}", &s[s.ceil_char_boundary(mid)..])) {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    format!("…{}", &s[s.ceil_char_boundary(lo)..])
}

#[cfg(test)]
#[test]
fn abbreviated_path_keeps_unicode_name_and_extension() {
    let path = "C:/Some exceptionally long folder/子目录/⚙.unsynapsed";
    let short = abbreviate(path, |v| v.chars().count() <= 16);
    assert!(
        short.starts_with('…') && short.ends_with("⚙.unsynapsed") && short.chars().count() <= 16
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_translated_picker_button_fits_beside_or_below_the_path() {
        for &lang in Language::ALL {
            lang.activate();
            let ctx = Context::default();
            configure(&ctx);
            let (_keep, rx) = mpsc::channel();
            for (mut browser, label) in [
                (Browser::Closed, tr("Browse…")),
                (Browser::Native(Kind::Folder, rx), tr("Cancel")),
            ] {
                for w in [225., 380., 560.] {
                    let rect = Rect::from_min_size(Pos2::ZERO, vec2(w, 150.));
                    let frame = offscreen_frame(
                        &ctx,
                        RawInput {
                            screen_rect: Some(rect),
                            ..Default::default()
                        },
                        |ui| {
                            browser.path_row(
                                ui,
                                &mut String::new(),
                                Kind::Folder,
                                tr("Choose a folder"),
                            );
                        },
                    );
                    assert!(frame.shapes.iter().any(|s|matches!(&s.shape,Shape::Text(t) if t.galley.text()==label && !t.galley.elided && t.visual_bounding_rect().right()<=w+1.)),"{lang:?} {w} {label}");
                }
            }
        }
    }

    #[test]
    fn picked_files_remain_local_and_match_the_requested_format() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path();
        assert_eq!(
            validate(Kind::Folder, Some(dir.into()))?.as_deref(),
            Some(dir)
        );
        assert!(validate(Kind::Folder, Some("relative".into())).is_err());
        let resolved = validate(Kind::ApplicationFolder, Some(dir.into()))?.unwrap();
        assert_eq!(resolved, dir.canonicalize()?);
        assert!(crate::foreground::gaming::folder_entry(&resolved).is_some());
        assert!(validate(Kind::ApplicationFolder, Some("relative".into())).is_err());
        assert!(!Kind::ApplicationFolder.accepts(dir));
        assert!(validate(Kind::Program, Some(dir.into())).is_err());
        for (kind, name) in [
            (Kind::Cover, "Cover.JPG"),
            (Kind::Emote, "Animated.gif"),
            (Kind::Display, "Image.bmp"),
            (Kind::Report, "Results.csv"),
            (Kind::Profiles, "Profile.synapse4"),
            (Kind::Profiles, "Profile.unsynapsed"),
            (Kind::Lighting, "Show.ChromaEffects"),
            (Kind::Lighting, "Show.unsynapsed-lighting"),
            (Kind::Macros, "Keyboard.XML"),
            (Kind::LegacyProfiles, "Workspace.RazerSynapse"),
            (Kind::LegacyProfiles, "Settings.synapse3"),
            (Kind::LegacyProfiles, "Profile.XML"),
            (Kind::Macros, "Library.json"),
            (Kind::Program, "a game.exe"),
        ] {
            let path = dir.join(name);
            assert!(validate(kind, Some(path.clone())).is_err());
            std::fs::write(&path, [])?;
            assert_eq!(kind.folder(Some(&path)).as_deref(), Some(dir));
            assert!(validate(Kind::Folder, Some(path.clone())).is_err());
            assert_eq!(validate(kind, Some(path.clone()))?, Some(path));
        }
        assert!(validate(Kind::Cover, Some(dir.join("Animated.gif"))).is_err());
        Ok(())
    }

    #[test]
    fn cancelling_or_replacing_a_picker_never_overwrites_the_previous_path() {
        let ctx = Context::default();
        let mut text = "keep.xml".to_string();
        let (tx, rx) = mpsc::channel();
        let mut picker = Browser::Native(Kind::Macros, rx);
        tx.send(Ok(None)).unwrap();
        let _ = offscreen_frame(&ctx, Default::default(), |ui| {
            assert!(!picker.import_row(ui, &mut text));
        });
        assert_eq!(text, "keep.xml");
        assert!(picker.kind().is_none());

        let (tx, rx) = mpsc::channel();
        let mut picker = Browser::Native(Kind::Profiles, rx);
        picker.close();
        assert!(tx.send(Ok(Some("late.unsynapsed".into()))).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn selected_paths_keep_trailing_spaces_and_quotes() {
        for selected in ["/tmp/My folder ", "/tmp/Path\"", "/tmp/A\\B"] {
            assert_eq!(input_path(selected).as_os_str(), selected);
            assert_eq!(
                input_path(&format!("  \"{selected}\" ")).as_os_str(),
                selected
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn executable_filter_is_drive_independent_and_only_launch_accepts_shortcuts() {
        let file = input_path(r#""D:\Games\My Game\game.EXE""#);
        let link = Path::new(r"F:\Programs\App.LNK");
        assert!(Kind::Program.accepts(file) && Kind::Launch.accepts(file));
        assert!(Kind::Launch.accepts(link) && !Kind::Program.accepts(link));
        assert!(!Kind::Launch.accepts(Path::new(r"D:\script.cmd")));
        assert!(validate(Kind::Launch, Some(r"\\server\share\app.exe".into())).is_err());
    }
}
