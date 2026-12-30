use crate::{catalog::PRODUCTS, model::ROUTES, panels};

pub(super) fn field(pid: u16) -> Option<&'static panels::Field> {
    // A dedicated dock route edits the paired mouse's sensitivity.
    let mouse = ROUTES
        .iter()
        .find(|r| r.id == pid)
        .and_then(|r| r.paired())
        .unwrap_or(pid);
    let model = PRODUCTS.get(&mouse)?.model;
    panels::sensitivity(model)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{DOCK, DONGLE, WIRED};

    fn limits(pid: u16) -> Option<(i32, i32, i32)> {
        field(pid).map(|f| (f.min, f.max, f.step))
    }

    #[test]
    fn naga_routes_use_the_paired_model_limits() {
        for pid in [0x00a7, 0x00a8] {
            assert_eq!(limits(pid), Some((100, 30_000, 50)));
        }
        for pid in [WIRED, DONGLE, DOCK] {
            assert_eq!(limits(pid), Some((100, 50_000, 1)));
        }
    }

    #[test]
    fn uses_the_full_sensitivity_range_when_available() {
        assert_eq!(limits(0x0062), Some((200, 7_200, 100)));
        // Pro Click now uses the shared editor's full DPI range.
        for pid in [0x00c7, 0x00c8, 0x00d0, 0x00d1] {
            assert_eq!(limits(pid), Some((100, 30_000, 50)));
        }
        assert_eq!(limits(0xffff), None);
    }
    #[test]
    fn pro_click_uses_the_shared_sensitivity_stage_editor() {
        for pid in [0x00c7, 0x00c8, 0x00d0, 0x00d1] {
            let product = &PRODUCTS[&pid];
            let fields = panels::for_tab(product.model, "Performance")
                .iter()
                .find(|panel| panel.title == "Sensitivity")
                .unwrap()
                .fields
                .as_slice();
            assert!(
                fields
                    .iter()
                    .any(|field| { field.label == "Sensitivity Stages" && field.kind == "toggle" }),
                "{pid:04X} must expose the shared stage toggle"
            );
            assert!(
                fields.iter().any(|field| {
                    field.label == "Sensitivity"
                        && field.kind == "range"
                        && field.min == 100
                        && field.max == 30_000
                }),
                "{pid:04X} must expose the full shared DPI range"
            );
            assert!(
                !fields.iter().any(|field| {
                    matches!(
                        field.label.as_str(),
                        "Basic Sensitivity" | "Advanced Sensitivity" | "Mode"
                    )
                }),
                "{pid:04X} must not expose the legacy mode selector"
            );
            assert!(crate::catalog::can_resize_stages(pid));
            assert!(!crate::catalog::two_way_dpi_mode(pid));
        }
    }
}
