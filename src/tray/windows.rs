//! A notification icon attached to the existing eframe window and event loop.
use super::HideReason;
use crate::i18n::tr;
use eframe::egui::{Context, ViewportCommand, ViewportId};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
};
use windows_sys::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    core::w,
};

const ICON_ID: u32 = 1;
const CALLBACK: u32 = WM_APP + 0x197;
pub(crate) const ACTIVATE: u32 = WM_APP + 0x198;
const NIN_KEYSELECT: u32 = NIN_SELECT | 1;
const SHOW: u32 = 1;
const EXIT: u32 = 2;
const DEVICE: u32 = 10;

use super::Item;
fn wide(title: &str) -> Vec<u16> {
    title
        .replace('&', "&&")
        .replace(['\0', '\r', '\n', '\t'], " ")
        .encode_utf16()
        .chain(Some(0))
        .collect()
}

// The window thread owns the subclass. TrackPopupMenu runs a nested message
// loop, so take an Rc before calling Windows and never retain a borrow or a
// pointer to eframe's App across callbacks.
thread_local! {
    static WINDOWS: RefCell<HashMap<HWND, Rc<State>>> = RefCell::new(HashMap::new());
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Exit {
    #[default]
    Idle,
    Posted,
    Repaint,
}

struct State {
    hwnd: HWND,
    ctx: Context,
    available: Cell<bool>,
    menu_open: Cell<bool>,
    keys: RefCell<crate::recorder::windows::Input>,
    exit: Cell<Exit>,
    items: RefCell<Vec<Item>>,
    chosen: RefCell<super::Selection>,
}

pub(crate) struct Tray(Rc<State>);

impl Tray {
    pub(crate) fn new(cc: &eframe::CreationContext<'_>) -> Option<Self> {
        if cfg!(test) {
            return None;
        }
        let RawWindowHandle::Win32(window) = cc.window_handle().ok()?.as_raw() else {
            return None;
        };
        let hwnd = window.hwnd.get() as HWND;
        if lookup(hwnd).is_some() {
            return None;
        }
        unsafe {
            let restart = RegisterWindowMessageW(w!("TaskbarCreated"));
            if restart == 0
                || SetWindowSubclass(hwnd, Some(callback), ICON_ID as usize, restart as usize) == 0
            {
                return None;
            }
        }
        let tray = Self(Rc::new(State {
            hwnd,
            ctx: cc.egui_ctx.clone(),
            available: Cell::new(false),
            menu_open: Cell::new(false),
            keys: RefCell::default(),
            items: Default::default(),
            chosen: Default::default(),
            exit: Cell::default(),
        }));
        WINDOWS.with_borrow_mut(|windows| windows.insert(hwnd, tray.0.clone()));
        tray.0.available.set(add(hwnd));
        tray.0.available.get().then_some(tray)
    }

    pub(crate) fn begin_keys(&self) {
        self.0.keys.borrow_mut().begin(&self.0.ctx);
    }
    pub(crate) fn finish_keys(&self, recording: bool) {
        self.0.keys.borrow_mut().finish(&self.0.ctx, recording);
    }
    pub(crate) fn can_hide(&self) -> bool {
        self.0.available.get() && self.0.exit.get() == Exit::Idle
    }
    pub(crate) fn hide(&self, reason: HideReason) -> bool {
        if reason == HideReason::Startup && super::show_requested(&self.0.ctx) {
            return false;
        }
        self.0.keys.borrow_mut().reset();
        if !self.can_hide() {
            return false;
        }
        self.0
            .ctx
            .send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Visible(false));
        true
    }

    pub(crate) fn notify(&self, title: &str, message: &str) {
        if !self.can_hide() || self.0.hwnd.is_null() {
            return;
        }
        let data = NOTIFYICONDATAW {
            uFlags: NIF_INFO | NIF_REALTIME,
            dwInfoFlags: NIIF_NOSOUND | NIIF_INFO,
            szInfoTitle: notice_text(title),
            szInfo: notice_text(message),
            ..identifier(self.0.hwnd)
        };
        // SAFETY: the notification belongs to our existing tray icon.
        // Both text fields are bounded, NUL-terminated UTF-16 buffers.
        unsafe {
            Shell_NotifyIconW(NIM_MODIFY, &data);
        }
    }
    pub(crate) fn set_items(&self, items: Vec<Item>) {
        self.0.items.replace(items);
    }
    pub(crate) fn take_item(&self) -> Option<Item> {
        self.0.chosen.borrow_mut().item.take()
    }
    pub(crate) fn capture_request(&self) -> Option<super::CaptureRequest> {
        // A lighting release or keyboard handoff can veto this frame's
        // WM_CLOSE. Remember its arrival so Quit still runs after the veto.
        if self.0.exit.get() == Exit::Posted && self.0.ctx.input(|i| i.viewport().close_requested())
        {
            self.0.exit.set(Exit::Repaint);
        }
        self.0
            .chosen
            .borrow_mut()
            .capture_request(self.0.exit.get() != Exit::Idle)
    }
    pub(crate) fn show(&self) {
        self.0.show();
    }
    pub(crate) fn take_exit(&self) -> bool {
        // An unrelated repaint may arrive before our WM_CLOSE. Leave the
        // request queued so that it cannot turn into an ordinary X later.
        if self.0.exit.get() == Exit::Posted
            && !self.0.ctx.input(|i| i.viewport().close_requested())
        {
            return false;
        }
        self.0.exit.take() != Exit::Idle
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        if lookup(self.0.hwnd).is_some_and(|s| Rc::ptr_eq(&s, &self.0)) {
            detach(self.0.hwnd);
        }
    }
}

