//! USB feature reports. All transfers for a session run on one worker thread.
#[cfg(any(test, windows, target_os = "macos"))]
pub(crate) mod collections;
pub mod commands;
#[cfg(any(test, target_os = "macos"))]
pub(crate) mod macos;
use crate::{catalog::units::Unit, model::*};
#[cfg(not(target_os = "macos"))]
use anyhow::Context;
use anyhow::{Result, bail, ensure};
use std::{
    sync::atomic::{AtomicU8, Ordering},
    thread,
    time::Duration,
};
pub trait Transport {
    fn mixer_effect(
        &mut self,
        _: crate::catalog::mixer::Effect,
        _: Option<(bool, bool)>,
    ) -> Result<bool> {
        bail!("Expected an Audio Mixer DSP interface")
    }
    /// Child endpoints know the receiver and how many radio slots are
    /// occupied. Direct USB devices don't inherit a nearby dock's limits.
    fn paired_receiver(&self) -> Option<(u16, bool)> {
        None
    }
    fn send(&mut self, data: &[u8; 90]) -> Result<()>;
    /// Forward an observed transfer. A receiver must first validate the
    /// child and its limits before reporting a possible hardware write.
    fn send_observed(&mut self, data: &[u8; 90], written: &std::cell::Cell<bool>) -> Result<()> {
        if data[7] < 128 {
            written.set(true);
        }
        self.send(data)
    }
    /// A receiver runs its own checks before passing this final permission
    /// check to the underlying transport. A cancellation is always unsent.
    fn send_guarded(
        &mut self,
        data: &[u8; 90],
        written: &std::cell::Cell<bool>,
        check: Option<WriteCheck<'_>>,
    ) -> Result<()> {
        if let Some(check) = check {
            check()?;
        }
        self.send_observed(data, written)
    }
    fn recv(&mut self) -> Result<[u8; 90]>;
}
pub struct ReadOnly(pub Box<dyn Transport>);
impl Transport for ReadOnly {
    fn mixer_effect(
        &mut self,
        effect: crate::catalog::mixer::Effect,
        edit: Option<(bool, bool)>,
    ) -> Result<bool> {
        ensure!(edit.is_none(), "Diagnostic refused a DSP edit");
        self.0.mixer_effect(effect, None)
    }
    fn paired_receiver(&self) -> Option<(u16, bool)> {
        self.0.paired_receiver()
    }
    fn send(&mut self, data: &[u8; 90]) -> Result<()> {
        ensure!(data[7] & 0x80 != 0, "Diagnostic refused a write");
        self.0.send(data)
    }
    fn send_observed(&mut self, data: &[u8; 90], _: &std::cell::Cell<bool>) -> Result<()> {
        self.send(data)
    }
    fn recv(&mut self) -> Result<[u8; 90]> {
        self.0.recv()
    }
}
#[cfg(not(target_os = "macos"))]
impl Transport for hidapi::HidDevice {
    fn send(&mut self, data: &[u8; 90]) -> Result<()> {
        let mut b = [0; 91];
        b[1..].copy_from_slice(data);
        Ok(self.send_feature_report(&b)?)
    }
    fn recv(&mut self) -> Result<[u8; 90]> {
        let mut b = [0; 91];
        let n = self.get_feature_report(&mut b)?;
        unnumbered_reply(&b, n)
    }
}

#[derive(Debug)]
struct ShortReply(usize);
impl std::fmt::Display for ShortReply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Short HID response ({})", self.0)
    }
}
impl std::error::Error for ShortReply {}

#[cfg(not(target_os = "macos"))]
fn unnumbered_reply(wire: &[u8; 91], n: usize) -> Result<[u8; 90]> {
    // HIDAPI 0.15 windows/hid.c, hid_get_report, adds a byte for ID 0.
    // Some Windows stacks already counted that byte (Naga Epic Chroma
    // Dock, 003F). Only the count changes. Keep the exact same buffer,
    // offsets and Link checks for checksum, transaction, command and status.
    // A numbered packet isn't a fragment of this feature report.
    ensure!(wire[0] == 0, "Invalid HID report");
    ensure!(n >= wire.len(), ShortReply(n));
    ensure!(
        n == wire.len() || (cfg!(windows) && n == wire.len() + 1),
        "Invalid report length"
    );
    Ok(wire[1..].try_into()?)
}

#[cfg(not(target_os = "macos"))]
fn control_collection(
    pid: u16,
    interface: i32,
    fallback: Option<(u16, u16)>,
    index: i32,
    usage: (u16, u16),
) -> bool {
    // Windows lists individual HID collections. Some mouse receivers
    // include their unnumbered control report in a pointer collection.
    // Windows gives a USB LampArray its own HID path, sometimes with
    // the same interface number as the vendor control collection. It is
    // evidence for Dynamic Lighting, never a Razer feature transport.
    if cfg!(windows) && usage == (0x59, 1) {
        return false;
    }
    if cfg!(windows)
        && let Some(r) = ROUTES.iter().find(|r| r.pid == pid)
    {
        return index == interface && index == r.interface && usage == r.usage;
    }
    if let Some(legacy) = crate::catalog::legacy_matrix::find(pid) {
        return legacy.collection(interface, index, (usage.0.into(), usage.1.into()));
    }
    if pid == crate::catalog::emote::PID {
        return usage == (12, 1)
            && fallback == Some(usage)
            && (crate::catalog::emote::interface(interface, index)
                || (interface == crate::catalog::emote::INTERFACE && index == -1));
    }
    index == interface || (cfg!(target_os = "linux") && index < 0 && fallback == Some(usage))
}

#[cfg(not(target_os = "macos"))]
pub fn open_interface(
    pid: u16,
    interface: i32,
    fallback: Option<(u16, u16)>,
) -> Result<Box<dyn Transport>> {
    let api = crate::catalog::units::usb_hid_api()?;
    let found = api
        .device_list()
        .filter(|d| !cfg!(windows) || !matches!(d.bus_type(), hidapi::BusType::Bluetooth))
        .filter(|d| crate::catalog::units::hid(d))
        .filter(|d| {
            d.vendor_id() == 0x1532
                && d.product_id() == pid
                && control_collection(
                    pid,
                    interface,
                    fallback,
                    d.interface_number(),
                    (d.usage_page(), d.usage()),
                )
        });
    #[cfg(target_os = "linux")]
    let mut found = found.filter(|d| {
        !crate::catalog::display::supported(pid)
            || crate::catalog::display::selected_stand(pid, d.path())
    });
    #[cfg(not(target_os = "linux"))]
    let mut found = found;
    let first = found.next();
    #[cfg(target_os = "linux")]
    if first.is_none()
        && fallback.is_none()
        && let Some(control) = crate::catalog::units::feature::open(pid, interface)?
    {
        return Ok(control);
    }
    let d = first.with_context(|| {
        format!("No matching USB control interface {interface} on 1532:{pid:04X}. Check --inventory after reconnecting the device.")
    })?;
    #[cfg(windows)]
    if let Some(other) = found.next() {
        // A receiver can expose two mouse collections. Don't use the
        // first one arbitrarily or move to another interface to probe it.
        ensure!(
            fallback.is_none()
                && interface == 0
                && crate::catalog::dynamic_lighting::mouse_receiver(pid)
                && found.next().is_none(),
            "Multiple matching interfaces. Connect only one receiver of this type"
        );
        return collections::receiver(&api, pid, [d, other]);
    }
    #[cfg(target_os = "linux")]
    ensure!(
        found.all(|other| d.path() == other.path()),
        "Multiple matching interfaces. Connect only one receiver of this type"
    );
    Ok(Box::new(
        crate::catalog::units::open_usb_hid(d, &api)
            .context("Unable to open HID device. Check device permissions")?,
    ))
}
#[cfg(target_os = "macos")]
pub use crate::mac::open_interface;

