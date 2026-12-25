// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! What Windows calls in the DLL itself. Port of `Server.cpp` and `dllmain.cpp`.
use crate::env::{Environment, System, expand};
use crate::ids::{CLSID_TEXT_SERVICE, LANG_HANS, LANG_HANT, LANG_HONGKONG, LANG_MACAU, LANG_SINGAPORE, LOG_DIR};
use crate::register;
use crate::service::TextService;
use crate::sta::{Alive, Sta, guard, objects_alive};
use crate::worker::this_module;
use std::ffi::c_void;
use std::io::Write;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Once;
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::*;
use windows::core::*;

#[implement(IClassFactory, Agile = false)]
struct Factory {
    /// Only set by tests.
    env: Option<Sta<Rc<dyn Environment>>>,
    _alive: Alive,
}
impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(&self, outer: Ref<IUnknown>, iid: *const GUID, out: *mut *mut c_void) -> Result<()> {
        guard(|| {
            if out.is_null() || iid.is_null() {
                return Err(E_INVALIDARG.into());
            }
            unsafe { *out = std::ptr::null_mut() };
            if !outer.is_null() {
                return Err(CLASS_E_NOAGGREGATION.into());
            }
            let env = match &self.env {
                Some(e) => e.get()?.clone(),
                None => Rc::new(System),
            };
            let service: IUnknown = TextService::new(env).into();
            unsafe { service.query(iid, out).ok() }
        })
    }
    fn LockServer(&self, _: BOOL) -> Result<()> {
        Ok(()) // the module is pinned, see below
    }
}

/// The factory `DllGetClassObject` hands out, but with the outside world replaced.
#[doc(hidden)]
pub fn factory_for_tests(env: Rc<dyn Environment>) -> IClassFactory {
    Factory { env: Some(Sta::new(env)), _alive: Alive::new() }.into()
}

/// Once in use the DLL stays until the process ends. COM may otherwise unload it as soon as
/// the program shuts COM down, with a window, a timer or a thread of ours still around.
///
/// Panics are caught everywhere, so all that is left to do is leave a trace: the place only,
/// because messages can quote what the user typed. The default hook would write into the
/// console of command line programs.
fn settle_in() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let mut module = HMODULE::default();
        let flags = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_PIN;
        let _ = unsafe { GetModuleHandleExW(flags, PCWSTR(settle_in as *const u16), &mut module) };
        std::panic::set_hook(Box::new(|info| {
            let dir = PathBuf::from(expand(LOG_DIR));
            let _ = std::fs::create_dir_all(&dir);
            let file = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("weasel-tsf.log"));
            if let (Ok(mut file), Some(at)) = (file, info.location()) {
                let _ = writeln!(file, "{} panic at {}:{}", System.client_app(), at.file(), at.line());
            }
        }));
    });
}

#[cfg(feature = "win7-shims")]
win7_compat::install!();

/// Nothing to prepare and nothing to clean up: this runs under the loader lock, where little is
/// allowed. The original installs a handler for unhandled exceptions here, which would replace
/// the one of the program we are loaded into.
///
/// `DisableThreadLibraryCalls` must not be called: Rust frees thread-local data when a thread
/// ends, and learns about that from the same notifications.
#[unsafe(no_mangle)]
extern "system" fn DllMain(_: HMODULE, _reason: u32, _: *mut c_void) -> BOOL {
    TRUE
}

#[unsafe(no_mangle)]
extern "system" fn DllGetClassObject(class: *const GUID, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
    let r = guard(|| unsafe {
        if class.is_null() || iid.is_null() || out.is_null() {
            return Err(E_INVALIDARG.into());
        }
        *out = std::ptr::null_mut();
        if *class != CLSID_TEXT_SERVICE {
            return Err(CLASS_E_CLASSNOTAVAILABLE.into());
        }
        settle_in();
        let factory: IClassFactory = Factory { env: None, _alive: Alive::new() }.into();
        factory.query(iid, out).ok()
    });
    code(r)
}

#[unsafe(no_mangle)]
extern "system" fn DllCanUnloadNow() -> HRESULT {
    if objects_alive() == 0 { S_OK } else { S_FALSE }
}

/// For `regsvr32`; the setup program calls `register` directly. Like the original, the
/// language comes from the environment variable TEXTSERVICE_PROFILE.
#[unsafe(no_mangle)]
extern "system" fn DllRegisterServer() -> HRESULT {
    code(guard(|| {
        let lang = match std::env::var("TEXTSERVICE_PROFILE").as_deref() {
            Ok("hant") => LANG_HANT,
            Ok("hongkong") => LANG_HONGKONG,
            Ok("macau") => LANG_MACAU,
            Ok("singapore") => LANG_SINGAPORE,
            _ => LANG_HANS,
        };
        let mut buf = vec![0u16; 32 * 1024];
        let n = unsafe { GetModuleFileNameW(Some(this_module()), &mut buf) } as usize;
        if n == 0 || n >= buf.len() {
            return Err(Error::from_thread());
        }
        let dll = PathBuf::from(String::from_utf16_lossy(&buf[..n]));
        register::register(&[lang], &dll, &dll.with_file_name("weasel.ico"))
    }))
}

#[unsafe(no_mangle)]
extern "system" fn DllUnregisterServer() -> HRESULT {
    code(guard(register::unregister))
}

fn code(r: Result<()>) -> HRESULT {
    match r {
        Ok(()) => S_OK,
        Err(e) => e.code(),
    }
}