fn lookup(hwnd: HWND) -> Option<Rc<State>> {
    WINDOWS.with_borrow(|windows| windows.get(&hwnd).cloned())
}

impl State {
    fn request_exit(&self) {
        if self.exit.get() != Exit::Idle {
            return;
        }
        // eframe throttles redraws while hidden. A close event wakes its
        // normal, cancellable close path without restoring or focusing the
        // window. Post it to our own window after the menu callback unwinds.
        if !self.hwnd.is_null() && unsafe { PostMessageW(self.hwnd, WM_CLOSE, 0, 0) } != 0 {
            self.exit.set(Exit::Posted);
        } else {
            self.exit.set(Exit::Repaint);
            self.ctx.request_repaint();
        }
    }

    fn show(&self) {
        super::request_show(&self.ctx);
        // Restore natively even if a hidden viewport is no longer painting.
        // The viewport command also keeps winit's flags in sync and requests a repaint.
        if !self.hwnd.is_null() {
            unsafe {
                ShowWindow(
                    self.hwnd,
                    if IsIconic(self.hwnd) != 0 {
                        SW_RESTORE
                    } else {
                        SW_SHOW
                    },
                );
                SetForegroundWindow(self.hwnd);
            }
        }
        self.ctx
            .send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Visible(true));
    }

    fn popup(&self) {
        if self.menu_open.replace(true) {
            return;
        }
        let items = self.items.borrow().clone();
        let selected = Menu::new().map_or(0, |menu| {
            menu.devices(&items);
            menu.track(self.hwnd)
        });
        self.menu_open.set(false);
        if !self.available.get() {
            return;
        }
        match selected {
            SHOW => self.show(),
            id if id >= DEVICE => {
                if let Some(item) = items.get((id - DEVICE) as usize) {
                    self.chosen.borrow_mut().choose(item.clone());
                    if item.action == super::Action::Open {
                        self.show();
                    }
                    self.ctx.request_repaint();
                }
            }
            EXIT => self.request_exit(),
            _ => unsafe {
                Shell_NotifyIconW(NIM_SETFOCUS, &identifier(self.hwnd));
            },
        }
    }
}

struct Menu(HMENU);

impl Menu {
    fn new() -> Option<Self> {
        unsafe {
            let handle = CreatePopupMenu();
            if handle.is_null() {
                return None;
            }
            let menu = Self(handle);
            if AppendMenuW(
                handle,
                MF_STRING,
                SHOW as usize,
                wide(tr("Show Window")).as_ptr(),
            ) == 0
                || AppendMenuW(handle, MF_SEPARATOR, 0, std::ptr::null()) == 0
                || AppendMenuW(handle, MF_STRING, EXIT as usize, wide(tr("Exit")).as_ptr()) == 0
            {
                return None;
            }
            SetMenuDefaultItem(handle, SHOW, 0);
            Some(menu)
        }
    }