fn crc(b: &[u8; 90]) -> u8 {
    b[2..88].iter().fold(0, |v, x| v ^ x)
}
pub(crate) fn valid_checksum(b: &[u8; 90]) -> bool {
    // Some dock firmware leaves old bytes after the declared payload.
    b[5] <= 80 && (b[88] == crc(b) || b[88] == b[2..8 + b[5] as usize].iter().fold(0, |a, v| a ^ v))
}
fn packet(tx: u8, class: u8, op: u8, len: u8, args: &[u8]) -> Result<[u8; 90]> {
    ensure!(
        len <= 80 && args.len() <= len as usize,
        "Invalid report length"
    );
    let mut b = [0; 90];
    b[1] = tx;
    b[5] = len;
    b[6] = class;
    b[7] = op;
    b[8..8 + args.len()].copy_from_slice(args);
    b[88] = crc(&b);
    Ok(b)
}
/// rzDevice25 rotates the transaction counters in the low five bits.
/// Only for devices addressed directly on the base transaction channel.
pub(crate) fn fresh_transaction() -> u8 {
    static NEXT: AtomicU8 = AtomicU8::new(0);
    take_transaction(&NEXT)
}

fn take_transaction(next: &AtomicU8) -> u8 {
    // Links stay on their worker. Another device can use all 30 other
    // IDs between consecutive reads here. Skip a repeated ID inside the
    // atomic update to reserve the next distinct ID across workers.
    thread_local! {
        static LAST: std::cell::Cell<u8> = const { std::cell::Cell::new(0x1f) };
    }
    let last = LAST.get();
    let choose = |v| if v == last { (v + 1) % 31 } else { v };
    let start = next
        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |v| {
            Some((choose(v) + 1) % 31)
        })
        .unwrap();
    let id = choose(start);
    LAST.set(id);
    id
}

pub struct Link {
    pub pid: u16,
    pub io: Box<dyn Transport>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum EditWrite {
    NotSent,
    Attempted,
    Acknowledged,
}

pub type WriteCheck<'a> = Box<dyn FnOnce() -> Result<()> + 'a>;

struct TrackedWrite<'a> {
    sent: &'a std::cell::Cell<bool>,
    check: Option<WriteCheck<'a>>,
}

struct ShortcutWrite {
    pid: u16,
    check: Option<WriteCheck<'static>>,
}

thread_local! {
    static EDIT_WRITE: std::cell::Cell<Option<EditWrite>> = const { std::cell::Cell::new(None) };
    static SHORTCUT_WRITE: std::cell::RefCell<Option<ShortcutWrite>> = const { std::cell::RefCell::new(None) };
}

pub fn edit_write() -> Option<EditWrite> {
    EDIT_WRITE.get()
}

/// Check a shortcut after the last read, including any mode-slider query.
/// A dial burst arms one check per output. Once the first transfer starts,
/// the remaining channels, readback and recovery can finish independently.
pub fn with_shortcut_write<T>(
    pid: u16,
    check: impl FnOnce() -> Result<()> + 'static,
    action: impl FnOnce() -> T,
) -> T {
    struct Restore(Option<ShortcutWrite>);
    impl Drop for Restore {
        fn drop(&mut self) {
            SHORTCUT_WRITE.set(self.0.take());
        }
    }
    let _scope = Restore(SHORTCUT_WRITE.replace(Some(ShortcutWrite {
        pid,
        check: Some(Box::new(check)),
    })));
    action()
}

/// Also used by lighting transports that bypass Link. Keep a canceled
/// output blocked until its scope ends: undoing an in-memory program edit
/// may itself try to present a frame even though nothing was sent.
pub(crate) fn start_shortcut_write(pid: u16) -> Result<()> {
    let pending = SHORTCUT_WRITE.with_borrow_mut(|slot| {
        slot.as_mut()
            .filter(|guard| guard.pid == pid)
            .map(|guard| guard.check.take())
    });
    if let Some(check) = pending {
        let Some(check) = check else {
            bail!("The request expired. Confirm again.");
        };
        check()?;
        SHORTCUT_WRITE.set(None);
    }
    Ok(())
}

/// Reviewed edits run synchronously on one worker. Observe the last SET
/// that reached the transport, after any receiver checks. An attempt alone
/// never proves acknowledgement or authorizes another write.
pub fn observe_edit<T>(edit: impl FnOnce() -> T) -> (T, EditWrite) {
    struct Restore(Option<EditWrite>);
    impl Drop for Restore {
        fn drop(&mut self) {
            EDIT_WRITE.set(self.0);
        }
    }
    let _scope = Restore(EDIT_WRITE.replace(Some(EditWrite::NotSent)));
    (edit(), EDIT_WRITE.get().unwrap_or(EditWrite::Attempted))
}

/// Observe an edit containing a single SET plus any preflight and readback
/// queries. Keep the outer worker's last transfer intact on preflight failure.
/// Return the separate recovery decision because a rejected SET was sent,
/// whereas an unsuccessful GET after an acknowledged SET cannot undo it.
pub(crate) fn track_edit<T>(
    pid: u16,
    edit: impl FnOnce() -> Result<T>,
) -> (Result<T>, EditWrite, bool) {
    let (result, progress) = observe_edit(edit);
    if progress != EditWrite::NotSent && edit_write().is_some() {
        EDIT_WRITE.set(Some(progress));
    }
    let changed = match progress {
        EditWrite::NotSent => false,
        EditWrite::Attempted => !rejected_write(pid, &result),
        EditWrite::Acknowledged => true,
    };
    (result, progress, changed)
}

/// A matching, checksum-validated rejection. Preserve the usual diagnostic
/// text, but let a worker retain the numeric status without parsing a message
/// that can also contain paths, profile names or other user data.
#[derive(Clone, Copy, Debug)]
pub struct DeviceStatus {
    pid: u16,
    class: u8,
    op: u8,
    code: u8,
}
impl DeviceStatus {
    pub fn code_for(self, pid: u16) -> Option<u8> {
        (self.pid == pid).then_some(self.code)
    }
}
impl std::fmt::Display for DeviceStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:02X}/{:02X} ", self.class, self.op)?;
        if self.code == 5 {
            f.write_str("unsupported")
        } else {
            write!(f, "device status {}", self.code)
        }
    }
}
impl std::error::Error for DeviceStatus {}

fn rejected_write<T>(pid: u16, result: &Result<T>) -> bool {
    result.as_ref().is_err_and(|error| {
        error.downcast_ref::<DeviceStatus>().is_some_and(|status| {
            status.op < 128 && status.code_for(pid).is_some_and(|code| code != 4)
        })
    })
}

// Hybrid's UI LED reader and worker-owned mode guard open separate handles
// to the same feature-report collection. A SET/GET pair must not interleave
// with another handle's command or the firmware's reply can be overwritten.
// Restrict serialization to the two registered direct Hybrid connections.
#[cfg(any(windows, test))]
fn hybrid_report_gate(pid: u16) -> Option<&'static std::sync::Mutex<()>> {
    static WIRED: std::sync::Mutex<()> = std::sync::Mutex::new(());
    static RECEIVER: std::sync::Mutex<()> = std::sync::Mutex::new(());
    match pid {
        0x02b3 => Some(&WIRED),
        0x02b4 => Some(&RECEIVER),
        _ => None,
    }
}

/// A matching negative reply to the first page of the factory slot's
/// name. Callers must distinguish it from a timeout or a truncated read.
#[derive(Debug)]
pub(crate) struct DefaultNameRejected;
impl std::fmt::Display for DefaultNameRejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("05/88 device status 3")
    }
}
impl std::error::Error for DefaultNameRejected {}

/// Exhausted the reply window. A transport error, explicit refusal, or
/// valid but unexpected payload is distinct from this condition.
#[derive(Debug)]
pub(crate) struct NoMatchingReply {
    tx: u8,
    class: u8,
    op: u8,
}
impl std::fmt::Display for NoMatchingReply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "No matching reply to {:02X} {:02X}/{:02X}. Wake the device and close other controllers",
            self.tx, self.class, self.op
        )
    }
}
impl std::error::Error for NoMatchingReply {}

/// Only an explicit refusal of the live high-speed GET permits the separate
/// read-only shared-dock path. A missed or malformed response does not.
#[derive(Debug)]
pub(crate) struct LivePollingUnsupported;
impl std::fmt::Display for LivePollingUnsupported {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("00/C0 unsupported")
    }
}
impl std::error::Error for LivePollingUnsupported {}

