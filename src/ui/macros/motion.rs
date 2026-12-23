//! Draw an editor-only preview. Never move the OS pointer to preview a take.
use super::*;
use crate::bindings::motion::{Space, Stroke as Path};

fn draw(p: &Painter, r: Rect, path: &Path, progress: f64) {
    let r = r.shrink(9.);
    // Endpoints and extrema are computed on the full stroke. Only the
    // visual polyline is downsampled, never the events in the library.
    let mut bounds = Rect::from_min_max(Pos2::ZERO, Pos2::ZERO);
    let raw = |p: &crate::bindings::motion::Sample| pos2(p.x as f32, p.y as f32);
    for point in &path.samples {
        bounds.extend_with(raw(point));
    }
    let scale = (r.width() / bounds.width().max(1.)).min(r.height() / bounds.height().max(1.));
    let at = |pt| r.center() + (raw(pt) - bounds.center()) * scale;
    let stride = path.samples.len().div_ceil(1024).max(1);
    let mut points = Vec::new();
    let mut elapsed = 0;
    let total = path.duration();
    let mut here = None;
    for (i, pt) in path.samples.iter().enumerate() {
        let position = at(pt);
        let fraction = if total == 0 {
            i as f64 / (path.samples.len() - 1).max(1) as f64
        } else {
            elapsed as f64 / total as f64
        };
        if fraction <= progress {
            here = Some(position);
        }
        elapsed += u64::from(pt.wait);
        if i % stride == 0 || i + 1 == path.samples.len() {
            points.push(position);
        }
    }
    if let Some(start) = points.first() {
        p.circle_stroke(*start, 3., Stroke::new(1., INK));
    }
    if points.len() > 1 {
        p.add(Shape::line(points, Stroke::new(1.6, GREEN)));
    }
    if let Some(marker) = here {
        p.circle_filled(marker, 4.2, INK);
        p.circle_stroke(marker, 4.2, Stroke::new(1., PANEL));
    }
}
pub(super) fn hover(ui: &Ui, id: Id, row: Rect, at: Pos2, path: &Path) {
    let screen = ui.ctx().content_rect().shrink(6.);
    let size = vec2(226., 126.).min(screen.size());
    if size.min_elem() < 32. {
        return;
    }
    let y = if row.top() < screen.top() + 207. && row.bottom() + size.y + 6. < screen.bottom() {
        row.bottom() + 5.
    } else {
        row.top() - size.y - 5.
    };
    let corner = pos2(at.x, y).clamp(screen.min, screen.max - size);
    let bounds = Rect::from_min_size(corner, size);
    let p = ui.ctx().layer_painter(LayerId::new(Order::Tooltip, id));
    p.rect_filled(bounds, 3, PANEL);
    p.rect_stroke(bounds, 3, Stroke::new(1., EDGE), StrokeKind::Inside);
    let now = ui.input(|s| s.time);
    let frame = ui.ctx().cumulative_frame_nr();
    let origin = ui.data_mut(|d| {
        let start = d
            .get_temp::<(u64, f64)>(id)
            .filter(|(f, _)| frame.saturating_sub(*f) <= 1)
            .map_or(now, |(_, s)| s);
        d.insert_temp(id, (frame, start));
        start
    });
    let seconds = (path.duration() as f64 / 1000.).clamp(0.45, 5.);
    let progress = ((now - origin) % (seconds + 0.5) / seconds).clamp(0., 1.);
    draw(&p, bounds, path, progress);
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_millis(16));
}

pub(super) fn properties(ui: &mut Ui, path: &Path) -> Option<Step> {
    ui.label(tr("Mouse Movement"));
    let kind = match path.space {
        Space::Screen => tr("Screen"),
        Space::Window => tr("Foreground"),
        Space::Start => tr("Start Point"),
    };
    caption(ui, trf!("{0} · {1} positions", kind, path.samples.len()));
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 126.), Sense::hover());
    ui.painter().rect_filled(r, 3, BG);
    draw(ui.painter(), r, path, 1.);
    let mut t = path.duration() as f64 / 1000.;
    ui.label(tr("Duration"));
    ui.add(
        DragValue::new(&mut t)
            .range(0.0..=99999.999)
            .max_decimals(3)
            .speed(0.001)
            .suffix(" s")
            .clamp_existing_to_range(false),
    )
    .changed()
    .then(|| Step::Path(path.retimed((t * 1000.).round() as u32).into()))
}