    fn devices(&self, items: &[Item]) {
        let mut offset = 0;
        for (pos, group) in (1..).zip(items.chunk_by(Item::same_device)) {
            // The top-level menu owns each inserted submenu. No application
            // data or Rust pointers are passed to the nested native loop.
            unsafe {
                if group[0].action == super::Action::StopAppMic {
                    if InsertMenuW(
                        self.0,
                        pos,
                        MF_BYPOSITION | MF_STRING,
                        DEVICE as usize + offset,
                        wide(&group[0].title).as_ptr(),
                    ) == 0
                    {
                        return;
                    }
                    offset += 1;
                    continue;
                }
                let sub = CreatePopupMenu();
                if sub.is_null() {
                    return;
                }
                for row in group {
                    let flags = MF_STRING | if row.checked { MF_CHECKED } else { 0 };
                    let id = DEVICE as usize + offset;
                    if AppendMenuW(sub, flags, id, wide(&row.title).as_ptr()) == 0 {
                        DestroyMenu(sub);
                        return;
                    }
                    offset += 1;
                }
                if InsertMenuW(
                    self.0,
                    pos,
                    MF_BYPOSITION | MF_POPUP,
                    sub as usize,
                    wide(&group[0].device).as_ptr(),
                ) == 0
                {
                    DestroyMenu(sub);
                    return;
                }
            }
        }
    }

    fn track(&self, hwnd: HWND) -> u32 {
        unsafe {
            let mut point = POINT::default();
            GetCursorPos(&mut point);
            // Keyboard activation can leave the pointer on another monitor.
            let icon = NOTIFYICONIDENTIFIER {
                cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32,
                hWnd: hwnd,
                uID: ICON_ID,
                ..Default::default()
            };
            let mut rect = RECT::default();
            if Shell_NotifyIconGetRect(&icon, &mut rect) == 0
                && (!(rect.left..rect.right).contains(&point.x)
                    || !(rect.top..rect.bottom).contains(&point.y))
            {
                point.x = rect.left.midpoint(rect.right);
                point.y = rect.top.midpoint(rect.bottom);
            }
            let align = if GetSystemMetrics(SM_MENUDROPALIGNMENT) != 0 {
                TPM_RIGHTALIGN
            } else {
                TPM_LEFTALIGN
            };
            // The foreground owner and posted message let Windows dismiss a
            // tray menu on outside clicks and open it again on the next click.
            SetForegroundWindow(hwnd);
            let selected = TrackPopupMenu(
                self.0,
                TPM_RIGHTBUTTON | TPM_NONOTIFY | TPM_RETURNCMD | TPM_WORKAREA | align,
                point.x,
                point.y,
                0,
                hwnd,
                std::ptr::null(),
            );
            PostMessageW(hwnd, WM_NULL, 0, 0);
            selected as u32
        }
    }
}

impl Drop for Menu {
    fn drop(&mut self) {
        unsafe {
            DestroyMenu(self.0);
        }
    }
}

fn notice_text<const N: usize>(s: &str) -> [u16; N] {
    let mut text = [0; N];
    let mut used = 0;
    for c in s.chars().filter(|c| !c.is_control()) {
        if used + c.len_utf16() >= N {
            break;
        }
        used += c.encode_utf16(&mut text[used..]).len();
    }
    text
}
fn identifier(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: ICON_ID,
        ..Default::default()
    }
}

fn add(hwnd: HWND) -> bool {
    let mut tip = [0; 128];
    for (dst, ch) in tip[..127].iter_mut().zip(crate::APP_NAME.encode_utf16()) {
        *dst = ch;
    }
    // Both the shared executable resource and the fallback window icon are borrowed.
    unsafe {
        let mut icon = LoadImageW(
            GetModuleHandleW(std::ptr::null()),
            ICON_ID as *const u16,
            IMAGE_ICON,
            GetSystemMetrics(SM_CXSMICON),
            GetSystemMetrics(SM_CYSMICON),
            LR_SHARED,
        );
        if icon.is_null() {
            icon = SendMessageW(hwnd, WM_GETICON, ICON_SMALL2 as usize, 0) as HICON;
        }
        if icon.is_null() {
            return false;
        }
        let mut data = NOTIFYICONDATAW {
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP,
            uCallbackMessage: CALLBACK,
            hIcon: icon,
            szTip: tip,
            ..identifier(hwnd)
        };
        if Shell_NotifyIconW(NIM_ADD, &data) == 0 && Shell_NotifyIconW(NIM_MODIFY, &data) == 0 {
            return false;
        }
        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        Shell_NotifyIconW(NIM_SETVERSION, &data);
        true
    }
}

