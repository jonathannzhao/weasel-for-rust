// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! A message box, for what has to be read before anything goes on. Setup needs it when something went wrong.
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::HSTRING;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Information,
    Warning,
    Error,
}

pub fn message_box(owner: Option<HWND>, text: &str, caption: &str, icon: Icon) {
    let icon = match icon {
        Icon::Information => MB_ICONINFORMATION,
        Icon::Warning => MB_ICONWARNING,
        Icon::Error => MB_ICONERROR,
    };
    let owner = owner.filter(|o| !o.is_invalid());
    unsafe {
        let lang = windows::Win32::Globalization::GetThreadUILanguage();
        MessageBoxExW(owner, &HSTRING::from(text), &HSTRING::from(caption), MB_OK | icon, lang);
    }
}
