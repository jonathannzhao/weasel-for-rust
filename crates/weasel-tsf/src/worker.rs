// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! A message-only window for things that have to happen a little later on the same thread.
use crate::service::Service;
use crate::sta::guard;
use std::rc::Weak;
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

const CLASS: PCWSTR = w!("WeaselRsTextServiceWorker");
const WM_WORK: u32 = WM_APP + 1;
const TIMER: usize = 1;

pub struct Worker(HWND);

impl Worker {
    fn new(service: Weak<Service>) -> Option<Worker> {
        unsafe {
            let class = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(wndproc),
                hInstance: this_module().into(),
                lpszClassName: CLASS,
                ..Default::default()
            };
            // fails from the second time on, which is fine
            RegisterClassExW(&class);
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                CLASS,
                None,
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                Some(class.hInstance),
                None,
            )
            .ok()?;
            // `as _`: these take and return an i32 in 32-bit programs
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(Box::new(service)) as isize as _);
            Some(Worker(hwnd))
        }
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

/// The DLL (or, in tests, the program) this code is part of.
pub fn this_module() -> HMODULE {
    let mut module = HMODULE::default();
    let flags = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
    let _ = unsafe { GetModuleHandleExW(flags, PCWSTR(wndproc as *const u16), &mut module) };
    module
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        let service = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as isize as *mut Weak<Service>;
        if !service.is_null() {
            match msg {
                WM_WORK | WM_TIMER => {
                    // hold on to the service itself: this window may be gone afterwards
                    let service = (*service).upgrade();
                    if msg == WM_TIMER {
                        let _ = KillTimer(Some(hwnd), w.0);
                    }
                    let _ = guard(|| {
                        if let Some(s) = service {
                            if msg == WM_TIMER { s.show_anyway() } else { s.handle_ui_events() }
                        }
                        Ok(())
                    });
                    return LRESULT(0);
                }
                WM_NCDESTROY => {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                    drop(Box::from_raw(service));
                }
                _ => {}
            }
        }
        DefWindowProcW(hwnd, msg, w, l)
    }
}

impl Service {
    fn with_worker<R>(&self, f: impl FnOnce(HWND) -> R) -> Option<R> {
        if self.worker.borrow().is_none() {
            self.thread_mgr()?; // not after deactivation
            let new = Worker::new(self.me.clone())?;
            drop(self.worker.replace(Some(new)));
        }
        let hwnd = self.worker.borrow().as_ref()?.0;
        Some(f(hwnd))
    }
    /// Has `handle_ui_events` called from the message loop.
    pub(crate) fn post_work(&self) {
        self.with_worker(|hwnd| unsafe { PostMessageW(Some(hwnd), WM_WORK, WPARAM(0), LPARAM(0)) });
    }
    /// Has `show_anyway` called in a while.
    pub(crate) fn start_timer(&self, ms: u32) -> bool {
        self.with_worker(|hwnd| unsafe { SetTimer(Some(hwnd), TIMER, ms, None) }).is_some_and(|t| t != 0)
    }
}
