//! The notification-area icon and its menu. The icon needs a window to receive its callbacks; an
//! invisible popup serves, as it does in most tray applications.

use std::mem::size_of;
use std::ptr::null;

use crate::ffi::{self, wide, HICON, HWND};

/// Posted to the tray window when the icon is clicked.
pub const WM_TRAY: u32 = ffi::WM_APP + 2;

const TRAY_ID: u32 = 1;

const CMD_SETTINGS: i32 = 1;
const CMD_TOGGLE: i32 = 2;
const CMD_CLEAR: i32 = 3;
const CMD_EXIT: i32 = 4;

pub struct Tray {
    data: ffi::NOTIFYICONDATAW,
}

impl Tray {
    pub fn add(window: HWND, icon: HICON) -> Result<Tray, String> {
        let mut data: ffi::NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        data.cbSize = size_of::<ffi::NOTIFYICONDATAW>() as u32;
        data.hWnd = window;
        data.uID = TRAY_ID;
        data.uFlags = ffi::NIF_MESSAGE | ffi::NIF_ICON | ffi::NIF_TIP | ffi::NIF_SHOWTIP;
        data.uCallbackMessage = WM_TRAY;
        data.hIcon = icon;
        for (slot, unit) in data.szTip.iter_mut().zip("WinSnowRoll".encode_utf16()) {
            *slot = unit;
        }
        let mut tray = Tray { data };
        if !tray.add_icon() {
            return Err("Shell_NotifyIcon(NIM_ADD) failed".into());
        }
        Ok(tray)
    }

    fn add_icon(&mut self) -> bool {
        unsafe { ffi::Shell_NotifyIconW(ffi::NIM_ADD, &mut self.data) != 0 }
    }

    /// Explorer restarted and forgot the icon: put it back.
    pub fn re_add(&mut self) {
        self.add_icon();
    }

    pub fn remove(mut self) {
        unsafe { ffi::Shell_NotifyIconW(ffi::NIM_DELETE, &mut self.data) };
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayCommand {
    Settings,
    ToggleSnow,
    ClearSnow,
    Exit,
}

/// Shows the context menu at a screen point and returns the chosen command.
///
/// Runs a nested message loop, so the caller must not hold a borrow into the app across it.
pub fn show_menu(anchor: HWND, x: i32, y: i32, snow_enabled: bool) -> Option<TrayCommand> {
    unsafe {
        let menu = ffi::CreatePopupMenu();
        if menu.is_null() {
            return None;
        }
        ffi::AppendMenuW(menu, ffi::MF_STRING, CMD_SETTINGS as usize, wide("Settings...").as_ptr());
        let toggle_flags = ffi::MF_STRING | if snow_enabled { ffi::MF_CHECKED } else { 0 };
        ffi::AppendMenuW(menu, toggle_flags, CMD_TOGGLE as usize, wide("Snow").as_ptr());
        ffi::AppendMenuW(menu, ffi::MF_STRING, CMD_CLEAR as usize, wide("Clear snow").as_ptr());
        ffi::AppendMenuW(menu, ffi::MF_SEPARATOR, 0, null());
        ffi::AppendMenuW(menu, ffi::MF_STRING, CMD_EXIT as usize, wide("Exit").as_ptr());

        // The menu only dismisses on an outside click while its owner is the foreground window.
        ffi::SetForegroundWindow(anchor);
        let flags = ffi::TPM_RETURNCMD | ffi::TPM_NONOTIFY | ffi::TPM_RIGHTBUTTON | ffi::TPM_LEFTALIGN;
        let chosen = ffi::TrackPopupMenu(menu, flags, x, y, 0, anchor, null());
        ffi::DestroyMenu(menu);
        ffi::PostMessageW(anchor, ffi::WM_NULL, 0, 0);

        match chosen {
            CMD_SETTINGS => Some(TrayCommand::Settings),
            CMD_TOGGLE => Some(TrayCommand::ToggleSnow),
            CMD_CLEAR => Some(TrayCommand::ClearSnow),
            CMD_EXIT => Some(TrayCommand::Exit),
            _ => None,
        }
    }
}
