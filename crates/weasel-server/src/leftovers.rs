// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Menus of earlier versions. The text service lives inside of every program, and a program that has been open since before an
//! update goes on with the one it has loaded, which cannot be taken away from it. Up to 0.2.1 that one had a menu of its own,
//! so there were two kinds of menus, now this one and now the other, until every program had been closed once.
//!
//! So while such programs may be there, Windows tells us about every menu that opens. If it is one of ours, it is closed
//! before anybody has read it, and the only menu that there should be is shown instead.
use crate::server::command;
use std::cell::Cell;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime};
use windows::Win32::Foundation::*;
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::WindowsAndMessaging::*;

/// Asks a window that shows a menu which one.
const MN_GETHMENU: u32 = 0x01e1;
const PATIENCE_MS: u32 = 200;

thread_local! {
    /// Who wants to know, and with which message.
    static TOLD: Cell<(HWND, u32)> = const { Cell::new((HWND(std::ptr::null_mut()), 0)) };
}

/// Watches until it is dropped.
pub struct Watch(HWINEVENTHOOK);
impl Watch {
    /// `window` belongs to this thread, which handles messages. It gets `message` each time that an old menu has been closed.
    pub fn new(window: HWND, message: u32) -> Option<Watch> {
        TOLD.set((window, message));
        let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
        let hook = unsafe { SetWinEventHook(EVENT_SYSTEM_MENUPOPUPSTART, EVENT_SYSTEM_MENUPOPUPSTART, None, Some(opened), 0, 0, flags) };
        (!hook.is_invalid()).then_some(Watch(hook))
    }
}
impl Drop for Watch {
    fn drop(&mut self) {
        let _ = unsafe { UnhookWinEvent(self.0) };
    }
}

/// Can there be a program that was started before this version was installed? After a restart of Windows there is none.
pub fn may_be_there(program_dir: &Path) -> bool {
    let up = Duration::from_millis(unsafe { GetTickCount64() });
    // Setup writes this list at the end of each installation. The DLL itself does not tell: it brings the time at which it was
    // built, and a file that takes the place of another one gets the creation time of that.
    let installed = std::fs::metadata(program_dir.join("installed-files.txt")).and_then(|m| m.modified());
    installed.map_or(true, |i| SystemTime::now().checked_sub(up).is_none_or(|started| i > started))
}

unsafe extern "system" fn opened(_: HWINEVENTHOOK, _: u32, popup: HWND, _: i32, _: i32, _: u32, _: u32) {
    if is_ours(popup) && close(popup) {
        let (window, message) = TOLD.get();
        let _ = unsafe { PostMessageW(Some(window), message, WPARAM(0), LPARAM(0)) };
    }
}

fn is_ours(popup: HWND) -> bool {
    let mut menu = 0;
    let answered = unsafe { SendMessageTimeoutW(popup, MN_GETHMENU, WPARAM(0), LPARAM(0), SMTO_ABORTIFHUNG, PATIENCE_MS, Some(&mut menu)) };
    if answered.0 == 0 || menu == 0 {
        return false;
    }
    let menu = HMENU(menu as *mut _);
    let text = |id: u32| {
        let mut b = [0u16; 64];
        let n = unsafe { GetMenuStringW(menu, id, Some(&mut b), MF_BYCOMMAND) };
        String::from_utf16_lossy(&b[..n.max(0) as usize])
    };
    // numbers alone could be those of any program
    const RESTART: u32 = 40015;
    const OURS: [(u32, [&str; 5]); 3] = [
        (command::SETTINGS, ["输入法设定", "輸入法設定", "设置", "設置", "Settings"]),
        (RESTART, ["重启", "重啓", "重啟", "重新", "Restart"]),
        (command::QUIT, ["退出", "退出算法服务", "退出算法服務", "離開", "Exit"]),
    ];
    OURS.iter().all(|(id, names)| {
        let t = text(*id);
        names.iter().any(|n| t.starts_with(n))
    })
}

/// True if it is gone.
fn close(popup: HWND) -> bool {
    unsafe {
        let _ = ShowWindowAsync(popup, SW_HIDE);
        let thread = GetWindowThreadProcessId(popup, None);
        let mut info = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        if GetGUIThreadInfo(thread, &mut info).is_err() || info.hwndMenuOwner.is_invalid() {
            return false;
        }
        let gone = || {
            let began = Instant::now();
            while began.elapsed() < Duration::from_millis(60) {
                if !IsWindow(Some(popup)).as_bool() || !in_menu(thread) {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            false
        };
        let _ = SendMessageTimeoutW(info.hwndMenuOwner, WM_CANCELMODE, WPARAM(0), LPARAM(0), SMTO_ABORTIFHUNG, PATIENCE_MS, None);
        if gone() {
            return true;
        }
        // a window that keeps that message for itself; the menu takes the keys of its thread
        let _ = PostMessageW(Some(info.hwndMenuOwner), WM_KEYDOWN, WPARAM(0x1b), LPARAM(1));
        gone()
    }
}
fn in_menu(thread: u32) -> bool {
    let mut info = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() };
    unsafe { GetGUIThreadInfo(thread, &mut info) }.is_ok() && info.flags.contains(GUI_INMENUMODE)
}