fn detach(hwnd: HWND) {
    // Either eframe or the native window can be destroyed first. Remove only once.
    let Some(state) = WINDOWS.with_borrow_mut(|windows| windows.remove(&hwnd)) else {
        return;
    };
    state.available.set(false);
    unsafe {
        RemoveWindowSubclass(hwnd, Some(callback), ICON_ID as usize);
        Shell_NotifyIconW(NIM_DELETE, &identifier(hwnd));
    }
}

fn notification(w: WPARAM, l: LPARAM) -> Option<u32> {
    // Version 4 sends WM_CONTEXTMENU after the button event. Only react to
    // WM_RBUTTONUP on older shells, where the icon ID is in wParam.
    let id = (l as u32) >> 16;
    match (id, l as u32 & 0xffff) {
        (ICON_ID, WM_CONTEXTMENU) => Some(WM_CONTEXTMENU),
        (ICON_ID, NIN_SELECT | NIN_KEYSELECT | WM_LBUTTONUP) => Some(NIN_SELECT),
        (0, WM_RBUTTONUP | WM_CONTEXTMENU) if w == ICON_ID as usize => Some(WM_CONTEXTMENU),
        (0, WM_LBUTTONUP) if w == ICON_ID as usize => Some(NIN_SELECT),
        _ => None,
    }
}

unsafe extern "system" fn callback(
    hwnd: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    _: usize,
    restart: usize,
) -> LRESULT {
    match msg {
        WM_KEYDOWN | WM_KEYUP | WM_SYSKEYDOWN | WM_SYSKEYUP | WM_MOUSEWHEEL | WM_MOUSEHWHEEL
        | WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_LBUTTONUP | WM_RBUTTONDOWN
        | WM_RBUTTONDBLCLK | WM_RBUTTONUP | WM_MBUTTONDOWN | WM_MBUTTONDBLCLK | WM_MBUTTONUP
        | WM_XBUTTONDOWN | WM_XBUTTONDBLCLK | WM_XBUTTONUP => {
            if let Some(state) = lookup(hwnd)
                && !state.menu_open.get()
                && state.keys.try_borrow().is_ok_and(|keys| keys.armed())
                // SAFETY: compares an existing handle. No other app is inspected.
                && unsafe { GetForegroundWindow() } == hwnd
                && state.keys.try_borrow_mut().is_ok_and(|mut keys| keys.message(msg, w, l))
            {
                state.ctx.request_repaint();
            }
        }
        WM_KILLFOCUS | WM_CLOSE | WM_CANCELMODE => {
            if let Some(state) = lookup(hwnd)
                && let Ok(mut keys) = state.keys.try_borrow_mut()
            {
                keys.reset();
            }
        }
        _ => {}
    }
    if msg == ACTIVATE {
        if let Some(state) = lookup(hwnd) {
            state.show();
        }
        return 0;
    }
    if msg == CALLBACK {
        if let Some(state) = lookup(hwnd) {
            match notification(w, l) {
                Some(WM_CONTEXTMENU) => state.popup(),
                Some(NIN_SELECT) => state.show(),
                _ => {}
            }
        }
        return 0;
    }
    if msg == WM_NCDESTROY {
        detach(hwnd);
    } else if msg as usize == restart
        && let Some(state) = lookup(hwnd)
    {
        state.available.set(add(hwnd));
        if !state.available.get() {
            state.show();
        }
    }
    unsafe { DefSubclassProc(hwnd, msg, w, l) }
}

