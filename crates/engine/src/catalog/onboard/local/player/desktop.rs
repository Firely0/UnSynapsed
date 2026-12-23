//! Explicit macro shortcuts only. Never turn a newly imported or modified
//! macro into a running shortcut merely because a library name matches.
use super::*;
use crate::{foreground, hotkeys::Chord};
use ring::digest::{SHA256, digest};

#[cfg(target_os = "linux")]
mod x11;

pub mod assignments;
pub mod controls;
mod guard;
pub use super::hold::held_chord;

pub(super) const SESSION_LIMIT: Duration = Duration::from_secs(120);

#[cfg(target_os = "linux")]
fn desktop_output(program: &Program) -> Result<x11::Desktop> {
    let mut output = x11::Desktop::open()?;
    if matches!(program, Program::Direct(Key::Mouse(6))) {
        output.prepare_button6()?;
    }
    Ok(output)
}

#[cfg(not(target_os = "linux"))]
fn desktop_output(p: &Program) -> Result<Option<output::Output>> {
    output::Output::open(p.pointer(), p.absolute()).map(Some)
}

/// Keyboard-only voices for dynamic strokes. Reuse shared modifier ownership
/// and the player's unconditional release on error, disconnect and shutdown.
pub fn key_voices(
    count: usize,
    _window: u64,
    _muted: &[u8],
) -> Result<impl FnMut(usize, &[u8]) -> Result<()> + use<>> {
    let desktop = desktop_output(&Program::Disabled)?;
    #[cfg(target_os = "linux")]
    let desktop = desktop.game(_window, _muted)?;
    let mut bank = Player::new(desktop, count);
    Ok(move |index: usize, keys: &[u8]| {
        ensure!(index < count, "Unknown dynamic action");
        bank.release(index)?;
        for &key in keys {
            bank.change(index, Key::Keyboard(key), true)?;
        }
        Ok(())
    })
}
/// Validate the actual timeline before it has a saved name or a shortcut.
pub fn check_draft(draft: &Sequence, library: &[Sequence]) -> Result<()> {
    draft.local_steps(library, validate_steps).map(drop)
}
fn program(name: &str, library: &[Sequence]) -> Result<Program> {
    Ok(Program::Macro(
        ActionKind::MacroRepeat,
        1,
        macro_steps(name, library)?,
    ))
}
fn revision_of(p: &Program) -> Result<[u8; 32]> {
    let Program::Macro(_, _, steps) = p else {
        bail!("Choose a macro.")
    };
    Ok(digest(&SHA256, &serde_json::to_vec(steps)?)
        .as_ref()
        .try_into()?)
}
pub fn revision(name: &str, library: &[Sequence]) -> Result<[u8; 32]> {
    revision_of(&program(name, library)?)
}
pub fn check(
    name: &str,
    library: &[Sequence],
    approved: [u8; 32],
    triggers: &[Chord],
) -> Result<()> {
    reviewed(name, library, approved, triggers).map(drop)
}
fn reviewed(
    name: &str,
    library: &[Sequence],
    approved: [u8; 32],
    triggers: &[Chord],
) -> Result<Program> {
    let p = program(name, library)?;
    ensure!(
        revision_of(&p)? == approved,
        "“{name}” changed. Review and save its global shortcut again."
    );
    let Program::Macro(_, _, steps) = &p else {
        bail!("Invalid macro")
    };
    #[cfg(target_os = "linux")]
    if crate::hotkeys::wayland::session() {
        wayland_steps(steps)?;
    }
    ensure!(
        !steps
            .iter()
            .any(|s| matches!(s, Step::Down(k) if triggers.iter().any(|c|c.usage==*k))),
        "Choose trigger keys that the macro never presses."
    );
    ensure!(
        !cfg!(target_os = "linux")
            || !triggers.contains(&PASTE)
            || !steps.iter().any(|s| matches!(s, Step::Text(_))),
        "Remove the Ctrl+V shortcut before pasting Unicode text."
    );
    Ok(p)
}

