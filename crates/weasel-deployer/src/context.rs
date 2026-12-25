// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Where this installation keeps its files and what its processes call each other.
use rime_config::{DataDirs, DistributionInfo};
use std::path::{Path, PathBuf};
use weasel_style::UiLang;
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::Globalization::GetUserDefaultUILanguage;
use windows::Win32::System::Registry::*;
use windows::core::HSTRING;

/// Per-user settings live below HKEY_CURRENT_USER, the installation below HKEY_LOCAL_MACHINE.
pub const REG_KEY: &str = r"SOFTWARE\WeaselRS";
/// Held while files are being rebuilt. The server checks for it before it opens them.
pub const DEPLOYER_MUTEX: &str = "WeaselRsDeployerMutex";
/// Held as long as the settings program runs.
pub const EXCLUSIVE_MUTEX: &str = "WeaselRsDeployerExclusiveMutex";

pub const WINDOW: &str = "WeaselRsSettings";

/// Everything the program takes from its surroundings, so that a test can replace all of it.
#[derive(Clone, Debug)]
pub struct Context {
    pub dirs: DataDirs,
    pub info: DistributionInfo,
    pub pipe: String,
    pub deployer_mutex: String,
    /// Class of the settings window, by which another start finds it, and with "Mutex" behind it the name of its mutex.
    pub window: String,
    /// Held while there is work without a window.
    pub exclusive_mutex: String,
}

impl Context {
    pub fn installed() -> Context {
        let shared = exe_dir().join("data");
        let user = user_data_dir();
        Context {
            dirs: DataDirs { prebuilt: shared.clone(), staging: user.join("build"), shared, user },
            info: DistributionInfo {
                name: if ui_language() == LANG_ENGLISH_US { "Weasel" } else { "小狼毫" }.to_string(),
                // Configurations and Lua scripts ask for this name; it says how the frontend
                // behaves, not whose it is.
                code_name: "Weasel".to_string(),
                version: env!("CARGO_PKG_VERSION").to_string(),
            },
            pipe: weasel_ipc::pipe_name(),
            deployer_mutex: DEPLOYER_MUTEX.to_string(),
            window: WINDOW.to_string(),
            exclusive_mutex: EXCLUSIVE_MUTEX.to_string(),
        }
    }
    /// Everything inside `root`, like `Place::sandbox` of the server; the two find each other.
    pub fn sandbox(root: &Path) -> Context {
        let root = std::path::absolute(root).unwrap_or_else(|_| root.to_path_buf());
        let id = weasel_ipc::sandbox_id(&root);
        let (shared, user) = (root.join("data"), root.join("user"));
        Context {
            dirs: DataDirs { prebuilt: shared.clone(), staging: user.join("build"), shared, user },
            pipe: format!(r"\\.\pipe\WeaselRsSandbox-{id:016x}"),
            deployer_mutex: format!("{DEPLOYER_MUTEX}-Sandbox-{id:016x}"),
            window: format!("{WINDOW}-Sandbox-{id:016x}"),
            exclusive_mutex: format!("{EXCLUSIVE_MUTEX}-Sandbox-{id:016x}"),
            ..Context::installed()
        }
    }
}

pub fn exe_dir() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(Into::into)).unwrap_or_default()
}

fn read_string(root: HKEY, key: &str, name: &str) -> Option<String> {
    let (key, name) = (HSTRING::from(key), HSTRING::from(name));
    let mut buf = vec![0u16; 1024];
    let mut bytes = (buf.len() * 2) as u32;
    let r = unsafe {
        RegGetValueW(root, &key, &name, RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut bytes))
    };
    if r != ERROR_SUCCESS {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(0);
    Some(String::from_utf16_lossy(&buf[..len]))
}
pub fn user_setting(name: &str) -> Option<String> {
    read_string(HKEY_CURRENT_USER, REG_KEY, name)
}
/// The folder the program was installed into.
pub fn installation_dir() -> Option<PathBuf> {
    read_string(HKEY_LOCAL_MACHINE, REG_KEY, "WeaselRoot").filter(|s| !s.is_empty()).map(Into::into)
}

/// Chosen during setup, otherwise next to where the official Weasel keeps its own.
pub fn user_data_dir() -> PathBuf {
    match user_setting("RimeUserDir").filter(|s| !s.is_empty()) {
        Some(dir) => dir.into(),
        None => PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join("RimeRS"),
    }
}

pub const LANG_ENGLISH_US: u16 = 0x0409;
/// One of the three languages there are texts for: the user's choice, or what Windows uses.
pub fn ui_language() -> u16 {
    match user_setting("Language").as_deref() {
        Some("chs") => 0x0804,
        Some("cht") => 0x0404,
        Some("eng") => LANG_ENGLISH_US,
        _ => match UiLang::from_langid(unsafe { GetUserDefaultUILanguage() }) {
            UiLang::Hans => 0x0804,
            UiLang::Hant => 0x0404,
            UiLang::English => LANG_ENGLISH_US,
        },
    }
}

/// Does the user want programs to be dark?
pub fn uses_dark_theme() -> bool {
    let (mut light, mut size) = (1u32, 4);
    let key = HSTRING::from(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
    let name = HSTRING::from("AppsUseLightTheme");
    let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, &key, &name, RRF_RT_REG_DWORD, None, Some((&raw mut light).cast()), Some(&mut size)) };
    r == ERROR_SUCCESS && light == 0
}
