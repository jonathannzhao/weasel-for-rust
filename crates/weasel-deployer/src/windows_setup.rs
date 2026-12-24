// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! What a GUI process does before its first window.
use windows::Win32::Globalization::{SetThreadLocale, SetThreadUILanguage};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::Console::*;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::WindowsAndMessaging::{SW_HIDE, ShowWindow};

/// The program is a console program for the sake of `/dict`. Everywhere else it lets go of
/// the console; one that was made for it alone is hidden first, or it would flash up.
pub fn detach_console() {
    unsafe {
        let console = GetConsoleWindow();
        if !console.is_invalid() {
            let mut processes = [0u32; 64];
            if GetConsoleProcessList(&mut processes) == 1 {
                let _ = ShowWindow(console, SW_HIDE);
            }
        }
        let _ = FreeConsole();
    }
}

/// Language of system dialogs and message boxes, COM and common controls.
pub fn prepare_thread(lang: u16) {
    unsafe {
        SetThreadUILanguage(lang);
        let _ = SetThreadLocale(lang as u32);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let classes = INITCOMMONCONTROLSEX {
            dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_BAR_CLASSES | ICC_LISTVIEW_CLASSES | ICC_PROGRESS_CLASS | ICC_STANDARD_CLASSES,
        };
        let _ = InitCommonControlsEx(&classes);
    }
}
