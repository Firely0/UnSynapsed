//! Single-profile productivity devices offer a keyboard command with a
//! nested mouse command. This is a software action. Neither half alone
//! represents the user's choice on the device.
use super::{ActionKind::*, Binding, MacroPart, Sequence, Step, describe};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Combined {
    pub keyboard: Binding,
    pub mouse: Binding,
}

pub fn supported(model: u16) -> bool {
    matches!(model, 0xc7 | 0xd0 | 0x2c4)
}

impl Combined {
    pub fn key(id: &str, shift: bool) -> String {
        crate::product::preference_key(
            "Customize",
            if shift {
                "Combined Hypershift"
            } else {
                "Combined Standard"
            },
            id,
        )
    }
    pub fn valid(&self) -> bool {
        let k = &self.keyboard;
        k.kind == Shortcut
            && k.encode().is_ok()
            && k.value != 0
            && (!(224..=231).contains(&k.value) || k.mods & (1 << (k.value - 224)) == 0)
            && self.mouse.encode().is_ok()
            && match self.mouse.kind {
                DoubleClick => true,
                Mouse => matches!(self.mouse.value, 1..=5 | 9 | 10 | 104 | 105),
                TurboMouse => {
                    matches!(self.mouse.value, 9 | 10 | 104 | 105)
                        && self.mouse.count == Binding::REPEAT_RATE
                }
                _ => false,
            }
    }
    pub fn labels(&self) -> (String, String) {
        let label = |b: &Binding| {
            b.encode()
                .map(|w| describe(&w, |_| String::new()))
                .unwrap_or_default()
        };
        (label(&self.keyboard), label(&self.mouse))
    }

    pub fn label(&self) -> String {
        let (key, mouse) = self.labels();
        format!("{key} + {mouse}")
    }

    // Reuse the phased macro player so cancellation and focus loss release
    // every held button and modifier, including a tap inside the first gap.
    pub fn sequence(&self) -> Result<Sequence> {
        use Step::*;
        ensure!(self.valid(), "Choose a key and a mouse command first.");
        let k = self.keyboard.value as u8;
        let mods = (0..8)
            .filter(|n| self.keyboard.mods & (1 << n) != 0)
            .map(|n| 224 + n)
            .collect::<Vec<u8>>();
        let mut steps = vec![Part(MacroPart::Press)];
        steps.extend(mods.iter().copied().map(Down));
        steps.extend([Down(k), Delay(30)]);
        let release = mods.iter().copied().map(Up);
        let mut hold = vec![Part(MacroPart::Hold)];
        let mut end = vec![Part(MacroPart::Release)];
        match (self.mouse.kind, self.mouse.value) {
            (super::ActionKind::DoubleClick, _) => {
                steps.extend([Buttons(1), Buttons(0), Delay(10), Buttons(1), Buttons(0)]);
                end.push(Up(k));
                end.extend(release);
            }
            (Mouse, id @ 1..=5) => {
                steps.push(Buttons(1 << (id - 1)));
                if !mods.is_empty() || matches!(k, 57 | 71 | 83 | 224..=231) {
                    end.extend([Buttons(0), Delay(30), Up(k)]);
                } else {
                    end.extend([Up(k), Delay(30), Buttons(0)]);
                }
                end.extend(release);
            }
            (action, id) => {
                let tick = if id >= 104 {
                    HorizontalWheel(id == 105)
                } else {
                    Wheel(id == 9)
                };
                if action == TurboMouse {
                    steps.extend(release);
                    steps.extend([Up(k), Delay(30), tick.clone()]);
                    hold.extend([Delay(143), tick]);
                } else {
                    steps.push(tick);
                    end.push(Up(k));
                    end.extend(release);
                }
            }
        }
        steps.extend(hold);
        steps.extend(end);
        Ok(Sequence {
            name: self.label(),
            steps,
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn combined_release_order_and_repeat_delay() {
        use Step::*;
        let mut c = Combined {
            keyboard: Binding::default(),
            mouse: Binding::new(Mouse),
        };
        c.mouse.value = 2;
        assert_eq!(
            c.sequence().unwrap().steps,
            [
                Part(MacroPart::Press),
                Down(4),
                Delay(30),
                Buttons(2),
                Part(MacroPart::Hold),
                Part(MacroPart::Release),
                Up(4),
                Delay(30),
                Buttons(0)
            ]
        );
        c.keyboard.mods = 3;
        let seq = c.sequence().unwrap();
        assert!(
            seq.steps
                .ends_with(&[Buttons(0), Delay(30), Up(4), Up(224), Up(225)])
        );
        c.mouse = Binding {
            kind: TurboMouse,
            value: 104,
            mods: 0,
            count: 7,
        };
        assert!(c.sequence().unwrap().steps.ends_with(&[
            Up(4),
            Delay(30),
            HorizontalWheel(false),
            Part(MacroPart::Hold),
            Delay(143),
            HorizontalWheel(false),
            Part(MacroPart::Release)
        ]));
        c.mouse.value = 2;
        assert!(!c.valid());
    }
}
