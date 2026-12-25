// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The tray icon: port of `WeaselTrayIcon.cpp` and of the parts of
//! `SystemTraySDK.cpp` it uses. By default it is only to be seen while files are being rebuilt.
use crate::log::Log;
use crate::place::Place;
use crate::server::{TrayState, command};
use std::cell::{Cell, RefCell};
use weasel_ipc::WString;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::PCWSTR;

/// `IDR_MENU_POPUP`, which the original uses for the icon as well.
const ICON_ID: u32 = 105;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Hidden,
    Chinese,
    Ascii,
    /// Files are being rebuilt.
    Disabled,
}

pub struct Tray {
    window: HWND,
    /// Posted to the window for mouse events on the icon.
    message: u32,
    mode: Cell<Mode>,
    added: Cell<bool>,
    icon: Cell<HICON>,
    /// Files of the icons on show.
    files: RefCell<(WString, WString)>,
    /// In a sandbox, notes go here instead of icons to the taskbar.
    log: Option<std::sync::Arc<Log>>,
    title: &'static str,
}

impl Tray {
    pub fn new(window: HWND, message: u32, place: &Place, log: &std::sync::Arc<Log>) -> Tray {
        Tray {
            window,
            message,
            mode: Cell::new(Mode::Hidden),
            added: Cell::new(false),
            icon: Cell::new(HICON::default()),
            files: RefCell::default(),
            log: place.sandbox.then(|| log.clone()),
            title: place.title,
        }
    }

    /// `WeaselTrayIcon::Refresh`, but quieter: the original also shows an icon and a balloon whenever files are rebuilt. Here
    /// that happens after each click in the settings, and takes a second, so nobody has to be told.
    pub fn refresh(&self, state: &TrayState) {
        if !state.display {
            self.remove();
            self.mode.set(Mode::Hidden);
            return;
        }
        let mode = match (state.disabled, state.ascii_mode) {
            (true, _) => Mode::Disabled,
            (_, true) => Mode::Ascii,
            _ => Mode::Chinese,
        };
        let files = (state.chinese_icon.clone(), state.ascii_icon.clone());
        let changed = self.files.replace(files) != (state.chinese_icon.clone(), state.ascii_icon.clone());
        if self.mode.replace(mode) != mode || changed || !self.added.get() {
            self.set_icon(load_icon(mode, state));
        }
    }

    fn data(&self, flags: NOTIFY_ICON_DATA_FLAGS) -> NOTIFYICONDATAW {
        let mut d = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.window,
            uID: ICON_ID,
            uFlags: flags,
            uCallbackMessage: self.message,
            hIcon: self.icon.get(),
            ..Default::default()
        };
        copy(self.title, &mut d.szTip);
        d
    }

    fn notify(&self, what: NOTIFY_ICON_MESSAGE, data: &NOTIFYICONDATAW) -> bool {
        match &self.log {
            Some(log) => {
                let what = match what {
                    NIM_ADD => "add",
                    NIM_DELETE => "remove",
                    _ => "change",
                };
                log.write(&format!("tray icon: {what} ({:?})", self.mode.get()));
                true
            }
            None => unsafe { Shell_NotifyIconW(what, data) }.as_bool(),
        }
    }

    fn set_icon(&self, icon: HICON) {
        let old = self.icon.replace(icon);
        if self.added.get() {
            self.notify(NIM_MODIFY, &self.data(NIF_ICON));
        } else {
            // fails while there is no taskbar; `taskbar_created` tries again
            self.added.set(self.notify(NIM_ADD, &self.data(NIF_ICON | NIF_MESSAGE | NIF_TIP)));
        }
        destroy(old);
    }

    /// Explorer has been restarted. The original loses its icon at this point.
    pub fn taskbar_created(&self) {
        if self.mode.get() != Mode::Hidden {
            self.added.set(self.notify(NIM_ADD, &self.data(NIF_ICON | NIF_MESSAGE | NIF_TIP)));
        }
    }

    pub fn remove(&self) {
        if self.added.replace(false) {
            self.notify(NIM_DELETE, &self.data(NOTIFY_ICON_DATA_FLAGS(0)));
        }
        destroy(self.icon.replace(HICON::default()));
    }

    /// What a mouse event on the icon means.
    pub fn clicked(&self, w: WPARAM, l: LPARAM) -> Option<u32> {
        if w.0 != ICON_ID as usize {
            return None;
        }
        match l.0 as u32 & 0xffff {
            WM_RBUTTONUP => Some(command::MENU),
            WM_LBUTTONDBLCLK => Some(command::SETTINGS),
            _ => None,
        }
    }
}
impl Drop for Tray {
    fn drop(&mut self) {
        self.remove();
    }
}

