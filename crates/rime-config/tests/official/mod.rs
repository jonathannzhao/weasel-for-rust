// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Drives the official rime.dll, so that tests compare with the real thing. The binding is cut down from
//! tools/oracle/src/api.rs.

#![allow(dead_code)]

pub mod compare;
pub mod generate;

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

#[link(name = "kernel32")]
unsafe extern "system" {
    fn LoadLibraryExW(name: *const u16, file: *mut c_void, flags: u32) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
}

#[repr(C)]
struct Traits {
    data_size: c_int,
    shared_data_dir: *const c_char,
    user_data_dir: *const c_char,
    distribution_name: *const c_char,
    distribution_code_name: *const c_char,
    distribution_version: *const c_char,
    app_name: *const c_char,
    modules: *const *const c_char,
    min_log_level: c_int,
    log_dir: *const c_char,
    prebuilt_data_dir: *const c_char,
    staging_dir: *const c_char,
}

type Unused = *const c_void;
type Text = *const c_char;
/// RimeConfig*
type Handle = *mut *mut c_void;

/// The first members of RimeApi.
#[repr(C)]
struct Api {
    data_size: c_int,
    setup: extern "C" fn(*mut Traits),
    set_notification_handler: Unused,
    initialize: Unused,
    finalize: Unused,
    start_maintenance: Unused,
    is_maintenance_mode: Unused,
    join_maintenance_thread: Unused,
    deployer_initialize: extern "C" fn(*mut Traits),
    prebuild: Unused,
    deploy: Unused,
    deploy_schema: Unused,
    deploy_config_file: extern "C" fn(Text, Text) -> c_int,
    sync_user_data_to_schema_open: [Unused; 24],
    config_open: Unused,
    config_close: extern "C" fn(Handle) -> c_int,
    config_get_bool: extern "C" fn(Handle, Text, *mut c_int) -> c_int,
    config_get_int: extern "C" fn(Handle, Text, *mut c_int) -> c_int,
    config_get_double: extern "C" fn(Handle, Text, *mut f64) -> c_int,
    config_get_string: Unused,
    config_get_cstring: extern "C" fn(Handle, Text) -> Text,
    config_update_signature: extern "C" fn(Handle, Text) -> c_int,
    config_begin_map_to_register_module: [Unused; 5],
    find_module: extern "C" fn(Text) -> *const Module,
    run_task_to_get_user_data_sync_dir: [Unused; 6],
    config_init: Unused,
    config_load_string: extern "C" fn(Handle, Text) -> c_int,
    config_set_bool: extern "C" fn(Handle, Text, c_int) -> c_int,
    config_set_int: extern "C" fn(Handle, Text, c_int) -> c_int,
    config_set_double: extern "C" fn(Handle, Text, f64) -> c_int,
    config_set_string: extern "C" fn(Handle, Text, Text) -> c_int,
    config_get_item: extern "C" fn(Handle, Text, Handle) -> c_int,
    config_set_item: extern "C" fn(Handle, Text, Handle) -> c_int,
    config_clear: extern "C" fn(Handle, Text) -> c_int,
    config_create_list: extern "C" fn(Handle, Text) -> c_int,
    config_create_map: extern "C" fn(Handle, Text) -> c_int,
    config_list_size: extern "C" fn(Handle, Text) -> usize,
}

#[repr(C)]
struct Module {
    data_size: c_int,
    module_name: Text,
    initialize: Unused,
    finalize: Unused,
    get_api: extern "C" fn() -> *const Levers,
}

/// The first members of RimeLeversApi.
#[repr(C)]
struct Levers {
    data_size: c_int,
    custom_settings_init: extern "C" fn(Text, Text) -> *mut c_void,
    custom_settings_destroy: extern "C" fn(*mut c_void),
    load_settings: extern "C" fn(*mut c_void) -> c_int,
    save_settings: extern "C" fn(*mut c_void) -> c_int,
    customize_bool: extern "C" fn(*mut c_void, Text, c_int) -> c_int,
    customize_int: extern "C" fn(*mut c_void, Text, c_int) -> c_int,
    customize_double: extern "C" fn(*mut c_void, Text, f64) -> c_int,
    customize_string: extern "C" fn(*mut c_void, Text, Text) -> c_int,
    is_first_run: extern "C" fn(*mut c_void) -> c_int,
    settings_is_modified: extern "C" fn(*mut c_void) -> c_int,
    settings_get_config: Unused,
    switcher_settings_init_to_import_user_dict: [Unused; 20],
    customize_item: extern "C" fn(*mut c_void, Text, Handle) -> c_int,
}

