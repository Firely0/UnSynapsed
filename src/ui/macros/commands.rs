//! A sequence press plays one whole command. Ordinary clicks/keystrokes
//! are two local edges but a single editable, draggable command in the UI.
//! Keep imported compound commands and unfinished drafts fully expanded.
use super::events::Pairs;
use super::*;
use std::ops::Range;

pub(super) struct Commands {
    // Indices of the leading Part, followed by one past the last action.
    boundaries: Vec<usize>,
}

impl Commands {
    pub fn new(steps: &[Step]) -> Option<Self> {
        use Step::*;
        let marker = Part(MacroPart::Sequence);
        if steps.first() != Some(&marker) {
            return None;
        }
        if steps.len() == 1 {
            return Some(Self {
                boundaries: vec![1],
            });
        }
        let mut boundaries = vec![0];
        let mut i = 0;
        while i < steps.len() {
            if steps[i] != marker {
                return None;
            }
            let len = match &steps[i + 1..] {
                [Down(a), Up(b), ..] if a == b => 2,
                [Buttons(mask), Buttons(0), ..] if mask.count_ones() == 1 => 2,
                [UnassignedMouse(true), UnassignedMouse(false), ..]
                | [DoubleClick(true), DoubleClick(false), ..]
                | [Media(1..), Media(0), ..] => 2,
                [
                    Wheel(_)
                    | HorizontalWheel(_)
                    | Audio(_)
                    | Switch(_)
                    | Text(_)
                    | Macro(_)
                    | LegacyMacro(_)
                    | RunCommand(_)
                    | Launch { .. }
                    | Cursor(..)
                    | MouseDelta(..)
                    | Foreground(..)
                    | Offset(..)
                    | Path(_),
                    ..,
                ] => 1,
                _ => return None,
            };
            i += 1 + len;
            boundaries.push(i);
        }
        Some(Self { boundaries })
    }
    pub fn len(&self) -> usize {
        self.boundaries.len() - 1
    }
    pub fn gap(&self, n: usize) -> usize {
        self.boundaries[n.min(self.len())]
    }
    pub fn number(&self, row: usize) -> usize {
        self.boundaries
            .partition_point(|&i| i <= row)
            .saturating_sub(1)
    }
    pub fn leader(&self, n: usize) -> usize {
        self.boundaries[n] + 1
    }
    pub fn leaders(&self) -> impl Iterator<Item = usize> + '_ {
        self.boundaries[..self.len()].iter().map(|i| i + 1)
    }
    fn range(&self, n: usize) -> Range<usize> {
        self.boundaries[n]..self.boundaries[n + 1]
    }
    pub fn next_gap(&self, at: usize) -> usize {
        self.gap(self.boundaries.partition_point(|&i| i < at))
    }
    pub fn moved(&self, rows: &BTreeSet<usize>, at: usize) -> Option<(Vec<usize>, usize)> {
        // The timeline and the arrow controls only move complete rows.
        let dst = self.boundaries.binary_search(&at).ok()?;
        let mut order = Vec::new();
        let mut moved = Vec::new();
        let mut start = 0;
        for (n, row) in self.leaders().enumerate() {
            if rows.contains(&row) {
                moved.extend(self.range(n));
            } else {
                if n < dst {
                    start += self.range(n).len();
                }
                order.extend(self.range(n));
            }
        }
        if moved.is_empty() {
            return None;
        }
        order.splice(start..start, moved);
        Some((order, start))
    }
    pub fn selected(&self, ed: &Editor) -> BTreeSet<usize> {
        self.leaders().filter(|&i| ed.selected(i)).collect()
    }
    pub fn copy(&self, steps: &[Step], rows: &BTreeSet<usize>) -> Vec<Step> {
        rows.iter()
            .flat_map(|i| steps[self.range(self.number(*i))].iter().cloned())
            .collect()
    }
    pub fn edit(&self, ed: &mut Editor, steps: &mut Vec<Step>, op: RowAction) {
        let rows = self.selected(ed);
        let (Some(&a), Some(&b)) = (rows.first(), rows.last()) else {
            return;
        };
        let lo = self.number(a);
        let hi = self.number(b);
        match op {
            RowAction::Delete => {
                let mut i = 0;
                steps.retain(|_| {
                    let drop = rows.contains(&self.leader(self.number(i)));
                    i += 1;
                    !drop
                });
                if steps.is_empty() {
                    *steps = MacroLayout::Sequence.initial();
                }
                ed.clear_selection();
            }
            RowAction::Duplicate => {
                let at = self.gap(hi + 1);
                let copy = self.copy(steps, &rows);
                if crate::bindings::motion::size(steps) + crate::bindings::motion::size(&copy)
                    > 100_000
                {
                    return;
                }
                steps.splice(at..at, copy);
                if let Some(new) = Self::new(steps) {
                    new.focus(ed, at, rows.len());
                }
            }
            RowAction::Earlier if lo > 0 => {
                ed.move_to(steps, rows, self.gap(lo - 1), &Pairs::new(steps))
            }
            RowAction::Later if hi + 1 < self.len() => {
                ed.move_to(steps, rows, self.gap(hi + 2), &Pairs::new(steps))
            }
            _ => (),
        }
    }
    pub fn focus(&self, ed: &mut Editor, marker: usize, n: usize) {
        let first = self.number(marker);
        ed.select_rows(self.leaders().skip(first).take(n).collect());
    }
}
