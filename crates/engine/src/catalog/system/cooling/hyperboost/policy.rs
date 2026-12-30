//! Blade 16 HyperBoost pairs. The four HID firmware floors and thermal
//! thresholds come from the model-specific Synapse manifests. See
//! docs/hyperboost.md for sources. Never infer them from a marketing name.
use super::profile::Temperatures;
use anyhow::{Result, ensure};

// UnSynapsed's policy deliberately ends here. The pad itself supports
// 2700 and Synapse has an eighth, sentinel-bounded row. Its return and
// sensor-loss behavior are not established for our latched controller.
const RPM: [u16; 7] = [1000, 1200, 1400, 1600, 1850, 2100, 2400];

pub(super) const MAX_RPM: u16 = RPM[RPM.len() - 1];

// Each adjacent pair is the rise threshold and the (strictly lower)
// threshold on the way back down. CPU and GPU are in degrees Celsius.
struct Trips {
    cpu: [(u16, u16); 6],
    gpu: [(u16, u16); 6],
}
const GEN_23: Trips = Trips {
    cpu: [(61, 53), (65, 57), (69, 61), (73, 65), (77, 69), (81, 73)],
    gpu: [(56, 51), (60, 55), (64, 59), (68, 63), (72, 67), (76, 71)],
};
const GEN_24: Trips = Trips {
    cpu: [(57, 52), (60, 55), (65, 60), (70, 65), (75, 70), (80, 75)],
    gpu: [(49, 47), (52, 51), (57, 55), (61, 59), (65, 63), (69, 67)],
};
const GEN_25: Trips = Trips {
    cpu: GEN_23.cpu,
    gpu: [(53, 49), (56, 52), (59, 55), (62, 58), (65, 61), (68, 64)],
};

pub(super) struct Policy {
    trips: &'static Trips,
    level: usize,
}

pub(super) fn supported(pid: u16) -> bool {
    matches!(pid, 0x029f | 0x02b7 | 0x02c6 | 0x02e0)
}

pub(super) const MODEL_MISMATCH: &str =
    "HyperBoost requires a matching Blade model and USB controller.";

// The controller follows the keyboard board. A board swap can pair a
// different generation's thermal thresholds with an otherwise valid GPU.
// Use explicit Blade 16 identifiers only as a veto, never to select a PID.
pub(super) fn check_model(pid: u16, label: &str) -> Result<()> {
    for model in label.as_bytes().windows(9) {
        if !model[..5].eq_ignore_ascii_case(b"RZ09-") {
            continue;
        }
        let expected = match &model[5..] {
            b"0483" => 0x029f,
            b"0510" => 0x02b7,
            b"0528" => 0x02c6,
            b"0581" => 0x02e0,
            _ => continue,
        };
        ensure!(pid == expected, MODEL_MISMATCH);
    }
    Ok(())
}

impl Policy {
    pub(super) fn new(
        pid: u16,
        version: &[u8],
        gpu: Option<u32>,
        sku: Option<&str>,
    ) -> Result<Self> {
        if let Some(sku) = sku {
            check_model(pid, sku)?;
        }
        let (minimum, trips) = match pid {
            0x029f => ([1, 5, 0, 0], &GEN_23),
            0x02b7 => ([1, 3, 0, 0], &GEN_24),
            0x02c6 => ([1, 8, 0, 0], &GEN_25),
            0x02e0 => ([0, 2, 0, 0], &GEN_25),
            _ => anyhow::bail!("HyperBoost is unavailable for this Blade."),
        };
        let compatible = match gpu {
            // PCI display IDs for the laptop editions. The 5070 and
            // 5070 Ti have different hardware IDs.
            Some(0x2717 | 0x2757 | 0x27a0 | 0x27e0 | 0x2820 | 0x2860 | 0x28a0 | 0x28e0) => {
                matches!(pid, 0x029f | 0x02b7)
            }
            Some(0x2c18 | 0x2c58 | 0x2c19 | 0x2c59) => matches!(pid, 0x02c6 | 0x02e0),
            Some(0x2f18 | 0x2f58) => pid == 0x02e0,
            _ => false,
        };
        // Apply the additional system-SKU exclusion on the three
        // generations that request it. An unknown SKU is never positive
        // evidence. Always require an independently verified GPU.
        let excluded = pid != 0x02e0
            && sku
                .and_then(|s| s.trim().as_bytes().get(9))
                .is_some_and(|b| matches!(b.to_ascii_uppercase(), b'R' | b'S' | b'5' | b'6'));
        ensure!(
            compatible && !excluded,
            "Could not verify a supported Blade and laptop GPU for HyperBoost."
        );
        ensure!(
            version.len() == 4 && !version.contains(&255) && version >= minimum.as_slice(),
            "Check the Blade firmware version required for HyperBoost."
        );
        Ok(Self { trips, level: 0 })
    }

    pub(super) fn rpm(&mut self, t: Temperatures) -> u16 {
        // Losing either sensor selects our policy ceiling. The pad
        // session also retains any already higher target at that level.
        let (Some(cpu @ 10..=1250), Some(gpu @ 10..=1250)) = (t.cpu, t.gpu) else {
            self.level = RPM.len() - 1;
            return RPM[self.level];
        };
        while self.level + 1 < RPM.len()
            && (cpu > self.trips.cpu[self.level].0 * 10 || gpu > self.trips.gpu[self.level].0 * 10)
        {
            self.level += 1;
        }
        while self.level > 0
            && cpu < self.trips.cpu[self.level - 1].1 * 10
            && gpu < self.trips.gpu[self.level - 1].1 * 10
        {
            self.level -= 1;
        }
        RPM[self.level]
    }
}
