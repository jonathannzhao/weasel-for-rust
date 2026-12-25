// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Things the operating system offers only in some versions or only by the back door.

use std::ffi::{CStr, c_void};
use std::sync::OnceLock;
use windows::Win32::Foundation::{HMODULE, HWND};
use windows::Win32::Graphics::Gdi::{
    GetDC, GetDeviceCaps, HMONITOR, LOGPIXELSX, MONITOR_DEFAULTTONEAREST, MonitorFromWindow,
    ReleaseDC,
};
use windows::Win32::System::LibraryLoader::{
    GetModuleHandleW, GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LOAD_WITH_ALTERED_SEARCH_PATH,
    LoadLibraryExW,
};
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows::core::{PCSTR, PCWSTR, w};

type Proc = unsafe extern "system" fn() -> isize;

fn find(module: HMODULE, name: &CStr) -> Option<Proc> {
    unsafe { GetProcAddress(module, PCSTR(name.as_ptr().cast())) }
}

/// The value of `cell`, made on first use. Unlike `get_or_init` it holds no lock while `make`
/// runs: `make` asks the loader for functions, and another thread may wait for this value with
/// the lock of the loader in its hands.
fn once<T>(cell: &'static OnceLock<T>, make: impl FnOnce() -> T) -> &'static T {
    if let Some(value) = cell.get() {
        return value;
    }
    let value = make();
    cell.get_or_init(|| value)
}

/// Loads a DLL from System32 safely on Windows 7 (even without KB2533623), 10, and 11.
pub fn load_system_library(library: PCWSTR) -> Option<HMODULE> {
    unsafe {
        if let Ok(module) = LoadLibraryExW(library, None, LOAD_LIBRARY_SEARCH_SYSTEM32) {
            return Some(module);
        }
        // Unpatched Windows 7 SP1 rejects LOAD_LIBRARY_SEARCH_SYSTEM32 with ERROR_INVALID_PARAMETER.
        let mut dir = [0u16; 260];
        let n = GetSystemDirectoryW(Some(&mut dir)) as usize;
        if n == 0 || n >= dir.len() {
            return None;
        }
        let lib = library.as_wide();
        let mut path = Vec::with_capacity(n + 1 + lib.len() + 1);
        path.extend_from_slice(&dir[..n]);
        path.push(b'\\' as u16);
        path.extend_from_slice(lib);
        path.push(0);
        LoadLibraryExW(PCWSTR(path.as_ptr()), None, LOAD_WITH_ALTERED_SEARCH_PATH).ok()
    }
}

/// Loads a system library on first use. The graphics libraries are not linked statically:
/// this code sits in every program that has a text field, and most never show the window.
pub fn system_proc(library: PCWSTR, name: &CStr) -> Option<Proc> {
    let module = load_system_library(library)?;
    find(module, name)
}

struct User32 {
    set_thread_dpi: Option<unsafe extern "system" fn(isize) -> isize>,
    dpi_for_window: Option<unsafe extern "system" fn(HWND) -> u32>,
    dpi_for_system: Option<unsafe extern "system" fn() -> u32>,
    dpi_for_monitor: Option<unsafe extern "system" fn(HMONITOR, i32, *mut u32, *mut u32) -> i32>,
}

/// DPI functions resolved once at runtime: Windows 7 has none of them, Windows 8.1 adds
/// `GetDpiForMonitor`, and Windows 10 1607 adds `GetDpiForWindow`/`GetDpiForSystem`.
fn user32() -> &'static User32 {
    static TABLE: OnceLock<User32> = OnceLock::new();
    once(&TABLE, || unsafe {
        let module = GetModuleHandleW(w!("user32.dll")).unwrap_or_default();
        let get = |name| find(module, name);
        // SAFETY: the signatures are those of the documentation.
        User32 {
            set_thread_dpi: get(c"SetThreadDpiAwarenessContext").map(|f| std::mem::transmute(f)),
            dpi_for_window: get(c"GetDpiForWindow").map(|f| std::mem::transmute(f)),
            dpi_for_system: get(c"GetDpiForSystem").map(|f| std::mem::transmute(f)),
            dpi_for_monitor: system_proc(w!("shcore.dll"), c"GetDpiForMonitor")
                .map(|f| std::mem::transmute(f)),
        }
    })
}