#[cfg(any(target_os = "linux", test))]
fn wayland_steps(steps: &[Step]) -> Result<()> {
    ensure!(
        !steps.iter().any(|s| matches!(
            s,
            Step::Cursor(..)
                | Step::Offset(..)
                | Step::Foreground(..)
                | Step::Text(_)
                | Step::Switch(_)
        )),
        "Wayland shortcuts support keys, buttons, scrolling, media and delays. Cursor, text and device actions need a window-aware desktop."
    );
    Ok(())
}

/// Wayland grants a compositor session, with no global window identity.
/// Never pass this session to the foreground app or linked game trackers.
#[derive(Clone)]
pub enum Target {
    Window(foreground::Target),
    // Some fullscreen games expose an AX application but no focused window.
    // Only direct button output can use this target. Never grant it to macros.
    #[cfg(target_os = "macos")]
    MouseApp(i32),
    #[cfg(target_os = "linux")]
    Portal(crate::hotkeys::wayland::Access),
}
impl Target {
    pub fn active(&self) -> bool {
        match self {
            Self::Window(t) => t.focused(),
            #[cfg(target_os = "macos")]
            Self::MouseApp(pid) => foreground::macos::active_pid() == Some(*pid),
            #[cfg(target_os = "linux")]
            Self::Portal(a) => a.active(),
        }
    }
    fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Window(a), Self::Window(b)) => a == b,
            #[cfg(target_os = "macos")]
            (Self::MouseApp(a), Self::MouseApp(b)) => a == b,
            #[cfg(target_os = "linux")]
            (Self::Portal(a), Self::Portal(b)) => a.same(b),
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            _ => false,
        }
    }
    fn pressed(&self, chord: Chord) -> Result<bool> {
        #[cfg(target_os = "linux")]
        if let Self::Portal(a) = self {
            return Ok(a.pressed(chord));
        }
        crate::controls::pressed(chord.usage)
    }
}

#[cfg(target_os = "linux")]
enum LinuxOutput {
    X11(Box<x11::Desktop>),
    Portal(crate::hotkeys::wayland::Access),
}
#[cfg(target_os = "linux")]
impl Sink for LinuxOutput {
    fn send(&mut self, key: Key, down: bool) -> Result<()> {
        match self {
            Self::X11(x) => x.send(key, down),
            Self::Portal(a) => match key {
                Key::Keyboard(k) => a.key(crate::keycodes::code(k).context("Unmapped key")?, down),
                Key::Media(k) => a.key(
                    crate::keycodes::media_code(k).context("Unmapped media key")?,
                    down,
                ),
                Key::Mouse(b) => a.mouse(b, down),
                _ => bail!("This action needs a window-aware desktop."),
            },
        }
    }
}
/// The event clock and output belong to a short-lived worker. A minimized
/// window or a slow paint must never keep an action pressed. Dropping the
/// handle signals cancellation and joins the worker before another starts.
pub struct Session {
    pub method: Playback,
    pub target: Target,
    pub trigger: Option<Chord>,
    pub combined: Option<crate::bindings::combined::Combined>,
    pub revision: [u8; 32],
    next: usize,
    requests: std::sync::mpsc::Receiver<controls::Request>,
    stop: std::sync::mpsc::Sender<()>,
    join: Option<std::thread::JoinHandle<Result<bool>>>,
}
fn advance(program: &Program, next: usize) -> usize {
    if let Program::Macro(_, _, steps) = program
        && matches!(steps.first(), Some(Step::Part(MacroPart::Sequence)))
    {
        let end = boundary(steps, next + 1);
        if end < steps.len() {
            return end;
        }
    }
    0
}
use crate::bindings::playback::Playback;

pub enum Progress {
    Playing,
    Done,
    Interrupted,
}