#[cfg(test)]
impl Tray {
    pub(crate) fn mock_choose(&self, item: Item) {
        self.0.chosen.borrow_mut().choose(item);
    }
    pub(crate) fn mock_posted_exit(&self) {
        self.0.exit.set(Exit::Posted);
    }
    pub(crate) fn mock(ctx: &Context, available: bool, exit: bool) -> Self {
        Self(Rc::new(State {
            hwnd: std::ptr::null_mut(),
            ctx: ctx.clone(),
            available: Cell::new(available),
            menu_open: Cell::new(false),
            keys: RefCell::default(),
            items: Default::default(),
            chosen: Default::default(),
            exit: Cell::new(if exit { Exit::Repaint } else { Exit::Idle }),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notification_activations_and_context_menu_are_distinct() {
        let v4 = |event| notification(0xffff_ffe0, ((ICON_ID << 16) | event) as LPARAM);
        assert_eq!(v4(WM_CONTEXTMENU), Some(WM_CONTEXTMENU));
        assert_eq!(v4(WM_RBUTTONUP), None);
        assert_eq!(v4(WM_MOUSEMOVE), None);
        for message in [WM_LBUTTONUP, NIN_SELECT, NIN_KEYSELECT] {
            assert_eq!(v4(message), Some(NIN_SELECT));
        }
        assert_eq!(
            notification(ICON_ID as usize, WM_RBUTTONUP as LPARAM),
            Some(WM_CONTEXTMENU)
        );
        assert_eq!(
            notification(ICON_ID as usize, WM_LBUTTONUP as LPARAM),
            Some(NIN_SELECT)
        );
        assert_eq!(notification(2, WM_RBUTTONUP as LPARAM), None);
    }

    #[test]
    fn profile_submenu_uses_snapshot_indices_and_escapes_access_keys() {
        let menu = Menu::new().unwrap();
        let row = Item {
            pid: 1,
            unit: None,
            arrival: Some(crate::catalog::units::Unit::new(1, b"mouse", 1)),
            child: None,
            generation: 0,
            connection: 1,
            device: "Mouse".into(),
            title: "Work & Play".into(),
            action: crate::tray::Action::Stored(crate::model::Slot::named(1, "Default")),
            checked: true,
        };
        menu.devices(&[row]);
        assert_eq!(wide("A&B"), "A&&B\0".encode_utf16().collect::<Vec<_>>());
        unsafe {
            let child = GetSubMenu(menu.0, 1);
            assert_eq!(GetMenuItemID(child, 0), DEVICE);
            assert_ne!(GetMenuState(child, DEVICE, MF_BYCOMMAND) & MF_CHECKED, 0);
            assert_eq!(GetMenuItemID(menu.0, 3), EXIT);
        }
    }

    #[test]
    fn native_menu_has_show_and_exit() {
        // An unattached menu can be inspected without showing any UI.
        let menu = Menu::new().unwrap();
        unsafe {
            assert_eq!(GetMenuItemCount(menu.0), 3);
            assert_eq!(GetMenuDefaultItem(menu.0, 0, 0), SHOW);
            for (index, command, name) in [(0, SHOW, "Show Window"), (2, EXIT, "Exit")] {
                assert_eq!(GetMenuItemID(menu.0, index), command);
                let mut text = [0; 32];
                let n = GetMenuStringW(
                    menu.0,
                    command,
                    text.as_mut_ptr(),
                    text.len() as i32,
                    MF_BYCOMMAND,
                );
                assert_eq!(String::from_utf16_lossy(&text[..n as usize]), name);
            }
        }
    }

    #[test]
    fn exit_wakes_logic_without_showing_the_window() {
        let ctx = Context::default();
        let tray = Tray::mock(&ctx, true, false);
        let out = ctx.run_logic(&Default::default(), |_| tray.0.request_exit());
        assert!(out.viewport_commands.is_empty());
        assert!(tray.take_exit());
        assert!(!tray.take_exit());
        let out = ctx.run_logic(&Default::default(), |_| tray.show());
        assert!(out.viewport_commands[&ViewportId::ROOT].contains(&ViewportCommand::Visible(true)));
    }

    #[test]
    fn hide_requires_a_live_icon_and_respects_a_queued_exit() {
        let ctx = Context::default();
        let tray = Tray::mock(&ctx, false, false);
        assert!(!tray.can_hide());
        assert!(!tray.hide(HideReason::Close));
        tray.0.available.set(true);
        assert!(tray.can_hide());
        tray.0.exit.set(Exit::Repaint);
        assert!(!tray.can_hide());
        assert!(!tray.hide(HideReason::Close));
        assert!(tray.take_exit());
        assert!(!tray.take_exit());
        let _ = ctx.run_logic(&Default::default(), |_| tray.show());
        assert!(!tray.hide(HideReason::Startup));
        let out = ctx.run_logic(&Default::default(), |_| {
            assert!(tray.hide(HideReason::Close))
        });
        assert_eq!(
            out.viewport_commands[&ViewportId::ROOT].as_slice(),
            &[ViewportCommand::Visible(false)]
        );
    }
}

#[cfg(test)]
#[test]
fn notices_never_split_a_surrogate_pair_or_embed_a_terminator() {
    assert_eq!(notice_text::<4>("a😀x"), [97, 0xd83d, 0xde00, 0]);
    assert_eq!(notice_text::<3>("a😀"), [97, 0, 0]);
    assert_eq!(notice_text::<3>("a\0b"), [97, 98, 0]);
}
