//! Discover installed libraries once per picker, without blocking a frame.
//! Choosing a library still goes through the ordinary read-only preview.
use super::*;
use crate::synapse::sources::{self, Library as SourceLibrary};
use std::path::Path;

#[derive(Default)]
pub(in crate::ui) struct Libraries {
    scan: Option<Pending<(Vec<SourceLibrary>, Vec<String>)>>,
    found: Option<Result<(Vec<SourceLibrary>, Vec<String>)>>,
}

impl Libraries {
    pub(in crate::ui) fn choose(
        &mut self,
        ui: &mut Ui,
        exclude: Option<&Path>,
    ) -> Option<SourceLibrary> {
        // Offscreen setup tests must not enumerate the developer's libraries.
        #[cfg(test)]
        if self.found.is_none() && self.scan.is_none() {
            self.found = Some(Ok((Vec::new(), Vec::new())));
        }
        if self.found.is_none() && self.scan.is_none() {
            match Pending::spawn(|| Ok(sources::installed_with_warnings())) {
                Ok(scan) => self.scan = Some(scan),
                Err(e) => self.found = Some(Err(e)),
            }
        }
        if let Some(scan) = &self.scan {
            if let Some(done) = scan.poll(ui.ctx()) {
                self.found = Some(done);
                self.scan = None;
            } else {
                caption(ui, tr("Looking for local macro libraries…"));
                return None;
            }
        }
        let mut selected = None;
        let mut refresh = false;
        ui.horizontal_wrapped(|ui| {
            match &self.found {
                Some(Ok((found, warnings))) => {
                    for warning in warnings {
                        caption(
                            ui,
                            trf!(
                                "Could not check for installed libraries · {0}",
                                notice(warning.clone())
                            ),
                        );
                    }
                    let mut visible = false;
                    for item in found {
                        if item.paths.len() == 1 && Some(item.paths[0].as_path()) == exclude {
                            continue;
                        }
                        visible = true;
                        let response = command(ui, notice(&item.title));
                        if response.clicked() {
                            selected = Some(item.clone());
                        }
                        response.on_hover_ui(|ui| {
                            if let Some(first) = item.paths.first() {
                                ui.label(first.display().to_string());
                            }
                            if item.paths.len() > 1 {
                                caption(ui, trf!("{0} files in this library", item.paths.len()));
                            }
                        });
                    }
                    if !visible && warnings.is_empty() {
                        caption(
                            ui,
                            if exclude.is_some() {
                                tr("No other local libraries found.")
                            } else {
                                tr("No local macro libraries found.")
                            },
                        );
                    }
                }
                Some(Err(e)) => caption(
                    ui,
                    trf!(
                        "Could not check for installed libraries · {0}",
                        notice(format!("{e:#}"))
                    ),
                ),
                None => {}
            }
            refresh = ui.link(tr("Scan again")).clicked();
        });
        if refresh {
            self.found = None;
        }
        selected
    }
}
