//! Optional macOS status item rendering. The UI supplies fresh readings.
//! All AppKit objects stay on the main thread, including during notices.
use super::*;
use block2::RcBlock;
use objc2::runtime::{AnyObject, Bool};
use objc2_app_kit::{
    NSAccessibility, NSAppearance, NSAppearanceNameAqua, NSAppearanceNameDarkAqua,
    NSCellImagePosition, NSColor, NSFont, NSFontAttributeName, NSForegroundColorAttributeName,
    NSImageCacheMode, NSStringDrawing, NSVariableStatusItemLength,
};
use objc2_foundation::{NSArray, NSDictionary, NSPoint, NSRect};
/// CPU and GPU in tenths of a degree.
pub(super) type Pair = [Option<u16>; 2];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Heat {
    Normal,
    Warm,
    Hot,
}
fn heat(value: Option<u16>) -> Heat {
    // Judge the whole degrees on show, so one number never has two colours.
    match value.map_or(0, degrees) {
        95.. => Heat::Hot,
        80.. => Heat::Warm,
        _ => Heat::Normal,
    }
}
fn degrees(deci: u16) -> u16 {
    (deci + 5) / 10
}
fn whole(value: Option<u16>) -> String {
    value.map_or_else(|| "—".to_owned(), |t| format!("{}°", degrees(t)))
}
fn details([cpu, gpu]: Pair) -> String {
    let exact = |v: Option<u16>| {
        v.map_or_else(
            || "—".to_owned(),
            |t| format!("{:.1} °C", f32::from(t) / 10.),
        )
    };
    format!("UnSynapsed\nCPU   {}\nGPU   {}", exact(cpu), exact(gpu))
}

fn ink(heat: Heat) -> Retained<NSColor> {
    // SAFETY: AppKit's constant appearance names live for the whole process.
    let (light, dark) = unsafe { (NSAppearanceNameAqua, NSAppearanceNameDarkAqua) };
    let is_dark = NSAppearance::currentDrawingAppearance()
        .bestMatchFromAppearancesWithNames(&NSArray::from_slice(&[light, dark]))
        .is_some_and(|name| &*name == dark);
    // The system orange and red are too pale for small text on a light bar.
    match (heat, is_dark) {
        (Heat::Normal, _) => NSColor::labelColor(),
        (Heat::Warm, true) => NSColor::systemOrangeColor(),
        (Heat::Hot, true) => NSColor::systemRedColor(),
        (Heat::Warm, false) => NSColor::colorWithSRGBRed_green_blue_alpha(0.66, 0.29, 0., 1.),
        (Heat::Hot, false) => NSColor::colorWithSRGBRed_green_blue_alpha(0.76, 0.13, 0.1, 1.),
    }
}
/// Draw text centered on `x`. The degree sign hangs past the centered digits.
fn write(text: &str, font: &NSFont, color: &NSColor, x: f64, y: f64) {
    // SAFETY: Both keys are AppKit constants paired with their documented types.
    let style = unsafe {
        NSDictionary::<_, AnyObject>::from_slices(
            &[NSFontAttributeName, NSForegroundColorAttributeName],
            &[font as &AnyObject, color as &AnyObject],
        )
    };
    let digits = NSString::from_str(text.trim_end_matches('°'));
    // SAFETY: The attributes above match their keys.
    unsafe {
        let width = digits.sizeWithAttributes(Some(&style)).width;
        NSString::from_str(text)
            .drawAtPoint_withAttributes(NSPoint::new(x - width / 2., y), Some(&style));
    }
}
/// The icon followed by two stacked columns. Each column fits "100°" so other
/// menu bar items stay put. Colors resolve while drawing, so the text follows
/// a light or dark menu bar on each display.
fn image(icon: &Retained<NSImage>, pair: Pair) -> Retained<NSImage> {
    const HEIGHT: f64 = 22.;
    const ICON: f64 = 17.;
    const LEAD: f64 = 5.;
    const COLUMN: f64 = 31.;
    let icon = icon.clone();
    let draw = RcBlock::new(move |_: NSRect| {
        icon.drawInRect(NSRect::new(
            NSPoint::new(0., (HEIGHT - ICON) / 2.),
            NSSize::new(ICON, ICON),
        ));
        let (label, value) = (
            NSFont::systemFontOfSize_weight(7.5, 0.3),
            NSFont::monospacedDigitSystemFontOfSize_weight(11.5, 0.3),
        );
        let muted = NSColor::labelColor().colorWithAlphaComponent(0.7);
        for (i, (name, v)) in ["CPU", "GPU"].into_iter().zip(pair).enumerate() {
            let x = ICON + LEAD + COLUMN * (i as f64 + 0.5) - 2.;
            write(name, &label, &muted, x, 12.);
            write(&whole(v), &value, &ink(heat(v)), x, -0.5);
        }
        Bool::YES
    });
    let size = NSSize::new(ICON + LEAD + COLUMN * 2., HEIGHT);
    let image = NSImage::imageWithSize_flipped_drawingHandler(size, false, &draw);
    image.setCacheMode(NSImageCacheMode::Never);
    image
}

impl Platform {
    pub fn set_temperatures(&self, pair: Pair) {
        if self.temperatures.replace(pair) != pair && !self.showing_notice.get() {
            self.paint_icon();
        }
    }

    pub(super) fn paint_icon(&self) {
        let Some(button) = self.status.button(self.mtm) else {
            return;
        };
        let pair = self.temperatures.get();
        button.setTitle(&NSString::from_str(""));
        button.setImagePosition(NSCellImagePosition::ImageOnly);
        let label = if pair == [None, None] {
            self.status.setLength(26.);
            button.setImage(Some(&self.icon));
            NSString::from_str("UnSynapsed")
        } else {
            self.status.setLength(NSVariableStatusItemLength);
            button.setImage(Some(&image(&self.icon, pair)));
            NSString::from_str(&details(pair))
        };
        button.setToolTip(Some(&label));
        button.setAccessibilityLabel(Some(&label));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn menu_readings_round_and_keep_missing_values_visible() {
        assert_eq!(whole(Some(525)), "53°");
        assert_eq!(whole(Some(494)), "49°");
        assert_eq!(whole(None), "—");
        assert_eq!(
            details([Some(525), None]),
            "UnSynapsed\nCPU   52.5 °C\nGPU   —"
        );
    }
    #[test]
    fn color_marks_only_high_readings() {
        for (value, expected) in [
            (None, Heat::Normal),
            (Some(794), Heat::Normal),
            (Some(795), Heat::Warm),
            (Some(944), Heat::Warm),
            (Some(945), Heat::Hot),
        ] {
            assert_eq!(heat(value), expected);
        }
    }
}
