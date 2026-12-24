// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::core::{s, w};

/// Inside Wine the registry and the disk are a folder that nobody misses. Only Wine's own
/// ntdll has this function.
pub fn inside_wine() -> bool {
    unsafe {
        let ntdll = GetModuleHandleW(w!("ntdll.dll")).unwrap();
        GetProcAddress(ntdll, s!("wine_get_version")).is_some()
    }
}
