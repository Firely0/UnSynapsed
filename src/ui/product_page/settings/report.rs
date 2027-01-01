use super::*;
use crate::{
    catalog::system::screen::report::{self, Report},
    ui::file_browser::{Browser, Kind},
};
use std::path::{Path, PathBuf};

#[derive(Default)]
pub(in crate::ui::product_page) struct Viewer {
    files: Browser,
    path: Option<PathBuf>,
    report: Option<Report>,
    message: String,
    column: usize,
    samples: Vec<(usize, f64)>,
    row: Option<usize>,
}

impl Viewer {
    fn open() -> Self {
        let mut view = Self::default();
        #[cfg(windows)]
        match report::factory() {
            Ok(path) if path.is_file() => view.read(&path),
            Ok(_) => {
                view.message =
                    "Factory report unavailable. Choose the original display calibration CSV."
                        .into()
            }
            Err(e) => view.message = e.to_string(),
        }
        #[cfg(not(windows))]
        {
            view.message =
                "Choose a copy of the display calibration CSV from the original system.".into();
        }
        view
    }
    fn read(&mut self, path: &Path) {
        self.files.close();
        // Keep the chosen path available for retry, never old measurements.
        self.path = Some(path.to_owned());
        self.samples.clear();
        self.column = 0;
        self.row = None;
        self.report = match Report::load(path) {
            Ok(data) => {
                self.message.clear();
                Some(data)
            }
            Err(e) => {
                self.message = format!("Could not read this report. {e}");
                None
            }
        };
    }
    fn show(&mut self, ui: &mut Ui) -> bool {
        let screen = ui.ctx().content_rect().size();
        let mut close = false;
        let dialog = Modal::new(Id::new("display-calibration-report"))
            .frame(
                Frame::new()
                    .fill(PANEL)
                    .inner_margin(22)
                    .stroke(Stroke::new(1., EDGE)),
            )
            .show(ui.ctx(), |ui| {
                ui.set_width((screen.x - 96.).clamp(280., 942.));
                ui.horizontal_wrapped(|ui| {
                    heading(ui, tr("Display calibration report"));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        close = command(ui, tr("Close")).clicked()
                    });
                });
                ui.separator();

                if self.choose(ui) {
                    self.table(ui, screen.y);
                }
            });
        close || dialog.should_close()
    }

    fn choose(&mut self, ui: &mut Ui) -> bool {
        let selecting = self.files.kind().is_some();
        if !self.message.is_empty() {
            ui.label(notice(&self.message));
        }
        ui.horizontal_wrapped(|ui| {
            if command(
                ui,
                if selecting {
                    tr("Cancel")
                } else {
                    tr("Browse CSV…")
                },
            )
            .clicked()
            {
                self.files.toggle(Kind::Report, self.path.as_deref());
            }
            if let Some(path) = self.path.clone() {
                if command(ui, tr("Reload")).clicked() {
                    self.read(&path);
                }
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                ui.add(Label::new(name.as_ref()).truncate())
                    .on_hover_text(path.display().to_string());
            }
        });
        if self.files.kind().is_some() {
            if let Some(file) = self.files.show(ui) {
                self.read(&file);
            }
            return false;
        }

        self.report.is_some()
    }

    fn table(&mut self, ui: &mut Ui, height: f32) {
        let Some(report) = &self.report else { return };
        ui.horizontal_wrapped(|ui| {
            caption(
                ui,
                trf!(
                    "{0} rows · {1} columns",
                    report.records.len(),
                    report.columns
                ),
            );
            ui.label(tr("Plot column"));
            let prev = self.column;
            ComboBox::from_id_salt("report-plot-column")
                .selected_text(if prev == 0 {
                    tr("None").to_owned()
                } else {
                    prev.to_string()
                })
                .width(96.)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.column, 0, tr("None"));
                    for col in 1..=report.columns {
                        ui.selectable_value(&mut self.column, col, col.to_string());
                    }
                });
            if prev != self.column {
                self.samples = if self.column > 0 {
                    report.series(self.column - 1)
                } else {
                    Vec::new()
                };
            }
        });
        if self.column > 0 {
            plot(ui, &self.samples, &mut self.row);
        }
        let height = (height - 292. - if self.column > 0 { 163. } else { 0. }).clamp(115., 479.);

        if let Some((row, col)) = grid(ui, report, height, self.row, self.column) {
            self.row = row;
            if let Some(c) = col
                && self.column != c + 1
            {
                self.column = c + 1;
                self.samples = report.series(c);
            }
        }
        caption(
            ui,
            tr(
                "Select a cell to plot the numeric values in its column. Measurements and labels come directly from the file.",
            ),
        );
    }
}

