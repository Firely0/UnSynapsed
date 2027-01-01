//! Naga V2 Pro, class 0x15. Profile selector 1 is the active settings
//! area. Never iterate other onboard slots or issue the stage-reset opcode.
use super::*;
use crate::{catalog::onboard, foreground, link::commands::WHEEL_BROWSER, model::Slot};
use anyhow::bail;
#[cfg(test)]
mod tests;

const CLASS: u8 = 0x15;
const PROFILE: u8 = 1;
const GENERATOR: u8 = 6;
const BYTES: u8 = 80;
const CUSTOM_ID: u8 = 0x86;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub wheel: Wheel,
    pub slot: Slot,
    pub accel: Option<bool>,
    pub custom: bool,
    pub browser: bool,
}
pub struct Change {
    pub before: Snapshot,
    pub wanted: Wheel,
    pub accel: bool,
    pub browser: bool,
    pub high_resolution: bool,
}
impl Change {
    pub fn replaces_custom(&self) -> bool {
        self.wanted.enabled[CUSTOM as usize]
            && metadata(&self.wanted) != metadata(&self.before.wheel)
    }
}

fn stages(w: &Wheel) -> [u8; 9] {
    let mut data = [0; 9];
    data[0] = PROFILE;
    for i in w.order {
        if w.enabled[i as usize] {
            data[3 + data[2] as usize] = 0x81 + i;
            data[2] += 1;
            if w.active == i {
                data[1] = data[2];
            }
        }
    }
    data
}
fn decode_stages(data: &[u8]) -> Result<Wheel> {
    ensure!(data.len() >= 3 && data[0] == PROFILE, "Wrong wheel profile");
    let n = data[2] as usize;
    ensure!(
        (1..=6).contains(&n)
            && (1..=n).contains(&(data[1] as usize))
            && (3 + n..=9).contains(&data.len()),
        "Invalid scroll stage count"
    );
    let mut out = Wheel {
        enabled: [false; 6],
        ..Wheel::default()
    };
    for (i, &stage) in data[3..3 + n].iter().enumerate() {
        ensure!((0x81..=CUSTOM_ID).contains(&stage), "Unknown wheel stage");
        let id = stage - 0x81;
        ensure!(!out.enabled[id as usize], "Repeated wheel stage");
        out.enabled[id as usize] = true;
        out.order[i] = id;
    }
    for (slot, id) in out.order[n..]
        .iter_mut()
        .zip((0..6).filter(|&id| !out.enabled[id as usize]))
    {
        *slot = id;
    }
    out.active = out.order[data[1] as usize - 1];
    Ok(out)
}
fn metadata(w: &Wheel) -> [u8; 40] {
    let mut data = [0; 40];
    data[..5].copy_from_slice(&[PROFILE, 40, GENERATOR, 1, w.linked as u8]);
    for (i, dir) in w.curves.iter().enumerate() {
        data[5 + i * 2] = dir.steps;
        data[6 + i * 2] = dir.tension;
        let start = 9 + i * 12;
        for (point, p) in data[start..start + 10].chunks_exact_mut(2).zip(dir.points) {
            point.copy_from_slice(&p.percent());
        }
        data[start + 10..start + 12].fill(255);
    }
    data
}
fn decode_metadata(data: &[u8], w: &mut Wheel) -> Result<()> {
    ensure!(
        matches!(data.len(), 40 | 80) && data[..4] == [PROFILE, 40, GENERATOR, 1] && data[4] <= 1,
        "No valid custom stage metadata"
    );
    let mut curves = [Curve::default(); 2];
    for (i, curve) in curves.iter_mut().enumerate() {
        curve.steps = data[5 + i * 2];
        curve.tension = data[6 + i * 2];
        let start = 9 + i * 12;
        for (p, xy) in curve
            .points
            .iter_mut()
            .zip(data[start..start + 10].chunks_exact(2))
        {
            ensure!(xy[0] <= 100 && xy[1] <= 100, "Invalid wheel point");
            *p = Point::new(xy[0] as f64 * 5.2, (100 - xy[1]) as f64 * 3.3);
        }
        ensure!(curve.valid(), "Invalid wheel curve");
    }
    w.curves = curves;
    w.linked = data[4] != 0;
    Ok(())
}