/// The device explicitly lacks a region table. A transport error or a
/// malformed reply must never grant permission to use a fallback selector.
#[derive(Debug)]
pub(crate) struct RegionsUnavailable;
impl std::fmt::Display for RegionsUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("0F/80 unsupported")
    }
}
impl std::error::Error for RegionsUnavailable {}
enum ReplyData {
    Declared,
    AllowEmptyDockButton,
    HyperPollingChips,
}

/// Delay the first GET_FEATURE and subsequent reads independently. A
/// flash operation may take longer than a routine button query.
struct ReplyPacing {
    polls: u8,
    first: u64,
    interval: u64,
}

impl ReplyPacing {
    fn new(pid: u16, class: u8, op: u8, len: u8, receiver_owner: bool, lancehead: bool) -> Self {
        let assignment = (class, op, len) == (2, 0x0c, 10);
        let catalog_button = (class, op, len) == (2, 0x8c, 10)
            && crate::catalog::PRODUCTS
                .get(&pid)
                .is_some_and(|p| p.family == "Mouse" && !p.dedicated());
        let profile_write = class == 5 && op < 128;
        let dock_write = pid == DOCK && (assignment || profile_write || (class, op) == (0, 4));
        let interval = if dock_write {
            25
        } else if class == 6 && op < 128 {
            35
        } else if assignment || catalog_button {
            5
        } else if class == 2 {
            3
        } else {
            6
        };
        // Lancehead TE needs at least 15 ms during flash activity.
        // Do not shorten the longer wait for macro writes.
        let interval = if lancehead {
            interval.max(15)
        } else {
            interval
        };
        let first = if profile_write {
            if lancehead { 80 } else { 50 }
        } else if receiver_owner {
            35
        } else {
            interval
        };
        // One radio round trip for the owner query without increasing
        // the existing polling budget (35 + 16 * 6 instead of 22 * 6).
        let polls = if dock_write {
            10
        } else if receiver_owner {
            17
        } else {
            22
        };
        Self {
            polls,
            first,
            interval,
        }
    }

    fn delay(&self, poll: u8) -> u64 {
        if poll == 0 { self.first } else { self.interval }
    }
}

impl Link {
    /// Only this wired endpoint has the FW 01.03 reply quirks.
    pub(crate) fn direct_lancehead_te(&self) -> bool {
        self.pid == 0x0060 && self.io.paired_receiver().is_none()
    }

    pub fn connect(pid: u16) -> Result<Self> {
        let r = ROUTES
            .iter()
            .find(|r| r.id == pid)
            .ok_or_else(|| anyhow::anyhow!("Unknown USB device"))?;
        Ok(Self {
            pid,
            io: open_interface(r.pid, r.interface, Some(r.usage))?,
        })
    }
    pub fn get(&mut self, class: u8, op: u8, len: u8, args: &[u8]) -> Result<Vec<u8>> {
        self.request(MOUSE, class, op | 128, len, args)
    }
    pub fn set(&mut self, class: u8, op: u8, len: u8, args: &[u8]) -> Result<()> {
        ensure!(op < 128, "Invalid write");
        self.request(MOUSE, class, op, len, args)?;
        Ok(())
    }
    pub fn request(&mut self, tx: u8, class: u8, op: u8, len: u8, args: &[u8]) -> Result<Vec<u8>> {
        self.exchange(tx, (class, op), len, args, ReplyData::Declared, None)
    }

    // This receiver declares the first four bytes while populating the
    // second chip's version in the same checksummed feature report.
    pub(super) fn hyperpolling_chips(&mut self) -> Result<[u8; 8]> {
        ensure!(
            self.pid == crate::pairing::HYPERPOLLING && self.io.paired_receiver().is_none(),
            "Unsupported connection"
        );
        let data = self.exchange(BASE, (0, 0x87), 4, &[], ReplyData::HyperPollingChips, None)?;
        data.try_into()
            .map_err(|_| anyhow::anyhow!("Incomplete firmware version"))
    }
    /// Track a single complete SET separately from the enclosing edit. A
    /// local refusal or a matching device rejection cannot justify recovery
    /// even if another editor later supplies exactly the requested value.
    /// Status 4 can mean a USB timeout, so preserve it for guarded readback.
    pub(crate) fn set_tracked(
        &mut self,
        tx: u8,
        command: (u8, u8),
        args: &[u8],
        record: impl FnOnce(),
    ) -> Result<()> {
        self.set_guarded(tx, command, args, None, record)
    }

    pub(crate) fn set_guarded(
        &mut self,
        tx: u8,
        command: (u8, u8),
        args: &[u8],
        check: Option<WriteCheck<'_>>,
        record: impl FnOnce(),
    ) -> Result<()> {
        let sent = std::cell::Cell::new(false);
        ensure!(command.1 < 128, "Invalid write");
        let result = self.exchange(
            tx,
            command,
            u8::try_from(args.len())?,
            args,
            ReplyData::Declared,
            Some(TrackedWrite { sent: &sent, check }),
        );
        if sent.get() && !rejected_write(self.pid, &result) {
            record();
        }
        result.map(drop)
    }
    /// One assignment always has a three-byte address and seven-byte action.
    pub(crate) fn set_button_report(
        &mut self,
        args: &[u8; 10],
        pending: &std::cell::Cell<bool>,
    ) -> Result<()> {
        self.set_tracked(MOUSE, (2, 12), args, || pending.set(true))
    }
    /// Each report in a multi-step controller edit owns its own recovery.
    /// A transport refusal before sending must not look like a lost reply.
    pub(crate) fn set_controller_report(
        &mut self,
        op: u8,
        args: &[u8],
        written: &std::cell::Cell<bool>,
    ) -> Result<()> {
        ensure!(
            matches!((op, args.len()), (5, 9) | (6 | 0x15, 3) | (0x13 | 0x16, 4)),
            "Unsupported controller setting"
        );
        self.set_tracked(0, (12, op), args, || written.set(true))
    }
    /// A single, fixed seat haptics preview. Like Chroma rows, stream
    /// frames are sent without polling for an acknowledgement or retrying.
    pub(crate) fn freyja_pulse(&mut self, zone: crate::catalog::freyja::Zone) -> Result<()> {
        let tx = crate::catalog::freyja::transaction(self.pid)?;
        let frame = zone.frame(self.pid)?;
        self.io
            .send(&packet(tx, 0x16, 0x0e, frame.len() as u8, &frame)?)?;
        thread::sleep(Duration::from_millis(1));
        Ok(())
    }

