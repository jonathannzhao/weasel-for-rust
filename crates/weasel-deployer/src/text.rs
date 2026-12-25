// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The language of this program. The words of the window stand beside what they belong to, in `app`.
use weasel_style::UiLang;
use windows::Win32::Globalization::GetThreadUILanguage;

/// The language chosen at start-up with `SetThreadUILanguage`.
pub fn ui_lang() -> UiLang {
    UiLang::from_langid(unsafe { GetThreadUILanguage() })
}
