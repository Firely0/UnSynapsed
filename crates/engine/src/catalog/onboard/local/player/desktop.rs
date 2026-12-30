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
mod timing;
pub use super::hold::held_chord;
pub use timing::{Delays, DraftTiming, mapping_timing, shortcut_timing};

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

/// One registered key press, one horizontal wheel detent. Use the ordinary
/// platform output path. A wheel pulse has no held state or release timer.
pub fn horizontal_scroll(
    right: bool,
    trigger: Chord,
    _registry: &crate::hotkeys::Registry,
    expected: Option<&Target>,
) -> Result<()> {
    ensure!(
        trigger.mods == 0 && (104..=115).contains(&trigger.usage),
        "Choose a function key without modifiers."
    );
    let code = if right { 105 } else { 104 };
    #[cfg(target_os = "linux")]
    if crate::hotkeys::wayland::session() {
        let access = _registry
            .portal(trigger)
            .filter(|a| a.active())
            .context("Approve Wayland playback in App Shortcuts first.")?;
        let Some(Target::Portal(original)) = expected.filter(|t| t.active()) else {
            bail!("The queued application's focus changed.")
        };
        ensure!(
            access.same(original),
            "The queued application's focus changed."
        );
        return original.mouse(code, true);
    }
    let target = foreground::target()
        .map(Target::Window)
        .context("Focus the target application first.")?;
    ensure!(
        target.accepts(expected),
        "The queued application's focus changed."
    );
    let key = Key::Mouse(code);
    let mut output = desktop_output(&Program::Direct(key))?;
    guard::check(|| target.active())?;
    output.send(key, true)
}

/// A fixed factory action approved with the laptop function row. It may
/// never contain a user macro, text, a program or an arbitrary shortcut.
#[cfg(any(windows, target_os = "linux"))]
pub fn multimedia(
    pid: u16,
    usage: u8,
    #[cfg(target_os = "linux")] portal: Option<crate::hotkeys::wayland::Access>,
) -> Result<()> {
    use crate::product::function_row::{self, Media};
    let p = crate::catalog::PRODUCTS
        .get(&pid)
        .context("Unknown device")?;
    ensure!(
        !crate::TEST_SUPPORT && function_row::software_media(p),
        "Unsupported media control"
    );
    let action =
        function_row::media_shortcut(p.model, usage).context("Unsupported media control")?;
    #[cfg(windows)]
    let output = desktop_output(&Program::Disabled)?;
    #[cfg(target_os = "linux")]
    let output = if crate::hotkeys::wayland::session() {
        LinuxOutput::Portal(portal.context(crate::hotkeys::wayland::REQUIREMENTS)?)
    } else {
        LinuxOutput::X11(Box::new(desktop_output(&Program::Disabled)?))
    };
    #[cfg(target_os = "linux")]
    let desktop_key = |code: u16| {
        let send = |down| match &output {
            LinuxOutput::Portal(a) => a.key(code, down),
            LinuxOutput::X11(x) => x.keyboard(Some(code), down),
        };
        send(true)?;
        send(false).or_else(|_| send(false))
    };
    match action {
        Media::Keyboard(_) => bail!("Unsupported media control"),
        Media::Desktop(key) => {
            #[cfg(windows)]
            return output::Output::desktop(key);
            #[cfg(target_os = "linux")]
            {
                use crate::product::function_row::DesktopKey::*;
                desktop_key(match key {
                    Mail => 155,
                    Refresh => 173,
                    Calculator => 140,
                    Computer => 157,
                })
            }
        }
        Media::Screen(up) => {
            #[cfg(windows)]
            return crate::catalog::system::screen::step_brightness(pid, up);
            #[cfg(target_os = "linux")]
            {
                // KEY_BRIGHTNESSUP / DOWN. Keep these out of arbitrary
                // consumer-key bindings and the user macro vocabulary.
                desktop_key(if up { 225 } else { 224 })
            }
        }
        Media::Consumer(_) | Media::Project => {
            let mut player = Player::new(output, 1);
            if let Media::Consumer(value) = action {
                player.change(0, Key::Media(value), true)?;
            } else {
                // Projection settings (Super + P). Player owns both keys
                // and unwinds in reverse order even on an output failure.
                player.change(0, Key::Keyboard(0xe3), true)?;
                player.change(0, Key::Keyboard(19), true)?;
            }
            player.release(0)
        }
    }
}

