//! Hue uses xy chromaticity and a separate brightness, or a white point
//! in reciprocal megakelvins. Constrain the requested color to the lamp's
//! reported triangle before asking the bridge to set it.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
pub(super) struct Xy {
    pub x: f64,
    pub y: f64,
}
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
struct Gamut {
    red: Xy,
    green: Xy,
    blue: Xy,
}
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
pub(super) struct Color {
    pub xy: Xy,
    gamut: Option<Gamut>,
}
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
pub(super) struct Temperature {
    mirek: Option<u16>,
    mirek_valid: bool,
    mirek_schema: Option<Limits>,
}
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
struct Limits {
    mirek_minimum: u16,
    mirek_maximum: u16,
}

fn reciprocal(value: u16) -> u16 {
    (1_000_000_f64 / f64::from(value.max(1)))
        .round()
        .min(65535.) as u16
}

impl Temperature {
    pub fn within(self, n: u16) -> bool {
        self.limits().is_some_and(|r| r.contains(&n))
    }
    pub fn current(self) -> Option<u16> {
        self.mirek
            .filter(|v| self.mirek_valid && self.limits().is_some_and(|r| r.contains(v)))
    }
    fn limits(self) -> Option<std::ops::RangeInclusive<u16>> {
        let Limits {
            mirek_minimum: lo,
            mirek_maximum: hi,
        } = self.mirek_schema?;
        (lo >= 50 && hi <= 1000 && lo < hi).then_some(lo..=hi)
    }
    pub fn kelvin(self) -> Option<(Option<u16>, std::ops::RangeInclusive<u16>)> {
        let limits = self.limits()?;
        Some((
            self.current().map(reciprocal),
            reciprocal(*limits.end())..=reciprocal(*limits.start()),
        ))
    }
    pub fn convert(self, k: u16) -> Option<u16> {
        self.kelvin()?.1.contains(&k).then(|| reciprocal(k))
    }
}
impl Xy {
    fn valid(self) -> bool {
        self.x >= 0. && self.y > 0. && self.x + self.y <= 1.001
    }
    pub fn dist2(self, b: Self) -> f64 {
        (self.x - b.x).powi(2) + (self.y - b.y).powi(2)
    }
    fn side(self, a: Self, b: Self) -> f64 {
        (b.x - a.x) * (self.y - a.y) - (b.y - a.y) * (self.x - a.x)
    }
    fn nearest(self, a: Self, b: Self) -> Self {
        let (x, y) = (b.x - a.x, b.y - a.y);
        let fraction = (((self.x - a.x) * x + (self.y - a.y) * y) / a.dist2(b)).clamp(0., 1.);
        Self {
            x: a.x + fraction * x,
            y: a.y + fraction * y,
        }
    }
    // Signify wide-gamut D65 coefficients. Normalize to full brightness
    // when displaying a swatch. The dimming slider is independent.
    fn from_rgb(rgb: [u8; 3]) -> Option<Self> {
        if rgb == [0; 3] {
            return None;
        }
        let [r, g, b] = rgb.map(|n| {
            let c = f64::from(n) / 255.;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        });
        let x = 0.664511 * r + 0.154324 * g + 0.162028 * b;
        let y = 0.283881 * r + 0.668433 * g + 0.047685 * b;
        let total = x + y + 0.000088 * r + 0.072310 * g + 0.986039 * b;
        Some(Self {
            x: x / total,
            y: y / total,
        })
    }
    fn rgb(self) -> [u8; 3] {
        let Self { x, y } = self;
        let z = 1. - x - y;
        let linear = [
            1.656492 * x - 0.354851 * y - 0.255038 * z,
            -0.707196 * x + 1.655397 * y + 0.036152 * z,
            0.051713 * x - 0.121364 * y + 1.011530 * z,
        ];
        let max = linear.into_iter().fold(f64::EPSILON, f64::max);
        linear.map(|c| {
            let v = (c / max).max(0.);
            let gamma = if v <= 0.0031308 {
                v * 12.92
            } else {
                1.055 * v.powf(1. / 2.4) - 0.055
            };
            (gamma * 255.).round() as u8
        })
    }
}
impl Gamut {
    fn safe(self) -> bool {
        [self.red, self.green, self.blue].iter().all(|p| p.valid())
            && self.red.side(self.green, self.blue).abs() > 1e-6
    }
    fn clip(self, p: Xy) -> Xy {
        let edges = [
            (self.red, self.blue),
            (self.blue, self.green),
            (self.green, self.red),
        ];
        if edges.iter().all(|&(a, b)| p.side(a, b) >= 0.)
            || edges.iter().all(|&(a, b)| p.side(a, b) <= 0.)
        {
            return p;
        }
        edges
            .map(|(a, b)| p.nearest(a, b))
            .into_iter()
            .min_by(|a, b| p.dist2(*a).total_cmp(&p.dist2(*b)))
            .unwrap()
    }
}
impl Color {
    pub fn accepts(self, p: Xy) -> bool {
        p.valid() && self.rgb().is_some() && self.gamut.is_none_or(|g| g.clip(p).dist2(p) < 1e-9)
    }
    pub fn rgb(self) -> Option<[u8; 3]> {
        (self.xy.valid() && self.gamut.is_none_or(Gamut::safe)).then(|| self.xy.rgb())
    }
    pub fn target(self, rgb: [u8; 3]) -> Option<Xy> {
        self.rgb()?;
        let p = Xy::from_rgb(rgb)?;
        Some(self.gamut.map_or(p, |g| g.clip(p)))
    }
}
impl Light {
    pub fn temperature(&self) -> Option<(Option<u16>, std::ops::RangeInclusive<u16>)> {
        self.temperature?.kelvin()
    }
    pub fn rgb(&self) -> Option<[u8; 3]> {
        self.color?.rgb()
    }
    pub fn temperature_changed(&self, k: u16) -> bool {
        self.temperature
            .is_some_and(|t| t.convert(k) != t.current())
    }
    pub fn color_changed(&self, rgb: [u8; 3]) -> bool {
        self.color
            .and_then(|c| c.target(rgb))
            .is_some_and(|p| self.xy_changed(p))
    }
    pub(super) fn xy_changed(&self, p: Xy) -> bool {
        self.color.is_some_and(|c| {
            p.dist2(c.xy) > 1e-8 || self.temperature.and_then(Temperature::current).is_some()
        })
    }
    pub(super) fn confirms_color(&self, before: &Self, target: Xy) -> bool {
        let Some(color) = self.color else {
            return false;
        };
        if !color.xy.valid()
            || color.xy.dist2(target) >= 0.000004
            || self.temperature.is_some_and(|t| t.mirek_valid)
        {
            return false;
        }
        // A white point can have exactly the requested xy. In that case
        // require the bridge to report the switch out of temperature mode.
        if before.temperature.is_some_and(|t| t.mirek_valid) {
            return self.temperature.is_some();
        }
        before.color.is_some_and(|old| old.xy != color.xy)
    }
}
impl Bridge {
    pub fn set_kelvin(&self, light: &Light, k: u16) -> Result<Light> {
        let n = light
            .temperature
            .and_then(|t| t.convert(k))
            .context("Choose a supported white temperature")?;
        self.apply(light, Edit::Temperature(n))
    }
    pub fn set_color(&self, light: &Light, rgb: [u8; 3]) -> Result<Light> {
        let p = light
            .color
            .and_then(|c| c.target(rgb))
            .context("Choose a non-black color or turn off this light")?;
        self.apply(light, Edit::Color(p))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn swatches_and_projection_preserve_white_and_bound_saturated_colors() {
        let g = Gamut {
            red: Xy {
                x: 0.6915,
                y: 0.3083,
            },
            green: Xy { x: 0.17, y: 0.7 },
            blue: Xy {
                x: 0.1532,
                y: 0.0475,
            },
        };
        assert!(g.safe());
        for rgb in [
            [255, 0, 0],
            [0, 255, 0],
            [0, 0, 255],
            [255; 3],
            [72, 255, 140],
        ] {
            let p = Xy::from_rgb(rgb).unwrap();
            assert_eq!(p.rgb(), rgb);
            let projected = g.clip(p);
            assert!(projected.dist2(g.clip(projected)) < 1e-9);
        }
        assert_eq!(
            g.clip(Xy::from_rgb([255; 3]).unwrap()),
            Xy::from_rgb([255; 3]).unwrap()
        );
        assert!(Xy::from_rgb([0; 3]).is_none());
        assert!(!Gamut { red: g.blue, ..g }.safe());
    }
    #[test]
    fn reciprocal_slider_never_writes_the_unknown_state() {
        let mut t = Temperature {
            mirek: None,
            mirek_valid: false,
            mirek_schema: Some(Limits {
                mirek_minimum: 153,
                mirek_maximum: 500,
            }),
        };
        assert_eq!(t.kelvin(), Some((None, 2000..=6536)));
        for n in 153..=500 {
            t.mirek = Some(n);
            t.mirek_valid = true;
            assert_eq!(t.convert(t.kelvin().unwrap().0.unwrap()), Some(n));
        }
        assert_eq!(t.convert(6600), None);
        assert_eq!(t.convert(1000), None);
    }
}