    /// One complete RGB row, volatile profile and all regions only. Razer
    /// does not read an acknowledgement between these reports.
    pub(crate) fn lighting_row(&mut self, tx: u8, row: u8, rgb: &[u8]) -> Result<()> {
        if self.pid == 0x1013 {
            // SagePC splits its one 32-pixel row at the 25-pixel packet
            // boundary. Never expose an arbitrary offset or a partial strip.
            ensure!(
                tx == 0 && row == 0 && rgb.len() == 96 && self.io.paired_receiver().is_none(),
                "Invalid RGB row"
            );
            self.lighting_part(0, 0, 0, &rgb[..75])?;
            return self.lighting_part(0, 0, 25, &rgb[75..]);
        }
        ensure!(
            row < 16 && (3..=75).contains(&rgb.len()) && rgb.len().is_multiple_of(3),
            "Invalid RGB row"
        );
        self.lighting_part(tx, row, 0, rgb)
    }
    fn lighting_part(&mut self, tx: u8, row: u8, start: u8, rgb: &[u8]) -> Result<()> {
        let mut data = [0; 80];
        let len = 5 + rgb.len();
        data[2] = row;
        data[3] = start;
        data[4] = start + (rgb.len() / 3 - 1) as u8;
        data[5..len].copy_from_slice(rgb);
        #[cfg(any(windows, test))]
        let _gate = hybrid_report_gate(self.pid)
            .map(|gate| {
                gate.lock()
                    .map_err(|_| anyhow::anyhow!("Keyboard report lock unavailable"))
            })
            .transpose()?;
        crate::catalog::scenes::require_device_management(self.pid)?;
        self.io.send(&packet(tx, 15, 3, len as u8, &data[..len])?)?;
        thread::sleep(Duration::from_millis(1));
        Ok(())
    }
    /// Select custom mode again after the rows of a changed frame. Like the
    /// rows, this is sent once and nobody waits for an acknowledgement.
    pub(crate) fn show_lighting_rows(&mut self, tx: u8) -> Result<()> {
        crate::catalog::mode_slider::require_windows(self)?;
        crate::catalog::scenes::require_device_management(self.pid)?;
        self.io.send(&packet(tx, 15, 2, 6, &[0, 0, 8])?)?;
        thread::sleep(Duration::from_millis(5));
        Ok(())
    }
    /// Each 16-LED display row spans two adjacent 8-pixel scanlines.
    /// Activate the custom effect only after all four transfers succeed.
    pub(crate) fn emote_pixels(&mut self, pixels: &crate::catalog::emote::Picture) -> Result<()> {
        ensure!(self.pid == crate::catalog::emote::PID, "Unexpected display");
        for (row, pair) in pixels.chunks_exact(2).enumerate() {
            self.lighting_row(0x3f, row as u8, pair.as_flattened().as_flattened())?;
            thread::sleep(Duration::from_millis(4));
        }
        crate::catalog::scenes::require_device_management(self.pid)?;
        self.io.send(&packet(0x3f, 0x0f, 2, 12, &[0, 0, 8])?)?;
        thread::sleep(Duration::from_millis(5));
        Ok(())
    }
    pub(super) fn assignment_sample(&mut self, address: &[u8; 3], strict: bool) -> Result<Vec<u8>> {
        let data = if strict {
            ReplyData::Declared
        } else {
            ReplyData::AllowEmptyDockButton
        };
        self.exchange(MOUSE, (2, 0x8c), 10, address, data, None)
    }
    fn exchange(
        &mut self,
        tx: u8,
        (class, op): (u8, u8),
        len: u8,
        args: &[u8],
        data: ReplyData,
        mut tracked: Option<TrackedWrite<'_>>,
    ) -> Result<Vec<u8>> {
        let tx = crate::pairing::turret::address(self)
            .unwrap_or_else(|| crate::pairing::original::control_address(self, tx, class, op));
        let cmd = packet(tx, class, op, len, args)?;
        // Includes linked profiles and restores, which can outlive a UI read.
        // The slider query is itself a GET. Acquire any report gate afterwards.
        if op < 128 {
            crate::catalog::mode_slider::require_windows(self)?;
        }
        #[cfg(any(windows, test))]
        let mut cmd = cmd;
        #[cfg(any(windows, test))]
        let _gate = hybrid_report_gate(self.pid)
            .map(|gate| {
                gate.lock()
                    .map_err(|_| anyhow::anyhow!("Keyboard report lock unavailable"))
            })
            .transpose()?;
        // On the V3 dock, after assigning the top button the unused second
        // layer can echo layer 1 with the checksum for layer 0. Accept only
        // this exact empty frame on three separate GETs. Strict reads (in
        // particular macro deletion) always require a valid original frame.
        let empty = if matches!(data, ReplyData::AllowEmptyDockButton)
            && self.pid == DOCK
            && matches!(args, [0..=5, 128, 1])
        {
            let mut reply = packet(MOUSE, 2, 0x8c, 10, &[args[0], 128, 0])?;
            reply[0] = 2;
            reply[10] = 1;
            Some(reply)
        } else {
            None
        };
        let mut empty_reads = 0;
        // Only GETs may be reissued on timeout. A flash write is ambiguous.
        let mut busy_retries = 2;
        let attempts = if op == 0x8c || (class == 4 && op == 0x86) {
            10
        } else if op >= 128 {
            4
        } else {
            1
        };
        #[cfg(any(windows, test))]
        let receiver_owner = tx <= 0x1f
            && (class, op, len) == (15, 0x90, 1)
            && args.is_empty()
            && crate::catalog::dynamic_lighting::receiver_query(self);
        #[cfg(not(any(windows, test)))]
        let receiver_owner = false;
        let lancehead = self.direct_lancehead_te();
        let pacing = ReplyPacing::new(self.pid, class, op, len, receiver_owner, lancehead);
        for attempt in 1..=attempts {
            // A receiver can keep returning a stale Force Chroma reply.
            // Retain the registered ID on the first try, then spend only
            // the remaining GET attempts with fresh rzDevice25 IDs. The
            // transaction is outside the report checksum.
            #[cfg(any(windows, test))]
            if attempt > 1 && receiver_owner && tx == 0x1f {
                cmd[1] = fresh_transaction();
            }
            // A live lighting job may lose permission during a preceding
            // read. Never interrupt a GET, an acknowledgement or readback.
            if op < 128 {
                let pid = self.pid;
                let permission = move || {
                    if class == 0x0f && matches!(op, 2..=4) {
                        crate::catalog::scenes::require_device_management(pid)
                    } else {
                        crate::catalog::scenes::require_transport_management(pid)
                    }
                };
                permission()?;
                let shortcut = SHORTCUT_WRITE
                    .with_borrow(|slot| slot.as_ref().is_some_and(|guard| guard.pid == pid));
                let editing = EDIT_WRITE.get().is_some();
                if editing || tracked.is_some() || shortcut {
                    let observed = std::cell::Cell::new(false);
                    let flag = tracked.as_ref().map_or(&observed, |t| t.sent);
                    let mut check = tracked.as_mut().and_then(|t| t.check.take());
                    if shortcut {
                        check = Some(Box::new(move || {
                            if let Some(check) = check {
                                check()?;
                            }
                            start_shortcut_write(pid)?;
                            // Lighting can be revoked while probing the receiver
                            // or draining the power listener.
                            permission()
                        }));
                    }
                    let sent = self.io.send_guarded(&cmd, flag, check);
                    if editing && flag.get() {
                        EDIT_WRITE.set(Some(EditWrite::Attempted));
                    }
                    sent?;
                } else {
                    self.io.send(&cmd)?;
                }
            } else {
                self.io.send(&cmd)?;
            }
            for poll in 0..pacing.polls {
                if !crate::TEST_SUPPORT {
                    thread::sleep(Duration::from_millis(pacing.delay(poll)));
                }
                let b = match self.io.recv() {
                    Ok(b) => b,
                    // FW 01.03 can split a feature reply into 64 and 26
                    // bytes, plus the report ID. Discard fragments. Never
                    // send a SET twice or combine pieces from different polls.
                    Err(e)
                        if lancehead
                            && matches!(
                                e.downcast_ref::<ShortReply>(),
                                Some(ShortReply(65 | 27))
                            ) =>
                    {
                        if op >= 128 && attempt < attempts {
                            empty_reads = 0;
                            break;
                        }
                        if poll + 1 < pacing.polls {
                            continue;
                        }
                        return Err(e);
                    }
                    Err(e) => return Err(e),
                };
                if b[1] != cmd[1] || b[6..8] != cmd[6..8] || b[5] > 80 {
                    continue;
                }
                if !valid_checksum(&b) {
                    if empty.as_ref() == Some(&b) {
                        empty_reads += 1;
                        if empty_reads == 3 {
                            return Ok(b[8..18].to_vec());
                        }
                        break;
                    }
                    if op >= 128 && b[0] == 2 {
                        empty_reads = 0;
                        break;
                    }
                    continue;
                }
                match b[0] {
                    1 if busy_retries > 0
                        && crate::catalog::system::static_frame::retry_busy(self.pid, &cmd) =>
                    {
                        busy_retries -= 1;
                        thread::sleep(Duration::from_millis(1));
                        if class == 0x0f && matches!(op, 2..=4) {
                            crate::catalog::scenes::require_device_management(self.pid)?;
                        } else {
                            crate::catalog::scenes::require_transport_management(self.pid)?;
                        }
                        self.io.send(&cmd)?;
                        continue;
                    }
                    0 | 1 => continue,
                    2 => {
                        let reply = &b[8..8 + b[5] as usize];
                        // Some firmwares echo the layer of the last WRITE even for a GET.
                        let matches = match (class, op) {
                            (2, 0x8c) => reply.get(..2) == args.get(..2),
                            (2, 0xc2 | 0xc3)
                                if matches!(self.pid, 756 | 757) && !args.is_empty() =>
                            {
                                let stride = if op == 0xc2 { 2 } else { 3 };
                                args.len() == reply.len()
                                    && args.len().is_multiple_of(stride)
                                    && args
                                        .chunks_exact(stride)
                                        .zip(reply.chunks_exact(stride))
                                        .all(|(request, row)| {
                                            (1..=254).contains(&request[0])
                                                && request[1..].iter().all(|&v| v == 0)
                                                && request[0] == row[0]
                                        })
                            }
                            // A switch query interleaves key IDs and zeroes.
                            // The reply retains only the header and IDs.
                            (2, 0x99 | 0x9a) if args.len() >= 2 => {
                                let size = if op == 0x99 { 5 } else { 6 };
                                reply.len() == args.len()
                                    && reply[..2] == args[..2]
                                    && (args.len() - 2).is_multiple_of(size)
                                    && (2..args.len()).step_by(size).all(|i| reply[i] == args[i])
                            }
                            (2, 0x9b)
                                if args.len() == 17
                                    && crate::catalog::onboard::actuation::modtap::available(
                                        self.pid,
                                    ) =>
                            {
                                reply.len() == args.len()
                                    && reply[0] == args[0]
                                    && reply[1..].iter().step_by(4).eq(args[1..].iter().step_by(4))
                            }
                            // T3 sidetone uses a different reply from prompt volume.
                            // Some revisions return just profile and level.
                            (24, 0x83)
                                if len == 3
                                    && args == [0, 3]
                                    && crate::catalog::valkyrie::supports(self.pid) =>
                            {
                                matches!(reply, [0, 3, 0..=15] | [0, 0..=15])
                            }
                            // Sage asks for sensor data with its three header
                            // bytes repeated as arguments. The reply starts with X.
                            (12, 0x98)
                                if tx == 0
                                    && len == 80
                                    && args == [80, 12, 0x98]
                                    && crate::catalog::gamepad::calibration::spec(self.pid)
                                        .is_some() =>
                            {
                                reply.len() >= 12
                            }
                            // The pad can answer either selector with its shared
                            // setting. Only a software-owned reply can attest a
                            // separate manual target (checked by vent::pad_read).
                            (13, 0x90)
                                if self.pid == crate::catalog::vent::PAD
                                    && len == 3
                                    && args == [1] =>
                            {
                                matches!(reply, [0..=1, _, _] | [0..=1, 3..=6])
                            }
                            (15, 0x82) => reply.get(1) == args.get(1),
                            _ => reply.starts_with(args),
                        };
                        if op >= 128 {
                            if !matches {
                                break;
                            }
                        } else {
                            if EDIT_WRITE.get() == Some(EditWrite::Attempted) {
                                EDIT_WRITE.set(Some(EditWrite::Acknowledged));
                            }
                            if lancehead && !crate::TEST_SUPPORT {
                                thread::sleep(Duration::from_millis(15));
                            }
                        }
                        if matches!(data, ReplyData::HyperPollingChips) {
                            ensure!(matches!(b[5], 4 | 8 | 80), "Incomplete firmware version");
                            return Ok(b[8..16].to_vec());
                        }
                        return Ok(reply.to_vec());
                    }
                    3 if (class, op) == (5, 0x88) && args == [1, 0, 0] => {
                        let data = &b[8..8 + usize::from(b[5])];
                        if data.starts_with(args) || data.iter().all(|v| *v == 0) {
                            return Err(DefaultNameRejected.into());
                        }
                        bail!(DeviceStatus {
                            pid: self.pid,
                            class,
                            op,
                            code: 3
                        })
                    }
                    // rzDevice25 reports USB IN timeouts as status 4, including
                    // 05/84 on the wired Basilisk V3 Pro 35K. Spend only the
                    // remaining GET budget. Never resend an ambiguous SET.
                    4 if op >= 128 && attempt < attempts => {
                        empty_reads = 0;
                        break;
                    }
                    5 if self.pid == DOCK
                        && (tx, class, op, len) == (MOUSE, 0, 0xc0, 2)
                        && args == [0]
                        && (b[5] == 0 || (b[5] == 2 && b[8] == 0)) =>
                    {
                        return Err(LivePollingUnsupported.into());
                    }
                    5 if (class, op, len) == (15, 0x80, 80) && args.is_empty() => {
                        return Err(RegionsUnavailable.into());
                    }
                    code => bail!(DeviceStatus {
                        pid: self.pid,
                        class,
                        op,
                        code
                    }),
                }
            }
        }
        bail!(NoMatchingReply { tx, class, op })
    }
    /// Check the actual receiver before arming a rule or writing a rate.
    /// A sleeping second device still occupies a radio slot.
    pub(crate) fn polling_peer(&mut self) -> Result<Option<u16>> {
        if self.pid != DOCK {
            return Ok(None);
        }
        let list = commands::PAIRED_DEVICES.read_on(self, BASE, 80, &[])?;
        ensure!(
            paired(&list, DONGLE),
            "Dock has no matching awake mouse. Check pairing and wake the mouse"
        );
        Ok(peer(&list, DONGLE))
    }
    pub fn verify(&mut self) -> Result<()> {
        if let Some(expected) = route(self.pid).paired() {
            let list = commands::PAIRED_DEVICES.read_on(self, BASE, 80, &[])?;
            ensure!(
                paired(&list, expected),
                "Dock has no matching awake mouse. Check pairing and wake the mouse"
            );
        }
        self.verify_sensor()
    }
    pub(crate) fn verify_sensor(&mut self) -> Result<()> {
        let dpi = commands::DPI.read(self, 7, &[0])?;
        ensure!(
            dpi.len() >= 5 && dpi[1..3] != [0, 0],
            "Mouse did not report DPI"
        );
        Ok(())
    }
}
// Polling does not need the empty slots that a pairing review requires.
// Accept either a single listed mouse or a mouse and an empty record.
// Called only on a checked list. A sleeping keyboard still shares bandwidth.
fn peer(a: &[u8], expected: u16) -> Option<u16> {
    a[1..1 + 3 * usize::from(a[0])]
        .chunks_exact(3)
        .map(|row| u16::from_be_bytes([row[1], row[2]]))
        .find(|&id| id != expected && id != u16::MAX)
}
fn paired(a: &[u8], expected: u16) -> bool {
    let Some(&n) = a.first() else { return false };
    let Some(records) = a.get(1..1 + n as usize * 3) else {
        return false;
    };
    if !(1..=2).contains(&n) || a[1 + n as usize * 3..].iter().any(|&b| b != 0) {
        return false;
    }
    let mut found = false;
    for row in records.chunks_exact(3) {
        if row == [0, 255, 255] {
            continue;
        }
        if row[0] > 1 {
            return false;
        }
        let id = u16::from_be_bytes([row[1], row[2]]);
        if id == expected {
            if found || row[0] != 1 {
                return false;
            }
            found = true;
        } else if !crate::pairing::keyboard(id) || !crate::pairing::supports(DOCK, id) {
            return false;
        }
    }
    found
}