/// Keyboard-only voices for dynamic strokes. Reuse shared modifier ownership
/// and the player's unconditional release on error, disconnect and shutdown.
pub fn key_voices(
    count: usize,
    _window: u64,
    _muted: &[u8],
) -> Result<impl FnMut(usize, &[u8]) -> Result<()> + use<>> {
    #[cfg(not(target_os = "linux"))]
    let desktop = desktop_output(&Program::Disabled)?;
    #[cfg(target_os = "linux")]
    let desktop = guard::output(
        assignments::Mapped::game(_window, _muted, &[Program::Disabled])?,
        move || {
            !foreground::LINUX_SESSION.wayland || foreground::shortcut_window() == Some(_window)
        },
    );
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
    shortcut_timing(draft, library).map(drop)
}
/// Keypads and focused per-device mappings use the local key compiler.
/// This only checks the timeline. Choosing a trigger and approving its
/// source and destination remain separate steps.
pub fn check_mapping_draft(draft: &Sequence, library: &[Sequence]) -> Result<()> {
    mapping_timing(draft, library).map(drop)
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
pub struct Revision {
    pub hash: [u8; 32],
    pub contains_text: bool,
    #[cfg(target_os = "linux")]
    pub access: crate::hotkeys::wayland::Kind,
}
pub fn review(name: &str, library: &[Sequence]) -> Result<Revision> {
    let p = program(name, library)?;
    let Program::Macro(_, _, steps) = &p else {
        bail!("Invalid macro")
    };
    Ok(Revision {
        hash: revision_of(&p)?,
        contains_text: steps.iter().any(|s| matches!(s, Step::Text(_))),
        #[cfg(target_os = "linux")]
        access: crate::hotkeys::wayland::Kind::timeline(steps),
    })
}
pub fn revision(name: &str, library: &[Sequence]) -> Result<[u8; 32]> {
    review(name, library).map(|r| r.hash)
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
        "Remove the Ctrl+V shortcut before pasting text."
    );
    Ok(p)
}

#[cfg(target_os = "linux")]
fn wayland_steps(steps: &[Step], access: &crate::hotkeys::wayland::Access) -> Result<()> {
    access.check_timeline(steps)?;
    if steps.iter().any(|s| matches!(s, Step::Text(_))) {
        access.check_text()?;
    }
    if steps.iter().any(|s| matches!(s, Step::Switch(_))) {
        ensure!(
            access.has_window(),
            "This action needs a window-aware desktop."
        );
    }
    let relative = steps
        .iter()
        .any(|s| matches!(s, Step::Foreground(..) | Step::Offset(..)));
    if relative || steps.iter().any(|s| matches!(s, Step::Cursor(..))) {
        access.check_pointer(relative)?;
    }
    Ok(())
}

