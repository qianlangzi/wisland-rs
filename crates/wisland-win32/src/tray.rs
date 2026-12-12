use std::{mem::size_of, rc::Rc};

use windows::{
    Win32::{
        Foundation::{HWND, POINT, WPARAM},
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    core::PCWSTR,
};

use crate::{
    Win32Error,
    window::{IslandWindow, WM_WISLAND_TRAY_COMMAND},
};

pub const CMD_THEME_AUTO: u16 = 1;
pub const CMD_THEME_LIGHT: u16 = 2;
pub const CMD_THEME_DARK: u16 = 3;
pub const CMD_THEME_ROUGE: u16 = 4;
pub const CMD_THEME_SKY: u16 = 5;
pub const CMD_TOGGLE_EXPAND: u16 = 6;
pub const CMD_TOGGLE_PASSTHROUGH: u16 = 7;
pub const CMD_EXIT: u16 = 8;
pub const CMD_SETTINGS: u16 = 9;

pub(crate) const WM_TRAY_ICON: u32 = WM_APP + 2;
pub(crate) const TRAY_ICON_ID: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrayMenuItem {
    Command { id: u16, label: String },
    Separator,
}

pub struct TrayIcon<'window> {
    window: &'window IslandWindow,
    data: NOTIFYICONDATAW,
}

impl<'window> TrayIcon<'window> {
    pub fn new(
        window: &'window IslandWindow,
        tooltip: &str,
        items: Vec<TrayMenuItem>,
    ) -> Result<Self, Win32Error> {
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: HWND(window.hwnd() as *mut _),
            uID: TRAY_ICON_ID,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: WM_TRAY_ICON,
            hIcon: unsafe { LoadIconW(None, IDI_APPLICATION)? },
            ..Default::default()
        };
        let mut offset = 0;
        for character in tooltip.chars() {
            let end = offset + character.len_utf16();
            if character == '\0' || end >= data.szTip.len() {
                break;
            }
            character.encode_utf16(&mut data.szTip[offset..end]);
            offset = end;
        }
        window.attach_tray_menu(Rc::from(items))?;
        if !unsafe { Shell_NotifyIconW(NIM_ADD, &data) }.as_bool() {
            window.detach_tray_menu();
            return Err(Win32Error::TrayIconAddFailed);
        }
        Ok(Self { window, data })
    }
}

impl Drop for TrayIcon<'_> {
    fn drop(&mut self) {
        let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &self.data) };
        self.window.detach_tray_menu();
    }
}

pub(crate) fn show_menu(hwnd: HWND, items: &[TrayMenuItem]) {
    if let Some(command) = choose_menu(hwnd, items) {
        let _ = unsafe {
            PostMessageW(
                hwnd,
                WM_WISLAND_TRAY_COMMAND,
                WPARAM(command as usize),
                None,
            )
        };
    }
}

pub(crate) fn choose_menu(hwnd: HWND, items: &[TrayMenuItem]) -> Option<u16> {
    if items.is_empty() {
        return None;
    }
    let mut cursor = POINT::default();
    let Ok(menu) = (unsafe { GetCursorPos(&mut cursor).and_then(|()| CreatePopupMenu()) }) else {
        return None;
    };
    unsafe {
        for item in items {
            let result = match item {
                TrayMenuItem::Command { id, label } => {
                    let label: Vec<u16> = label.encode_utf16().chain(Some(0)).collect();
                    AppendMenuW(menu, MF_STRING, usize::from(*id), PCWSTR(label.as_ptr()))
                }
                TrayMenuItem::Separator => AppendMenuW(menu, MF_SEPARATOR, 0, None),
            };
            if result.is_err() {
                let _ = DestroyMenu(menu);
                return None;
            }
        }
        let _ = SetForegroundWindow(hwnd);
        let command = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
            cursor.x,
            cursor.y,
            0,
            hwnd,
            None,
        )
        .0;
        let _ = DestroyMenu(menu);
        let _ = PostMessageW(hwnd, WM_NULL, None, None);
        (command != 0).then_some(command as u16)
    }
}