fn c_string(s: &str) -> CString {
    CString::new(s).unwrap()
}

/// A Config object of the official engine.
pub struct OfficialConfig {
    api: &'static Api,
    handle: *mut c_void,
}

impl Drop for OfficialConfig {
    fn drop(&mut self) {
        (self.api.config_close)(&mut self.handle);
    }
}

impl OfficialConfig {
    pub fn load_string(&mut self, yaml: &str) -> bool {
        (self.api.config_load_string)(&mut self.handle, c_string(yaml).as_ptr()) != 0
    }
    pub fn get_bool(&mut self, path: &str) -> Option<bool> {
        let mut value = 0;
        ((self.api.config_get_bool)(&mut self.handle, c_string(path).as_ptr(), &mut value) != 0).then_some(value != 0)
    }
    pub fn get_int(&mut self, path: &str) -> Option<i32> {
        let mut value = 0;
        ((self.api.config_get_int)(&mut self.handle, c_string(path).as_ptr(), &mut value) != 0).then_some(value)
    }
    pub fn get_double(&mut self, path: &str) -> Option<f64> {
        let mut value = 0.0;
        ((self.api.config_get_double)(&mut self.handle, c_string(path).as_ptr(), &mut value) != 0).then_some(value)
    }
    pub fn get_string(&mut self, path: &str) -> Option<String> {
        let text = (self.api.config_get_cstring)(&mut self.handle, c_string(path).as_ptr());
        (!text.is_null()).then(|| unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned())
    }
    pub fn list_size(&mut self, path: &str) -> usize {
        (self.api.config_list_size)(&mut self.handle, c_string(path).as_ptr())
    }
    pub fn set_bool(&mut self, path: &str, value: bool) -> bool {
        (self.api.config_set_bool)(&mut self.handle, c_string(path).as_ptr(), value.into()) != 0
    }
    pub fn set_int(&mut self, path: &str, value: i32) -> bool {
        (self.api.config_set_int)(&mut self.handle, c_string(path).as_ptr(), value) != 0
    }
    pub fn set_double(&mut self, path: &str, value: f64) -> bool {
        (self.api.config_set_double)(&mut self.handle, c_string(path).as_ptr(), value) != 0
    }
    pub fn set_string(&mut self, path: &str, value: &str) -> bool {
        (self.api.config_set_string)(&mut self.handle, c_string(path).as_ptr(), c_string(value).as_ptr()) != 0
    }
    pub fn clear(&mut self, path: &str) -> bool {
        (self.api.config_clear)(&mut self.handle, c_string(path).as_ptr()) != 0
    }
    pub fn create_list(&mut self, path: &str) -> bool {
        (self.api.config_create_list)(&mut self.handle, c_string(path).as_ptr()) != 0
    }
    pub fn create_map(&mut self, path: &str) -> bool {
        (self.api.config_create_map)(&mut self.handle, c_string(path).as_ptr()) != 0
    }
    pub fn set_item(&mut self, path: &str, value: &mut OfficialConfig) -> bool {
        (self.api.config_set_item)(&mut self.handle, c_string(path).as_ptr(), &mut value.handle) != 0
    }
    pub fn get_item(&mut self, path: &str) -> OfficialConfig {
        let mut value = OfficialConfig { api: self.api, handle: std::ptr::null_mut() };
        (self.api.config_get_item)(&mut self.handle, c_string(path).as_ptr(), &mut value.handle);
        value
    }
    pub fn update_signature(&mut self, signer: &str) -> bool {
        (self.api.config_update_signature)(&mut self.handle, c_string(signer).as_ptr()) != 0
    }
}

/// A CustomSettings object of the official engine.
pub struct OfficialSettings {
    levers: &'static Levers,
    settings: *mut c_void,
}

impl Drop for OfficialSettings {
    fn drop(&mut self) {
        (self.levers.custom_settings_destroy)(self.settings);
    }
}