#[cfg(not(target_os = "macos"))]
fn native_hid_presence(pid: u16, bus: hidapi::BusType) -> bool {
    if cfg!(windows) {
        // A departing Bluetooth interface can lose its bus metadata during
        // enumeration. Only the paired-device list can establish its presence.
        !matches!(bus, hidapi::BusType::Bluetooth)
            && !crate::catalog::PRODUCTS
                .get(&pid)
                .is_some_and(|p| p.bluetooth_address())
    } else {
        // Some controllers reuse the USB PID on Bluetooth (Serval).
        !matches!(bus, hidapi::BusType::Bluetooth)
            || !crate::catalog::gamepad::input::supported(pid)
    }
}

pub fn connected() -> Result<Vec<u16>> {
    let (pids, bluetooth) = connected_with_bluetooth()?;
    bluetooth?;
    Ok(pids)
}

// Keep the paired snapshot fallible independently of native devices.
pub(crate) fn connected_with_bluetooth() -> Result<(Vec<u16>, Result<Vec<Unit>>)> {
    #[cfg(not(target_os = "macos"))]
    let api = crate::catalog::units::hid_inventory()?;
    #[cfg(not(target_os = "macos"))]
    let mut pids = api
        .iter()
        .flat_map(|api| api.device_list())
        .filter(|d| d.vendor_id() == 0x1532)
        .filter(|d| native_hid_presence(d.product_id(), d.bus_type()))
        .filter(|d| crate::catalog::units::hid(d))
        .map(|d| d.product_id())
        .collect::<Vec<_>>();
    #[cfg(target_os = "macos")]
    let mut pids = crate::mac::connected()?;
    // The ASRock alias and Raptor display IDs belong to other namespaces.
    // Only their own discovery paths can identify a connected model.
    pids.retain(|&pid| pid != 0x30a && crate::catalog::display::port(pid).is_none());
    #[cfg(not(target_os = "macos"))]
    if api
        .as_ref()
        .is_some_and(|api| crate::catalog::asrock::present(api))
    {
        pids.push(0x30a);
    }
    let bluetooth = crate::catalog::ble::known_units();
    pids.extend(bluetooth.iter().flatten().map(|unit| unit.pid));
    pids.extend(crate::catalog::serial::connected());
    pids.extend(crate::catalog::camera::connected());
    pids.extend(crate::catalog::display::connected());
    pids.extend(crate::catalog::microphone::connected());
    pids.sort_unstable();
    pids.dedup();
    Ok((pids, bluetooth))
}
/// Unclassified products, ambiguous receivers and three revision-sensitive
/// wired mice. Descriptors cannot select a child or authorize a command.
pub(crate) fn needs_usb_identity(pid: u16) -> bool {
    matches!(pid, 0x0013 | 0x0016 | 0x0029)
        || crate::catalog::PRODUCTS
            .get(&pid)
            .is_some_and(|p| p.family == "Other" || p.variant == "Shared")
}

