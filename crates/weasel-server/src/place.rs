// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Where this installation keeps its files and what its processes call each other.
use rime_config::{DataDirs, DistributionInfo};
use std::path::{Path, PathBuf};
use weasel_style::{Label, UiLang};
use windows::Win32::Foundation::{CloseHandle, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_SUCCESS, HANDLE};
use windows::Win32::Foundation::{GetLastError, WIN32_ERROR};
use windows::Win32::Globalization::GetUserDefaultUILanguage;
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::{CreateMutexW, OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE};
use windows::core::HSTRING;

/// Per-user settings live below HKEY_CURRENT_USER, the installation below HKEY_LOCAL_MACHINE.
const REG_KEY: &str = r"SOFTWARE\WeaselRS";
/// Held by the settings program while files are being rebuilt.
const DEPLOYER_MUTEX: &str = "WeaselRsDeployerMutex";
const INSTANCE_MUTEX: &str = "WeaselRsServer";
const DEPLOYER_EXE: &str = "WeaselRsDeployer.exe";
/// Name of our log files and of their folder below %TEMP%.
pub const LOG_NAME: &str = "rime.weasel-rs";

/// Everything the program takes from its surroundings, so that a test can replace all of it.
#[derive(Clone, Debug)]
pub struct Place {
    pub program_dir: PathBuf,
    pub dirs: DataDirs,
    pub log_dir: PathBuf,
    pub distribution: DistributionInfo,
    pub lang: UiLang,
    /// Shown as the title of the tray icon.
    pub title: &'static str,
    /// Web page of the project; without one there is no "check for updates".
    pub update_page: Option<String>,
    pub pipe: String,
    pub instance_mutex: String,
    pub deployer_mutex: String,
    /// A private copy for tests: it starts no programs, registers nothing, has no tray icon and
    /// keeps its window off the screen. What it would have done is in its log.
    pub sandbox: bool,
}

impl Place {
    pub fn installed() -> Place {
        let program_dir = exe_dir();
        let user = match user_setting("RimeUserDir").filter(|s| !s.is_empty()) {
            Some(dir) => PathBuf::from(dir),
            None => PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join("RimeRS"),
        };
        Place {
            dirs: data_dirs(&program_dir, user),
            log_dir: std::env::temp_dir().join(LOG_NAME),
            distribution: distribution(),
            lang: ui_language(),
            title: title(),
            update_page: user_setting("UpdatePage").or_else(|| machine_setting("UpdatePage")).filter(|s| !s.is_empty()),
            pipe: weasel_ipc::pipe_name(),
            instance_mutex: format!("{INSTANCE_MUTEX}-{}", weasel_ipc::user_name()),
            deployer_mutex: DEPLOYER_MUTEX.to_string(),
            program_dir,
            sandbox: false,
        }
    }

    /// Everything inside `root`: `root\data`, `root\user`, `root\log`, and names of its own.
    pub fn sandbox(root: &Path) -> Place {
        let root = std::path::absolute(root).unwrap_or_else(|_| root.to_path_buf());
        // FNV-1a, so that every folder gets its own names
        let id = root.to_string_lossy().to_lowercase().bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
            (h ^ b as u64).wrapping_mul(0x100_0000_01b3)
        });
        Place {
            dirs: data_dirs(&root, root.join("user")),
            log_dir: root.join("log"),
            distribution: distribution(),
            lang: UiLang::Hans,
            title: title(),
            update_page: None,
            pipe: format!(r"\\.\pipe\WeaselRsSandbox-{id:016x}"),
            instance_mutex: format!("{INSTANCE_MUTEX}-Sandbox-{id:016x}"),
            deployer_mutex: format!("{DEPLOYER_MUTEX}-Sandbox-{id:016x}"),
            program_dir: root,
            sandbox: true,
        }
    }

    pub fn deployer(&self) -> PathBuf {
        self.program_dir.join(DEPLOYER_EXE)
    }

    /// Does Windows ask programs to be dark? Tests must not depend on that.
    pub fn is_dark_mode(&self) -> bool {
        !self.sandbox && is_dark_mode()
    }

    /// The original looks by creating the mutex, which can make the settings program believe
    /// that another one is at work. Opening it has no such effect.
    pub fn is_deployer_running(&self) -> bool {
        match unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, &HSTRING::from(&self.deployer_mutex)) } {
            Ok(h) => {
                let _ = unsafe { CloseHandle(h) };
                true
            }
            // it exists but belongs to an elevated process
            Err(e) => WIN32_ERROR::from_error(&e) == Some(ERROR_ACCESS_DENIED),
        }
    }
}