impl OfficialSettings {
    pub fn load(&mut self) -> bool {
        (self.levers.load_settings)(self.settings) != 0
    }
    pub fn save(&mut self) -> bool {
        (self.levers.save_settings)(self.settings) != 0
    }
    pub fn is_first_run(&mut self) -> bool {
        (self.levers.is_first_run)(self.settings) != 0
    }
    pub fn customize_bool(&mut self, key: &str, value: bool) -> bool {
        (self.levers.customize_bool)(self.settings, c_string(key).as_ptr(), value.into()) != 0
    }
    pub fn customize_int(&mut self, key: &str, value: i32) -> bool {
        (self.levers.customize_int)(self.settings, c_string(key).as_ptr(), value) != 0
    }
    pub fn customize_double(&mut self, key: &str, value: f64) -> bool {
        (self.levers.customize_double)(self.settings, c_string(key).as_ptr(), value) != 0
    }
    pub fn customize_string(&mut self, key: &str, value: &str) -> bool {
        (self.levers.customize_string)(self.settings, c_string(key).as_ptr(), c_string(value).as_ptr()) != 0
    }
    pub fn customize_item(&mut self, key: &str, value: &mut OfficialConfig) -> bool {
        (self.levers.customize_item)(self.settings, c_string(key).as_ptr(), &mut value.handle) != 0
    }
}

pub struct Official {
    api: &'static Api,
}

pub fn project_dir() -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    std::path::absolute(&dir).unwrap_or(dir)
}

/// A new empty directory for the output of one test.
pub fn fresh_dir(name: &str) -> PathBuf {
    let dir = project_dir().join("target/rime-config/test-output").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

impl Official {
    /// `None` when the official binary is not there. Only one per process: librime has global state.
    pub fn load(shared: &Path, user: &Path, staging: &Path) -> Option<Official> {
        let dll = project_dir().join("oracle/librime-1.19.0-x64/dist/lib/rime.dll");
        if !dll.exists() {
            return None;
        }
        let wide: Vec<u16> = dll.as_os_str().encode_wide().chain([0]).collect();
        // LOAD_WITH_ALTERED_SEARCH_PATH: finds DLLs next to the target.
        let module = unsafe { LoadLibraryExW(wide.as_ptr(), std::ptr::null_mut(), 0x8) };
        assert!(!module.is_null(), "cannot load {}", dll.display());
        let get_api = unsafe { GetProcAddress(module, c"rime_get_api".as_ptr().cast()) };
        assert!(!get_api.is_null());
        let get_api: extern "C" fn() -> &'static Api = unsafe { std::mem::transmute(get_api) };
        let api = get_api();
        // Leaked on purpose: librime may keep the pointers.
        let text = |s: &str| CString::new(s).unwrap().into_raw().cast_const();
        let dir = |p: &Path| text(&p.to_string_lossy());
        let log = staging.join("../official-log");
        std::fs::create_dir_all(&log).unwrap();
        let mut traits = Traits {
            data_size: (size_of::<Traits>() - size_of::<c_int>()) as c_int,
            shared_data_dir: dir(shared),
            user_data_dir: dir(user),
            distribution_name: text("Test"),
            distribution_code_name: text("Test"),
            distribution_version: text("0"),
            app_name: text("rime.test"),
            modules: std::ptr::null(),
            min_log_level: 3,
            log_dir: dir(&log),
            prebuilt_data_dir: dir(&staging.join("../no-prebuilt")),
            staging_dir: dir(staging),
        };
        (api.setup)(&mut traits);
        (api.deployer_initialize)(&mut traits);
        Some(Official { api })
    }

    pub fn config(&self) -> OfficialConfig {
        let mut config = OfficialConfig { api: self.api, handle: std::ptr::null_mut() };
        config.load_string("");
        config
    }

    pub fn custom_settings(&self, config_id: &str, generator_id: &str) -> OfficialSettings {
        let module = (self.api.find_module)(c"levers".as_ptr());
        let levers = unsafe { &*((*module).get_api)() };
        let settings = (levers.custom_settings_init)(c_string(config_id).as_ptr(), c_string(generator_id).as_ptr());
        OfficialSettings { levers, settings }
    }

    pub fn deploy_config_file(&self, file_name: &str, version_key: &str) -> bool {
        let file_name = CString::new(file_name).unwrap();
        let version_key = CString::new(version_key).unwrap();
        (self.api.deploy_config_file)(file_name.as_ptr(), version_key.as_ptr()) != 0
    }
}

/// A compiled file without the lines under `__build_info/timestamps`: the official engine's clock arithmetic
/// makes them one second early now and then.
pub fn without_timestamps(text: &str) -> String {
    let mut out = String::new();
    let mut skipping = false;
    for line in text.split_inclusive('\n') {
        if skipping && line.starts_with("    ") {
            continue;
        }
        skipping = line.trim_end() == "  timestamps:";
        out.push_str(line);
    }
    out
}
