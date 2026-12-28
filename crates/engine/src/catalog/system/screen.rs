//! Desktop refresh and ICC changes belong to a specific OS display, not the
//! HID or DDC interface. Reacquire the same output before every change.
use super::banks::{Source, Supply};
use crate::catalog::display::FAST;
use anyhow::{Context, Result, bail, ensure};
use std::time::{Duration, Instant};
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::wayland_canvas;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(crate) use windows::brightness::step as step_brightness;

pub mod report;
pub const MONITOR_RATE: &str = "Refresh Rate";
pub const DISPLAY: &str = "Laptop Display";
pub const RATE: &str = "Laptop Screen Refresh Rate";
pub const COLOR: &str = "Color Profile";
pub const ICC: &str = "Laptop Color Profile";

// Some laptop layouts only include the selector for particular panel
// variants. Ask the OS which modes the installed panel actually exposes.
// Keep the newer Display page and its separate battery policy distinct.
pub fn laptop_rate(pid: u16) -> Option<&'static str> {
    if super::cooling::modes(pid).is_empty() {
        return None;
    }
    if matches!(pid,669..=672|694..=696|709..=711|736|737) {
        Some(DISPLAY)
    } else {
        Some(RATE)
    }
}

pub fn handles(pid: u16, title: &str) -> bool {
    if cfg!(target_os = "macos") {
        return false;
    }
    match title {
        MONITOR_RATE => pid == FAST,
        RATE | DISPLAY => laptop_rate(pid) == Some(title),
        ICC => matches!(pid,694..=696|709..=711|736|737),
        COLOR => {
            matches!(pid,FAST|594|595|597|598|601|616|618|621..=624|630|633|634|650..=652|669..=672)
        }
        _ => false,
    }
}
pub fn supported(pid: u16) -> bool {
    [DISPLAY, RATE, MONITOR_RATE, COLOR, ICC]
        .iter()
        .any(|n| handles(pid, n))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profiles {
    pub names: Vec<String>,
    pub current: String,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Panel {
    key: String,
    pub size: (u32, u32),
    pub rates: Vec<u32>, // milliHz
    pub rate: u32,
    pub colors: Result<Profiles, String>,
}
impl Panel {
    pub fn battery(&self) -> Option<u32> {
        self.rates
            .iter()
            .copied()
            .filter(|r| r.abs_diff(60_000) <= 500)
            .min_by_key(|r| r.abs_diff(60_000))
    }
    fn same_screen(&self, other: &Self) -> bool {
        self.key == other.key && self.size == other.size && self.rates == other.rates
    }
    fn normalize(mut self) -> Result<Self> {
        ensure!(
            !self.key.is_empty()
                && self.size.0 > 0
                && self.size.1 > 0
                && (10_000..=1_000_000).contains(&self.rate),
            "Invalid panel mode"
        );
        self.rates.retain(|r| (10_000..=1_000_000).contains(r));
        self.rates.push(self.rate);
        self.rates.sort_unstable();
        self.rates.dedup();
        if let Ok(c) = &mut self.colors {
            c.names.sort();
            c.names.dedup();
            if c.names.is_empty() || c.current.is_empty() || !c.names.contains(&c.current) {
                self.colors =
                    Err("No selectable color profiles are associated with this panel.".into());
            }
        }
        Ok(self)
    }
}
pub fn hz(rate: u32) -> String {
    let n = format!("{:.3}", f64::from(rate) / 1000.);
    format!("{} Hz", n.trim_end_matches('0').trim_end_matches('.'))
}
pub fn friendly(name: &str) -> &str {
    name.rsplit(['/', '\\']).next().unwrap_or(name)
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct View {
    pub pid: u16,
    pub panel: Panel,
    pub battery: bool,
    pub testing: Option<Instant>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Try(u32),
    Keep,
    Revert,
    Battery(bool),
    Profile(usize),
}
#[derive(Debug, Clone)]
pub struct Request {
    pub before: View,
    pub action: Action,
}
impl Request {
    pub fn confirmation(&self) -> String {
        match self.action {
            Action::Battery(true) => format!(
                "Use {} on battery while UnSynapsed runs? The current {} refresh rate returns on AC power. The rule stops if the panel or its settings change elsewhere.",
                hz(self.before.panel.battery().unwrap_or(60_000)),
                hz(self.before.panel.rate)
            ),
            Action::Profile(i) => format!(
                "Set this display's default color profile to “{}”? This affects other apps on this computer.",
                self.before
                    .panel
                    .colors
                    .as_ref()
                    .ok()
                    .and_then(|p| p.names.get(i))
                    .map(|s| friendly(s))
                    .unwrap_or("")
            ),
            _ => "Change this display?".into(),
        }
    }
}

trait Host {
    fn panel(&self) -> Result<Panel>;
    fn set_rate(&self, current: &Panel, rate: u32) -> Result<()>;
    fn set_profile(&self, current: &Panel, profile: &str) -> Result<()>;
}
struct Desktop(u16);
#[cfg(target_os = "macos")]
impl Host for Desktop {
    fn panel(&self) -> Result<Panel> {
        bail!("Display settings are unavailable for device {:04x}", self.0)
    }
    fn set_rate(&self, _: &Panel, _: u32) -> Result<()> {
        bail!("No supported display")
    }
    fn set_profile(&self, _: &Panel, _: &str) -> Result<()> {
        bail!("No supported display")
    }
}

// An OS mode switch can temporarily remove the panel from enumeration.
// Keep the requested mode and the last confirmed one until it reappears.
// A retry reads first and never blindly replays a failed change.
struct Revert {
    view: View,
    original: u32,
    sent: bool,
    reads_left: u8,
    next: Instant,
}

#[derive(Default)]
pub struct Service {
    recovery: Option<Revert>,
    panel: Option<View>,
    restore: Option<u32>,
    power: Option<Source>,
}
pub type Update = Result<View, String>;
impl Service {
    pub fn inspect(&mut self, pid: u16) -> Update {
        self.read(pid, &Desktop(pid)).map_err(|e| format!("{e:#}"))
    }
    pub fn apply(&mut self, r: Request) -> Update {
        self.edit(
            &Desktop(r.before.pid),
            r,
            Instant::now(),
            Supply::sample().source,
        )
        .map_err(|e| format!("{e:#}"))
    }
    pub fn running(&self) -> Option<u16> {
        self.recovery.as_ref().map(|r| r.view.pid).or_else(|| {
            self.panel
                .as_ref()
                .filter(|_| self.restore.is_some())
                .map(|v| v.pid)
        })
    }
    pub fn tick(&mut self) -> Option<(u16, Update)> {
        let pid = self.running()?;
        let source = Supply::sample().source;
        self.update(&Desktop(pid), Instant::now(), source)
            .map(|v| (pid, v.map_err(|e| format!("{e:#}"))))
    }
    pub fn stop(&mut self, only: Option<u16>) -> Option<(u16, Update)> {
        let pid = self.running()?;
        if only.is_some_and(|id| id != pid) {
            return None;
        }
        let mut result = self.restore(&Desktop(pid));
        // On shutdown there may be no next tick. Give a transient
        // disconnect a short grace period without retrying writes.
        for _ in 0..3 {
            if self.recovery.is_none() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
            result = self.restore(&Desktop(pid));
        }
        Some((pid, result.map_err(|e| format!("{e:#}"))))
    }
    pub fn forget(&mut self, connected: &[u16]) {
        if self
            .panel
            .as_ref()
            .is_some_and(|p| !connected.contains(&p.pid))
        {
            if let (Some(mut view), Some(original)) = (self.panel.take(), self.restore.take()) {
                view.battery = false;
                view.testing = None;
                self.arm_revert(view, original);
            }
            self.power = None;
        }
    }
    fn read(&mut self, pid: u16, h: &impl Host) -> Result<View> {
        ensure!(supported(pid), "No display controls for this device");
        ensure!(
            self.recovery.is_none(),
            "Waiting for the original panel to restore the refresh rate."
        );
        let panel = h.panel()?.normalize()?;
        ensure!(
            self.restore.is_none()
                || self
                    .panel
                    .as_ref()
                    .is_some_and(|v| v.pid == pid && v.panel.same_screen(&panel)),
            "Restore the previous screen before selecting a different display."
        );
        let previous = self.panel.take();
        let mut view = View {
            pid,
            panel,
            battery: false,
            testing: None,
        };
        if let Some(old) = previous
            && old.pid == pid
            && old.panel.same_screen(&view.panel)
            && old.panel.rate == view.panel.rate
        {
            view.testing = old.testing;
            view.battery = old.battery;
        } else {
            self.restore = None;
            self.power = None;
        }
        self.panel = Some(view.clone());
        Ok(view)
    }

    fn fresh(&self, h: &impl Host) -> Result<View> {
        let mut v = self.panel.clone().context("Read the display first")?;
        let current = h.panel()?.normalize()?;
        ensure!(
            v.panel.same_screen(&current) && v.panel.rate == current.rate,
            "Display settings changed. Read controls again."
        );
        v.panel = current;
        Ok(v)
    }
    fn rate(&mut self, h: &impl Host, mut v: View, target: u32) -> Result<View> {
        ensure!(
            v.panel.rates.contains(&target),
            "Unsupported refresh rate at the current resolution"
        );
        if v.panel.rate != target {
            let change = h.set_rate(&v.panel, target);
            let after = match h.panel().and_then(Panel::normalize) {
                Ok(after) => after,
                Err(read) => {
                    let original = self.restore.unwrap_or(v.panel.rate);
                    let mut pending = v;
                    pending.panel.rate = target;
                    self.arm_revert(pending, original);
                    return Err(read.context(
                        "Display change unconfirmed. Checking the original panel before reverting.",
                    ));
                }
            };
            if after.rate != target {
                change?;
            }
            ensure!(
                v.panel.same_screen(&after) && after.rate == target,
                "The display did not confirm the new rate. Check display settings."
            );
            v.panel = after;
        }
        self.panel = Some(v.clone());
        Ok(v)
    }
    fn arm_revert(&mut self, mut view: View, original: u32) {
        self.panel = None;
        self.power = None;
        self.restore = None;
        view.testing = None;
        view.battery = false;
        self.recovery = Some(Revert {
            view,
            original,
            sent: false,
            reads_left: 12,
            next: Instant::now(),
        });
    }

    fn restore(&mut self, h: &impl Host) -> Result<View> {
        if self.recovery.is_none() {
            let original = self.restore.context("No temporary rate")?;
            let view = self.panel.take().context("Missing display preview")?;
            self.arm_revert(view, original);
        }
        let mut r = self.recovery.take().context("Missing panel identity")?;
        let mut change = Ok(());
        loop {
            let current = match h.panel().and_then(Panel::normalize) {
                Ok(panel) => panel,
                Err(e) if r.reads_left > 0 => {
                    r.reads_left -= 1;
                    r.next = Instant::now() + Duration::from_millis(350);
                    self.recovery = Some(r);
                    return Err(e.context("Waiting for the display to return."));
                }
                Err(e) => {
                    return Err(e.context(
                        "Cannot verify the original panel. Check your display settings.",
                    ));
                }
            };
            ensure!(
                r.view.panel.same_screen(&current),
                "The display changed. Check display settings."
            );
            if current.rate == r.original {
                r.view.panel = current;
                self.panel = Some(r.view.clone());
                return Ok(r.view);
            }
            change?;
            ensure!(
                !r.sent && current.rate == r.view.panel.rate,
                "Display settings changed. Check the refresh rate."
            );
            r.sent = true;
            change = h.set_rate(&current, r.original);
        }
    }
    fn edit(
        &mut self,
        h: &impl Host,
        r: Request,
        now: Instant,
        source: Option<Source>,
    ) -> Result<View> {
        ensure!(
            self.panel.as_ref() == Some(&r.before),
            "The display changed. Read controls again."
        );
        let mut view = self.fresh(h)?;
        let pid = view.pid;
        match r.action {
            Action::Try(rate) => {
                ensure!(
                    handles(pid, DISPLAY) || handles(pid, RATE) || handles(pid, MONITOR_RATE),
                    "No refresh rate control"
                );
                ensure!(
                    self.restore.is_none() && view.panel.rate != rate,
                    "Finish the current screen change first"
                );
                let before = view.panel.rate;
                view.testing = Some(now + Duration::from_secs(15));
                let tested = self.rate(h, view, rate)?;
                self.restore = Some(before);
                Ok(tested)
            }
            Action::Keep => {
                ensure!(
                    view.testing.is_some_and(|until| now < until),
                    "Refresh rate preview expired"
                );
                self.restore = None;
                view.testing = None;
                self.panel = Some(view.clone());
                Ok(view)
            }
            Action::Revert if view.testing.is_some() => self.restore(h),
            Action::Battery(false) if view.battery => self.restore(h),
            Action::Battery(true) => {
                ensure!(
                    handles(pid, DISPLAY) && self.restore.is_none(),
                    "Finish the current display change first"
                );
                let battery = view
                    .panel
                    .battery()
                    .context("No 60 Hz mode at this resolution")?;
                let before = view.panel.rate;
                ensure!(
                    before > battery && matches!(source, Some(Source::Battery | Source::Plugged)),
                    "Choose a higher desktop rate and check laptop power"
                );
                view.battery = true;
                let rate = if source == Some(Source::Battery) {
                    battery
                } else {
                    before
                };
                let v = self.rate(h, view, rate)?;
                self.restore = Some(before);
                self.power = source;
                Ok(v)
            }
            Action::Profile(i) => {
                ensure!(
                    handles(pid, ICC) || handles(pid, COLOR),
                    "No color profile selector"
                );
                ensure!(
                    view.testing.is_none() && view.panel.colors == r.before.panel.colors,
                    "Read the latest profile list first"
                );
                let p = view
                    .panel
                    .colors
                    .as_ref()
                    .ok()
                    .context("No color profiles")?;
                let name = p.names.get(i).context("Unknown profile")?;
                ensure!(name != &p.current, "This profile is already active");
                h.set_profile(&view.panel, name)?;
                let result = self.fresh(h)?;
                ensure!(
                    result
                        .panel
                        .colors
                        .as_ref()
                        .is_ok_and(|c| c.current == *name),
                    "The system did not confirm the default profile"
                );
                self.panel = Some(result.clone());
                Ok(result)
            }
            _ => bail!("This display change is no longer active"),
        }
    }
    fn update(
        &mut self,
        h: &impl Host,
        now: Instant,
        source: Option<Source>,
    ) -> Option<Result<View>> {
        if let Some(r) = &self.recovery {
            if now < r.next {
                return None;
            }
            let result = self.restore(h);
            return self.recovery.is_none().then_some(result);
        }
        let v = self.panel.as_ref()?;
        if v.testing.is_some_and(|until| now >= until) {
            return Some(self.restore(h));
        }
        if v.battery
            && matches!(source, Some(Source::Battery | Source::Plugged))
            && self.power != source
        {
            let target = if source == Some(Source::Battery) {
                v.panel.battery()?
            } else {
                self.restore?
            };
            let result = self.fresh(h).and_then(|v| self.rate(h, v, target));
            if result.is_err() {
                if self.recovery.is_none() {
                    *self = Self::default()
                }
            } else {
                self.power = source;
            }
            return Some(result);
        }
        None
    }
}

#[cfg(all(test, not(target_os = "macos")))]
mod tests;