type Pair = [f64; 2];
// Two quadratic arcs share the middle point. Firmware expects the sparse
// piecewise-linear response, sampled at 50 intervals per arc before scaling.
fn samples(curve: Curve) -> Vec<Pair> {
    let p = curve.points.map(|p| p.percent().map(f64::from));
    let mut all = Vec::with_capacity(101);
    for i in 0..=100 {
        let (a, b, n) = if i <= 50 { (0, 1, i) } else { (4, 3, 100 - i) };
        let t = n as f64 / 50.;
        all.push(std::array::from_fn::<_, 2, _>(|k| {
            (1. - t) * (1. - t) * p[a][k] + 2. * (1. - t) * t * p[b][k] + t * t * p[2][k]
        }));
    }
    let mut out = vec![all[0]];
    let mut start = 0;
    for end in 1..100 {
        let [x, y] = all[start];
        let slope = (all[end][1] - y) / (all[end][0] - x);
        let intercept = y - slope * x;
        if all[start + 1..end]
            .iter()
            .any(|[x, y]| (slope * x + intercept - y).abs() > 0.2)
        {
            start = end - 1;
            out.push(all[start]);
        }
    }
    out.push(all[100]);
    out
}
fn table(dir: Curve) -> (Vec<Pair>, f32) {
    let mut points = samples(dir);
    let step_angle = 360. / f64::from(dir.steps);
    let current = 0.2 * f64::from(dir.tension) / 100.;
    let peak = points
        .iter()
        .fold(&points[0], |best, p| if p[1] > best[1] { p } else { best });
    let index = step_angle * (peak[0] / 100.);
    for pair in &mut points {
        pair[0] = step_angle * (pair[0] / 100.);
        pair[1] = current * (pair[1] / 100.);
    }
    (points, index as f32)
}
struct Generator {
    settings: [u8; 26],
    chunks: Vec<Vec<u8>>,
}
impl Generator {
    fn new(w: &Wheel) -> Self {
        let [(up, u), (down, d)] = w.curves.map(table);
        let mut settings = [0; 26];
        settings[..4].copy_from_slice(&[PROFILE, GENERATOR, 1, 1]);
        settings[8..12].copy_from_slice(&u.to_le_bytes());
        settings[16..20].copy_from_slice(&d.to_le_bytes());
        let mut chunks = vec![];
        for (k, points) in [
            up.as_slice(),
            down.as_slice(),
            &[[-720., 1.], [0., 1.], [720., 1.]],
        ]
        .into_iter()
        .enumerate()
        {
            // Counts and offsets are big-endian u16s. Angles and currents
            // are little-endian IEEE 754 floats, including in the header.
            settings[20 + k * 2..22 + k * 2].copy_from_slice(&(points.len() as u16).to_be_bytes());
            for (chunk, block) in points.chunks(8).enumerate() {
                let mut data = vec![PROFILE, GENERATOR, (k + 1) as u8];
                data.extend_from_slice(&((chunk * 8) as u16).to_be_bytes());
                data.extend_from_slice(&(block.len() as u16).to_be_bytes());
                for &v in block.iter().flatten() {
                    data.extend_from_slice(&(v as f32).to_le_bytes());
                }
                chunks.push(data);
            }
        }
        Self { settings, chunks }
    }
    fn preflight(&self, l: &mut Link) -> Result<()> {
        let max = l.get(CLASS, 6, 6, &[])?;
        ensure!(max.len() == 6, "Missing wheel table limits");
        for (size, limit) in self.settings[20..].chunks_exact(2).zip(max.chunks_exact(2)) {
            ensure!(
                size <= limit,
                "Wheel curve exceeds the device's table limit"
            );
        }
        Ok(())
    }
    fn verify(&self, l: &mut Link) -> Result<()> {
        ensure!(
            l.get(CLASS, 3, BYTES, &[PROFILE, GENERATOR])?
                .starts_with(&self.settings),
            "Wheel generator mismatch"
        );
        for chunk in &self.chunks {
            ensure!(
                l.get(CLASS, 4, BYTES, &chunk[..7])?.starts_with(chunk),
                "Wheel table mismatch"
            );
        }
        Ok(())
    }
    fn write(&self, l: &mut Link, slot: &Slot, w: &Wheel) -> Result<()> {
        set_active(l, slot, CLASS, 9, BYTES, &metadata(w))?;
        set_active(l, slot, CLASS, 3, BYTES, &self.settings)?;
        for block in &self.chunks {
            set_active(l, slot, CLASS, 4, BYTES, block)?;
        }
        self.verify(l)
    }
}
// The wire selector remains 1 when the user changes the onboard slot.
// Check the active profile immediately before every dependent write.
fn check_active(l: &mut Link, slot: &Slot) -> Result<()> {
    ensure!(
        onboard::wheel_key(l)? == *slot,
        "Profile changed during wheel verification"
    );
    Ok(())
}
fn set_active(l: &mut Link, slot: &Slot, class: u8, op: u8, len: u8, data: &[u8]) -> Result<()> {
    check_active(l, slot)?;
    l.set(class, op, len, data)
}
fn accel(l: &mut Link) -> Result<bool> {
    match l.get(2, 0x16, 2, &[PROFILE])?.as_slice() {
        [PROFILE, v @ 0..=1] => Ok(*v == 1),
        _ => bail!("Unexpected acceleration response"),
    }
}
fn read(l: &mut Link) -> Result<Snapshot> {
    let slot = onboard::wheel_key(l)?;
    let mut wheel = decode_stages(&l.get(CLASS, 7, 9, &[PROFILE])?)?;
    let custom = l
        .get(CLASS, 9, BYTES, &[PROFILE])
        .and_then(|data| decode_metadata(&data, &mut wheel))
        .is_ok();
    let accel = accel(l).ok();
    check_active(l, &slot)?;
    Ok(Snapshot {
        slot,
        wheel,
        custom,
        accel,
        browser: false,
    })
}
fn apply(l: &mut Link, edit: &Change) -> Result<Snapshot> {
    let w = &edit.wanted;
    ensure!(w.valid(), "Invalid scroll settings");
    let now = read(l)?;
    ensure!(
        now.slot == edit.before.slot
            && now.wheel.order == edit.before.wheel.order
            && now.wheel.active == edit.before.wheel.active
            && now.wheel.enabled == edit.before.wheel.enabled
            && now.wheel.curves == edit.before.wheel.curves
            && now.wheel.linked == edit.before.wheel.linked
            && now.custom == edit.before.custom
            && now.accel == edit.before.accel,
        "The wheel changed. Read it again before applying"
    );
    ensure!(
        now.accel.is_some() || !edit.accel,
        "Acceleration is unavailable"
    );
    if edit.browser {
        ensure!(!w.apps.is_empty(), "Add browser application names first");
        foreground::active().context("Foreground app detection unavailable")?;
        browser(l)?;
    }
    let custom = w.enabled[CUSTOM as usize];
    ensure!(
        !custom || now.custom,
        "Custom stage not recognized. No custom curve will be written"
    );
    if custom {
        // An interrupted transfer can leave metadata that no longer matches
        // the actual response tables. Never replace an unrecognized program.
        Generator::new(&now.wheel)
            .verify(l)
            .context("Unrecognized existing haptics. No changes made")?;
        check_active(l, &now.slot)?;
    }
    if edit.replaces_custom() {
        let data = Generator::new(w);
        data.preflight(l)?;
        data.write(l, &now.slot, w)?;
    }
    let wanted = stages(w);
    let previous = stages(&now.wheel);
    if previous[2..] != wanted[2..] {
        set_active(l, &now.slot, CLASS, 7, 9, &wanted)?;
    } else if previous[1] != wanted[1] {
        set_active(l, &now.slot, CLASS, 0, 2, &wanted[..2])?;
    }
    if let Some(old) = now.accel
        && edit.accel != old
    {
        set_active(l, &now.slot, 2, 0x16, 2, &[PROFILE, edit.accel as u8])?;
    }
    let after = read(l)?;
    ensure!(
        after.slot == now.slot
            && stages(&after.wheel) == wanted
            && after.accel == now.accel.map(|_| edit.accel),
        "Wheel readback differs"
    );
    ensure!(
        !custom || (after.custom && metadata(w) == metadata(&after.wheel)),
        "Custom wheel readback differs"
    );
    Ok(after)
}
fn browser(l: &mut Link) -> Result<bool> {
    match WHEEL_BROWSER.read(l, 1, &[])?.as_slice() {
        [v @ 0..=1] => Ok(*v == 1),
        _ => bail!("Invalid browser mode"),
    }
}
pub struct Browser {
    link: Link,
    apps: Vec<String>,
    initial: bool,
    last: bool,
    pending: Option<bool>,
    #[cfg(target_os = "windows")]
    lines: Option<super::lines::Lines>,
}

