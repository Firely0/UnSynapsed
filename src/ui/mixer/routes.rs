//! Endpoint-only drafts. Keep active gains, mutes, processing and physical
//! fader state until the listener reviews the complete new layout.
use super::*;
use crate::catalog::levels::{
    outputs::Key as Endpoint,
    surround::broadcast::console::{BUSES, Console, INPUTS, PID, WIDTH},
};
use crate::ui::levels::RouteCheck;
use std::collections::BTreeMap;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Layout {
    visible: [bool; N],
    sources: [Option<Feed>; N],
    outputs: [Option<Endpoint>; 4],
}
impl Layout {
    fn stream(p: &Preset) -> Self {
        let [stream, playback] = p.outputs;
        Self {
            visible: p.channels.map(|c| c.visible),
            sources: p.channels.map(|c| c.visible.then_some(c.source).flatten()),
            outputs: [stream, playback, None, None],
        }
    }
    fn desk(c: &Console) -> Self {
        let mut sources = [None; N];
        sources[..WIDTH].copy_from_slice(&c.sources);
        Self {
            visible: std::array::from_fn(|i| i < WIDTH),
            sources,
            outputs: c.destinations,
        }
    }
    fn apply(self, p: &Preset) -> Preset {
        let mut next = p.clone();
        for (i, c) in next.channels.iter_mut().enumerate() {
            if c.visible {
                c.source = self.sources[i];
            }
        }
        next.outputs.copy_from_slice(&self.outputs[..2]);
        next
    }
    fn console(self, c: &Console) -> Console {
        let mut next = *c;
        next.sources.copy_from_slice(&self.sources[..WIDTH]);
        next.destinations = self.outputs;
        next
    }

    fn select(&mut self, ui: &mut Ui, pid: u16, devices: &Devices) {
        for (i, &label) in channels(pid).iter().enumerate() {
            if self.visible[i] {
                ui.push_id(("bind-source", i), |ui| {
                    ui.label(tr(label));
                    strips::source(
                        ui,
                        devices,
                        pid,
                        i,
                        &mut self.sources[i],
                        ui.available_width(),
                    );
                });
            }
        }
        for (i, &label) in buses(pid).iter().enumerate() {
            ui.push_id(("bind-output", i), |ui| {
                ui.label(tr(label));
                let choice = &mut self.outputs[i];
                let text = choice.map_or(tr("No output"), |k| {
                    devices.outputs.label_or(k, tr("Unavailable"))
                });
                ComboBox::from_id_salt("output")
                    .selected_text(text)
                    .truncate()
                    .width(ui.available_width())
                    .show_ui(ui, |ui| {
                        ui.selectable_value(choice, None, tr("No output"));
                        for d in &devices.outputs.available {
                            ui.selectable_value(choice, Some(d.key), &d.label);
                        }
                    })
                    .response
                    .on_hover_text(text);
            });
        }
    }
    fn review(&self, ui: &mut Ui, pid: u16, devices: &Devices, ready: bool) -> Option<bool> {
        review_routes(
            ui,
            devices,
            channels(pid)
                .iter()
                .zip(self.sources)
                .filter_map(|(&name, feed)| Some((name, feed?))),
            buses(pid).iter().copied().zip(self.outputs),
            ready,
        )
    }
}

fn channels(pid: u16) -> &'static [&'static str] {
    if pid == PID { &INPUTS } else { &CHANNELS }
}
fn buses(pid: u16) -> &'static [&'static str] {
    if pid == PID { &BUSES } else { &OUTPUTS }
}

struct Edit {
    original: Layout,
    next: Layout,
    reviewing: bool,
}
#[derive(Default)]
pub(super) struct Bindings {
    edit: Option<Edit>,
    checks: [RouteCheck; N],
    names: BTreeMap<Feed, String>,
}

impl Bindings {
    pub fn expire(&mut self) {
        for check in &mut self.checks {
            check.expire();
        }
    }
    pub fn editing(&self) -> bool {
        self.edit.is_some()
    }
    pub fn cancel(&mut self) {
        self.edit = None;
        self.checks = Default::default();
    }