fn configure(program: &mut Program, method: Playback) -> Result<()> {
    let Program::Macro(kind, count, steps) = program else {
        bail!("Choose a macro.")
    };
    ensure!(method.valid(), "Choose a repeat count from 2 to 255.");
    ensure!(
        method == Playback::Once || layout(steps)? == Layout::Standard,
        "This macro has its own press and release behavior."
    );
    // The shortcut scheduler runs each queued item once, with focus and
    // approval checks at the start of every item.
    (*kind, *count) = if method == Playback::Queue {
        Playback::Once.pair()
    } else {
        method.pair()
    };
    Ok(())
}

pub struct Shortcut<'a> {
    pub method: Playback,
    pub target: Option<&'a Target>,
    pub name: &'a str,
    pub library: &'a [Sequence],
    pub approved: [u8; 32],
    pub triggers: &'a [Chord],
}
/// Linux needs a persistent clipboard owner. Native text events on
/// Windows and macOS leave the clipboard alone.
#[derive(Clone, Default)]
pub struct Writer {
    #[cfg(target_os = "linux")]
    clipboard: std::sync::Arc<std::sync::Mutex<Option<arboard::Clipboard>>>,
}
impl Writer {
    fn enter(
        &self,
        value: &str,
        target: &foreground::Target,
        active: &dyn Fn() -> bool,
    ) -> Result<()> {
        #[cfg(target_os = "linux")]
        {
            let mut owner = self
                .clipboard
                .lock()
                .map_err(|_| anyhow::anyhow!("Clipboard unavailable"))?;
            paste_into(value, &mut owner, target, active)
        }
        #[cfg(not(target_os = "linux"))]
        {
            allow_text(target)?;
            #[cfg(windows)]
            {
                // SendInput submits all UTF-16 pairs in one batch.
                guard::check(active)?;
                output::Output::unicode(value)
            }
            #[cfg(target_os = "macos")]
            {
                // Quartz posts one independent down/up pair per scalar.
                guard::text(value, active, output::Output::unicode)
            }
        }
    }
}
impl Session {
    pub fn supports_button6() -> bool {
        #[cfg(target_os = "linux")]
        {
            foreground::x11::local_display(&std::env::var("DISPLAY").unwrap_or_default())
        }
        #[cfg(not(target_os = "linux"))]
        {
            cfg!(target_os = "macos")
        }
    }
    fn button6_trigger(trigger: Chord) -> Result<()> {
        ensure!(
            Self::supports_button6()
                && trigger.valid()
                && (104..=115).contains(&trigger.usage)
                && output::supports(trigger.usage),
            "Mouse Button 6 needs a free extended function key on macOS or X11."
        );
        Ok(())
    }
    pub fn check_button6(trigger: Chord) -> Result<()> {
        ensure!(
            trigger.mods == 0,
            "Choose a function key without modifiers."
        );
        Self::button6_trigger(trigger)?;
        crate::controls::pressed(trigger.usage)?;
        desktop_output(&Program::Direct(Key::Mouse(6))).map(drop)
    }
    pub fn button6(trigger: Chord, wake: &crate::wake::Wake) -> Result<Self> {
        Self::button6_trigger(trigger)?;
        crate::controls::pressed(trigger.usage)?;
        let target = foreground::target().map(Target::Window);
        #[cfg(target_os = "macos")]
        let target = target.or_else(|| foreground::macos::active_pid().map(Target::MouseApp));
        Self::spawn(
            Program::Direct(Key::Mouse(6)),
            target.context("Focus the target application first.")?,
            Some(trigger),
            None,
            &Writer::default(),
            wake,
        )
    }
    pub fn start(
        trigger: Chord,
        registry: &crate::hotkeys::Registry,
        call: Shortcut<'_>,
        writer: &Writer,
        next: usize,
        wake: &crate::wake::Wake,
    ) -> Result<Self> {
        ensure!(
            trigger.mods == 0 && trigger.valid(),
            "Choose a free function key for macro playback."
        );
        Self::start_with(Some((trigger, registry)), call, writer, next, wake)
    }
    /// A headset sensor sends a single action, with no keyboard trigger to poll.
    pub fn on_event(call: Shortcut<'_>, writer: &Writer, wake: &crate::wake::Wake) -> Result<Self> {
        ensure!(
            call.method == Playback::Once,
            "Choose single playback for a headset action."
        );
        Self::start_with(None, call, writer, 0, wake)
    }
    fn start_with(
        source: Option<(Chord, &crate::hotkeys::Registry)>,
        call: Shortcut<'_>,
        writer: &Writer,
        next: usize,
        wake: &crate::wake::Wake,
    ) -> Result<Self> {
        let trigger = source.map(|s| s.0);
        let window = || {
            foreground::target()
                .map(Target::Window)
                .context("Focus the target application first.")
        };
        #[cfg(target_os = "linux")]
        let target = if crate::hotkeys::wayland::session() {
            Target::Portal(
                source
                    .and_then(|(c, r)| r.portal(c))
                    .context("Approve Wayland playback in App Shortcuts first.")?,
            )
        } else {
            window()?
        };
        #[cfg(not(target_os = "linux"))]
        let target = window()?;
        ensure!(
            call.target.is_none_or(|t| t.same(&target)),
            "The queued application's focus changed."
        );
        let Shortcut {
            method,
            name,
            library,
            approved,
            triggers,
            ..
        } = call;
        let mut program = reviewed(name, library, approved, triggers)?;
        configure(&mut program, method)?;
        Self::spawn(
            program,
            target,
            trigger,
            Some((method, approved, next)),
            writer,
            wake,
        )
    }
    fn spawn(
        program: Program,
        target: Target,
        trigger: Option<Chord>,
        playback: Option<(Playback, [u8; 32], usize)>,
        writer: &Writer,
        wake: &crate::wake::Wake,
    ) -> Result<Self> {
        let running_target = target.clone();
        let (method, approved, next) = playback.unwrap_or((Playback::Held, [0; 32], 0));
        let writer = writer.clone();
        let command = advance(&program, next);
        let (stop, cancel) = std::sync::mpsc::channel();
        let (device, requests) = controls::channel(wake);
        let wake = wake.clone();
        let join = std::thread::Builder::new()
            .name("shortcut playback".into())
            .spawn(crate::catalog::units::scoped(move || {
                let result = guard::finish(play(
                    program,
                    running_target,
                    trigger,
                    next,
                    cancel,
                    writer,
                    device,
                ));
                wake.now();
                result
            }))?;
        Ok(Self {
            trigger,
            method,
            target,
            combined: None,
            revision: approved,
            next: command,
            requests,
            stop,
            join: Some(join),
        })
    }
    pub fn request(&self) -> Option<controls::Request> {
        let request = self.requests.try_recv().ok()?;
        if request.expired() || self.join.as_ref().is_none_or(|thread| thread.is_finished()) {
            return None;
        }
        Some(request)
    }
    pub fn next_command(&self) -> usize {
        self.next
    }
    pub fn tick(&mut self) -> Result<Progress> {
        if self.join.as_ref().is_some_and(|t| !t.is_finished()) {
            return Ok(Progress::Playing);
        }
        if let Some(t) = self.join.take()
            && t.join()
                .map_err(|_| anyhow::anyhow!("Playback stopped unexpectedly."))??
        {
            return Ok(Progress::Done);
        }
        Ok(Progress::Interrupted)
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(t) = self.join.take() {
            let _ = t.join();
        }
    }
}