fn data_dirs(program: &Path, user: PathBuf) -> DataDirs {
    let shared = program.join("data");
    DataDirs { prebuilt: shared.clone(), staging: user.join("build"), shared, user }
}

fn distribution() -> DistributionInfo {
    DistributionInfo {
        name: if ui_language() == UiLang::English { "Weasel" } else { "小狼毫" }.to_string(),
        // Configurations and Lua scripts ask for this name; it says how the frontend behaves,
        // not whose it is.
        code_name: "Weasel".to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
    }
}

fn exe_dir() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(Into::into)).unwrap_or_default()
}

/// Follows the language of Windows alone, unlike the menus.
fn title() -> &'static str {
    const TITLE: Label = Label::new("Rust 小狼毫", "Rust 小狼毫", "Weasel for Rust");
    TITLE.get(UiLang::from_langid(unsafe { GetUserDefaultUILanguage() }))
}

/// Port of `get_language_id`: the user's choice, else the language of Windows.
fn ui_language() -> UiLang {
    match user_setting("Language").as_deref() {
        Some("chs") => UiLang::Hans,
        Some("cht") => UiLang::Hant,
        Some("eng") => UiLang::English,
        _ => UiLang::from_langid(unsafe { GetUserDefaultUILanguage() }),
    }
}

fn read_string(root: HKEY, name: &str) -> Option<String> {
    let mut buf = vec![0u16; 1024];
    let mut bytes = (buf.len() * 2) as u32;
    let (key, name) = (HSTRING::from(REG_KEY), HSTRING::from(name));
    let r = unsafe {
        RegGetValueW(root, &key, &name, RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr().cast()), Some(&mut bytes))
    };
    let len = buf.iter().position(|&c| c == 0)?;
    (r == ERROR_SUCCESS).then(|| String::from_utf16_lossy(&buf[..len]))
}
fn user_setting(name: &str) -> Option<String> {
    read_string(HKEY_CURRENT_USER, name)
}
fn machine_setting(name: &str) -> Option<String> {
    read_string(HKEY_LOCAL_MACHINE, name)
}

/// Port of `IsUserDarkMode`.
fn is_dark_mode() -> bool {
    let mut light = 1u32;
    let mut size = 4;
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            &HSTRING::from("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut light).cast()),
            Some(&mut size),
        )
    };
    r == ERROR_SUCCESS && light == 0
}

/// A named mutex whose mere existence is the message.
pub struct NamedMutex(HANDLE);
impl NamedMutex {
    /// `None` when somebody else has it.
    pub fn create(name: &str) -> Option<NamedMutex> {
        unsafe {
            let mutex = NamedMutex(CreateMutexW(None, false, &HSTRING::from(name)).ok()?);
            (GetLastError() != ERROR_ALREADY_EXISTS).then_some(mutex)
        }
    }
}
impl Drop for NamedMutex {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sandboxes_are_apart_from_each_other_and_from_the_real_thing() {
        let (a, b) = (Place::sandbox(Path::new("x/a")), Place::sandbox(Path::new("x/b")));
        assert_ne!(a.pipe, b.pipe);
        assert_ne!(a.instance_mutex, b.instance_mutex);
        assert_ne!(a.pipe, weasel_ipc::pipe_name());
        assert_eq!(a.pipe, Place::sandbox(Path::new("X/A")).pipe, "the same folder");
        assert!(a.dirs.user.starts_with(&a.program_dir) && a.log_dir.starts_with(&a.program_dir));
    }

    #[test]
    fn the_deployer_is_seen_by_its_mutex() {
        let place = Place::sandbox(&std::env::temp_dir().join("weasel-rs-mutex-test"));
        assert!(!place.is_deployer_running());
        let held = NamedMutex::create(&place.deployer_mutex).expect("free");
        assert!(place.is_deployer_running());
        assert!(NamedMutex::create(&place.deployer_mutex).is_none());
        drop(held);
        assert!(!place.is_deployer_running());
    }
}