    // Never select by a label. Retain names only for the assignments in
    // view, to identify unplugged devices after the next Refresh.
    fn remember(&mut self, devices: &Devices, current: Layout) {
        self.names.retain(|feed, _| {
            current.sources.contains(&Some(*feed))
                || matches!(feed,Feed::Output(key) if current.outputs.contains(&Some(*key)))
        });
        for feed in current
            .sources
            .into_iter()
            .flatten()
            .chain(current.outputs.into_iter().flatten().map(Feed::Output))
        {
            if let Some(d) = devices
                .source(feed)
                .available
                .iter()
                .find(|d| d.key == feed.key())
            {
                self.names.insert(feed, d.label.clone());
            }
        }
    }
    fn missing(&self, ui: &mut Ui, devices: &Devices, feed: Feed, slot: &str) {
        if !devices
            .source(feed)
            .available
            .iter()
            .any(|d| d.key == feed.key())
        {
            let label = self
                .names
                .get(&feed)
                .map_or_else(String::new, |name| format!(" · {name}"));
            caption(ui, format!("{} · {}{label}", tr(slot), tr("Unavailable")));
        }
    }
    fn live(&mut self, ui: &mut Ui, s: &Session, devices: &Devices) {
        ui.collapsing(tr("Live routes"), |ui| {
            for (i, &name) in channels(s.pid).iter().enumerate() {
                let Some(feed) = s.feed(i) else { continue };
                ui.push_id(("feed", i), |ui| {
                    let label = devices.source(feed).label_or(feed.key(), tr("Unavailable"));
                    ui.strong(format!("{} · {label}", tr(name)));
                    if let Some(query) = s.client_check(i)
                        && self.checks[i].requested(ui)
                    {
                        self.checks[i].start(move || query.inspect());
                    }
                    let destinations = s.destinations(i);
                    if destinations.iter().all(Option::is_none) {
                        caption(ui, tr("No active destination"));
                    }
                    for (&bus, k) in buses(s.pid).iter().zip(destinations) {
                        if let Some(k) = k {
                            let name = devices.outputs.label_or(k, tr("Unavailable"));
                            caption(ui, format!("→ {} · {name}", tr(bus)));
                        }
                    }
                });
            }
        });
    }
    fn show(
        &mut self,
        ui: &mut Ui,
        pid: u16,
        session: Option<&Session>,
        devices: &Devices,
        current: Layout,
        check: impl Fn(Layout) -> anyhow::Result<()>,
    ) -> Option<Layout> {
        self.remember(devices, current);
        for (&slot, feed) in channels(pid).iter().zip(current.sources) {
            if let Some(feed) = feed {
                self.missing(ui, devices, feed, slot);
            }
        }
        for (&slot, output) in buses(pid).iter().zip(current.outputs) {
            if let Some(k) = output {
                self.missing(ui, devices, Feed::Output(k), slot);
            }
        }
        let Some(s) = session.filter(|s| s.pid == pid && s.started()) else {
            self.cancel();
            return None;
        };
        self.live(ui, s, devices);
        if self.edit.as_ref().is_some_and(|e| e.original != current) {
            self.cancel();
        }
        if self.edit.is_none() && command(ui, tr("Change audio devices")).clicked() {
            self.edit = Some(Edit {
                original: current,
                next: current,
                reviewing: false,
            });
        }
        let e = self.edit.as_mut()?;
        caption(
            ui,
            tr(
                "Reconnecting briefly interrupts audio. Review all inputs, including muted microphones.",
            ),
        );
        if e.reviewing {
            let result = check(e.next);
            if let Err(error) = &result {
                caption(ui, notice(error.to_string()));
            }
            if let Some(accept) = e.next.review(ui, pid, devices, result.is_ok()) {
                let saved = (accept && result.is_ok() && s.started()).then_some(e.next);
                self.cancel();
                return saved;
            }
            return None;
        }
        e.next.select(ui, pid, devices);
        let checked = check(e.next);
        if let Err(error) = &checked {
            caption(ui, notice(error.to_string()));
        }
        let mut cancel = false;
        ui.horizontal_wrapped(|ui| {
            cancel = command(ui, tr("Cancel")).clicked();
            e.reviewing = primary(
                ui,
                tr("Review routing"),
                e.next != current && checked.is_ok(),
            );
        });
        if cancel {
            self.cancel()
        }
        None
    }
    pub fn stream(
        &mut self,
        ui: &mut Ui,
        pid: u16,
        session: Option<&Session>,
        devices: &Devices,
        p: &Preset,
    ) -> Option<Preset> {
        self.show(ui, pid, session, devices, Layout::stream(p), |l| {
            l.apply(p).check(pid, devices)
        })
        .map(|l| l.apply(p))
    }
    pub fn console(
        &mut self,
        ui: &mut Ui,
        session: Option<&Session>,
        devices: &Devices,
        c: &Console,
    ) -> Option<Console> {
        self.show(ui, PID, session, devices, Layout::desk(c), |l| {
            l.console(c).check(devices)
        })
        .map(|l| l.console(c))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::levels::outputs::{List, Output};

    fn devices() -> Devices {
        let list = |keys: &[u8]| List {
            available: keys
                .iter()
                .map(|&i| Output {
                    key: [i; 32],
                    label: format!("Device {i}"),
                    pid: None,
                    blade: None,
                })
                .collect(),
            active: [keys[0]; 32],
        };
        Devices::simulated(list(&[1, 2]), list(&[3, 4, 5, 6]))
    }
    #[test]
    fn rebind_only_swaps_visible_endpoints_and_preserves_the_latest_levels() {
        let mut p = Preset {
            monitor: true,
            outputs: [Some([3; 32]), Some([4; 32])],
            ..Default::default()
        };
        p.channels[MIC].source = Some(Feed::Input([1; 32]));
        p.channels[1].source = Some(Feed::Output([6; 32]));
        p.channels[MIC].linked = false;
        p.channels[MIC].mix[1].value = 69;
        p.channels[MIC].mix[0].enabled = false;
        let mut layout = Layout::stream(&p);
        layout.sources[MIC] = Some(Feed::Input([2; 32]));
        layout.outputs[1] = Some([5; 32]);
        p.master[0].value = 83;
        let patch = layout.apply(&p);
        patch.check(0xd06, &devices()).unwrap();
        p.channels[MIC].source = Some(Feed::Input([2; 32]));
        p.outputs[1] = Some([5; 32]);
        assert_eq!(patch, p);
        layout.outputs[1] = layout.outputs[0];
        assert!(layout.apply(&p).check(0xd06, &devices()).is_err());
        let mut desk = Console::default();
        desk.destinations[0] = Some([3; 32]);
        desk.sources[2] = Some(Feed::Output([5; 32]));
        desk.routing[0][2] = true;
        desk.monitor.value = 9;
        desk.surface = true;
        let mut layout = Layout::desk(&desk);
        layout.sources[2] = Some(Feed::Output([6; 32]));
        desk.muted[0][2] = true;
        desk.inputs[2].value = 72;
        let next = layout.console(&desk);
        desk.sources[2] = layout.sources[2];
        assert_eq!(next, desk);
        next.check(&devices()).unwrap();
        layout.outputs[0] = Some([6; 32]);
        assert!(layout.console(&desk).check(&devices()).is_err());
    }

    #[test]
    fn disconnected_labels_do_not_select_a_replacement_and_offline_reviews_expire() {
        let mut p = Preset::default();
        p.channels[MIC].source = Some(Feed::Input([1; 32]));
        p.outputs[0] = Some([3; 32]);
        let mut routes = Bindings::default();
        let mut devices = devices();
        let original = Layout::stream(&p);
        routes.remember(&devices, original);
        devices.inputs.available[0].key = [8; 32];
        devices.outputs.available[0].key = [9; 32];
        routes.edit = Some(Edit {
            original,
            next: original,
            reviewing: true,
        });
        let ctx = Context::default();
        let frame = crate::ui::offscreen_frame(&ctx, Default::default(), |ui| {
            ui.set_width(320.);
            assert!(routes.stream(ui, 0xd06, None, &devices, &p).is_none());
        });
        assert!(!routes.editing());
        assert!(p.check(0xd06, &devices).is_err());
        for name in ["Device 1", "Device 3"] {
            assert!(
                frame
                    .shapes
                    .iter()
                    .any(|s| matches!(&s.shape, Shape::Text(t) if t.galley.text().contains(name)))
            );
        }
        p.channels[MIC].source = None;
        p.outputs[0] = None;
        routes.remember(&devices, Layout::stream(&p));
        assert!(routes.names.is_empty());
    }
    #[test]
    fn narrow_rebind_edit_and_review_only_render_the_current_assignment() {
        let ctx = Context::default();
        let devices = devices();
        let mut c = Console::default();
        c.sources[1] = Some(Feed::Output([4; 32]));
        c.destinations[2] = Some([5; 32]);
        for (pid, mut layout) in [
            (PID, Layout::desk(&c)),
            (0xd06, Layout::stream(&Preset::default())),
        ] {
            let previous = layout;
            let frame = crate::ui::offscreen_frame(&ctx, Default::default(), |ui| {
                ui.set_width(268.);
                layout.select(ui, pid, &devices);
                assert!(layout.review(ui, pid, &devices, false).is_none());
            });
            assert!(layout == previous);
            assert!(!frame.shapes.is_empty());
        }
    }
}
