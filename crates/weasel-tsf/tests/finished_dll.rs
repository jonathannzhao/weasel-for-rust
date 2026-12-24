// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The DLL as it will be installed, loaded from its file. Name the file in WEASEL_TSF_DLL;
//! without it there is nothing to test and nothing is. (The other tests use the same code linked
//! into the test program, with the outside world replaced. Here everything is the real thing.)
mod host;
use host::store::*;
use host::{DOWN, UP, current_profile, remembering};
use std::ffi::c_void;
use weasel_tsf::env::{Environment, System};
use weasel_tsf::ids::CLSID_TEXT_SERVICE;
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::*;
use windows::Win32::UI::TextServices::*;
use windows::core::*;

type GetClassObject = unsafe extern "system" fn(*const GUID, *const GUID, *mut *mut c_void) -> HRESULT;
type CanUnload = unsafe extern "system" fn() -> HRESULT;

#[test]
fn the_finished_dll() {
    let Some(file) = std::env::var_os("WEASEL_TSF_DLL") else {
        println!("NOTHING TESTED: WEASEL_TSF_DLL is not set");
        return;
    };
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap();
        let dll = LoadLibraryW(&HSTRING::from(file.as_os_str())).unwrap();
        let get: GetClassObject = std::mem::transmute(GetProcAddress(dll, s!("DllGetClassObject")).unwrap());
        let can_unload: CanUnload = std::mem::transmute(GetProcAddress(dll, s!("DllCanUnloadNow")).unwrap());
        for name in [s!("DllMain"), s!("DllRegisterServer"), s!("DllUnregisterServer")] {
            assert!(GetProcAddress(dll, name).is_some()); // there, but not to be called here
        }
        assert_eq!(can_unload(), S_OK);

        let mut raw = std::ptr::null_mut();
        assert_eq!(get(&GUID::zeroed(), &IClassFactory::IID, &mut raw), CLASS_E_CLASSNOTAVAILABLE);
        assert!(raw.is_null());
        assert_eq!(get(&CLSID_TEXT_SERVICE, std::ptr::null(), &mut raw), E_INVALIDARG);
        get(&CLSID_TEXT_SERVICE, &IClassFactory::IID, &mut raw).ok().unwrap();
        let factory = IClassFactory::from_raw(raw);
        assert_eq!(can_unload(), S_FALSE);

        let service: ITfTextInputProcessorEx = factory.CreateInstance(None).unwrap();
        let address = Interface::vtable(&service) as *const _ as *const u16;
        let mut owner = HMODULE::default();
        let flags = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
        GetModuleHandleExW(flags, PCWSTR(address), &mut owner).unwrap();
        assert_eq!(owner, dll, "the object comes from the file under test");

        // Activated by somebody who is not the framework: it must say no and take everything back.
        for _ in 0..3 {
            let tm: ITfThreadMgr = CoCreateInstance(&CLSID_TF_ThreadMgr, None, CLSCTX_INPROC_SERVER).unwrap();
            let mut app = 0;
            tm.cast::<ITfThreadMgrEx>().unwrap().ActivateEx(&mut app, TF_TMAE_NOACTIVATETIP).unwrap();
            assert_eq!(service.ActivateEx(&tm, app, 0).unwrap_err().code(), E_FAIL);
            let _ = tm.Deactivate();
        }
        assert_eq!(can_unload(), S_FALSE);
        drop(service);

        let by_framework = activated_by_the_framework(&factory);
        drop(factory);
        assert_eq!(can_unload(), S_OK, "everything was released");
        // COM may unload it now; the code must survive that
        FreeLibrary(dll).unwrap();
        let _ = FreeLibrary(dll);
        assert!(GetModuleHandleW(&HSTRING::from(std::path::Path::new(&file).file_name().unwrap())).is_ok(), "pinned");
        assert_eq!(can_unload(), S_OK);
        println!("tested {}, also activated by the framework: {by_framework}", file.to_string_lossy());
        if installed() {
            println!("keys were skipped: the input method is installed here");
        }
    }
}

fn installed() -> bool {
    System.install_dir().is_some()
}

/// As in `Host::new`: COM answers the framework's request for the user's current text service
/// with this class. False if the framework does not ask.
unsafe fn activated_by_the_framework(factory: &IClassFactory) -> bool {
    unsafe {
        let Some(vehicle) = current_profile().ok().filter(|p| p.dwProfileType == TF_PROFILETYPE_INPUTPROCESSOR) else {
            return false;
        };
        let (substitute, made) = remembering(factory.clone());
        let class =
            CoRegisterClassObject(&vehicle.clsid, &substitute, CLSCTX_INPROC_SERVER, REGCLS_MULTIPLEUSE).unwrap();
        let mut asked = true;
        for _ in 0..20 {
            let tm: ITfThreadMgr = CoCreateInstance(&CLSID_TF_ThreadMgr, None, CLSCTX_INPROC_SERVER).unwrap();
            let app = tm.Activate().unwrap();
            let Some(service) = made.take().pop() else {
                let _ = tm.Deactivate();
                asked = false;
                break;
            };
            assert_eq!(tm.cast::<ITfKeystrokeMgr>().unwrap().GetForeground().unwrap(), vehicle.clsid);
            // our button is there, so ActivateEx went through to the end
            let button = tm.cast::<ITfLangBarItemMgr>().unwrap().GetItem(&GUID_LBI_INPUTMODE).unwrap();
            let mut info = TF_LANGBARITEMINFO::default();
            button.GetInfo(&mut info).unwrap();
            assert_eq!(info.clsidService, CLSID_TEXT_SERVICE);
            drop(button);

            let doc = Doc::new();
            let acp: ITextStoreACP = Store(OneThread(doc.clone())).into();
            let manager = tm.CreateDocumentMgr().unwrap();
            let (mut context, mut cookie) = (None, 0);
            manager.CreateContext(app, 0, &acp, &mut context, &mut cookie).unwrap();
            let context = context.unwrap();
            manager.Push(&context).unwrap();
            tm.SetFocus(&manager).unwrap();
            // Nobody has installed a server: every key is the program's, also when the DLL has
            // given up and tried to start one.
            // Where one is installed, the keys would go to the input method of whoever uses this computer.
            let keys: ITfKeyEventSink = service.cast().unwrap();
            for vk in b"NIHAO \x08\x0d\x1b12".iter().filter(|_| !installed()) {
                let vk = *vk;
                let (w, down, up) = (WPARAM(vk as usize), LPARAM(DOWN), LPARAM(UP));
                assert!(!keys.OnTestKeyDown(&context, w, down).unwrap().as_bool());
                assert!(!keys.OnTestKeyUp(&context, w, up).unwrap().as_bool());
            }
            drop((keys, service));
            let _ = tm.SetFocus(None);
            let _ = manager.Pop(TF_POPF_ALL);
            let _ = tm.Deactivate();
        }
        let _ = CoRevokeClassObject(class);
        asked
    }
}