fn grid(
    ui: &mut Ui,
    report: &Report,
    height: f32,
    selected_row: Option<usize>,
    column: usize,
) -> Option<(Option<usize>, Option<usize>)> {
    let mut pick = None;
    let col_width = (ui.available_width() - 58.) / (report.columns as f32);
    let col_width = col_width.clamp(132., 300.);
    let row_h = 26.;
    let scroll = ScrollArea::both()
        .id_salt(("report-data", &report.file))
        .max_height(height)
        .auto_shrink([false, true]);
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        scroll.show_rows(ui, row_h, report.records.len() + 1, |ui, rows| {
            for r in rows {
                let id = r.checked_sub(1);
                let line = id.map(|i| &report.records[i]);
                ui.horizontal(|ui| {
                    let label = if r == 0 {
                        "#".to_owned()
                    } else {
                        r.to_string()
                    };
                    if ui
                        .add_sized([54., row_h], Button::selectable(selected_row == id, label))
                        .clicked()
                    {
                        pick = Some((id, None));
                    }
                    for c in 0..report.columns {
                        let value = if let Some(row) = line {
                            row.get(c).unwrap_or("").to_string()
                        } else {
                            (c + 1).to_string()
                        };
                        let selected =
                            column == c + 1 || selected_row.is_some() && selected_row == id;
                        let short = value.replace(['\r', '\n', '\t'], " ");
                        let cell = ui
                            .add_sized(
                                [col_width, row_h],
                                Button::selectable(selected, short).truncate(),
                            )
                            .on_hover_text(&value);
                        if cell.clicked() {
                            pick = Some((id, Some(c)));
                        }
                    }
                });
            }
        });
    });

    pick
}

fn plot(ui: &mut Ui, points: &[(usize, f64)], row: &mut Option<usize>) {
    if points.is_empty() {
        caption(ui, tr("No numeric values in this column."));
        return;
    }
    let min = points.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
    let max = points.iter().map(|p| p.1).fold(f64::NEG_INFINITY, f64::max);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 123.), Sense::click());
    ui.painter().rect_filled(rect, 3, BG);
    let area = rect.shrink(8.);
    let position = |&(r, value): &(usize, f64)| {
        let x = (r - points[0].0) as f32 / (points.last().unwrap().0 - points[0].0).max(1) as f32;
        let y = if min == max {
            0.5
        } else {
            ((value - min) / (max - min)) as f32
        };
        pos2(
            area.left() + x * area.width(),
            area.bottom() - y * area.height(),
        )
    };
    for y in [0., 0.5, 1.] {
        let y = area.top() + area.height() * y;
        ui.painter().hline(area.x_range(), y, Stroke::new(1., EDGE));
    }
    ui.painter().add(Shape::line(
        points.iter().map(position).collect(),
        Stroke::new(1.6, GREEN),
    ));
    if points.len() < 80 {
        for p in points {
            ui.painter().circle_filled(position(p), 2.5, GREEN);
        }
    }
    let nearest = response.hover_pos().and_then(|cursor| {
        points.iter().min_by(|a, b| {
            (position(a).x - cursor.x)
                .abs()
                .total_cmp(&(position(b).x - cursor.x).abs())
        })
    });
    let active = nearest.or_else(|| points.iter().find(|p| Some(p.0) == *row));
    if let Some(p) = active {
        let q = position(p);
        ui.painter().circle_filled(q, 4., INK);
        if response.clicked() {
            *row = Some(p.0);
        }
    }
    let detail = active.map_or_else(String::new, |p| {
        format!(
            " · {}",
            trf!("Row {0}  {1}", p.0 + 1, format_args!("{:.5}", p.1))
        )
    });
    ui.add(
        Label::new(trf!(
            "{0} samples · Min {1} · Max {2}{3}",
            points.len(),
            format_args!("{min:.4}"),
            format_args!("{max:.4}"),
            detail
        ))
        .truncate(),
    );
}

impl App {
    pub(super) fn report_card(&mut self, ui: &mut Ui) {
        heading(ui, tr(report::TITLE));
        ui.add_space(14.);
        ui.label(tr("View the factory measurements for your laptop display."));
        ui.add_space(10.);
        if primary(ui, tr("View Calibration Report"), true) {
            self.product.report = Some(Box::new(Viewer::open()));
        }
        if self
            .product
            .report
            .as_mut()
            .is_some_and(|viewer| viewer.show(ui))
        {
            self.product.report = None;
        }
    }
}

#[test]
fn a_failed_report_reload_clears_the_previous_measurements() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("calibration.csv");
    std::fs::write(&path, "red,0.75\nblue,1.25\n").unwrap();
    let mut view = Viewer::default();
    view.read(&path);
    view.column = 2;
    view.row = Some(1);
    view.samples = view.report.as_ref().unwrap().series(1);
    assert_eq!(view.samples.len(), 2);

    std::fs::write(&path, "incomplete").unwrap();
    view.read(&path);
    assert!(!view.message.is_empty());
    assert!(view.report.is_none() && view.samples.is_empty());
    assert_eq!((view.column, view.row), (0, None));

    let retry = view.path.clone().unwrap();
    std::fs::write(&path, "green,2.5\n").unwrap();
    view.read(&retry);
    assert!(view.message.is_empty());
    assert_eq!(view.report.unwrap().series(1), [(0, 2.5)]);
}