fn play(
    program: Program,
    target: Target,
    trigger: Option<Chord>,
    next: usize,
    cancel: std::sync::mpsc::Receiver<()>,
    writer: Writer,
    device: controls::Sender,
) -> Result<bool> {
    #[cfg(windows)]
    super::super::replacement::check_desktop()?;
    ensure!(target.active(), "The target application changed.");
    #[cfg(target_os = "linux")]
    let output = match &target {
        Target::Window(_) => LinuxOutput::X11(Box::new(desktop_output(&program)?)),
        Target::Portal(a) => LinuxOutput::Portal(a.clone()),
    };
    #[cfg(not(target_os = "linux"))]
    let output = desktop_output(&program)?;
    #[cfg(target_os = "macos")]
    let output = output.map(|mut out| {
        if let (Program::Direct(Key::Mouse(6)), Some(chord)) = (&program, trigger) {
            out.prime_button6(chord.mods);
        }
        out
    });
    let active = || guard::active(&cancel, || target.active());
    let mut player = Player::new(guard::output(output, active), 1);
    player.voices[0].next_command = next;
    player.event(0, &program, true)?;
    let since = Instant::now();
    let mut down = true;
    loop {
        #[cfg(windows)]
        super::super::replacement::check_desktop()?;
        ensure!(
            since.elapsed() < SESSION_LIMIT,
            "Local shortcut stopped after two minutes."
        );
        if !active() {
            return Ok(false);
        }
        if down
            && !match trigger {
                Some(chord) => target.pressed(chord)?,
                None => false,
            }
        {
            player.event(0, &program, false)?;
            down = false;
        }
        player.tick_with(0, &program, Instant::now(), |s| {
            guard::check(active)?;
            match s {
                Step::Text(v) => match &target {
                    Target::Window(t) => writer.enter(v, t, &active),
                    #[cfg(target_os = "macos")]
                    Target::MouseApp(_) => bail!("Text actions need a focused window."),
                    #[cfg(target_os = "linux")]
                    Target::Portal(_) => bail!("Text actions need a window-aware desktop."),
                },
                Step::Audio(a) => a.run().map(drop),
                Step::Switch(action) => device.switch(action, &cancel, || target.active()),
                _ => bail!("Unsupported desktop action"),
            }
        })?;
        let v = &player.voices[0];
        if !v.running
            && (!down
                || (v.phase != Some(MacroPart::Hold) && !matches!(program, Program::Direct(_))))
        {
            // A final action can itself change focus. Never advance a queue
            // after an interruption that arrived during the last dispatch.
            return Ok(active());
        }
        let idle = if matches!(program, Program::Direct(_)) {
            4
        } else {
            1
        };
        let wait = v.due.map_or(Duration::from_millis(idle), |d| {
            d.saturating_duration_since(Instant::now())
                .min(Duration::from_millis(4))
        });
        if !matches!(
            cancel.recv_timeout(wait),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ) {
            return Ok(false);
        }
    }
}
/// Synapse's Text Function is a clipboard operation, independent of the US
/// keyboard expansion used for onboard macro rows. Never request or store
/// the old clipboard contents. On X11 the owner must remain alive.
pub const PASTE: Chord = Chord {
    usage: 25,
    mods: if cfg!(target_os = "macos") { 8 } else { 1 },
};
pub fn paste(text: &str, owner: &mut Option<arboard::Clipboard>) -> Result<()> {
    #[cfg(windows)]
    super::super::replacement::check_desktop()?;
    let target = foreground::target().context("Focus the target application first.")?;
    paste_into(text, owner, &target, &|| target.focused())
}
fn allow_text(target: &foreground::Target) -> Result<()> {
    let modifiers = crate::controls::read(&[224, 225, 226, 227, 228, 229, 230, 231], false)?;
    ensure!(
        modifiers.keys == 0,
        "Release the modifier keys before typing text."
    );
    ensure!(target.focused(), "The target application changed.");
    Ok(())
}
fn paste_into(
    text: &str,
    owner: &mut Option<arboard::Clipboard>,
    target: &foreground::Target,
    active: &dyn Fn() -> bool,
) -> Result<()> {
    let program = Program::Chord(vec![if PASTE.mods == 8 { 227 } else { 224 }, PASTE.usage]);
    let mut player = Player::new(guard::output(desktop_output(&program)?, active), 1);
    if owner.is_none() {
        *owner = Some(arboard::Clipboard::new().context("Clipboard unavailable")?);
    }
    allow_text(target)?;
    guard::check(active)?;
    owner
        .as_mut()
        .context("Clipboard unavailable")?
        .set_text(text.to_owned())
        .context("Could not set the clipboard")?;
    ensure!(
        active(),
        "Focus changed before pasting. The text is on the clipboard."
    );
    player.event(0, &program, true)?;
    player.event(0, &program, false)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn portal_checks_window_dependent_rows_before_playing_any_keys() {
        assert!(
            wayland_steps(&[
                Step::Down(4),
                Step::Delay(10),
                Step::Up(4),
                Step::Buttons(1),
                Step::Buttons(0),
                Step::Media(0xe9),
                Step::Media(0),
                Step::Wheel(true)
            ])
            .is_ok()
        );
        for step in [
            Step::Text("abc".into()),
            Step::Cursor(1, 2),
            Step::Foreground(1, 2),
            Step::Offset(1, 2),
            Step::Switch(Box::new(crate::bindings::switch::Action::Navigate {
                model: 44,
                backward: false,
                wrap: true,
            })),
        ] {
            assert!(wayland_steps(&[Step::Down(4), Step::Up(4), step]).is_err());
        }
    }
    #[test]
    fn approval_does_not_permit_repeating_a_part_based_macro() -> Result<()> {
        let mut standard = Program::Macro(ActionKind::MacroRepeat, 1, vec![Step::Wheel(false)]);
        configure(&mut standard, Playback::Multiple(7))?;
        assert!(matches!(
            standard,
            Program::Macro(ActionKind::MacroRepeat, 7, _)
        ));
        configure(&mut standard, Playback::Queue)?;
        assert!(matches!(
            standard,
            Program::Macro(ActionKind::MacroRepeat, 1, _)
        ));
        let mut parts = Program::Macro(
            ActionKind::MacroRepeat,
            1,
            vec![Step::Part(MacroPart::Sequence), Step::Wheel(false)],
        );
        assert!(configure(&mut parts, Playback::Held).is_err());
        assert!(configure(&mut parts, Playback::Toggle).is_err());
        assert!(configure(&mut parts, Playback::Queue).is_err());
        configure(&mut parts, Playback::Once)
    }

    #[test]
    fn sequence_cursor_moves_once_per_trigger_then_wraps() -> Result<()> {
        let command = Step::Part(MacroPart::Sequence);
        let items = [Sequence {
            name: "cycle".into(),
            steps: vec![
                command.clone(),
                Step::Down(6),
                Step::Up(6),
                command,
                Step::Wheel(true),
            ],
        }];
        let p = program("cycle", &items)?;
        assert_eq!(advance(&p, 0), 3);
        assert_eq!(advance(&p, 3), 0);
        Ok(())
    }
    #[test]
    fn editing_a_dependency_revokes_shortcut_approval_and_feedback_is_rejected() -> Result<()> {
        use Step::*;
        let mut library = [
            Sequence {
                name: "a".into(),
                steps: vec![Macro("b".into())],
            },
            Sequence {
                name: "b".into(),
                steps: vec![Down(58), Up(58)],
            },
        ];
        let approval = revision("a", &library)?;
        assert!(reviewed("a", &library, approval, &[]).is_ok());
        assert!(reviewed("a", &library, approval, &[Chord { usage: 58, mods: 0 }]).is_err());
        library[1].steps = vec![Wheel(false)];
        assert!(reviewed("a", &library, approval, &[]).is_err());
        library[1].steps = vec![RunCommand("inert".into())];
        assert!(revision("a", &library).is_err());
        Ok(())
    }
}
