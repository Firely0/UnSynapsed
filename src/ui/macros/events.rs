//! Timeline operations. Positions are gaps between rows. Pairs are derived
//! from the current event order, never stored as fragile row numbers.
use super::*;
use std::{collections::BTreeMap, ops::Range};

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Tool {
    Delay,
    Key,
    Mouse,
    Macro,
    Launch,
    Command,
    Text,
    Loop,
    Wheel,
    Cursor,
    Media,
    Profile,
    Lighting,
}
impl Tool {
    pub(super) const ALL: [(Self, &'static str, &'static str); 13] = [
        (Self::Delay, "DELAY", "delay"),
        (Self::Key, "KEYBOARD FUNCTION", "keys"),
        (Self::Mouse, "MOUSE FUNCTION", "buttons"),
        (Self::Macro, "MACRO", "insert-macro"),
        (Self::Launch, "LAUNCH", "launch"),
        (Self::Command, "RUN COMMAND", "command"),
        (Self::Text, "TEXT FUNCTION", "text"),
        (Self::Loop, "LOOP", "loop"),
        (Self::Wheel, "SCROLL WHEEL", "scroll"),
        (Self::Cursor, "CURSOR POSITION", "cursor"),
        (Self::Media, "MEDIA KEY", "media"),
        (Self::Profile, "SWITCH DEVICE PROFILE", "layers"),
        (Self::Lighting, "SWITCH LIGHTING", "scene"),
    ];
    pub(super) fn unavailable(self, layout: MacroLayout) -> Option<&'static str> {
        match (self, layout) {
            (Tool::Delay, MacroLayout::Sequence | MacroLayout::Phased) => {
                Some(tr("Use Standard Macro for recorded and inserted delays."))
            }
            (Tool::Macro, MacroLayout::Phased) => Some(tr(
                "Use Standard or Sequence Macro to insert another macro.",
            )),
            _ => None,
        }
    }
    fn rows(self) -> Vec<Step> {
        use Step::*;
        match self {
            Self::Delay => vec![Delay(0)],
            Self::Key => vec![Down(0), Up(0)],
            Self::Mouse => vec![UnassignedMouse(true), UnassignedMouse(false)],
            Self::Loop => vec![LoopStart(1), LoopEnd],
            Self::Wheel => vec![Wheel(true)],
            Self::Text => vec![Text(String::new())],
            Self::Launch => vec![Launch {
                website: false,
                target: String::new(),
            }],
            Self::Command => vec![RunCommand(String::new())],
            Self::Macro => vec![Macro(String::new())],
            Self::Cursor => vec![Cursor(0, 0)],
            Self::Media => vec![Media(0xcd), Media(0)],
            Self::Profile | Self::Lighting => {
                vec![Switch(Box::new(crate::bindings::switch::Action::Choose {
                    lighting: self == Self::Lighting,
                    source: serde_json::Value::Null,
                }))]
            }
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Drag {
    Tool(Tool),
    Row { index: usize, from_grip: bool },
}

/// A held button is a bit in a mask. Do not treat a chord as one press
/// followed by a release of every button.
pub(super) fn mouse_delta(steps: &[Step], i: usize) -> Option<(u8, bool)> {
    if let Step::MouseEdge(bit, down) = steps[i] {
        return Some((bit, down));
    }
    let Step::Buttons(now) = steps[i] else {
        return None;
    };
    let old = steps[..i]
        .iter()
        .rev()
        .find_map(|s| match s {
            Step::Buttons(v) => Some(*v),
            _ => None,
        })
        .unwrap_or(0);
    let bit = old ^ now;
    bit.is_power_of_two().then_some((bit, now & bit != 0))
}

#[derive(Default)]
pub(super) struct Pairs {
    pub(super) other: Vec<Option<usize>>,
    pub(super) depth: Vec<usize>,
    // Button reports store absolute masks. Preserve which bits each row
    // actually changes, including simultaneous changes from imported macros.
    changes: Vec<u8>,
    chords: BTreeMap<(usize, u8), usize>,
    overlaps: BTreeSet<usize>,
}
impl Pairs {
    pub(super) fn new(steps: &[Step]) -> Self {
        Self::scan(steps, 0..steps.len(), None)
    }

    // Index by original row ID even when simulating a drag. This catches a
    // release changing owners even when the final keys and masks balance.
    fn scan(steps: &[Step], order: impl Iterator<Item = usize>, source: Option<&Self>) -> Self {
        let mut other = vec![None; steps.len()];
        let mut depth = Vec::with_capacity(steps.len());
        let mut changes = vec![0; steps.len()];
        let mut chords = BTreeMap::new();
        let mut overlaps = BTreeSet::new();
        let mut loops = Vec::new();
        let mut keys: [Vec<usize>; 256] = std::array::from_fn(|_| Vec::new());
        let mut mouse = [None; 8];
        let mut blank = vec![];
        let mut doubles = vec![];
        let mut mask = 0u8;
        let mut media = None;
        for i in order {
            let mut level = loops.len();
            let partner = match steps[i] {
                Step::LoopStart(_) => {
                    loops.push(i);
                    None
                }
                Step::LoopEnd => {
                    level = level.saturating_sub(1);
                    loops.pop()
                }
                Step::Down(k) => {
                    let stack = &mut keys[k as usize];
                    if k != 0 && !stack.is_empty() {
                        overlaps.insert(i);
                    }
                    stack.push(i);
                    None
                }
                Step::Up(k) => keys[k as usize].pop(),
                Step::DoubleClick(true) => {
                    doubles.push(i);
                    None
                }
                Step::DoubleClick(false) => doubles.pop(),
                Step::UnassignedMouse(true) => {
                    blank.push(i);
                    None
                }
                Step::UnassignedMouse(false) => blank.pop(),
                Step::Media(0) => media.take(),
                Step::Media(_) => {
                    if media.replace(i).is_some() {
                        overlaps.insert(i);
                    }
                    None
                }
                Step::Buttons(now) => {
                    let change = source.map_or(mask ^ now, |old| old.changes[i]);
                    changes[i] = change;
                    mask ^= change;
                    if (mask ^ now) & change != 0 {
                        overlaps.insert(i);
                    }
                    for (n, slot) in mouse.iter_mut().enumerate() {
                        let bit = 1u8 << n;
                        if change & bit == 0 {
                            continue;
                        }
                        if mask & bit != 0 {
                            *slot = Some(i);
                        } else if let Some(j) = slot.take() {
                            if change.is_power_of_two() && changes[j].is_power_of_two() {
                                other[i] = Some(j);
                                other[j] = Some(i);
                            } else {
                                chords.insert((i, bit), j);
                                chords.insert((j, bit), i);
                            }
                        }
                    }
                    None
                }
                _ => None,
            };
            if let Some(j) = partner {
                other[i] = Some(j);
                other[j] = Some(i);
            }
            depth.push(level);
        }
        Self {
            other,
            depth,
            changes,
            chords,
            overlaps,
        }
    }
    pub(super) fn block(&self, i: usize) -> Option<Range<usize>> {
        let j = (*self.other.get(i)?)?;
        Some(i.min(j)..i.max(j) + 1)
    }
    pub(super) fn complete(&self, mut rows: BTreeSet<usize>) -> BTreeSet<usize> {
        let partners = rows
            .iter()
            .filter_map(|&i| self.other[i])
            .collect::<Vec<_>>();
        rows.extend(partners);
        if !self.chords.is_empty() {
            let mut pending: Vec<_> = rows.iter().copied().collect();
            while let Some(i) = pending.pop() {
                for (_, &other) in self.chords.range((i, 0)..=(i, u8::MAX)) {
                    if rows.insert(other) {
                        pending.push(other);
                    }
                }
            }
        }
        rows
    }

    fn rebuild(&self, i: usize, step: &mut Step, mask: &mut u8) {
        if let Step::Buttons(state) = step {
            *mask ^= self.changes[i];
            *state = *mask;
        }
    }

    fn clip(&self, steps: &[Step], rows: &BTreeSet<usize>) -> Vec<Step> {
        let mut mask = 0;
        rows.iter()
            .map(|&i| {
                let mut step = steps[i].clone();
                self.rebuild(i, &mut step, &mut mask);
                step
            })
            .collect()
    }
}

/// Clipboard rows start with no inputs held. Rebase each report onto the
/// destination chord and leave the surrounding press/release pairs intact.
fn insert_rows(steps: &mut Vec<Step>, at: usize, mut clip: Vec<Step>) -> bool {
    if clip.is_empty()
        || crate::bindings::motion::size(steps) + crate::bindings::motion::size(&clip) > 100_000
    {
        return false;
    }
    if at == 0
        && matches!(steps.first(), Some(Step::Part(_)))
        && !matches!(clip.first(), Some(Step::Part(MacroPart::Sequence)))
    {
        return false;
    }
    if clip.iter().any(|s| matches!(s, Step::Part(_))) {
        let mut draft = steps.clone();
        draft.splice(at..at, clip.iter().cloned());
        if parts::layout(&draft).is_err() {
            return false;
        }
    }
    let mut keys = [false; 256];
    let mut buttons = 0;
    let mut media = false;
    for step in &steps[..at] {
        match *step {
            Step::Down(k) => keys[k as usize] = true,
            Step::Up(k) => keys[k as usize] = false,
            Step::Media(code) => media = code != 0,
            Step::Buttons(state) => buttons = state,
            _ => {}
        }
    }
    let mut pending_keys = [false; 256];
    let mut pending_buttons = 0;
    let mut pending_media = false;
    for step in &mut clip {
        match *step {
            Step::Down(k) | Step::Up(k) if k != 0 => {
                let down = matches!(step, Step::Down(_));
                if keys[k as usize] || (down && pending_keys[k as usize]) {
                    return false;
                }
                pending_keys[k as usize] = down;
            }
            Step::Media(code) => {
                if media || (pending_media && code != 0) {
                    return false;
                }
                pending_media = code != 0;
            }
            Step::Buttons(ref mut state) => {
                if *state & buttons != 0 {
                    return false;
                }
                pending_buttons = *state;
                *state |= buttons;
            }
            _ => {}
        }
    }
    // An unfinished local draft can be inserted, provided later reports
    // cannot release or take over its unfinished inputs.
    if steps[at..].iter().any(|step| match *step {
        Step::Down(k) | Step::Up(k) => pending_keys[k as usize],
        Step::Media(_) => pending_media,
        Step::Buttons(_) => pending_buttons != 0,
        _ => false,
    }) {
        return false;
    }
    steps.splice(at..at, clip);
    true
}

impl Editor {
    pub(super) fn insert_at(&self, count: usize) -> usize {
        if self.all {
            return count;
        }
        self.extra
            .last()
            .copied()
            .into_iter()
            .chain(self.row)
            .chain(self.anchor)
            .max()
            .map_or(count, |i| (i + 1).min(count))
    }
    pub(super) fn selected(&self, i: usize) -> bool {
        self.all
            || self.extra.contains(&i)
            || self.row.is_some_and(|r| {
                let a = self.anchor.unwrap_or(r);
                (a.min(r)..=a.max(r)).contains(&i)
            })
    }
    // A phase title is never a clipboard event, even inside a shift selection.
    pub(super) fn action_counts(&self, steps: &[Step]) -> (usize, usize) {
        if let Some(commands) = Commands::new(steps) {
            return (
                commands.leaders().filter(|&i| self.selected(i)).count(),
                commands.len(),
            );
        }
        let mut total = steps.len();
        let mut selected = self.selected_count(total);
        if let Some(headers) = phases::Rows::new(steps, self.phase).headers() {
            total -= headers.len();
            for marker in headers {
                if self.selected(marker) {
                    selected = selected.saturating_sub(1);
                }
            }
        }
        (selected, total)
    }
    pub(super) fn action_indices(&self, steps: &[Step]) -> BTreeSet<usize> {
        if let Some(commands) = Commands::new(steps) {
            return commands.selected(self);
        }
        let mut rows = self.indices(steps.len());
        if let Some(headers) = phases::Rows::new(steps, self.phase).headers() {
            for i in headers {
                rows.remove(&i);
            }
        }
        rows
    }
    fn selected_count(&self, count: usize) -> usize {
        if self.all {
            return count;
        }
        self.extra.len()
            + self
                .row
                .map_or(0, |i| i.abs_diff(self.anchor.unwrap_or(i)) + 1)
    }
    pub(super) fn indices(&self, count: usize) -> BTreeSet<usize> {
        if self.all {
            return (0..count).collect();
        }
        let mut rows = self.extra.clone();
        if let Some(i) = self.row {
            let a = self.anchor.unwrap_or(i);
            rows.extend(a.min(i)..=a.max(i));
        }
        rows.retain(|i| *i < count);
        rows
    }
    pub(super) fn select_rows(&mut self, mut rows: BTreeSet<usize>) {
        self.clear_selection();
        if let (Some(&lo), Some(&hi)) = (rows.first(), rows.last()) {
            if hi - lo + 1 == rows.len() {
                self.set_range(lo..hi + 1);
            } else {
                self.row = rows.pop_last();
                self.extra = rows;
            }
            self.show_properties = true;
        }
    }
    pub(super) fn focus_event(&mut self, i: usize) {
        self.clear_selection();
        self.row = Some(i);
        self.show_properties = true;
    }
    pub(super) fn insert_at_gap(
        &mut self,
        seq: &mut Sequence,
        at: usize,
        steps: Vec<Step>,
    ) -> bool {
        let at = at.min(seq.steps.len());
        let n = steps.len();
        if !insert_rows(&mut seq.steps, at, steps) {
            return false;
        }
        self.show_phase(&seq.steps, at + n - 1);
        let last = at + n - 1;
        let focus = Commands::new(&seq.steps)
            .filter(|c| c.len() > 0)
            .map_or(last, |c| c.leader(c.number(last)));
        self.focus_event(focus);
        self.reveal = true;
        true
    }
    pub(super) fn copy_rows(&self, steps: &[Step]) -> Vec<Step> {
        if let Some(c) = Commands::new(steps) {
            return c.copy(steps, &c.selected(self));
        }
        let pairs = Pairs::new(steps);
        pairs.clip(steps, &pairs.complete(self.action_indices(steps)))
    }
    pub(super) fn row_action(&mut self, steps: &mut Vec<Step>, action: RowAction) {
        if let Some(c) = Commands::new(steps) {
            return c.edit(self, steps, action);
        }
        let rows = self.action_indices(steps);
        let (Some(&start), Some(&last)) = (rows.first(), rows.last()) else {
            return;
        };
        let pairs = Pairs::new(steps);
        if matches!(action, RowAction::Delete) && rows.len() == self.action_counts(steps).1 {
            *steps = parts::layout(steps)
                .unwrap_or(MacroLayout::Standard)
                .initial();
            self.phase = Default::default();
            self.clear_selection();
            return;
        }
        if rows.iter().any(|&i| matches!(steps[i], Step::Part(_))) {
            // Protect phase headers. A sequence separator can be removed to
            // combine adjacent commands or split off a new one.
            if !matches!(action, RowAction::Delete)
                || rows.iter().any(|&i| {
                    i == 0
                        || matches!(
                            steps[i],
                            Step::Part(MacroPart::Press | MacroPart::Hold | MacroPart::Release)
                        )
                })
            {
                return;
            }
        }
        match action {
            RowAction::Earlier if start > 0 => self.move_to(steps, rows, start - 1, &pairs),
            RowAction::Later if last + 1 < steps.len() => {
                self.move_to(steps, rows, last + 2, &pairs)
            }
            RowAction::Duplicate => {
                let rows = pairs.complete(rows);
                let at = rows.last().copied().unwrap_or(last) + 1;
                let copy = if rows.len() == 1 {
                    match steps[start] {
                        Step::MouseEdge(bit, _) => vec![Step::Buttons(bit), Step::Buttons(0)],
                        Step::Down(k) | Step::Up(k) => vec![Step::Down(k), Step::Up(k)],
                        Step::DoubleClick(_) => {
                            vec![Step::DoubleClick(true), Step::DoubleClick(false)]
                        }
                        Step::UnassignedMouse(_) => {
                            vec![Step::UnassignedMouse(true), Step::UnassignedMouse(false)]
                        }
                        _ => pairs.clip(steps, &rows),
                    }
                } else {
                    pairs.clip(steps, &rows)
                };
                let count = copy.len();
                if insert_rows(steps, at, copy) {
                    self.set_range(at..at + count);
                    self.show_phase(steps, at);
                }
            }
            RowAction::Delete => {
                let mut remove = pairs.complete(rows.clone());
                remove.retain(|&i| {
                    // Ordinary press/release rows are independently editable.
                    // A compound report has several simultaneous transitions.
                    rows.contains(&i)
                        || matches!(
                            steps[i],
                            Step::LoopStart(_) | Step::LoopEnd | Step::Media(_)
                        )
                        || matches!(steps[i], Step::Buttons(_)) && pairs.other[i].is_none()
                });
                let mut index = 0;
                let mut mask = 0;
                steps.retain_mut(|step| {
                    let i = index;
                    index += 1;
                    if remove.contains(&i) {
                        return false;
                    }
                    if let Step::Buttons(before) = *step
                        && pairs.other[i].is_some_and(|j| remove.contains(&j))
                    {
                        let bit = pairs.changes[i];
                        *step = Step::MouseEdge(bit, before & bit != 0);
                    } else {
                        pairs.rebuild(i, step, &mut mask);
                    }
                    true
                });
                self.clear_selection();
            }
            _ => {}
        }
    }
    pub(super) fn drag_rows(&self, i: usize, steps: &[Step]) -> BTreeSet<usize> {
        if self.selected(i) {
            self.action_indices(steps)
        } else {
            [i].into()
        }
    }
    pub(super) fn move_to(
        &mut self,
        steps: &mut Vec<Step>,
        rows: BTreeSet<usize>,
        at: usize,
        pairs: &Pairs,
    ) {
        let Some((order, start)) = move_order(steps, &rows, at, pairs) else {
            return;
        };
        let mut old = std::mem::take(steps)
            .into_iter()
            .map(Some)
            .collect::<Vec<_>>();
        let mut mask = 0;
        *steps = order
            .into_iter()
            .map(|i| {
                let mut step = old[i].take().unwrap();
                pairs.rebuild(i, &mut step, &mut mask);
                step
            })
            .collect();
        if let Some(c) = Commands::new(steps) {
            c.focus(self, start, rows.len());
        } else {
            self.set_range(start..start + rows.len());
            self.show_phase(steps, start);
        }
        self.show_properties = true;
        self.reveal = false;
    }
}

/// Validate by original row identity. Merely balancing marker counts would
/// allow a nested loop to steal its parent's closing marker.
pub(super) fn move_order(
    steps: &[Step],
    rows: &BTreeSet<usize>,
    at: usize,
    pairs: &Pairs,
) -> Option<(Vec<usize>, usize)> {
    if rows.is_empty()
        || at > steps.len()
        || pairs.other.len() != steps.len()
        || rows.last().is_some_and(|&i| i >= steps.len())
    {
        return None;
    }
    if let Some(c) = Commands::new(steps) {
        return c.moved(rows, at);
    }
    if rows.iter().any(|&i| matches!(steps[i], Step::Part(_)))
        || (at == 0 && matches!(steps.first(), Some(Step::Part(_))))
    {
        return None;
    }
    let mut order = (0..steps.len())
        .filter(|i| !rows.contains(i))
        .collect::<Vec<_>>();
    let start = at - rows.range(..at).count();
    order.splice(start..start, rows.iter().copied());
    if steps.iter().any(|s| matches!(s, Step::Part(_))) {
        let mut depth = 0i32;
        for index in &order {
            match steps[*index] {
                Step::LoopStart(_) => depth += 1,
                Step::LoopEnd => depth -= 1,
                Step::Part(_) if depth != 0 => return None,
                _ => (),
            }
        }
    }
    let next = Pairs::scan(steps, order.iter().copied(), Some(pairs));
    if next.other != pairs.other || next.chords != pairs.chords || next.overlaps != pairs.overlaps {
        return None;
    }
    Some((order, start))
}

impl App {
    pub(super) fn add_tool(&mut self, tool: Tool, at: usize) {
        let mut rows = tool.rows();
        if crate::bindings::motion::size(&self.seq.steps) + rows.len() > 100_000 {
            self.info("The timeline is full.");
            return;
        }
        let before = self.seq.clone();
        let mut pos = at.min(self.seq.steps.len());
        Editor::prepare_insert(&self.seq.steps, &mut pos, &mut rows);
        let focus = pos + usize::from(matches!(rows.first(), Some(Step::Part(_))));
        if !self.editor.insert_at_gap(&mut self.seq, pos, rows) {
            self.info("Release the held input before inserting that action.");
            return;
        }
        self.editor.remember(before);
        self.editor.focus_event(focus);
        if matches!(tool, Tool::Profile | Tool::Lighting) {
            self.editor.show_properties = true;
        }
        self.editor.reveal = true;
    }
    pub(super) fn wrap_selection(&mut self) {
        if crate::bindings::motion::size(&self.seq.steps) > 99_998 {
            return;
        }
        let Some(range) = self.editor.selection(self.seq.steps.len()) else {
            return;
        };
        let pairs = Pairs::new(&self.seq.steps);
        if range.clone().any(|i| {
            matches!(self.seq.steps[i], Step::Part(_))
                || matches!(self.seq.steps[i], Step::LoopStart(_) | Step::LoopEnd)
                    && !pairs.other[i].is_some_and(|j| range.contains(&j))
        }) {
            self.msg = "Select both ends of any included loop.".into();
            return;
        }
        self.seq.steps.insert(range.end, Step::LoopEnd);
        self.seq.steps.insert(range.start, Step::LoopStart(1));
        self.editor.focus_event(range.start);
    }
}
