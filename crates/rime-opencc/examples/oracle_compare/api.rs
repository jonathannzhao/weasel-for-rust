// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
// Copied from tools/oracle/src/api.rs, extended with the candidate list and set_input entries.
//! Raw binding to the librime C ABI, loaded at run time from an arbitrary DLL path,
//! so the official engine and the Rust engine are driven by exactly the same code.
#![allow(dead_code, non_snake_case)]
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::os::windows::ffi::OsStrExt;
use std::path::Path;

pub type Bool = c_int;
pub type SessionId = usize;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn LoadLibraryExW(name: *const u16, file: *mut c_void, flags: u32) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
    fn GetLastError() -> u32;
}

#[repr(C)]
pub struct Traits {
    pub data_size: c_int,
    pub shared_data_dir: *const c_char,
    pub user_data_dir: *const c_char,
    pub distribution_name: *const c_char,
    pub distribution_code_name: *const c_char,
    pub distribution_version: *const c_char,
    pub app_name: *const c_char,
    pub modules: *const *const c_char,
    pub min_log_level: c_int,
    pub log_dir: *const c_char,
    pub prebuilt_data_dir: *const c_char,
    pub staging_dir: *const c_char,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Composition {
    pub length: c_int,
    pub cursor_pos: c_int,
    pub sel_start: c_int,
    pub sel_end: c_int,
    pub preedit: *mut c_char,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Candidate {
    pub text: *mut c_char,
    pub comment: *mut c_char,
    pub reserved: *mut c_void,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Menu {
    pub page_size: c_int,
    pub page_no: c_int,
    pub is_last_page: Bool,
    pub highlighted_candidate_index: c_int,
    pub num_candidates: c_int,
    pub candidates: *mut Candidate,
    pub select_keys: *mut c_char,
}

#[repr(C)]
pub struct ListIterator {
    pub ptr: *mut c_void,
    pub index: c_int,
    pub candidate: Candidate,
}

#[repr(C)]
pub struct Commit {
    pub data_size: c_int,
    pub text: *mut c_char,
}

#[repr(C)]
pub struct Context {
    pub data_size: c_int,
    pub composition: Composition,
    pub menu: Menu,
    pub commit_text_preview: *mut c_char,
    pub select_labels: *mut *mut c_char,
}

#[repr(C)]
pub struct Status {
    pub data_size: c_int,
    pub schema_id: *mut c_char,
    pub schema_name: *mut c_char,
    pub is_disabled: Bool,
    pub is_composing: Bool,
    pub is_ascii_mode: Bool,
    pub is_full_shape: Bool,
    pub is_simplified: Bool,
    pub is_traditional: Bool,
    pub is_ascii_punct: Bool,
}

pub fn init<T>() -> T {
    // Every self-versioned struct starts with `int data_size` = sizeof(T) - sizeof(int).
    unsafe {
        let mut v: T = std::mem::zeroed();
        *(&mut v as *mut T as *mut c_int) = (size_of::<T>() - size_of::<c_int>()) as c_int;
        v
    }
}

type F = *const c_void;

#[repr(C)]
pub struct Api {
    pub data_size: c_int,
    pub setup: extern "C" fn(*mut Traits),
    pub set_notification_handler:
        extern "C" fn(Option<extern "C" fn(*mut c_void, SessionId, *const c_char, *const c_char)>, *mut c_void),
    pub initialize: extern "C" fn(*mut Traits),
    pub finalize: extern "C" fn(),
    pub start_maintenance: extern "C" fn(Bool) -> Bool,
    pub is_maintenance_mode: extern "C" fn() -> Bool,
    pub join_maintenance_thread: extern "C" fn(),
    pub deployer_initialize: extern "C" fn(*mut Traits),
    pub prebuild: extern "C" fn() -> Bool,
    pub deploy: extern "C" fn() -> Bool,
    pub deploy_schema: F,
    pub deploy_config_file: F,
    pub sync_user_data: extern "C" fn() -> Bool,
    pub create_session: extern "C" fn() -> SessionId,
    pub find_session: F,
    pub destroy_session: extern "C" fn(SessionId) -> Bool,
    pub cleanup_stale_sessions: F,
    pub cleanup_all_sessions: extern "C" fn(),
    pub process_key: extern "C" fn(SessionId, c_int, c_int) -> Bool,
    pub commit_composition: extern "C" fn(SessionId) -> Bool,
    pub clear_composition: extern "C" fn(SessionId),
    pub get_commit: extern "C" fn(SessionId, *mut Commit) -> Bool,
    pub free_commit: extern "C" fn(*mut Commit) -> Bool,
    pub get_context: extern "C" fn(SessionId, *mut Context) -> Bool,
    pub free_context: extern "C" fn(*mut Context) -> Bool,
    pub get_status: extern "C" fn(SessionId, *mut Status) -> Bool,
    pub free_status: extern "C" fn(*mut Status) -> Bool,
    pub set_option: extern "C" fn(SessionId, *const c_char, Bool),
    pub get_option: extern "C" fn(SessionId, *const c_char) -> Bool,
    pub set_property: F,
    pub get_property: F,
    pub get_schema_list: F,
    pub free_schema_list: F,
    pub get_current_schema: F,
    pub select_schema: extern "C" fn(SessionId, *const c_char) -> Bool,
    pub schema_open: F,
    pub config_open: F,
    pub config_close: F,
    pub config_get_bool: F,
    pub config_get_int: F,
    pub config_get_double: F,
    pub config_get_string: F,
    pub config_get_cstring: F,
    pub config_update_signature: F,
    pub config_begin_map: F,
    pub config_next: F,
    pub config_end: F,
    pub simulate_key_sequence: F,
    pub register_module: F,
    pub find_module: F,
    pub run_task: extern "C" fn(*const c_char) -> Bool,
    pub get_shared_data_dir: F,
    pub get_user_data_dir: F,
    pub get_sync_dir: F,
    pub get_user_id: F,
    pub get_user_data_sync_dir: F,
    pub config_init: F,
    pub config_load_string: F,
    pub config_set_bool: F,
    pub config_set_int: F,
    pub config_set_double: F,
    pub config_set_string: F,
    pub config_get_item: F,
    pub config_set_item: F,
    pub config_clear: F,
    pub config_create_list: F,
    pub config_create_map: F,
    pub config_list_size: F,
    pub config_begin_list: F,
    pub get_input: extern "C" fn(SessionId) -> *const c_char,
    pub get_caret_pos: extern "C" fn(SessionId) -> usize,
    pub select_candidate: F,
    pub get_version: extern "C" fn() -> *const c_char,
    pub set_caret_pos: F,
    pub select_candidate_on_current_page: F,
    pub candidate_list_begin: extern "C" fn(SessionId, *mut ListIterator) -> Bool,
    pub candidate_list_next: extern "C" fn(*mut ListIterator) -> Bool,
    pub candidate_list_end: extern "C" fn(*mut ListIterator),
    pub user_config_open: F,
    pub candidate_list_from_index: F,
    pub get_prebuilt_data_dir: F,
    pub get_staging_dir: F,
    pub commit_proto: F,
    pub context_proto: F,
    pub status_proto: F,
    pub get_state_label: F,
    pub delete_candidate: F,
    pub delete_candidate_on_current_page: F,
    pub get_state_label_abbreviated: F,
    pub set_input: extern "C" fn(SessionId, *const c_char) -> Bool,
}

pub struct Engine {
    pub api: &'static Api,
    // keep the strings alive: librime copies most of them, but not all versions do
    _strings: Vec<CString>,
}

pub fn cstr(p: *const c_char) -> String {
    if p.is_null() { String::new() } else { unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned() }
}

pub static NOTIFY: std::sync::Mutex<Vec<(usize, String, String)>> = std::sync::Mutex::new(Vec::new());

extern "C" fn on_notify(_: *mut c_void, sid: SessionId, ty: *const c_char, val: *const c_char) {
    NOTIFY.lock().unwrap().push((sid, cstr(ty), cstr(val)));
}

impl Engine {
    pub fn load(dll: &Path, shared: &Path, user: &Path, log_dir: &Path) -> Engine {
        let wide: Vec<u16> = dll.as_os_str().encode_wide().chain([0]).collect();
        // LOAD_WITH_ALTERED_SEARCH_PATH: resolve sibling DLLs next to the target.
        let h = unsafe { LoadLibraryExW(wide.as_ptr(), std::ptr::null_mut(), 0x8) };
        if h.is_null() {
            panic!("cannot load {}: error {}", dll.display(), unsafe { GetLastError() });
        }
        let p = unsafe { GetProcAddress(h, c"rime_get_api".as_ptr() as *const u8) };
        assert!(!p.is_null(), "rime_get_api not exported");
        let get: extern "C" fn() -> *const Api = unsafe { std::mem::transmute(p) };
        let api = unsafe { &*get() };
        let s = |s: &str| CString::new(s).unwrap();
        let strings = vec![
            s(&shared.to_string_lossy()),
            s(&user.to_string_lossy()),
            s("小狼毫"),
            s("Weasel"),
            s("0.18.0"),
            s("rime.oracle"),
            s(&log_dir.to_string_lossy()),
        ];
        let mut t: Traits = init();
        t.shared_data_dir = strings[0].as_ptr();
        t.user_data_dir = strings[1].as_ptr();
        t.prebuilt_data_dir = strings[0].as_ptr();
        t.distribution_name = strings[2].as_ptr();
        t.distribution_code_name = strings[3].as_ptr();
        t.distribution_version = strings[4].as_ptr();
        t.app_name = strings[5].as_ptr();
        t.min_log_level = 2;
        t.log_dir = strings[6].as_ptr();
        (api.setup)(&mut t);
        (api.set_notification_handler)(Some(on_notify), std::ptr::null_mut());
        Engine { api, _strings: strings }
    }
    pub fn version(&self) -> String {
        cstr((self.api.get_version)())
    }
}
