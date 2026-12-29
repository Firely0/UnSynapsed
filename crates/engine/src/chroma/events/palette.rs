//! Local interpretations of the public WYVRN lighting vocabulary.
//! https://doc.wyvrn.com/docs/wyvrn-sdk/wyvrn-effects-library/
//! No vendor clips or game-specific assets are loaded. A user's own clip
//! for the same name and canvas takes precedence.
use super::{Frame, Kind};
use crate::studio::{Rgb, rainbow};
use std::time::Duration;

#[derive(Clone, Copy)]
pub(super) enum Pattern {
    Solid(Rgb),
    Gradient(Rgb, Rgb),
    Spectrum,
    Pulse(Rgb),
    Sweep(Rgb),
    Edge(Rgb, bool),
    Ripple(Rgb),
}

impl Pattern {
    pub(super) fn named(event: &str) -> Option<Self> {
        use Pattern::*;
        Some(match event.strip_prefix('@')? {
            // The hotkey examples also use Red_Solid_Chroma and Green_Solid_Chroma.
            // The event parser has already stripped the channel suffix.
            // https://doc.wyvrn.com/docs/wyvrn-sdk/wyvrn-configuration/chroma/#hotkeys
            "Idle_Red" | "Red_Solid" => Solid([255, 0, 0]),
            "Idle_Green" | "Green_Solid" => Solid([0, 255, 0]),
            "Idle_Black" => Solid([0; 3]),
            "Idle_Blue" => Solid([0, 0, 255]),
            "Idle_Yellow" => Solid([255, 255, 0]),
            "Idle_Purple" => Solid([150, 0, 255]),
            "Idle_Rainbow" => Spectrum,
            "Idle_GreenBlue" => Gradient([0, 255, 0], [0, 0, 255]),
            "Idle_YellowRed" => Gradient([255, 255, 0], [255, 0, 0]),
            "Heal" => Ripple([7, 255, 66]),
            "Focus_ON" | "Scanning_ON" | "HackWatch" => Sweep([0, 208, 255]),
            "Struggle_ON" | "NoMoreStamina" | "NoMoreGas" => Pulse([255, 94, 0]),
            "Anxious" | "AnomalyDamage" | "Encroached_ON" => Pulse([187, 14, 255]),
            "Die" | "LethalDamage" | "Knockdown" => Pulse([149, 0, 0]),
            "Wounded" | "DamageNormal" | "ContinuousDamage" | "BulletHit" | "PhysicalDamage" => {
                Pulse([255, 0, 7])
            }
            "SoftDamage" => Pulse([168, 29, 28]),
            "WaterDamage" | "InWater_ON" | "Rain_ON" => Sweep([0, 106, 255]),
            "Slowed_ON" | "StunDamage" | "ShockGrenade" | "ShockWaveCamera" => {
                Ripple([92, 180, 255])
            }
            "ChemicalDamage" | "GasGrenade" | "PoisonDamage_ON" => Pulse([124, 245, 12]),
            "Block" | "PerfectBlock" | "SafecrackDefault" | "LockpickStart" | "Pick" => {
                Pulse([255, 206, 96])
            }
            "SafecrackClose" | "SafecrackVeryclose" | "LockpickPicked" | "LockPickSuccess" => {
                Pulse([87, 255, 0])
            }
            "LockpickFailure" | "Sabotage_Door" => Ripple([239, 54, 25]),
            "Buy" | "LootItem" | "ItemCollected" => Ripple([255, 179, 0]),
            "Bluff" | "Ui_Interaction" | "UseDoor" | "LongInteraction" | "Pull" => {
                Sweep([104, 194, 242])
            }
            "Jump" | "Mantle" | "Bounce" | "Start_Sticking" | "LandLite" | "Throw" => {
                Ripple([92, 242, 255])
            }
            "Start_GlideOnTheWind_ON" | "Start_Slide_ON" => Sweep([139, 177, 232]),
            "Start_GlideLeft_ON" | "Start_WallSlideLeft_ON" => Edge([119, 202, 255], false),
            "Start_GlideRight_ON" | "Start_WallSlideRight_ON" => Edge([119, 202, 255], true),
            "Kick" | "Punch" | "Uppercut" | "JumpAttack" | "LandHuge" | "LandMedium" => {
                Ripple([248, 78, 16])
            }
            "FlashGrenade" | "ThrowingKnife" | "Sniper" => Ripple([255, 251, 220]),
            "FragGrenade" | "RocketLauncher" | "Shotgun" | "FlameThrower" => Ripple([255, 68, 0]),
            "SmokeGrenade" | "SmockPods" => Pulse([172, 161, 198]),
            "Revolver" | "Pistol" | "SMG" | "AssaultRifle" | "SemiAutomaticRifle" => {
                Pulse([255, 132, 19])
            }
            "DartPhone" => Sweep([241, 0, 144]),
            "Boost" | "OverDrive_ON" => Sweep([181, 0, 250]),
            "Engine_Start" | "GearChange" | "Motor" | "PutGas" => Sweep([248, 98, 7]),
            x if x.starts_with("CrashRight_") || x.starts_with("CrashLeft_") => {
                let strength = match x.split_once('_')?.1 {
                    "Low" => [124, 56, 1],
                    "Medium" => [199, 37, 2],
                    "Strong" => [255, 10, 2],
                    _ => return None,
                };
                Edge(strength, x.starts_with("CrashRight_"))
            }
            x if x.starts_with("LeftWheel_") || x.starts_with("RightWheel_") => {
                let surface = match x.split_once('_')?.1 {
                    "Asphalt" => [167, 176, 179],
                    "Grass" => [31, 197, 7],
                    "Gravel" => [175, 152, 122],
                    "Ice" => [144, 239, 255],
                    "Mud" => [166, 73, 0],
                    "Sand" => [244, 199, 82],
                    "Snow" => [224, 236, 240],
                    "Water" => [0, 88, 254],
                    _ => return None,
                };
                Edge(surface, x.starts_with("RightWheel_"))
            }
            _ => return None,
        })
    }
    pub(super) fn pixel(self, x: f32, y: f32, t: f32) -> Rgb {
        use Pattern::*;
        let wave =
            |phase: f32| 0.21 + 0.79 * (0.5 + 0.5 * (phase * std::f32::consts::TAU).cos()).powi(2);
        let (rgb, gain) = match self {
            Solid(c) => return c,
            Gradient(a, b) => {
                return std::array::from_fn(|i| {
                    (f32::from(a[i]) * (1. - x) + f32::from(b[i]) * x).round() as u8
                });
            }
            Spectrum => return rainbow(x * 0.88 + 0.12 * y - t),
            Pulse(c) => (c, wave(t)),
            Sweep(c) => (c, wave(x * 0.7 + 0.2 * y - t)),
            Edge(c, right) => (c, (0.1 + 0.9 * if right { x } else { 1. - x }) * wave(t)),
            Ripple(c) => (c, wave((x - 0.5).hypot((y - 0.5) * 0.65) - t)),
        };
        rgb.map(|v| (f32::from(v) * gain).round() as u8)
    }
    pub(super) fn render(self, kind: Kind, elapsed: Duration, looped: bool) -> Frame {
        let tick = elapsed.as_secs_f32();
        let t = if looped { tick / 2.4 } else { tick / 0.82 };
        Frame::pattern(kind, |x, y| self.pixel(x, y, t))
    }
}