/// While alive, coordinates on this thread are physical pixels, whatever the host program
/// told Windows about its own DPI awareness.
pub struct DpiScope(Option<isize>);

const PER_MONITOR_AWARE_V2: isize = -4;

impl DpiScope {
    pub fn enter() -> Self {
        let old = user32().set_thread_dpi.map(|f| unsafe { f(PER_MONITOR_AWARE_V2) });
        // Zero means that the context was refused and nothing changed.
        DpiScope(old.filter(|&old| old != 0))
    }
}
impl Drop for DpiScope {
    fn drop(&mut self) {
        if let (Some(old), Some(f)) = (self.0, user32().set_thread_dpi) {
            unsafe { f(old) };
        }
    }
}

pub fn dpi_for_system() -> u32 {
    if let Some(f) = user32().dpi_for_system {
        let dpi = unsafe { f() };
        if dpi > 0 {
            return dpi;
        }
    }
    unsafe {
        let dc = GetDC(None);
        if !dc.is_invalid() {
            let dpi = GetDeviceCaps(Some(dc), LOGPIXELSX);
            let _ = ReleaseDC(None, dc);
            if dpi > 0 {
                return dpi as u32;
            }
        }
    }
    96
}

pub fn dpi_for_monitor(monitor: HMONITOR) -> u32 {
    let (mut x, mut y) = (0, 0);
    if let Some(f) = user32().dpi_for_monitor {
        if unsafe { f(monitor, 0, &mut x, &mut y) } == 0 && y > 0 {
            return y;
        }
    }
    dpi_for_system()
}

pub fn dpi_for_window(hwnd: HWND) -> u32 {
    if let Some(f) = user32().dpi_for_window {
        let dpi = unsafe { f(hwnd) };
        if dpi > 0 {
            return dpi;
        }
    }
    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    dpi_for_monitor(monitor)
}

/// Is this thread inside `DllMain`? Releasing or creating graphics devices there deadlocks,
/// and programs do tear down their text services at that moment.
pub fn loader_lock_held() -> bool {
    type IsLocked = unsafe extern "system" fn(*const c_void) -> u8;
    static IS_LOCKED: OnceLock<Option<IsLocked>> = OnceLock::new();
    let is_locked = once(&IS_LOCKED, || unsafe {
        let ntdll = GetModuleHandleW(w!("ntdll.dll")).ok()?;
        find(ntdll, c"RtlIsCriticalSectionLockedByThread").map(|f| std::mem::transmute(f))
    });
    let Some(is_locked) = is_locked else { return true };
    // The loader lock is not in any header; these offsets are the ones DXGI relies on.
    const LOADER_LOCK: usize = if cfg!(target_pointer_width = "64") { 0x110 } else { 0xa0 };
    unsafe {
        let lock = *peb().add(LOADER_LOCK).cast::<*const c_void>();
        lock.is_null() || is_locked(lock) != 0
    }
}

/// Address of the process environment block of this process.
fn peb() -> *const u8 {
    let peb: *const u8;
    unsafe {
        #[cfg(target_arch = "x86_64")]
        std::arch::asm!("mov {}, gs:[0x60]", out(reg) peb, options(nostack, pure, readonly));
        #[cfg(target_arch = "x86")]
        std::arch::asm!("mov {}, fs:[0x30]", out(reg) peb, options(nostack, pure, readonly));
        #[cfg(target_arch = "aarch64")]
        std::arch::asm!("ldr {}, [x18, #0x60]", out(reg) peb, options(nostack, pure, readonly));
    }
    peb
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loader_lock_is_free_in_ordinary_code() {
        assert!(!loader_lock_held());
    }

    #[test]
    fn dpi_scope_nests() {
        let Some(set) = user32().set_thread_dpi else { return };
        let now = || {
            let old = unsafe { set(PER_MONITOR_AWARE_V2) };
            unsafe { set(old) };
            old
        };
        let before = now();
        {
            let _a = DpiScope::enter();
            let inside = now();
            drop(DpiScope::enter());
            assert_eq!(now(), inside);
        }
        assert_eq!(now(), before);
    }
}