fn copy(text: &str, to: &mut [u16]) {
    let last = to.len() - 1;
    for (t, c) in to[..last].iter_mut().zip(text.encode_utf16()) {
        *t = c;
    }
}

fn destroy(icon: HICON) {
    if !icon.is_invalid() {
        let _ = unsafe { DestroyIcon(icon) };
    }
}

fn load_icon(mode: Mode, state: &TrayState) -> HICON {
    let size = unsafe { GetSystemMetrics(SM_CXSMICON) }.max(16);
    let (file, built_in): (&[u16], &[u8]) = match mode {
        Mode::Ascii => (&state.ascii_icon, include_bytes!("../res/en.ico")),
        Mode::Disabled => (&[], include_bytes!("../res/reload.ico")),
        Mode::Chinese | Mode::Hidden => (&state.chinese_icon, include_bytes!("../res/zh.ico")),
    };
    let from_file = (!file.is_empty()).then(|| {
        let path: Vec<u16> = file.iter().copied().chain([0]).collect();
        unsafe { LoadImageW(None, PCWSTR(path.as_ptr()), IMAGE_ICON, size, size, LR_LOADFROMFILE) }.ok()
    });
    match from_file.flatten() {
        Some(h) => HICON(h.0),
        None => from_ico(built_in, size).unwrap_or_default(),
    }
}

/// The smallest picture that is large enough; Windows scales it down.
fn from_ico(ico: &[u8], size: i32) -> Option<HICON> {
    let u32_at = |at: usize| Some(u32::from_le_bytes(ico.get(at..at + 4)?.try_into().ok()?) as usize);
    let count = u16::from_le_bytes(ico.get(4..6)?.try_into().ok()?) as usize;
    let pictures = (0..count).filter_map(|i| {
        let at = 6 + 16 * i;
        let edge = match *ico.get(at)? {
            0 => 256,
            n => n as i32,
        };
        Some((edge, u32_at(at + 8)?, u32_at(at + 12)?))
    });
    let (_, len, offset) = pictures.min_by_key(|p| if p.0 >= size { p.0 } else { 10_000 - p.0 })?;
    let bits = ico.get(offset..offset.checked_add(len)?)?;
    unsafe { CreateIconFromResourceEx(bits, true, 0x0003_0000, size, size, LR_DEFAULTCOLOR) }.ok()
}

/// The module the program itself was loaded from.
pub fn module() -> windows::Win32::Foundation::HINSTANCE {
    unsafe { GetModuleHandleW(None) }.unwrap_or_default().into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_load_at_every_size() {
        let state = TrayState { chinese_icon: weasel_ipc::w(r"C:\no\such.ico"), ..Default::default() };
        for mode in [Mode::Chinese, Mode::Ascii, Mode::Disabled] {
            let icon = load_icon(mode, &state);
            assert!(!icon.is_invalid(), "{mode:?}");
            destroy(icon);
        }
        for size in [16, 20, 24, 32, 48] {
            let icon = from_ico(include_bytes!("../res/zh.ico"), size).unwrap();
            destroy(icon);
        }
        assert!(from_ico(&[0, 0, 1, 0, 9, 0, 1], 16).is_none(), "damaged");
    }
}
