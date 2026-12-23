//! Press, hold, and release are fixed, independently editable sections.
//! View state never becomes macro data. Paint, scrolling and drop targets
//! all use the same visible row geometry, including closed sections.
use super::*;
use std::ops::Range;

const HEADER: f32 = 50.;
pub(super) const ROW: f32 = 42.;
const LABELS: [&str; 3] = ["On Press", "While Held", "On Release"];
const HINTS: [&str; 3] = [
    "Run these actions once when the button is pressed.",
    "Repeat these actions for as long as the button stays down.",
    "Run these actions once when the button is released.",
];
#[derive(Default, Clone, Copy)]
pub(super) struct State {
    pub active: usize,
    pub closed: [bool; 3],
}

#[derive(Default, Clone, Copy)]
struct Section {
    marker: usize,
    end: usize,
    y: f32,
    closed: bool,
}
impl Section {
    fn body(self) -> Range<usize> {
        self.marker + 1..self.end
    }
    fn height(self) -> f32 {
        HEADER
            + if self.closed {
                0.
            } else {
                self.body().len() as f32 * ROW
            }
    }
}
pub(super) struct Rows {
    pub commands: Option<Commands>,
    sections: Option<[Section; 3]>,
    count: usize,
}
impl Rows {
    pub fn new(steps: &[Step], state: State) -> Self {
        let count = steps.len();
        let mut rows = Self {
            count,
            commands: Commands::new(steps),
            sections: None,
        };
        if !matches!(steps.first(), Some(Step::Part(MacroPart::Press))) {
            return rows;
        }
        let mut sections = [Section::default(); 3];
        let mut markers = steps
            .iter()
            .enumerate()
            .filter_map(|(i, row)| {
                if let Step::Part(p) = row {
                    Some((i, *p))
                } else {
                    None
                }
            })
            .peekable();
        let mut y = 0.;
        for (j, p) in [MacroPart::Press, MacroPart::Hold, MacroPart::Release]
            .into_iter()
            .enumerate()
        {
            let Some((marker, kind)) = markers.next() else {
                return rows;
            };
            if p != kind {
                return rows;
            }
            let end = markers.peek().map_or(count, |&(k, _)| k);
            sections[j] = Section {
                marker,
                end,
                y,
                closed: state.closed[j] && end > marker + 1,
            };
            y += sections[j].height();
        }
        if markers.next().is_none() {
            rows.sections = Some(sections);
        }
        rows
    }
    pub fn headers(&self) -> Option<[usize; 3]> {
        self.sections.map(|ss| ss.map(|s| s.marker))
    }
    pub fn header(&self, index: usize) -> Option<usize> {
        self.sections
            .as_ref()?
            .iter()
            .position(|s| s.marker == index)
    }
    pub fn part(&self, index: usize) -> Option<usize> {
        self.sections
            .as_ref()?
            .iter()
            .position(|s| s.marker <= index && index < s.end)
    }
    pub fn size(&self) -> f32 {
        if let Some(c) = &self.commands {
            return c.len() as f32 * ROW;
        }
        self.sections
            .map_or(self.count as f32 * ROW, |s| s[2].y + s[2].height())
    }
    pub fn top(&self, index: usize) -> f32 {
        if let Some(c) = &self.commands {
            return c.number(index) as f32 * ROW;
        }
        let Some(ss) = &self.sections else {
            return index.min(self.count) as f32 * ROW;
        };
        let Some(s) = ss.iter().find(|s| index < s.end) else {
            return self.size();
        };
        if index <= s.marker {
            return s.y;
        }
        s.y + HEADER
            + if s.closed {
                0.
            } else {
                ROW * (index - s.marker - 1) as f32
            }
    }
    // Limit painting and hit testing to rows within the scroll viewport.
    pub fn visible(&self, v: Rect) -> Vec<usize> {
        let range = |y: f32, start: usize, end: usize| {
            let lo = start + ((v.min.y - y) / ROW).floor().max(0.) as usize;
            let hi = start + ((v.max.y - y) / ROW).ceil().max(0.) as usize + 1;
            lo.min(end)..hi.min(end)
        };
        if let Some(c) = &self.commands {
            return range(0., 0, c.len()).map(|n| c.leader(n)).collect();
        }
        let Some(ss) = self.sections else {
            return range(0., 0, self.count).collect();
        };
        let mut rows = Vec::new();
        for s in ss {
            if s.y + HEADER >= v.min.y && s.y <= v.max.y {
                rows.push(s.marker)
            }
            if !s.closed {
                rows.extend(range(s.y + HEADER, s.marker + 1, s.end))
            }
        }
        rows
    }
    pub fn gap(&self, y: f32) -> usize {
        if let Some(c) = &self.commands {
            return c.gap((y / ROW).ceil() as usize);
        }
        if let Some(ss) = self.sections {
            for s in ss {
                if y <= s.y + HEADER {
                    return s.marker + 1;
                }
                if !s.closed && y <= s.y + s.height() {
                    return (s.marker + 1 + ((y - s.y - HEADER) / ROW).ceil() as usize).min(s.end);
                }
            }
            return self.count;
        }
        ((y / ROW).ceil() as usize).min(self.count)
    }
    pub fn end(&self, phase: usize) -> Option<usize> {
        self.sections?.get(phase).map(|s| s.end)
    }
    pub fn paint_header(&self, ui: &mut Ui, r: Rect, phase: usize, active: usize) -> Option<Op> {
        let section = self.sections?[phase];
        let available = !section.body().is_empty();
        let radio = r.left_center() + vec2(22., 0.);
        ui.painter().rect_filled(r, 0, PANEL);
        line(ui, r.left_bottom(), r.right_bottom(), BG);
        let id = ui.id().with(("phase", phase));
        let hit_radio = hit(ui, r.with_max_x(r.right() - 110.), id.with("radio"));
        ui.painter().circle_stroke(
            radio,
            9.,
            Stroke::new(
                1.,
                if hit_radio.hovered() {
                    GREEN
                } else {
                    Color32::from_gray(127)
                },
            ),
        );
        if active == phase {
            ui.painter().circle_filled(radio, 5., GREEN);
        }
        text(
            ui,
            radio + vec2(20., 0.),
            Align2::LEFT_CENTER,
            tr(LABELS[phase]),
            14.,
            INK,
        );
        let tip = radio + vec2(108., 0.);
        ui.painter().circle_filled(tip, 7., EDGE);
        text(ui, tip, Align2::CENTER_CENTER, "?", 11., INK);
        if hit_radio.on_hover_text(tr(HINTS[phase])).clicked() {
            return Some(Op::Select(phase));
        }
        let c = r.right_center();
        let record = c - vec2(90., 0.);
        let hot = ui.rect_contains_pointer(r);
        let button = hit(
            ui,
            Rect::from_center_size(record, Vec2::splat(24.)),
            id.with("record"),
        );
        if hot {
            if button.hovered() {
                ui.painter().rect_filled(button.rect, 4, BG);
            }
            ui.painter().circle_filled(record, 6.5, INK);
            ui.painter()
                .circle_filled(record, 4.5, Color32::from_rgb(213, 56, 64));
        }
        if button.on_hover_text(tr("Record in this section")).clicked() {
            return Some(Op::Record(phase));
        }
        if available {
            let mut controls = child(ui, r, id.with("clear"));
            if !hot {
                controls.set_opacity(0.);
            }
            if timeline::trash(&mut controls, c - vec2(56., 0.), id.with("delete")) {
                return Some(Op::Clear(phase));
            }
        }
        let at = c - vec2(22., 0.);
        let stroke = Stroke::new(1.7, if available { INK } else { EDGE });
        let dir = if section.closed { -1. } else { 1. };
        ui.painter().add(Shape::line(
            vec![
                at + vec2(-5., dir * 2.5),
                at - vec2(0., dir * 2.5),
                at + vec2(5., dir * 2.5),
            ],
            stroke,
        ));
        if available
            && hit(
                ui,
                Rect::from_center_size(at, Vec2::splat(24.)),
                id.with("fold"),
            )
            .on_hover_text(if section.closed {
                tr("Expand")
            } else {
                tr("Collapse")
            })
            .clicked()
        {
            return Some(Op::Fold(phase));
        }
        None
    }
}

pub(super) enum Op {
    Select(usize),
    Fold(usize),
    Record(usize),
    Clear(usize),
}
impl Editor {
    pub(super) fn phase_op(&mut self, seq: &mut Sequence, op: Op) -> bool {
        let Some(ss) = Rows::new(&seq.steps, self.phase).sections else {
            return false;
        };
        self.clear_selection();
        self.drag = None;
        self.show_properties = false;
        match op {
            Op::Select(n) => self.phase.active = n,
            Op::Fold(n) => self.phase.closed[n] = !ss[n].closed,
            Op::Record(n) => {
                self.phase.active = n;
                self.phase.closed[n] = false;
                return true;
            }
            Op::Clear(n) => {
                let rows = ss[n].body();
                if !rows.is_empty() {
                    self.remember(seq.clone());
                    seq.steps.drain(rows);
                }
                self.phase.closed[n] = false;
            }
        }
        false
    }
    pub(super) fn show_phase(&mut self, steps: &[Step], row: usize) {
        if let Some(n) = Rows::new(steps, self.phase).part(row) {
            self.phase.active = n;
            self.phase.closed[n] = false;
        }
    }
}
