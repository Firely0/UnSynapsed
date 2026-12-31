//! Controller sensitivity uses distance on the physical key, not keyboard
//! repeat events. Keep these mappings separate from onboard key assignments.
use super::*;
use crate::{
    catalog::onboard::actuation,
    product::{Input, defaults},
};
use anyhow::{Context, bail};

mod output;
pub use output::Digital;
pub use output::Frame;
pub use output::Output;
pub use output::frame;
pub use output::physical;
pub use output::with_buttons;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(any(test, target_os = "macos"))]
mod macos;
#[cfg(test)]
mod tests;
#[cfg(windows)]
mod windows;

#[derive(Debug, Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Port {
    Controller,
    Joystick,
}
impl Port {
    pub fn title(self) -> &'static str {
        match self {
            Self::Controller => "Controller",
            Self::Joystick => "Joystick",
        }
    }
    pub fn group(self) -> &'static str {
        match self {
            Self::Controller => "CONTROLLER",
            Self::Joystick => "JOYSTICK",
        }
    }
    pub fn available(self, p: &Product, b: &Input) -> bool {
        b.layer_editable(p, false)
            && (digital(p, b) || supported(p.pid) && depth::sensor(p, b).is_some())
            && defaults::menu(p.model, &b.id).is_some_and(|m| m.has(self.group()))
    }
    pub fn editable(self, p: &Product, b: &Input) -> bool {
        self.available(p, b) && (digital(p, b) || depth::live(p) && depth::original(p, b).is_ok())
    }
    pub fn backend(self) -> &'static str {
        #[cfg(windows)]
        match self {
            Self::Controller => "Windows controller output needs an existing ViGEmBus driver.",
            Self::Joystick => {
                "Windows joystick output needs a free vJoy device with the selected axes and buttons."
            }
        }
        #[cfg(target_os = "linux")]
        {
            "Linux output requires access to /dev/uinput."
        }
        #[cfg(target_os = "macos")]
        {
            "macOS output requires permission to create virtual HID devices."
        }
    }
}
/// Fixed keys and the discrete four/eight-way stick use the isolated
/// local input session. They can produce full deflection, never distance.
pub fn digital(p: &Product, b: &Input) -> bool {
    use crate::catalog::onboard::inputs::{self, Route};
    p.family == "Keypad"
        && (p.pid != 0x244 || depth::sensor(p, b).is_none())
        && inputs::route(p, b)
            .is_some_and(|r| !r.pulse() && matches!(r, Route::Keypad(_) | Route::Stick(_)))
}
pub fn supported(pid: u16) -> bool {
    pid == 0x244 || actuation::rapid(pid) || (actuation::legacy(pid) && matches!(pid, 614 | 642))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Destination {
    Controller(Control),
    Axis(Direction),
    Button(u8),
}
impl Destination {
    pub fn port(self) -> Port {
        match self {
            Self::Controller(_) => Port::Controller,
            _ => Port::Joystick,
        }
    }
    pub fn name(self) -> String {
        match self {
            Self::Controller(c) => c.label().into(),
            Self::Button(i) => format!("Button {i:02}"),
            Self::Axis(d) => d.label().into(),
        }
    }
    pub fn analog(self) -> bool {
        match self {
            Self::Controller(c) => c.bit() == 0,
            Self::Button(_) => false,
            Self::Axis(_) => true,
        }
    }
}

macro_rules! controls {
    ($($id:ident => $code:literal, $label:literal, $bit:expr);+ $(;)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
        pub enum Control { $($id),+ }
        impl Control {
            pub const ALL: &'static [Self] = &[$(Self::$id),+];

            pub fn label(self) -> &'static str {
                match self { $(Self::$id => $label),+ }
            }
            pub fn code(self) -> &'static str {
                match self { $(Self::$id => $code),+ }
            }
            pub fn bit(self) -> u16 {
                match self { $(Self::$id => $bit),+ }
            }
        }
    };
}
controls! {
    Lt => "LEFTTRIGGER", "Left trigger", 0;
    Rt => "RIGHTTRIGGER", "Right trigger", 0;
    Lu => "LEFT_JS_UP", "Left stick up", 0;
    Ld => "LEFT_JS_DOWN", "Left stick down", 0;
    Ll => "LEFT_JS_LEFT", "Left stick left", 0;
    Lr => "LEFT_JS_RIGHT", "Left stick right", 0;
    Ru => "RIGHT_JS_UP", "Right stick up", 0;
    Rd => "RIGHT_JS_DOWN", "Right stick down", 0;
    Rl => "RIGHT_JS_LEFT", "Right stick left", 0;
    Rr => "RIGHT_JS_RIGHT", "Right stick right", 0;
    A => "A_BUTTON", "A", 0x1000;
    B => "B_BUTTON", "B", 0x2000;
    X => "X_BUTTON", "X", 0x4000;
    Y => "Y_BUTTON", "Y", 0x8000;
    Up => "DPADUP", "D-pad up", 1;
    Down => "DPADDOWN", "D-pad down", 2;
    Left => "DPADLEFT", "D-pad left", 4;
    Right => "DPADRIGHT", "D-pad right", 8;
    Ls => "LEFT_JS_PRESS", "Left stick click", 64;
    Rs => "RIGHT_JS_PRESS", "Right stick click", 128;
    Lb => "LEFTBUMPER", "Left bumper", 256;
    Rb => "RIGHTBUMPER", "Right bumper", 512;
    View => "VIEWBUTTON", "View", 32;
    Menu => "MENUBUTTON", "Menu", 16;
}