/// USB strings are untrusted. Keep ordinary factory product labels and
/// omit paths, control characters, long numbers and serial-like tokens.
/// Never read serials or use Bluetooth's user-editable name here.
pub(crate) fn usb_identity(name: Option<&str>, revision: Option<u16>) -> String {
    let name = name
        .map(str::trim)
        .filter(|s| {
            (7..=80).contains(&s.len())
                && s.get(..6).is_some_and(|v| v.eq_ignore_ascii_case("Razer "))
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || " +-.()%™®".contains(c))
                && s.bytes().filter(u8::is_ascii_digit).count() <= 5
        })
        .unwrap_or("unavailable");
    let revision = revision.map_or_else(|| "unknown".into(), |v| format!("{v:04X}"));
    format!(" · USB product {name} · bcdDevice {revision}")
}

fn inventory_support(p: &crate::catalog::Product) -> String {
    // Windows PowerShell pipes can decode UTF-8 separators in an OEM code
    // page. Keep the CLI separators ASCII without changing UI typography.
    let mut support = p.support().replace(" · ", ", ");
    if cfg!(any(windows, target_os = "linux")) && crate::product::function_row::software_media(p) {
        support.push_str(", Multimedia keys (with app)");
    }
    support
}

pub fn inventory() -> Result<String> {
    let mut out = String::new();
    for pid in crate::catalog::units::inventory()? {
        if let Some(p) = crate::catalog::PRODUCTS.get(&pid) {
            out.push_str(&format!(
                "{} {} - {}\n",
                p.connection_id(),
                p.name,
                inventory_support(p)
            ));
        } else if let Some(id) = crate::catalog::components::reference(pid) {
            out.push_str(&format!(
                "USB 1532:{pid:04X} Component only - Related catalog entry {} ({id:04X})\n",
                crate::catalog::PRODUCTS[&id].name
            ));
        } else {
            out.push_str(&format!("1532:{pid:04X} Unknown - Identification only\n"))
        }
    }
    #[cfg(not(target_os = "macos"))]
    for d in hidapi::HidApi::new()?
        .device_list()
        .filter(|d| crate::catalog::units::hid(d))
        .filter(|d| d.vendor_id() == 0x1532)
    {
        out.push_str(&format!(
            "1532:{:04X} interface {} usage {:04X}:{:04X}",
            d.product_id(),
            d.interface_number(),
            d.usage_page(),
            d.usage()
        ));
        if needs_usb_identity(d.product_id()) && matches!(d.bus_type(), hidapi::BusType::Usb) {
            out.push_str(&usb_identity(d.product_string(), Some(d.release_number())));
        }
        out.push('\n');
    }
    #[cfg(target_os = "macos")]
    out.push_str(&crate::mac::inventory()?);
    Ok(out)
}
#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn a_disappearing_bluetooth_interface_cannot_become_a_cached_usb_mouse() {
        use hidapi::BusType::{Bluetooth, Unknown, Usb};
        for pid in [0x00e9, 0x0a65] {
            assert!(!native_hid_presence(pid, Unknown));
        }
        for product in crate::catalog::PRODUCTS.values() {
            assert!(!native_hid_presence(product.pid, Bluetooth));
            if product.bluetooth_address() {
                assert!(!native_hid_presence(product.pid, Unknown));
            }
        }
        for pid in [0x00e8, 0x00b7, 0x0f1b] {
            assert!(native_hid_presence(pid, Unknown));
            assert!(native_hid_presence(pid, Usb));
        }
    }
    #[test]
    fn a_busy_second_device_cannot_reuse_the_previous_button_transaction() {
        let counter = AtomicU8::new(30);
        let first = take_transaction(&counter);
        thread::scope(|scope| {
            scope.spawn(|| {
                for n in 1..=30 {
                    assert_eq!(take_transaction(&counter), (first + n) % 31);
                }
            });
        });
        // The shared counter has made one complete turn between the two
        // reads. The second read must still reject a delayed first reply.
        let second = take_transaction(&counter);
        assert_ne!(first, second);
        assert!(second < 31);
        assert_eq!(take_transaction(&counter), (second + 1) % 31);
    }

    #[test]
    fn inventory_distinguishes_software_keys_from_device_settings() {
        for p in crate::catalog::PRODUCTS.values() {
            let description = inventory_support(p);
            assert!(!description.contains(" · "));
            assert_eq!(
                description.contains("Multimedia keys (with app)"),
                cfg!(any(windows, target_os = "linux"))
                    && crate::product::function_row::software_media(p)
            );
        }
        assert!(inventory_support(&crate::catalog::PRODUCTS[&0x02b7]).is_ascii());
    }
    #[cfg(not(target_os = "macos"))]
    #[test]
    fn unnumbered_feature_counts_never_shift_or_truncate_the_body() {
        let mut wire = [0; 91];
        let body = packet(0x1f, 15, 0x82, 80, &[0xa5; 80]).unwrap();
        wire[1..].copy_from_slice(&body);
        assert_eq!(unnumbered_reply(&wire, 91).unwrap(), body);
        for n in [0, 1, 89, 90, 93, usize::MAX] {
            assert!(unnumbered_reply(&wire, n).is_err());
        }
        if cfg!(windows) {
            assert_eq!(unnumbered_reply(&wire, 92).unwrap(), body);
        } else {
            assert!(unnumbered_reply(&wire, 92).is_err());
        }
        for n in [27, 65] {
            let error = unnumbered_reply(&wire, n).unwrap_err();
            assert_eq!(error.downcast_ref::<ShortReply>().unwrap().0, n);
        }
        wire[0] = 7;
        for n in [27, 65, 91, 92] {
            let error = unnumbered_reply(&wire, n).unwrap_err();
            assert!(!error.is::<ShortReply>());
        }
    }

    #[cfg(windows)]
    #[test]
    fn epic_chroma_dock_reads_controls_when_windows_already_counted_the_zero_id() {
        use crate::catalog::{PRODUCTS, Value, polling};
        // 1532:003F reported 92 on the Read controls page. Simulate
        // distinct readbacks through the same read-only session as the CLI.
        struct Dock([u8; 91]);
        impl Transport for Dock {
            fn send(&mut self, cmd: &[u8; 90]) -> Result<()> {
                assert!(cmd[7] >= 0x80);
                let data: &[u8] = match (cmd[6], cmd[7]) {
                    (0, 0x87 | 0x93) => &[1, 2, 3, 0],
                    (4, 0x85) => &[0, 6, 64, 6, 64, 0, 0],
                    (0, 0x85) => &[1],
                    (7, 0x80) => &[0, 204],
                    (7, 0x84) => &[0, 0],
                    (7, 0x83) => &[1, 44],
                    (7, 0x81) => &[25],
                    (3, 0x83) => &[1, cmd[9], cmd[9] * 10],
                    _ => panic!("Unexpected command {:02X?}", &cmd[5..8]),
                };
                let mut reply = packet(cmd[1], cmd[6], cmd[7], data.len() as u8, data)?;
                reply[0] = 2;
                self.0[1..].copy_from_slice(&reply);
                Ok(())
            }
            fn recv(&mut self) -> Result<[u8; 90]> {
                unnumbered_reply(&self.0, 92)
            }
        }
        let link = Link {
            pid: 0x003f,
            io: Box::new(Dock([0; 91])),
        };
        let (rows, _) = polling::diagnostic::read(&PRODUCTS[&link.pid], link).unwrap();
        let readings: Vec<_> = rows.into_iter().map(|(_, v)| v.unwrap()).collect();
        assert_eq!(
            readings,
            [
                Value::Dpi(1600, 1600),
                Value::Polling(1000),
                Value::Battery(80, crate::catalog::Charge::Known(false)),
                Value::Sleep(300),
                Value::Threshold(25),
                Value::Brightness(10),
                Value::Brightness(50),
            ]
        );
    }

    #[cfg(windows)]
    #[test]
    fn extra_count_cannot_bypass_reply_validation_or_repeat_a_write() {
        struct BadAck(usize, [u8; 91]);
        impl Transport for BadAck {
            fn send(&mut self, cmd: &[u8; 90]) -> Result<()> {
                assert_eq!(self.1[1], 0, "unexpected repeat write");
                let mut reply = *cmd;
                reply[0] = 2;
                reply[self.0] ^= 1;
                if self.0 != 88 {
                    // Wrong command and transaction must fail even with a good checksum.
                    reply[88] = crc(&reply);
                }
                self.1[1..].copy_from_slice(&reply);
                Ok(())
            }
            fn recv(&mut self) -> Result<[u8; 90]> {
                unnumbered_reply(&self.1, 92)
            }
        }
        for field in [1, 6, 7, 88] {
            let mut link = Link {
                pid: 0x003f,
                io: Box::new(BadAck(field, [0; 91])),
            };
            let err = link.request(0xff, 0, 5, 1, &[1]).unwrap_err();
            assert!(err.to_string().contains("No matching reply"), "{err}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn lamp_array_never_competes_for_the_vendor_control_path() {
        for (pid, interface) in [(0xab, 0), (0xcd, 0), (0x25c, 2)] {
            assert!(!control_collection(
                pid,
                interface,
                None,
                interface,
                (0x59, 1)
            ));
            assert!(control_collection(pid, interface, None, interface, (1, 3)));
            assert!(!control_collection(
                pid,
                interface,
                None,
                interface + 1,
                (1, 3)
            ));
        }
    }
    #[cfg(not(target_os = "macos"))]
    #[test]
    fn emote_only_uses_the_display_consumer_collection() {
        use crate::catalog::emote::{INTERFACE, PID};
        let accepts =
            |index, usage| control_collection(PID, INTERFACE, Some((12, 1)), index, usage);
        for index in [-1, 0, 5] {
            assert!(accepts(index, (12, 1)));
            for wrong in [(1, 2), (1, 6), (0xff00, 1), (12, 2)] {
                assert!(!accepts(index, wrong));
            }
        }
        for index in [-2, 1, 2, 3, 4, 6] {
            assert!(!accepts(index, (12, 1)));
        }
        assert!(!control_collection(PID, INTERFACE, None, 0, (12, 1)));
        assert!(!control_collection(
            0x524,
            INTERFACE,
            Some((12, 1)),
            5,
            (12, 1)
        ));
    }
    #[cfg(not(target_os = "macos"))]
    #[test]
    fn dedicated_reports_exclude_pointer_keyboard_and_virtual_collections() {
        for (pid, usage) in [(WIRED, (1, 3)), (DONGLE, (1, 3)), (DOCK, (12, 1))] {
            let r = route(pid);
            let accepts =
                |index, found| control_collection(pid, r.interface, Some(r.usage), index, found);
            assert!(accepts(3, usage));
            for (index, found) in [
                (0, (1, 2)),
                (1, (1, 6)),
                (1, (12, 1)),
                (2, (1, 6)),
                (-1, (1, 128)),
            ] {
                assert!(!accepts(index, found));
            }
            assert_eq!(accepts(-1, usage), cfg!(target_os = "linux"));
            if cfg!(windows) {
                assert!(!accepts(3, (1, 2)));
                assert!(!control_collection(pid, 0, Some(usage), 0, (1, 2)));
            }
        }
    }
    #[test]
    fn unresolved_usb_descriptors_are_sanitized_and_never_authorize_controls() {
        let unresolved: Vec<_> = crate::catalog::PRODUCTS
            .keys()
            .copied()
            .filter(|&pid| needs_usb_identity(pid))
            .collect();
        assert_eq!(
            unresolved,
            [
                0x0013, 0x0016, 0x0029, 0x00fd, 0x02a8, 0x0904, 0x0a21, 0x0a65
            ]
        );
        for pid in unresolved {
            let product = &crate::catalog::PRODUCTS[&pid];
            assert!(!product.has_hardware());
        }
        for (pid, name) in [
            (0x0013, "Razer Orochi"),
            (0x0016, "Razer DeathAdder 3.5G"),
            (0x0029, "Razer DeathAdder 3.5G Black"),
        ] {
            let product = &crate::catalog::PRODUCTS[&pid];
            assert_eq!(product.model, pid);
            assert!(product.can_assign() && product.controls.is_empty());
            assert_eq!(
                usb_identity(Some(name), Some(0x0102)),
                format!(" · USB product {name} · bcdDevice 0102")
            );
        }
        // Original Orochi Bluetooth and the later DeathAdder 3500 edition
        // must never inherit the USB routes of similarly named models.
        assert!(!needs_usb_identity(0x0014));
        assert!(!needs_usb_identity(0x0054));
        assert_eq!(
            usb_identity(Some("Razer Sample Mini 65%"), Some(0x0102)),
            " · USB product Razer Sample Mini 65% · bcdDevice 0102"
        );
        for invalid in [
            None,
            Some("Unknown"),
            Some("Razer Foo\nBar"),
            Some("Razer A123456BCD"),
            Some("Razer Mini AB1234-CD5678"),
            Some("Razer C:\\local"),
            Some("Razer abc@def.com"),
        ] {
            assert_eq!(
                usb_identity(invalid, None),
                " · USB product unavailable · bcdDevice unknown"
            );
        }
    }
    #[test]
    fn hybrid_report_gates_are_shared_per_connection_not_per_handle() {
        let wired = hybrid_report_gate(0x02b3).unwrap();
        let receiver = hybrid_report_gate(0x02b4).unwrap();
        assert!(std::ptr::eq(wired, hybrid_report_gate(0x02b3).unwrap()));
        assert!(!std::ptr::eq(wired, receiver));
        assert!(hybrid_report_gate(0x00f1).is_none());
    }

    #[test]
    fn only_the_repeated_empty_dock_layer_is_accepted_for_non_destructive_reads() {
        struct Reply([u8; 90]);
        impl Transport for Reply {
            fn send(&mut self, data: &[u8; 90]) -> Result<()> {
                assert_eq!(data[7], 0x8c);
                Ok(())
            }
            fn recv(&mut self) -> Result<[u8; 90]> {
                Ok(self.0)
            }
        }
        let mut raw = packet(MOUSE, 2, 0x8c, 10, &[1, 128, 0]).unwrap();
        raw[0] = 2;
        raw[10] = 1;
        let read = |pid, frame, strict| {
            Link {
                pid,
                io: Box::new(Reply(frame)),
            }
            .assignment_sample(&[1, 128, 1], strict)
        };
        assert_eq!(
            read(DOCK, raw, false).unwrap(),
            [1, 128, 1, 0, 0, 0, 0, 0, 0, 0]
        );
        assert!(read(DOCK, raw, true).is_err());
        assert!(read(WIRED, raw, false).is_err());
        raw[11] = 3;
        assert!(read(DOCK, raw, false).is_err());
    }
    #[test]
    fn nested_tracking_preserves_the_last_transfer_and_distinguishes_failed_reads() {
        struct Bus([u8; 90]);
        impl Transport for Bus {
            fn send(&mut self, data: &[u8; 90]) -> Result<()> {
                self.0 = *data;
                self.0[0] = if data[7] >= 128 { 5 } else { data[8] };
                Ok(())
            }
            fn recv(&mut self) -> Result<[u8; 90]> {
                Ok(self.0)
            }
        }

        let mut l = Link {
            pid: WIRED,
            io: Box::new(Bus([0; 90])),
        };
        for status in [2, 3, 4, 5] {
            let ((), outer) = observe_edit(|| {
                let (result, inner, recover) = track_edit(l.pid, || {
                    l.set(5, 4, 1, &[status])?;
                    l.get(5, 4, 1, &[])
                });
                assert!(result.is_err());
                assert_eq!(recover, matches!(status, 2 | 4));
                assert_eq!(inner == EditWrite::Acknowledged, status == 2);
                assert!(edit_write() == Some(inner));
                let (failed, read, owns) = track_edit(l.pid, || l.get(5, 4, 1, &[]));
                assert!(failed.is_err() && read == EditWrite::NotSent && !owns);
                assert!(edit_write() == Some(inner));
            });
            assert!(outer != EditWrite::NotSent);
            assert!(edit_write().is_none());
        }
    }

    #[test]
    fn timeouts_never_repeat_a_set_or_turn_rejections_into_retries() {
        struct Rejected(u8, [u8; 90]);
        impl Transport for Rejected {
            fn send(&mut self, cmd: &[u8; 90]) -> Result<()> {
                assert_eq!(self.1[0], 0, "unexpected second transfer");
                self.1 = *cmd;
                self.1[0] = self.0;
                Ok(())
            }
            fn recv(&mut self) -> Result<[u8; 90]> {
                Ok(self.1)
            }
        }
        for (op, status) in [(4, 4), (0x84, 3), (0x84, 5)] {
            let mut link = Link {
                pid: WIRED,
                io: Box::new(Rejected(status, [0; 90])),
            };
            let args: &[u8] = if op == 4 { &[1] } else { &[] };
            let err = link.request(MOUSE, 5, op, 1, args).unwrap_err();
            let expected = if status == 5 {
                "unsupported".to_owned()
            } else {
                format!("device status {status}")
            };
            assert_eq!(err.to_string(), format!("05/{op:02X} {expected}"));
            let rejection = err.downcast_ref::<DeviceStatus>().unwrap();
            assert_eq!(rejection.code_for(WIRED), Some(status));
            assert_eq!(rejection.code_for(DONGLE), None);
        }
    }

    #[test]
    fn reject_other_mice() {
        let alone = |a: &[u8], id| paired(a, id) && peer(a, id).is_none();
        assert!(alone(&[1, 1, 0, 232], DONGLE));
        assert!(alone(&[2, 1, 0, 232, 0, 255, 255], DONGLE));
        assert!(alone(&[2, 0, 255, 255, 1, 0, 232], DONGLE));
        assert!(!alone(&[1, 0, 0, 232], DONGLE));
        assert!(!alone(&[2, 1, 0, 232, 0, 2, 0x71], DONGLE));
        assert!(!alone(&[], DONGLE));
        assert!(paired(&[2, 1, 0, 232, 0, 255, 255], DONGLE));
        assert!(paired(&[2, 1, 2, 0x5c, 1, 0, 232], DONGLE));
        assert!(paired(&[2, 1, 0, 232, 0, 2, 0x71], DONGLE));
        for id in [0x7b, 0xf5] {
            assert!(!paired(&[2, 1, 0, 232, 1, 2, id], DONGLE));
        }
        assert!(!paired(&[2, 1, 0, 232, 1, 0, 0xa8], DONGLE));
        for input in [
            &[1, 1, 0, 168][..],
            &[1, 0, 0, 232],
            &[2, 1, 0, 232, 1, 0, 232],
            &[2, 1, 0, 232],
            &[],
        ] {
            assert!(!paired(input, DONGLE));
        }
    }
    #[test]
    fn framing() {
        let b = packet(31, 4, 133, 7, &[0]).unwrap();
        assert_eq!(b[88], 134);
        assert!(packet(31, 0, 0, 81, &[]).is_err());
    }

    #[test]
    fn slower_ep0_polls_preserve_macro_and_receiver_budgets() {
        let check = |pid, class, op, len, owner| {
            let p = ReplyPacing::new(pid, class, op, len, owner, pid == 0x0060);
            (p.delay(0), p.delay(1), p.polls)
        };
        assert_eq!(check(0x0060, 2, 0x8c, 10, false), (15, 15, 22));
        assert_eq!(check(0x0060, 5, 4, 1, false), (80, 15, 22));
        assert_eq!(check(0x0060, 6, 8, 1, false), (35, 35, 22));
        assert_eq!(check(0x0067, 2, 0x8c, 10, false), (5, 5, 22));
        assert_eq!(check(DOCK, 5, 4, 1, false), (50, 25, 10));
        assert_eq!(check(DOCK, 15, 0x90, 1, true), (35, 6, 17));
    }

    #[test]
    fn lancehead_te_retries_short_hid_reply_without_resending_writes() {
        use std::{cell::Cell, rc::Rc};
        struct Fragmented {
            counts: Rc<Cell<(usize, usize)>>,
            fragment: usize,
            repeated: bool,
            via_receiver: bool,
            reply: [u8; 90],
        }
        impl Transport for Fragmented {
            fn paired_receiver(&self) -> Option<(u16, bool)> {
                self.via_receiver.then_some((DOCK, false))
            }
            fn send(&mut self, data: &[u8; 90]) -> Result<()> {
                let (sets, gets) = self.counts.get();
                self.counts.set((sets + 1, gets));
                self.reply = *data;
                self.reply[0] = 2;
                Ok(())
            }
            fn recv(&mut self) -> Result<[u8; 90]> {
                let (sets, gets) = self.counts.get();
                self.counts.set((sets, gets + 1));
                if gets == 0 || self.repeated {
                    bail!(ShortReply(self.fragment));
                }
                Ok(self.reply)
            }
        }
        let check = |pid, op, fragment, repeated, via_receiver| {
            let counts = Rc::new(Cell::new((0, 0)));
            let mut link = Link {
                pid,
                io: Box::new(Fragmented {
                    counts: counts.clone(),
                    fragment,
                    repeated,
                    via_receiver,
                    reply: [0; 90],
                }),
            };
            let read = link.request(0, 5, op, 1, &[4]);
            (read.is_ok(), counts.get())
        };
        // (success, (commands sent, reports read)). After a SET only
        // poll for the acknowledgement, even if every reply is short.
        for n in [27, 65] {
            assert_eq!(check(0x0060, 0x84, n, false, false), (true, (2, 2)));
            assert_eq!(check(0x0060, 0x03, n, false, false), (true, (1, 2)));
            assert_eq!(check(0x0060, 0x84, n, true, false), (false, (4, 25)));
            assert_eq!(check(0x0060, 0x03, n, true, false), (false, (1, 22)));
            assert_eq!(check(0x0060, 0x84, n, false, true), (false, (1, 1)));
            assert_eq!(check(0x0067, 0x84, n, false, false), (false, (1, 1)));
        }
        for n in [0, 1, 26, 64, 90] {
            assert_eq!(check(0x0060, 0x03, n, false, false), (false, (1, 1)));
        }
    }
}