/// Portal input approval is separate from any verified native focus feed.
/// Never use a portal session itself to identify the foreground app.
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
            Self::MouseApp(pid) => foreground::macos::windowless_pid() == Some(*pid),
            #[cfg(target_os = "linux")]
            Self::Portal(a) => a.active(),
        }
    }
    /// A queued shortcut stays on the initially approved window or portal.
    /// A fresh request with no earlier target uses the current foreground.
    pub fn accepts(&self, expected: Option<&Self>) -> bool {
        expected.is_none_or(|other| self.same(other))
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
                Key::Cursor(x, y) => a.motion(x, y),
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
            crate::hotkeys::wayland::session()
                || foreground::x11::local_display(&std::env::var("DISPLAY").unwrap_or_default())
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
            "Mouse Button 6 needs a free extended function key on Linux or macOS."
        );
        Ok(())
    }
    pub fn check_button6(trigger: Chord) -> Result<()> {
        ensure!(
            trigger.mods == 0,
            "Choose a function key without modifiers."
        );
        Self::button6_trigger(trigger)?;
        #[cfg(target_os = "linux")]
        if crate::hotkeys::wayland::session() {
            // No output before the reviewed portal grant and activation.
            return Ok(());
        }
        crate::controls::pressed(trigger.usage)?;
        desktop_output(&Program::Direct(Key::Mouse(6))).map(drop)
    }
    pub fn button6(
        trigger: Chord,
        wake: &crate::wake::Wake,
        expected: Option<&Target>,
    ) -> Result<Self> {
        Self::button6_trigger(trigger)?;
        #[cfg(target_os = "linux")]
        if crate::hotkeys::wayland::session() {
            let Some(Target::Portal(access)) = expected else {
                bail!("Approve Wayland playback in App Shortcuts first.")
            };
            ensure!(access.active(), "The queued application's focus changed.");
            return Self::spawn(
                Program::Direct(Key::Mouse(6)),
                Target::Portal(access.clone()),
                Some(trigger),
                None,
                &Writer::default(),
                wake,
            );
        }
        crate::controls::pressed(trigger.usage)?;
        let target = match expected {
            #[cfg(target_os = "macos")]
            Some(Target::MouseApp(_)) => foreground::macos::windowless_pid().map(Target::MouseApp),
            _ => foreground::target().map(Target::Window),
        };
        let target = target.context("Focus the target application first.")?;
        ensure!(
            target.accepts(expected),
            "The queued application's focus changed."
        );
        Self::spawn(
            Program::Direct(Key::Mouse(6)),
            target,
            Some(trigger),
            None,
            &Writer::default(),
            wake,
        )
    }
    #[cfg(target_os = "linux")]
    pub fn portal_text(
        trigger: Chord,
        target: &Target,
        body: &str,
        wake: &crate::wake::Wake,
    ) -> Result<Self> {
        ensure!(
            trigger.valid()
                && trigger.mods == 0
                && matches!(target, Target::Portal(_))
                && !body.is_empty()
                && !body.contains('\0')
                && body.chars().count() <= 4096,
            "Review this text block in App Shortcuts."
        );
        Self::spawn(
            Program::Macro(ActionKind::MacroRepeat, 1, vec![Step::Text(body.into())]),
            target.clone(),
            Some(trigger),
            Some((Playback::Once, text_revision(body), 0)),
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
        // A listener can end between polling a press (or a completed
        // queue item) and dispatch. Never start an uninterruptible toggle.
        ensure!(registry.registered(trigger), crate::hotkeys::ACCESS_ENDED);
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
            let access = match (source, call.target) {
                (None, Some(Target::Portal(sensor))) if sensor.sensor_event() => {
                    Some(sensor.clone())
                }
                (Some((chord, registry)), _) => registry.portal(chord),
                _ => None,
            };
            Target::Portal(access.context("Approve Wayland playback in App Shortcuts first.")?)
        } else {
            window()?
        };
        #[cfg(not(target_os = "linux"))]
        let target = window()?;
        ensure!(
            target.accepts(call.target),
            "The queued application's focus changed."
        );
        #[cfg(target_os = "linux")]
        let target = match call.target {
            // The freshly checked grant is still the original session.
            // Preserve the activation captured before the UI dispatched it.
            Some(Target::Portal(original)) => Target::Portal(original.clone()),
            _ => target,
        };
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
    /// Cancel outstanding steps, join the worker and check key releases.
    pub fn stop(&mut self) -> Result<()> {
        if let Some(t) = self.join.take() {
            let _ = self.stop.send(());
            t.join()
                .map_err(|_| anyhow::anyhow!("Playback stopped unexpectedly."))??;
        }
        Ok(())
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

// Registration already delivered the press. Only assignments with a
// release phase need the live state of the shortcut. In particular, a
// one-shot must not depend on translating an extended F-key back through
// the target keyboard layout after Windows delivered WM_HOTKEY.
fn tracks_release(program: &Program) -> bool {
    match program {
        Program::Macro(kind, _, steps) => {
            *kind == ActionKind::MacroHeld
                || matches!(steps.first(), Some(Step::Part(MacroPart::Press)))
        }
        _ => true,
    }
}

// None while still running. Only a completed action can advance a queue.
fn playback_tick<S: Sink>(
    player: &mut Player<S>,
    program: &Program,
    down: &mut bool,
    pressed: impl FnOnce() -> Result<bool>,
    desktop: impl FnMut(&Step) -> Result<()>,
) -> Result<Option<bool>> {
    if *down && !pressed()? {
        // Releasing an ordinary hold finishes and resets its voice. Capture
        // the result first, including any completed earlier iterations.
        let dispatched = player.voices[0].dispatched;
        player.event(0, program, false)?;
        *down = false;
        if matches!(program, Program::Macro(ActionKind::MacroHeld, _, _)) {
            return Ok(Some(dispatched));
        }
    }
    // A tap can still execute an immediate chord or release action. A
    // cancelled staggered chord resets the voice. Skipping the sole Hold
    // phase can also leave a completed timeline with no output.
    player.tick_with(0, program, Instant::now(), desktop)?;
    let v = &player.voices[0];
    let waiting =
        *down && (v.phase == Some(MacroPart::Hold) || matches!(program, Program::Direct(_)));
    Ok((!v.running && !waiting).then_some(v.dispatched))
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
        Target::Portal(a) => {
            if let Program::Macro(_, _, steps) = &program {
                wayland_steps(steps, a)?;
            }
            LinuxOutput::Portal(a.clone())
        }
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
    Player::new(guard::output(output, active), 1).run_checked(|player| {
        player.voices[0].next_command = next;
        player.event(0, &program, true)?;
        let since = Instant::now();
        let mut down = tracks_release(&program);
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
            let pressed = || trigger.map_or(Ok(false), |chord| target.pressed(chord));
            let result = playback_tick(player, &program, &mut down, pressed, |s| {
                guard::check(active)?;
                match s {
                    Step::Text(v) => match &target {
                        Target::Window(t) => writer.enter(v, t, &active),
                        #[cfg(target_os = "macos")]
                        Target::MouseApp(_) => bail!("Text actions need a focused window."),
                        #[cfg(target_os = "linux")]
                        Target::Portal(a) => {
                            a.offer(v)?;
                            guard::check(active)?;
                            let output = LinuxOutput::Portal(a.clone());
                            let paste = Program::Chord(vec![224, PASTE.usage]);
                            Player::new(guard::output(output, active), 1).run_checked(|p| {
                                p.event(0, &paste, true)?;
                                p.event(0, &paste, false)
                            })
                        }
                    },
                    Step::Audio(a) => a.run().map(drop),
                    Step::Switch(action) => device.switch(action, &cancel, || target.active()),
                    _ => bail!("Unsupported desktop action"),
                }
            })?;
            if let Some(dispatched) = result {
                // A final action can itself change focus. Never advance a queue
                // after an interruption that arrived during the last dispatch.
                return Ok(dispatched && active());
            }
            let idle = if matches!(program, Program::Direct(_)) {
                4
            } else {
                1
            };
            let wait = player.voices[0]
                .due
                .map_or(Duration::from_millis(idle), |d| {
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
    })
}
/// Synapse's Text Function is a clipboard operation, independent of the US
/// keyboard expansion used for onboard macro rows. Never request or store
/// the old clipboard contents. On X11 the owner must remain alive.
pub const PASTE: Chord = Chord {
    usage: 25,
    mods: if cfg!(target_os = "macos") { 8 } else { 1 },
};
#[cfg(target_os = "linux")]
pub fn text_revision(body: &str) -> [u8; 32] {
    digest(&SHA256, body.as_bytes())
        .as_ref()
        .try_into()
        .expect("SHA-256")
}

pub fn paste(
    text: &str,
    owner: &mut Option<arboard::Clipboard>,
    expected: Option<&Target>,
) -> Result<()> {
    #[cfg(windows)]
    super::super::replacement::check_desktop()?;
    let target = foreground::target().context("Focus the target application first.")?;
    ensure!(
        Target::Window(target.clone()).accepts(expected),
        "The queued application's focus changed."
    );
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
    let player = Player::new(guard::output(desktop_output(&program)?, active), 1);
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
    player.run_checked(|p| {
        p.event(0, &program, true)?;
        p.event(0, &program, false)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_lost_registration_stops_dispatch_before_any_foreground_lookup() {
        let key = Chord {
            usage: 104,
            mods: 0,
        };
        let registry = crate::hotkeys::Registry::default();
        for method in [
            Playback::Once,
            Playback::Held,
            Playback::Toggle,
            Playback::Queue,
        ] {
            let result = Session::start(
                key,
                &registry,
                Shortcut {
                    method,
                    target: None,
                    name: "tap",
                    library: &[],
                    approved: [1; 32],
                    triggers: &[key],
                },
                &Writer::default(),
                0,
                &crate::wake::Wake::default(),
            );
            assert_eq!(
                result.err().unwrap().to_string(),
                crate::hotkeys::ACCESS_ENDED
            );
        }
    }

    #[test]
    fn a_different_window_of_the_same_program_cannot_join_a_queue() {
        let window = |id| {
            Target::Window(foreground::Target {
                app: "editor".into(),
                window: id,
            })
        };
        let active = window(42);
        assert!(active.accepts(None));
        assert!(active.accepts(Some(&window(42))));
        assert!(!active.accepts(Some(&window(24))));
    }
    #[cfg(target_os = "macos")]
    #[test]
    fn direct_mouse_targets_cannot_replace_windows_or_cross_processes() {
        let app = Target::MouseApp(42);
        let window = Target::Window(foreground::Target {
            app: "editor".into(),
            window: (42 << 32) | 1,
        });
        assert!(app.accepts(Some(&Target::MouseApp(42))));
        assert!(!app.accepts(Some(&Target::MouseApp(43))));
        assert!(!app.accepts(Some(&window)));
        assert!(!window.accepts(Some(&app)));
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn a_rich_macro_cannot_use_an_ordinary_macro_grant() {
        use crate::hotkeys::wayland::Kind;
        let access = |steps| {
            let seq = Sequence {
                name: "demo".into(),
                steps,
            };
            review("demo", &[seq]).unwrap().access
        };
        assert_eq!(
            access(vec![Step::Text("abc".into())]),
            Kind::KeyMacro { text: true }
        );
        assert_eq!(
            access(vec![Step::Text("你好".into())]),
            Kind::KeyMacro { text: true }
        );
        assert_eq!(
            access(vec![Step::Buttons(1), Step::Buttons(0)]),
            Kind::MouseMacro { absolute: false }
        );
        assert_eq!(
            access(vec![Step::Wheel(false), Step::Down(4), Step::Up(4)]),
            Kind::Macro
        );
        assert_eq!(
            access(vec![Step::Text("你好".into()), Step::Cursor(1, 2)]),
            Kind::Timeline {
                text: true,
                pointer: true
            }
        );
        assert_eq!(
            access(vec![Step::Cursor(1, 2)]),
            Kind::MouseMacro { absolute: true }
        );
        assert_ne!(text_revision("sample"), text_revision("sample "));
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
    fn only_held_and_phased_macros_need_live_trigger_state() {
        for method in [
            Playback::Once,
            Playback::Multiple(2),
            Playback::Queue,
            Playback::Toggle,
            Playback::Held,
        ] {
            let mut program =
                Program::Macro(ActionKind::MacroRepeat, 1, vec![Step::Down(4), Step::Up(4)]);
            configure(&mut program, method).unwrap();
            assert_eq!(tracks_release(&program), method == Playback::Held);
        }
        for part in [MacroPart::Sequence, MacroPart::Press] {
            let program = Program::Macro(ActionKind::MacroRepeat, 1, vec![Step::Part(part)]);
            assert_eq!(tracks_release(&program), part == MacroPart::Press);
        }
        assert!(tracks_release(&Program::Direct(Key::Mouse(6))));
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
