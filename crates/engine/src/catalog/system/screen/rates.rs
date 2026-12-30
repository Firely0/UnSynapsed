//! Panel-specific filtering. Keep the full OS list and the original
//! refresh rate, including an original rate outside the selector, for
//! timed rollback. This table can never supply an OS mode or unlock a
//! native-resolution or graphics switch.
use super::{super::panel, View};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(super) enum Policy {
    #[default]
    Os,
    Limit(&'static [u16]),
    Dynamic(u16),
}

impl Policy {
    pub(super) fn detect(pid: u16) -> Self {
        if !matches!(pid,0x029e|0x02b6..=0x02b8|0x02c5..=0x02c7|0x02e0|0x02e1) {
            return Self::Os;
        }
        panel::system_sku()
            .as_deref()
            .map_or(Self::Os, |sku| Self::for_sku(pid, sku))
    }

    pub(super) fn for_sku(pid: u16, sku: &str) -> Self {
        // SystemSKU position 12 is meaningful only for the corresponding
        // RZ09 product. See https://mysupport.razer.com/app/answers/detail/a_id/5481
        let Some(part) = panel::part(sku) else {
            return Self::Os;
        };
        // Only nonempty lists actually injected as getSupportSRRList.
        // 029D has a helper but no injection. Other broad model tables
        // and initial reducer values do not identify the installed panel.
        match (pid, &part[..4], part.as_bytes()[6]) {
            (0x029e, "0485", code) if matches!(part.as_bytes()[4], b'Y' | b'Z') => match code {
                b'C' => Self::Limit(&[60, 360]),
                b'D' => Self::Limit(&[60, 240]),
                b'F' => Self::Limit(&[60, 144]),
                _ => Self::Os,
            },
            (0x02b6, "0508", b'J' | b'M' | b'N') | (0x02b7, "0510", b'J' | b'M' | b'N') => {
                Self::Limit(&[60, 120, 240])
            }
            (0x02c5, "0530", b'J') => Self::Limit(&[120, 240]),
            (0x02c5, "0530", b'N') => Self::Limit(&[60, 240]),
            (0x02c5, "0530", b'M' | b'S') => Self::Limit(&[60, 120]),
            (0x02c6, "0528", code) | (0x02e0, "0581", code) => match code {
                b'J' | b'M' => Self::Limit(&[120, 240]),
                b'N' => Self::Limit(&[60, 240]),
                _ => Self::Os,
            },
            (0x02c7, "0529", code) | (0x02e1, "0582", code) => match code {
                b'J' | b'M' => Self::Limit(&[120, 240]),
                b'N' => Self::Limit(&[60, 120, 240]),
                _ => Self::Os,
            },
            // 02B8 selects a nominal rate, not an exclusive allow-list.
            (0x02b8, "0509", b'K') => Self::Dynamic(300),
            (0x02b8, "0509", b'M' | b'P') => Self::Dynamic(200),
            (0x02b8, "0509", b'R') => Self::Dynamic(240),
            _ => Self::Os,
        }
    }

    fn permits(self, rate: u32) -> bool {
        match self {
            Self::Limit(list) => list
                .iter()
                .any(|&hz| rate.abs_diff(u32::from(hz) * 1000) <= 500),
            _ => true,
        }
    }
}

impl View {
    pub fn rate_allowed(&self, rate: u32) -> bool {
        self.panel.rates.contains(&rate) && self.policy.permits(rate)
    }
    pub fn panel_rate(&self) -> Option<u32> {
        let Policy::Dynamic(hz) = self.policy else {
            return None;
        };
        let target = u32::from(hz) * 1000;
        self.panel
            .rates
            .iter()
            .copied()
            .filter(|&rate| rate.abs_diff(target) <= 500)
            .min_by_key(|&rate| rate.abs_diff(target))
    }
    pub fn battery_rate(&self) -> Option<u32> {
        self.panel.battery().filter(|&r| self.rate_allowed(r))
    }
    pub fn battery_ready(&self) -> bool {
        // Switching between 59.94 and 60 Hz is not a higher-rate AC mode.
        self.panel.rate > 60_500
            && self.rate_allowed(self.panel.rate)
            && self.battery_rate().is_some()
    }
}
