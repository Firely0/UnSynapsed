use super::*;
use crate::ui::offscreen_frame;
use eframe::egui::{Context, Event, PointerButton, Pos2, RawInput, Rect, Shape, vec2};

struct View {
    ctx: Context,
    row: Channel,
    pid: u16,
    ready: bool,
    focused: bool,
    sent: Vec<Request>,
}
impl View {
    fn new(pid: u16, muted: bool, level: f32) -> Self {
        let mut row = Channel {
            usb: Default::default(),
            id: "mock|input".into(),
            label: "Microphone A".into(),
            levels: vec![0.24],
            muted: Some(false),
        };
        let key = voice::input_route(pid, &row).source.unwrap();
        row.usb.sidetone = Some(Status::Verified(Reading::simulated(
            pid, key, [9; 32], muted, level,
        )));
        Self {
            ctx: Context::default(),
            row,
            pid,
            ready: true,
            focused: true,
            sent: vec![],
        }
    }
    fn frame(&mut self, events: Vec<Event>) -> Vec<(String, Pos2)> {
        let Some(Status::Verified(r)) = self.row.usb.sidetone else {
            panic!()
        };
        offscreen_frame(
            &self.ctx,
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(337., 620.))),
                events,
                focused: self.focused,
                ..Default::default()
            },
            |ui| {
                if let Some(request) =
                    editor(ui, self.pid, &self.row, "Headphones A", r, self.ready)
                {
                    self.sent.push(request);
                }
            },
        )
        .shapes
        .into_iter()
        .filter_map(|s| match s.shape {
            Shape::Text(t) => Some((
                t.galley.text().to_owned(),
                t.visual_bounding_rect().center(),
            )),
            _ => None,
        })
        .collect()
    }
    fn has(&mut self, label: &str) -> bool {
        self.frame(vec![]).iter().any(|(name, _)| name == label)
    }
    fn click(&mut self, label: &str) {
        let names = self.frame(vec![]);
        let pos = names
            .iter()
            .find(|(name, _)| name == label)
            .unwrap_or_else(|| panic!("Missing {label} in {names:?}"))
            .1;
        self.frame(vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            self.frame(vec![Event::PointerButton {
                pos,
                pressed,
                button: PointerButton::Primary,
                modifiers: Default::default(),
            }]);
        }
    }
}

#[test]
fn only_the_reviewed_monitor_command_leaves_the_card() {
    for (pid, label, muted, destination) in [
        (0x560, "Enable", true, "Off · -36 dB → On · -36 dB"),
        (0x56d, "Volume down", true, "Off · -36 dB → Off · -39 dB"),
        (0x59f, "Volume up", false, "On · -36 dB → On · -33 dB"),
        (0x5b6, "Disable", false, "On · -36 dB → Off · -36 dB"),
    ] {
        let mut view = View::new(pid, muted, -36.);
        assert_eq!(blocked(&view.row).is_some(), !muted);
        assert!(view.has("Microphone A → Headphones A"));
        assert!(!view.has("Confirm"));
        view.click(label);
        assert!(view.has(destination));
        view.click("Cancel");
        assert!(view.sent.is_empty() && !view.has("Confirm"));
        view.click(label);
        assert!(view.has("Confirm") && view.sent.is_empty());
        view.click("Confirm");
        assert_eq!(view.sent.len(), 1);
        let request = &view.sent[0];
        assert_eq!((request.pid, request.flow), (pid, Flow::Capture));
        let edit = request.edit.as_ref().unwrap();
        assert!(matches!(edit.change, Change::Sidetone(_)));
        edit.verify(&view.row).unwrap();
    }
}

#[test]
fn unsafe_or_stale_monitor_review_never_arms_or_sends() {
    let mut loud = View::new(0x59f, true, -10.);
    for label in ["Enable", "Volume up"] {
        loud.click(label);
        assert!(!loud.has("Confirm") && loud.sent.is_empty());
    }
    let mut view = View::new(0x56d, true, -30.);
    view.row.muted = Some(true);
    view.click("Enable");
    assert!(!view.has("Confirm"));
    view.row.muted = Some(false);
    view.ready = false;
    view.click("Enable");
    assert!(!view.has("Confirm"));
    view.ready = true;
    view.click("Enable");
    assert!(view.has("Confirm"));
    view.row.levels[0] = 0.99;
    assert!(!view.has("Confirm"));
    view.click("Enable");
    assert!(view.has("Confirm"));
    view.focused = false;
    assert!(!view.has("Confirm"));
    view.focused = true;
    view.click("Enable");
    assert!(view.has("Confirm"));
    view.row = View::new(view.pid, true, -18.).row;
    assert!(!view.has("Confirm") && view.sent.is_empty());
    view.row.usb.sidetone = Some(Status::Ambiguous);
    assert_eq!(blocked(&view.row), Some(AMBIGUOUS));
    for status in [Some(Status::Unavailable), None] {
        view.row.usb.sidetone = status;
        assert!(blocked(&view.row).is_none());
    }
}