macro_rules! directions {
    ($($id:ident => $label:literal, $r:literal, $vector:expr);+ $(;)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
        pub enum Direction { $($id),+ }
        impl Direction {
            pub const ALL: &'static [Self] = &[$(Self::$id),+];

            pub fn label(self) -> &'static str {
                match self { $(Self::$id => $label),+ }
            }
            pub fn vector(self) -> (bool, [i8; 3]) {
                match self { $(Self::$id => ($r, $vector)),+ }
            }
        }
    }
}
directions! {
    Right => "Right (X+)", false, [1, 0, 0];
    Left => "Left (X−)", false, [-1, 0, 0];
    Up => "Up (Y−)", false, [0, -1, 0];
    Down => "Down (Y+)", false, [0, 1, 0];
    Clockwise => "Rotate clockwise (Z+)", false, [0, 0, 1];
    Counter => "Rotate counterclockwise (Z−)", false, [0, 0, -1];
    Ne => "Top right (X+, Y−)", false, [1, -1, 0];
    Nw => "Top left (X−, Y−)", false, [-1, -1, 0];
    Se => "Bottom right (X+, Y+)", false, [1, 1, 0];
    Sw => "Bottom left (X−, Y+)", false, [-1, 1, 0];
    Rx1 => "Joystick right (rX+)", true, [1, 0, 0];
    Rx2 => "Joystick left (rX−)", true, [-1, 0, 0];
    Ry1 => "Joystick down (rY+)", true, [0, 1, 0];
    Ry2 => "Joystick up (rY−)", true, [0, -1, 0];
    Rz1 => "Joystick clockwise (rZ+)", true, [0, 0, 1];
    Rz2 => "Joystick counterclockwise (rZ−)", true, [0, 0, -1];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Point {
    /// Physical distance in units of 0.0001 mm, including the fine coordinates
    /// of the factory 2.8 mm response curves.
    pub x: u16,
    pub y: u8,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Curve(pub [Point; 4]);
pub const PRESETS: [&str; 5] = ["Standard", "Fast", "Slow", "Instant", "Custom"];
pub fn limits(model: u16) -> (u16, u16) {
    let end = actuation::maximum(model);
    (if end == 36 { 15000 } else { 1000 }, u16::from(end) * 1000)
}
impl Curve {
    pub fn preset(model: u16, id: usize) -> Self {
        let (start, end) = limits(model);
        let middle = match end {
            36000 => [
                (22000, 85, 29000, 170),
                (21240, 155, 29000, 183),
                (25300, 83, 29500, 169),
                (15200, 174, 29200, 175),
                (17700, 129, 29200, 183),
            ],
            28000 => [
                (9550, 86, 19432, 176),
                (8561, 158, 19432, 176),
                (14210, 85, 19432, 176),
                (1000, 176, 19432, 176),
                (9560, 170, 24780, 217),
            ],
            _ => [
                (13640, 86, 27760, 176),
                (12230, 158, 27760, 176),
                (20300, 85, 27760, 176),
                (1600, 176, 27760, 176),
                (9560, 170, 24780, 217),
            ],
        };
        let (a, b, c, d) = middle[id.min(4)];
        Self([
            Point { x: start, y: 0 },
            Point { x: a, y: b },
            Point { x: c, y: d },
            Point { x: end, y: 255 },
        ])
    }
    pub fn index(self, model: u16) -> usize {
        (0..4)
            .find(|&i| Self::preset(model, i) == self)
            .unwrap_or(4)
    }
    fn valid(self, model: u16) -> bool {
        let (lo, hi) = limits(model);
        self.within(lo, hi)
    }
    fn within(self, lo: u16, hi: u16) -> bool {
        self.0.iter().all(|p| (lo..=hi).contains(&p.x))
            && self.0.windows(2).all(|w| w[0].x <= w[1].x)
            && self.0[0].x < self.0[3].x
    }
    pub fn value(self, distance: u16) -> u8 {
        let i = self.0.partition_point(|p| p.x <= distance);
        match i {
            0 => 0,
            4 => self.0[3].y,
            _ => {
                let (a, b) = (self.0[i - 1], self.0[i]);
                let width = u32::from(b.x - a.x);
                let y = u32::from(b.x - distance) * u32::from(a.y)
                    + u32::from(distance - a.x) * u32::from(b.y);
                ((y + width / 2) / width) as u8
            }
        }
    }
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mapping {
    pub target: Destination,
    pub threshold: u8,
    pub curve: Curve,
}
impl Mapping {
    pub fn new(model: u16, target: Destination) -> Self {
        Self {
            target,
            threshold: actuation::standard(model),
            curve: Curve::preset(model, 0),
        }
    }
    pub fn summary(self) -> String {
        self.target.name()
    }
    /// Profiles made before the twenty analogue positions were available
    /// use full-deflection mappings. Keep playing those as buttons until
    /// the user opens and saves a new curve.
    pub fn uses_legacy_button_curve(self, model: u16) -> bool {
        model == 0x244
            && !self.curve.valid(model)
            && (self.curve.0[0].x == 1000 || self.curve.0[3].x == 40000)
            && self.curve.within(1000, 40000)
            && (1..=40).contains(&self.threshold)
    }
    pub fn validate(self, model: u16) -> Result<()> {
        let (a, b) = limits(model);
        ensure!(
            !matches!(self.target,Destination::Button(i) if !(1..=24).contains(&i)),
            "Choose a joystick button between 1 and 24"
        );
        if self.uses_legacy_button_curve(model) {
            return Ok(());
        }
        ensure!(
            (a..=b).contains(&(u16::from(self.threshold).saturating_mul(1000))),
            "Choose a valid actuation point"
        );
        ensure!(
            self.curve.valid(model),
            "Keep the four points in order and within the key’s range"
        );
        Ok(())
    }
    pub fn value(self, model: u16, distance: u16) -> u8 {
        if distance == 0 {
            return 0;
        }
        let (a, b) = limits(model);
        match self.target {
            Destination::Axis(_) => {
                ((u32::from(distance.saturating_sub(a)) * 255) / u32::from(b - a)).min(255) as u8
            }
            Destination::Controller(c) if c.bit() == 0 => self.curve.value(distance),
            _ => {
                if distance >= u16::from(self.threshold).saturating_mul(1000) {
                    255
                } else {
                    0
                }
            }
        }
    }
    pub fn import(model: u16, row: &serde_json::Value) -> Result<Self> {
        let target = match row["outputType"].as_str() {
            Some("controllerGroup") => {
                let g = &row["controllerGroup"];
                let code = &g["controllerAssignment"];
                let control = *Control::ALL
                    .iter()
                    .find(|c| code == c.code())
                    .context("Unknown controller action")?;
                let mut m = Self::new(model, Destination::Controller(control));
                ensure!(
                    g["controllerMode"]["isAnalog"].as_bool() == Some(m.target.analog()),
                    "Unknown controller mode"
                );
                if m.target.analog() {
                    let points = &g["analogSensitivityList"]["analogSensitivityAssignment"];
                    if !points.is_null() {
                        ensure!(
                            points.as_array().is_some_and(|p| p.len() == 4),
                            "Expected four controller points"
                        );
                        for (i, point) in m.curve.0.iter_mut().enumerate() {
                            let x = points[i]["x"].as_f64().context("Missing travel")?;
                            let y = points[i]["y"].as_f64().context("Missing output")?;
                            ensure!(
                                (0.0..=4.0).contains(&x) && (0.0..=255.0).contains(&y),
                                "Invalid curve"
                            );
                            *point = Point {
                                x: (x * 10000.).round() as u16,
                                y: y.round() as u8,
                            };
                        }
                    } else if let Some(kind) = g["analogSensitivityType"].as_str() {
                        let id = PRESETS
                            .iter()
                            .position(|s| s.eq_ignore_ascii_case(kind))
                            .context("Unknown response curve")?;
                        ensure!(id < 4, "Custom curve requires all four points");
                        m.curve = Curve::preset(model, id);
                    }
                }
                m.validate(model)?;
                return Ok(m);
            }
            Some("joystickGroup") => {
                let g = &row["joystickGroup"];
                match g["joystickMode"].as_str() {
                    Some("button") => {
                        let b = &g["joystickButtonAssignment"];
                        let n = b
                            .as_str()
                            .and_then(|s| s.parse().ok())
                            .or_else(|| b.as_u64().and_then(|v| u8::try_from(v).ok()))
                            .context("Unknown joystick button")?;
                        Destination::Button(n)
                    }
                    Some(mode @ ("axes" | "raxes")) => {
                        let values = &g["joystickAxisAssignment"];
                        let mut vector = [0; 3];
                        for (slot, id) in vector.iter_mut().zip(["X", "Y", "Z"]) {
                            let n = if values[id].is_null() {
                                0
                            } else {
                                values[id].as_i64().context("Invalid axis")?
                            };
                            *slot = match n {
                                -128 | -127 | -255 => -1,
                                0 => 0,
                                127 | 128 | 255 => 1,
                                _ => bail!("Unsupported axis magnitude"),
                            };
                        }
                        Destination::Axis(
                            *Direction::ALL
                                .iter()
                                .find(|a| a.vector() == (mode == "raxes", vector))
                                .context("Unknown joystick direction")?,
                        )
                    }
                    _ => bail!("Unknown joystick mode"),
                }
            }
            _ => bail!("Unknown analogue output"),
        };
        let m = Self::new(model, target);
        m.validate(model)?;
        Ok(m)
    }
}