// Keep the original error (including its typed device status) when cleanup
// also fails. Restoring Windows scrolling and wheel mode are independent.
fn with_recovery(error: anyhow::Error, recovery: Result<()>) -> anyhow::Error {
    match recovery {
        Ok(()) => error,
        Err(restore) => error.context(format!("Could not restore settings. {restore:#}")),
    }
}

impl Browser {
    pub fn pid(&self) -> u16 {
        self.link.pid
    }
    /// A failed tick retires the monitor and attempts recovery exactly once.
    pub fn tick(self) -> Result<Self> {
        let active = foreground::active().map(|(_, process)| {
            self.apps
                .iter()
                .any(|name| name.eq_ignore_ascii_case(&process))
        });
        self.update(active)
    }
    fn update(mut self, active: Option<bool>) -> Result<Self> {
        let result = active
            .context("Cannot detect foreground application")
            .and_then(|active| self.apply(active));
        match result {
            Ok(()) => Ok(self),
            Err(error) => Err(with_recovery(error, self.stop())),
        }
    }
    fn apply(&mut self, active: bool) -> Result<()> {
        self.set(active)?;
        #[cfg(target_os = "windows")]
        if let Some(lines) = &mut self.lines {
            if active {
                lines.enter()?;
            } else {
                lines.leave()?;
            }
        }
        Ok(())
    }
    pub fn stop(mut self) -> Result<()> {
        let result = self.restore();
        #[cfg(target_os = "windows")]
        if let Some(lines) = &mut self.lines {
            let scroll = lines.leave();
            return match result {
                Ok(()) => scroll,
                Err(error) => Err(with_recovery(error, scroll)),
            };
        }
        result
    }
    fn restore(&mut self) -> Result<()> {
        self.check_pending()?;
        match self.set(self.initial) {
            // A direct stop (including shutdown) has no later tick to
            // resolve a lost acknowledgement. Only read the mode back.
            Err(error) if self.pending.is_some() => self.check_pending().map_err(|_| error),
            result => result,
        }
    }
    fn check_pending(&mut self) -> Result<()> {
        if let Some(wanted) = self.pending.take() {
            // A lost reply can follow a committed transition. If the
            // failed SET was itself a restore, verify without replaying it.
            self.last = browser(&mut self.link)?;
            if self.last != wanted {
                // An uncertain SET can settle after one stale observation.
                // Retry the read only, including when this was a restore.
                self.last = browser(&mut self.link)?;
            }
            ensure!(
                wanted != self.initial || self.last == self.initial,
                "Browser mode readback differs"
            );
        }
        Ok(())
    }
    fn set(&mut self, wanted: bool) -> Result<()> {
        if wanted != self.last {
            ensure!(
                browser(&mut self.link)? == self.last,
                "Another program changed browser mode"
            );
            let mut pending = false;
            let result = WHEEL_BROWSER.write_tracked_on(
                &mut self.link,
                crate::model::MOUSE,
                &[wanted as u8],
                &mut pending,
            );
            // A failed restore gets readback only, never a second SET.
            if wanted == self.initial || pending {
                self.pending = Some(wanted);
            }
            result?;
            ensure!(
                browser(&mut self.link)? == wanted,
                "Browser mode readback differs"
            );
            self.last = wanted;
            self.pending = None;
        }
        Ok(())
    }
}
pub fn execute(
    pid: u16,
    edit: Option<Box<Change>>,
    monitor: &mut Option<Browser>,
    radios: &crate::pairing::radio::Routes,
) -> Result<Box<Snapshot>> {
    ensure!(
        crate::wheel::supports_haptics(pid),
        "Use the V2 USB cable or receiver"
    );
    let mut l = crate::pairing::radio::controls(pid, radios)?;
    let mut snap = if let Some(edit) = edit {
        ensure!(
            !edit.high_resolution || (edit.browser && cfg!(target_os = "windows")),
            "Invalid high-resolution request"
        );
        ensure!(
            monitor.as_ref().is_none_or(|b| b.pid() == pid),
            "Stop browser detection on the other connection first"
        );
        let after = apply(&mut l, &edit)
            .context("Apply stopped. Read again because partial changes may remain")?;
        if let Some(b) = monitor.take() {
            b.stop()?;
        }
        if edit.browser {
            let initial = browser(&mut l)?;
            let b = Browser {
                link: l,
                apps: edit.wanted.apps,
                initial,
                last: initial,
                pending: None,
                #[cfg(target_os = "windows")]
                lines: edit.high_resolution.then(super::lines::Lines::default),
            };
            *monitor = Some(b.tick()?);
        }
        after
    } else {
        read(&mut l)?
    };
    if let Some(b) = monitor.as_ref().filter(|b| b.pid() == pid) {
        snap.wheel.apps = b.apps.clone();
        snap.browser = true;
    }
    Ok(Box::new(snap))
}
