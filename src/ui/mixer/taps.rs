//! Seiren button events are opt-in and belong to this visit to Stream Mixer.
//! A tap may edit a live fader just like a drag. It can never select a
//! route, open a stream, undo a mute, or change a hardware assignment.
use super::*;
use crate::catalog::{
    PRODUCTS,
    levels::surround::broadcast::Level,
    onboard::local::{TapGesture, TapInput},
    units::{self, Unit},
};
use std::time::Instant;

#[cfg(test)]
mod tests;

const GESTURES: [(TapGesture, &str); 4] = [
    (TapGesture::Single, "Single press"),
    (TapGesture::Double, "Double press"),
    (TapGesture::Triple, "Triple press"),
    (TapGesture::Hold, "Long press"),
];

mod faders;
use faders::{Assignment, Binding};

type Event = (Instant, TapGesture);
pub(super) struct Watch {
    scope: Id,
    _stop: mpsc::Sender<()>,
    incoming: Receiver<Option<Event>>,
    ready: bool,
    failed: bool,
    observed: [u32; 4],
    mixer: Option<Id>,
    actions: [Assignment; 4],
    after: Instant,
}
impl Watch {
    fn start(ctx: Context, scope: Id, unit: Unit) -> Self {
        let (stop, shutdown) = mpsc::channel();
        let (send, incoming) = mpsc::sync_channel(4);
        let task = std::thread::Builder::new()
            .name("Seiren button".into())
            .spawn(units::scoped(move || {
                let run = || -> anyhow::Result<()> {
                    let input = TapInput::open(unit)?;
                    send.try_send(None)?;
                    ctx.request_repaint();
                    let mut last = None::<Instant>;
                    while matches!(
                        shutdown.recv_timeout(Duration::from_millis(20)),
                        Err(mpsc::RecvTimeoutError::Timeout)
                    ) {
                        let Some(tap) = input.poll()? else { continue };
                        let now = Instant::now();
                        let repeated = last
                            .replace(now)
                            .is_some_and(|t| now.duration_since(t) < Duration::from_millis(150));
                        if !repeated && send.try_send(Some((now, tap))).is_ok() {
                            ctx.request_repaint();
                        }
                    }
                    Ok(())
                };
                // Dropping the sender invalidates the session and all
                // queued gestures, even on a disconnect during a UI stall.
                if run().is_err() {
                    drop(send);
                    ctx.request_repaint();
                }
            }));
        Self {
            scope,
            _stop: stop,
            incoming,
            ready: false,
            failed: task.is_err(),
            observed: [0; 4],
            mixer: None,
            actions: Default::default(),
            after: Instant::now(),
        }
    }

    fn read(&mut self, mixer: Option<Id>) -> Binding {
        if self.mixer != mixer {
            self.after = Instant::now();
            self.actions = Default::default();
            self.mixer = mixer;
        }
        let mut action = None;
        loop {
            match self.incoming.try_recv() {
                Ok(None) => self.ready = true,
                Ok(Some((t, gesture)))
                    if self.ready && t.elapsed() < Duration::from_millis(350) =>
                {
                    let i = GESTURES.iter().position(|&(g, _)| g == gesture).unwrap();
                    action = if mixer.is_some() && self.observed[i] != 0 && t > self.after {
                        self.actions[i].binding()
                    } else {
                        None
                    };
                    self.observed[i] = self.observed[i].saturating_add(1);
                }
                Ok(Some(_)) => {}
                Err(TryRecvError::Empty) => return action,
                Err(TryRecvError::Disconnected) => {
                    self.failed = true;
                    self.actions = Default::default();
                    return None;
                }
            }
        }
    }

    fn assignments(&mut self, ui: &mut Ui, preset: &Preset) -> bool {
        let mut editing = false;
        for (i, (_, name)) in GESTURES.iter().enumerate() {
            ui.horizontal_wrapped(|ui| {
                ui.label(tr(name));
                let count = self.observed[i];
                if count == 0 {
                    caption(ui, "—");
                    return;
                }
                caption(ui, format!("{} × {count}", tr("Detected")));
                if let Some(mixer) = self.mixer {
                    editing |= self.actions[i].select(ui, self.scope.with((mixer, i)), preset);
                }
            });
        }
        if editing {
            self.after = Instant::now();
        }
        editing
    }
}

fn target(app: &App, ctx: &Context, pid: u16, preset: u32) -> Option<(Unit, Id)> {
    let (current, section, _) = app.product.scroll_key();
    if !TapInput::supported(pid)
        || app.page != Screen::Product
        || current != Some(pid)
        || !PRODUCTS
            .get(&pid)?
            .tabs()
            .get(section)?
            .eq_ignore_ascii_case("Stream Mixer")
        || app.product.preview
        || app.catalog_preview(pid)
        || app.hardware.radios.contains_key(&pid)
        || !app.hardware.connected.contains(&pid)
        || !ctx.input(|i| i.focused && i.viewport().minimized != Some(true))
    {
        return None;
    }
    let unit = app
        .hardware
        .arrival(pid)
        .filter(|u| u.pid == pid && !u.bluetooth)?;
    Some((
        unit,
        app.card_scope(PRODUCTS.get(&pid)?).with(("tap", preset)),
    ))
}

impl State {
    pub(super) fn check_tap_scope(&mut self, app: &App, ctx: &Context, leaving: bool) {
        if self.taps.as_ref().is_some_and(|watch| {
            leaving
                || self
                    .pid
                    .and_then(|pid| target(app, ctx, pid, app.mixer_presets().current))
                    .is_none_or(|(_, scope)| scope != watch.scope)
        }) {
            self.taps = None;
        }
    }

    pub(super) fn tap_card(
        &mut self,
        app: &App,
        ui: &mut Ui,
        pid: u16,
        bank: &mut Bank,
        editing: bool,
    ) {
        let Some((unit, scope)) = target(app, ui.ctx(), pid, bank.current) else {
            self.taps = None;
            return;
        };
        if self.taps.as_ref().is_some_and(|w| w.scope != scope) {
            self.taps = None;
        }
        let idle = self.dialog.is_none()
            && !self.routes.editing()
            && ui.is_enabled()
            && app.confirmation.is_none()
            && app.pending.is_none();
        let live = || {
            self.session
                .as_ref()
                .is_some_and(|s| s.pid == pid && s.started())
        };
        let changing = editing || bank != app.mixer_presets();
        let preset = bank.presets.get_mut(&bank.current).unwrap();
        card(ui, |ui| {
            heading(ui, tr("Tap shortcuts"));
            caption(
                ui,
                tr("Check the button without recording. The microphone’s own actions still run."),
            );
            let Some(watch) = &mut self.taps else {
                let start = ui.push_id((scope, "check"), |ui| primary(ui, tr("Check taps"), idle));
                if start.inner {
                    self.taps = Some(Watch::start(ui.ctx().clone(), scope, unit));
                }
                return;
            };
            let action = watch.read((live() && idle).then(|| faders::route(preset)));
            if command(ui, tr("Stop")).clicked() {
                self.taps = None;
                return;
            }
            if watch.failed {
                caption(
                    ui,
                    tr("Tap input unavailable. Check the USB connection and HID permissions."),
                );
            } else if !watch.ready {
                caption(ui, tr("Opening…"));
            } else {
                caption(
                    ui,
                    tr("Try each gesture. Assign detected gestures while the mixer is live."),
                );
                if live() {
                    caption(
                        ui,
                        tr(
                            "Shortcuts end when this tab loses focus. Level changes stay in the preset. Unlink a channel to adjust each mix separately.",
                        ),
                    );
                }
                let assigning = watch.assignments(ui, preset);
                if let Some((fader, change)) = action
                    && !changing
                    && !assigning
                    && live()
                {
                    fader.apply(preset, change);
                }
            }
        });
    }
}
