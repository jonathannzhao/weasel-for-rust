// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! This machine: files, registry, text services, processes and windows.
use crate::migrate::{self, Official, Outcome, Pause};
use crate::plan::*;
use crate::product::*;
use crate::setup::{Answer, Choice, Host, Removed};
use crate::system::{Gone, Result, System};
use crate::text;
use crate::welcome::{self, Waiting};
use std::any::Any;
use std::cell::Cell;
use std::io::Write;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use weasel_deployer::{context, engine};
use weasel_deployer::dialog::{Icon, message_box};
use weasel_deployer::program::NamedMutex;
use weasel_style::UiLang;
use weasel_tsf::{ids, register};
use windows::Win32::Foundation::*;
use windows::Win32::Globalization::{GetThreadUILanguage, GetUserDefaultUILanguage, LocaleNameToLCID};
use windows::Win32::Security::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Console::*;
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::LibraryLoader::*;
use windows::Win32::System::Registry::*;
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::StationsAndDesktops::*;
use windows::Win32::System::SystemInformation::GetWindowsDirectoryW;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

fn wide(path: &Path) -> HSTRING {
    HSTRING::from(path.as_os_str())
}
fn describe(e: impl std::fmt::Display) -> String {
    e.to_string()
}
/// Turns the result of a registry function into ours.
fn done(e: WIN32_ERROR) -> Result {
    e.ok().map_err(describe)
}

pub(crate) fn known_folder(id: &GUID) -> Option<PathBuf> {
    unsafe {
        let name = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let path = name.to_string().ok().filter(|p| !p.is_empty()).map(PathBuf::from);
        CoTaskMemFree(Some(name.0 as *const _));
        path
    }
}

pub fn layout(lang: UiLang) -> Option<Layout> {
    let program_files = known_folder(&FOLDERID_ProgramFiles)?;
    let appdata = PathBuf::from(std::env::var_os("APPDATA")?);
    Some(Layout {
        source: context::exe_dir(),
        program: program_files.join(PRODUCT),
        start_menu: known_folder(&FOLDERID_CommonPrograms)?,
        logs: std::env::temp_dir().join(LOG_FOLDER),
        default_user_dir: appdata.join(USER_FOLDER),
        official_user_dir: appdata.join(OFFICIAL_USER_FOLDER),
        system: known_folder(&FOLDERID_System)?,
        lang,
    })
}

// ---- registry ----

struct Key(HKEY);
impl Drop for Key {
    fn drop(&mut self) {
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

/// The two registry trees. A test may put a private file in their place.
pub struct Registry {
    pub machine: HKEY,
    pub user: HKEY,
}
impl Registry {
    fn root(&self, key: &RegKey) -> HKEY {
        if key.root == Root::Machine { self.machine } else { self.user }
    }
    fn open(&self, key: &RegKey, access: REG_SAM_FLAGS) -> Option<Key> {
        let mut k = HKEY::default();
        let path = HSTRING::from(&key.path);
        let r = unsafe { RegOpenKeyExW(self.root(key), &path, None, access | KEY_WOW64_64KEY, &mut k) };
        (r == ERROR_SUCCESS).then_some(Key(k))
    }
    pub fn get(&self, key: &RegKey, name: &str) -> Option<RegValue> {
        let key = self.open(key, KEY_QUERY_VALUE)?;
        let name = HSTRING::from(name);
        let (mut ty, mut bytes) = (REG_VALUE_TYPE::default(), 0u32);
        unsafe {
            RegQueryValueExW(key.0, &name, None, Some(&mut ty), None, Some(&mut bytes)).ok().ok()?;
            let mut data = vec![0u8; bytes as usize + 2]; // room for a missing terminator
            RegQueryValueExW(key.0, &name, None, Some(&mut ty), Some(data.as_mut_ptr()), Some(&mut bytes)).ok().ok()?;
            data.truncate(bytes as usize);
            let units: Vec<u16> = data.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
            let text = || String::from_utf16_lossy(units.split(|&c| c == 0).next().unwrap_or_default());
            match ty {
                REG_SZ => Some(RegValue::Text(text())),
                REG_EXPAND_SZ => Some(RegValue::Expand(text())),
                REG_DWORD => Some(RegValue::Number(u32::from_le_bytes(data.get(..4)?.try_into().ok()?))),
                _ => None,
            }
        }
    }
    pub fn set(&self, key: &RegKey, name: &str, value: &RegValue) -> Result {
        let mut k = HKEY::default();
        let access = KEY_SET_VALUE | KEY_WOW64_64KEY;
        let path = HSTRING::from(&key.path);
        unsafe {
            let options = REG_OPTION_NON_VOLATILE;
            done(RegCreateKeyExW(self.root(key), &path, None, PCWSTR::null(), options, access, None, &mut k, None))?;
        }
        let k = Key(k);
        let text = |s: &str| s.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect::<Vec<u8>>();
        let (ty, data) = match value {
            RegValue::Text(s) => (REG_SZ, text(s)),
            RegValue::Expand(s) => (REG_EXPAND_SZ, text(s)),
            RegValue::Number(n) => (REG_DWORD, n.to_le_bytes().to_vec()),
        };
        unsafe { done(RegSetValueExW(k.0, &HSTRING::from(name), None, ty, Some(&data))) }
    }
    pub fn delete_value(&self, key: &RegKey, name: &str) -> Result {
        let Some(k) = self.open(key, KEY_SET_VALUE) else { return Ok(()) };
        match unsafe { RegDeleteValueW(k.0, &HSTRING::from(name)) } {
            ERROR_FILE_NOT_FOUND => Ok(()),
            r => done(r),
        }
    }
    pub fn delete_tree(&self, key: &RegKey) -> Result {
        if key.path.is_empty() {
            return Err("refusing to delete a whole registry tree".into());
        }
        match unsafe { RegDeleteTreeW(self.root(key), &HSTRING::from(&key.path)) } {
            ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(()),
            r => done(r),
        }
    }
    pub fn delete_empty(&self, key: &RegKey) -> Result<bool> {
        let Some(k) = self.open(key, KEY_QUERY_VALUE) else { return Ok(true) };
        let (mut keys, mut values) = (0, 0);
        unsafe {
            done(RegQueryInfoKeyW(
                k.0, None, None, None, Some(&mut keys), None, None, Some(&mut values), None, None, None, None,
            ))?;
            drop(k);
            if keys + values > 0 {
                return Ok(false);
            }
            done(RegDeleteKeyExW(self.root(key), &HSTRING::from(&key.path), KEY_WOW64_64KEY.0, None))?;
        }
        Ok(true)
    }
}

const LANGUAGE_LIST: &str = r"Control Panel\International\User Profile";

/// Language tags of the user's list, e.g. "zh-Hans-CN".
fn language_tags(user: HKEY) -> Vec<String> {
    let mut buf = vec![0u16; 4096];
    let mut bytes = (buf.len() * 2) as u32;
    let out = Some(buf.as_mut_ptr() as *mut _);
    let flags = RRF_RT_REG_MULTI_SZ;
    let r = unsafe {
        RegGetValueW(user, &HSTRING::from(LANGUAGE_LIST), w!("Languages"), flags, None, out, Some(&mut bytes))
    };
    if r != ERROR_SUCCESS {
        return Vec::new();
    }
    buf.truncate(bytes as usize / 2);
    buf.split(|&c| c == 0).filter(|s| !s.is_empty()).map(String::from_utf16_lossy).collect()
}

/// The language id behind a tag. Chinese tags carry a script since Windows 8, and not every
/// version of Windows knows ids for those.
pub fn language_of_tag(tag: &str) -> Option<u16> {
    let parts: Vec<String> = tag.split('-').map(str::to_ascii_lowercase).collect();
    if parts[0] == "zh" {
        const REGIONS: [(&str, u16); 5] =
            [("cn", 0x0804), ("sg", 0x1004), ("tw", 0x0404), ("hk", 0x0c04), ("mo", 0x1404)];
        return REGIONS.iter().find(|(r, _)| parts[1..].iter().any(|p| p == r)).map(|(_, id)| *id);
    }
    const LOCALE_ALLOW_NEUTRAL_NAMES: u32 = 0x0800_0000;
    const LOCALE_CUSTOM_UNSPECIFIED: u32 = 0x1000;
    let id = unsafe { LocaleNameToLCID(&HSTRING::from(tag), LOCALE_ALLOW_NEUTRAL_NAMES) };
    (id != 0 && id != LOCALE_CUSTOM_UNSPECIFIED).then_some(id as u16)
}

// ---- the machine ----

pub struct Machine {
    pub registry: Registry,
    /// Registers a file for deletion at the next start of Windows.
    pub delete_after_restart: fn(&Path) -> Result,
    /// Languages switched on by default, and the file with the icon. Wine has no such function,
    /// so a test there has to bring another one.
    pub register_profiles: fn(&[u16], &Path) -> windows::core::Result<()>,
    /// Where files in use wait for that. On the same volume as the program folder.
    pub waste: Option<PathBuf>,
}
impl Machine {
    pub fn new() -> Machine {
        let mut buf = [0u16; 260];
        let n = unsafe { GetWindowsDirectoryW(Some(&mut buf)) } as usize;
        let windows = buf.get(..n).filter(|w| !w.is_empty()).map(String::from_utf16_lossy);
        Machine {
            registry: Registry { machine: HKEY_LOCAL_MACHINE, user: HKEY_CURRENT_USER },
            delete_after_restart: |file| unsafe {
                MoveFileExW(&wide(file), PCWSTR::null(), MOVEFILE_DELAY_UNTIL_REBOOT).map_err(describe)
            },
            register_profiles: register::register_profiles,
            waste: windows.map(|w| Path::new(&w).join("Temp")),
        }
    }
}
impl Default for Machine {
    fn default() -> Self {
        Self::new()
    }
}

/// Windows 7 has no `Control Panel\International\User Profile` language list; read LANGIDs from
/// `Keyboard Layout\Preload` and `CTF\SortOrder\Language`.
fn legacy_keyboard_languages(reg: &Registry) -> Vec<u16> {
    let mut langs = Vec::new();
    for path in [r"Keyboard Layout\Preload", r"SOFTWARE\Microsoft\CTF\SortOrder\Language"] {
        let Some(k) = reg.open(&user(path), KEY_QUERY_VALUE) else { continue };
        let mut index = 0u32;
        loop {
            let mut name = [0u16; 64];
            let mut name_len = name.len() as u32;
            let mut ty = 0u32;
            let mut data = [0u8; 64];
            let mut data_len = data.len() as u32;
            let r = unsafe {
                RegEnumValueW(
                    k.0,
                    index,
                    Some(PWSTR(name.as_mut_ptr())),
                    &mut name_len,
                    None,
                    Some(&mut ty),
                    Some(data.as_mut_ptr()),
                    Some(&mut data_len),
                )
            };
            if r != ERROR_SUCCESS {
                break;
            }
            index += 1;
            if ty == REG_SZ.0 {
                let units: Vec<u16> = data[..data_len as usize]
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|c| u16::from_le_bytes(*c))
                    .collect();
                let s = String::from_utf16_lossy(units.split(|&c| c == 0).next().unwrap_or_default());
                if let Ok(v) = u32::from_str_radix(s.trim(), 16) {
                    let lang = (v & 0xffff) as u16;
                    if lang != 0 && !langs.contains(&lang) {
                        langs.push(lang);
                    }
                }
            }
        }
    }
    langs
}

/// True when the OS reports Windows 7 or earlier (NT 6.1 and below, lacking Win8's User Profile language list).
fn is_pre_win8(reg: &Registry) -> bool {
    let ver = machine(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion");
    if reg.get(&ver, "CurrentMajorVersionNumber").is_some() {
        return false;
    }
    match reg.get(&ver, "CurrentVersion") {
        Some(RegValue::Text(v)) => {
            let mut parts = v.split('.').filter_map(|p| p.parse::<u32>().ok());
            matches!((parts.next(), parts.next()), (Some(maj), Some(min)) if maj < 6 || (maj == 6 && min < 2))
        }
        _ => false,
    }
}

fn install_layout_or_tip(lang: u16, flags: u32) -> Result {
    type InstallLayoutOrTip = unsafe extern "system" fn(PCWSTR, u32) -> BOOL;
    unsafe {
        let input = weasel_ui::load_system_library(w!("input.dll")).ok_or("input.dll is missing")?;
        let function = GetProcAddress(input, s!("InstallLayoutOrTip")).ok_or("InstallLayoutOrTip is missing")?;
        let function: InstallLayoutOrTip = std::mem::transmute(function);
        let ok = function(PCWSTR(HSTRING::from(ids::tip_string(lang)).as_ptr()), flags).as_bool();
        if ok { Ok(()) } else { Err(format!("InstallLayoutOrTip: {}", Error::from_thread())) }
    }
}

impl System for Machine {
    fn is_file(&self, path: &Path) -> bool {
        path.is_file()
    }
    fn is_dir(&self, path: &Path) -> bool {
        path.is_dir()
    }
    fn same_file(&self, a: &Path, b: &Path) -> bool {
        matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
    }
    fn files_in(&self, dir: &Path) -> Vec<String> {
        let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
        let files = entries.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_file()));
        files.filter_map(|e| e.file_name().into_string().ok()).collect()
    }
    fn read_file(&self, path: &Path) -> Option<String> {
        std::fs::read_to_string(path).ok()
    }
    fn create_dir(&mut self, path: &Path) -> Result {
        std::fs::create_dir(path).map_err(describe)
    }
    fn remove_dir(&mut self, path: &Path) -> Result<bool> {
        match std::fs::remove_dir(path) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::DirectoryNotEmpty => Ok(false),
            Err(e) => Err(describe(e)),
        }
    }
    fn copy_file(&mut self, from: &Path, to: &Path) -> Result {
        std::fs::copy(from, to).map_err(describe)?;
        let _ = unsafe { SetFileAttributesW(&wide(to), FILE_ATTRIBUTE_NORMAL) }; // no longer read-only
        // A file from a downloaded archive remembers that. The user has agreed to installing it,
        // so Windows shall not ask again each time the server starts.
        let mut mark = to.as_os_str().to_owned();
        mark.push(":Zone.Identifier");
        let _ = unsafe { DeleteFileW(&HSTRING::from(mark.as_os_str())) };
        Ok(())
    }
    fn write_file(&mut self, path: &Path, text: &str) -> Result {
        std::fs::write(path, text).map_err(describe)
    }
    fn rename(&mut self, from: &Path, to: &Path) -> Result {
        std::fs::rename(from, to).map_err(describe)
    }
    fn delete_file(&mut self, path: &Path) -> Result<Gone> {
        let error = match std::fs::remove_file(path) {
            Ok(()) => return Ok(Gone::Now),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Gone::Now),
            Err(e) => describe(e),
        };
        // Programs that have the DLL loaded keep it, but let it be moved. It must get another
        // name before Windows is told to delete it later: installing again puts a new file
        // under the old one.
        let name = |i: u32| format!("{PRODUCT}-{}-{i}.old", std::process::id());
        let places = [self.waste.clone(), path.parent().map(Path::to_path_buf)];
        for place in places.into_iter().flatten() {
            let Some(to) = (0..1000).map(|i| place.join(name(i))).find(|p| !p.exists()) else { continue };
            if unsafe { MoveFileExW(&wide(path), &wide(&to), MOVE_FILE_FLAGS(0)) }.is_ok() {
                let _ = (self.delete_after_restart)(&to);
                return Ok(Gone::AfterRestart);
            }
        }
        Err(error)
    }
    fn delete_tree(&mut self, path: &Path) -> Result {
        std::fs::remove_dir_all(path).map_err(describe)
    }
    fn create_shortcut(&mut self, s: &Shortcut) -> Result {
        let create = || -> windows::core::Result<()> {
            unsafe {
                let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
                link.SetPath(&wide(&s.target))?;
                link.SetArguments(&HSTRING::from(s.args))?;
                link.SetIconLocation(&wide(&s.icon), s.icon_index)?;
                link.cast::<IPersistFile>()?.Save(&wide(&s.link), true)
            }
        };
        create().map_err(describe)
    }

    fn key_exists(&self, key: &RegKey) -> bool {
        self.registry.open(key, KEY_QUERY_VALUE).is_some()
    }
    fn get_value(&self, key: &RegKey, name: &str) -> Option<RegValue> {
        self.registry.get(key, name)
    }
    fn set_value(&mut self, key: &RegKey, name: &str, value: &RegValue) -> Result {
        self.registry.set(key, name, value)
    }
    fn delete_value(&mut self, key: &RegKey, name: &str) -> Result {
        self.registry.delete_value(key, name)
    }
    fn delete_key(&mut self, key: &RegKey) -> Result {
        self.registry.delete_tree(key)
    }
    fn delete_empty_key(&mut self, key: &RegKey) -> Result<bool> {
        self.registry.delete_empty(key)
    }

    fn user_languages(&self) -> Vec<u16> {
        let tags = language_tags(self.registry.user);
        if !tags.is_empty() {
            return tags.iter().filter_map(|t| language_of_tag(t)).collect();
        }
        // Windows 7 lacks `Control Panel\International\User Profile\Languages`.
        let mut langs = legacy_keyboard_languages(&self.registry);
        if is_pre_win8(&self.registry) {
            let ui = unsafe { GetUserDefaultUILanguage() };
            if ui != 0 && !langs.contains(&ui) {
                langs.push(ui);
            }
            // On Windows 7, InstallLayoutOrTip can add any Chinese TIP directly without a Win8 language pack.
            for &l in &ids::LANGUAGES {
                if !langs.contains(&l) {
                    langs.push(l);
                }
            }
        }
        langs
    }
    fn has_keyboard(&self, lang: u16) -> bool {
        let tags = language_tags(self.registry.user);
        if !tags.is_empty() {
            let tip = ids::tip_string(lang);
            // a number that says where in the list it stands
            return tags
                .iter()
                .any(|tag| self.registry.get(&user(&format!(r"{LANGUAGE_LIST}\{tag}")), &tip).is_some());
        }
        // Windows 7 fallback: query TSF directly for an enabled profile of our CLSID.
        is_pre_win8(&self.registry) && register::is_profile_enabled(lang)
    }
    fn service_registered(&self) -> bool {
        let class = ids::braced(&ids::CLSID_TEXT_SERVICE);
        self.key_exists(&machine(&format!(r"SOFTWARE\Classes\CLSID\{class}\InprocServer32")))
    }
    fn text_service(&mut self, action: &Action) -> Result {
        const ILOT_UNINSTALL: u32 = 1;
        let r = match action {
            Action::RegisterClass(dll) => register::register_class(dll),
            Action::RegisterProfiles { on, icon } => (self.register_profiles)(on, icon),
            Action::RegisterCategories => register::register_categories(),
            Action::EnableProfiles(langs) => register::enable_profiles(langs, true),
            Action::UnregisterClasses => register::unregister_class(),
            Action::UnregisterProfiles => register::unregister_profiles(),
            Action::UnregisterCategories => register::unregister_categories(),
            Action::AddKeyboard(lang) => return install_layout_or_tip(*lang, 0),
            Action::RemoveKeyboard(lang) => return install_layout_or_tip(*lang, ILOT_UNINSTALL),
            _ => return Err(format!("not about the text service: {action}")),
        };
        r.map_err(describe)
    }
    fn stop_server(&mut self) {
        let running = || weasel_ipc::Client::new().connect(None);
        let mut client = weasel_ipc::Client::new();
        if !client.connect(None) {
            return;
        }
        client.send(weasel_ipc::Request::ShutdownServer);
        drop(client);
        // It saves the user's dictionaries first. Should it never end, its files are moved
        // out of the way.
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline && running() {
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

// ---- windows and processes ----

/// Waits for a process to end and returns its exit code. Meanwhile it answers messages that
/// other programs send to our windows: changing the keyboard list is announced to all windows,
/// and whoever announces it may wait for the answers. Clicks and keys stay in the queue.
fn wait_for(process: HANDLE) -> Option<i32> {
    unsafe {
        while MsgWaitForMultipleObjects(Some(&[process]), false, INFINITE, QS_SENDMESSAGE).0 == WAIT_OBJECT_0.0 + 1 {
            let _ = PeekMessageW(&mut MSG::default(), None, 0, 0, PM_NOREMOVE | PM_QS_SENDMESSAGE);
        }
        let mut code = 0;
        GetExitCodeProcess(process, &mut code).ok()?;
        Some(code as i32)
    }
}

struct Process(PROCESS_INFORMATION);
impl Drop for Process {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0.hProcess);
            let _ = CloseHandle(self.0.hThread);
        }
    }
}

/// The rights of the desktop, i.e. of the user without "run as administrator".
fn desktop_token() -> windows::core::Result<Owned<HANDLE>> {
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(GetShellWindow(), Some(&mut pid));
        let shell = Owned::new(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid)?);
        let mut token = Owned::new(HANDLE::default());
        OpenProcessToken(*shell, TOKEN_DUPLICATE, &mut *token)?;
        let access =
            TOKEN_QUERY | TOKEN_DUPLICATE | TOKEN_ASSIGN_PRIMARY | TOKEN_ADJUST_DEFAULT | TOKEN_ADJUST_SESSIONID;
        let mut primary = Owned::new(HANDLE::default());
        DuplicateTokenEx(*token, access, None, SecurityImpersonation, TokenPrimary, &mut *primary)?;
        Ok(primary)
    }
}

/// One file per run of the program, beside the logs of the others. It begins with how the
/// program was called. A run without anything to tell leaves no file.
pub(crate) fn log(line: &str) {
    static LOG: OnceLock<engine::Log> = OnceLock::new();
    let log = LOG.get_or_init(|| {
        let log = engine::Log::new(&engine::default_log_dir(), "setup");
        let args: Vec<_> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
        let rights = if Desktop.is_elevated() { ", elevated" } else { "" };
        log.write(&format!("{SETUP_EXE} {} {}{rights}", env!("CARGO_PKG_VERSION"), args.join(" ")));
        log
    });
    log.write(line);
}

pub struct Desktop;

impl Desktop {
    /// Starts a program and waits for its exit code.
    pub fn run(&self, program: &Path, args: &str) -> Option<i32> {
        wait_for(self.start_process(program, args).ok()?.0.hProcess)
    }

    fn start_process(&self, program: &Path, args: &str) -> windows::core::Result<Process> {
        let command: Vec<u16> = [b'"' as u16]
            .into_iter()
            .chain(program.as_os_str().encode_wide())
            .chain(format!("\" {args}").encode_utf16())
            .chain([0])
            .collect();
        let si = STARTUPINFOW { cb: size_of::<STARTUPINFOW>() as u32, ..Default::default() };
        let mut pi = PROCESS_INFORMATION::default();
        let exe = wide(program);
        // not the program folder: a process keeps its current folder from being removed
        let folder = known_folder(&FOLDERID_System).map(|p| wide(&p)).unwrap_or_default();
        unsafe {
            if self.is_elevated()
                && let Ok(token) = desktop_token()
            {
                let mut line = command.clone();
                let line = Some(PWSTR(line.as_mut_ptr()));
                let flags = (CREATE_PROCESS_LOGON_FLAGS(0), PROCESS_CREATION_FLAGS(0));
                if CreateProcessWithTokenW(*token, flags.0, &exe, line, flags.1, None, &folder, &si, &mut pi).is_ok() {
                    return Ok(Process(pi));
                }
            }
            let mut line = command;
            let line = Some(PWSTR(line.as_mut_ptr()));
            let flags = PROCESS_CREATION_FLAGS(0);
            CreateProcessW(&exe, line, None, None, false, flags, None, &folder, &si, &mut pi)?;
        }
        Ok(Process(pi))
    }
}

impl Host for Desktop {
    fn is_elevated(&self) -> bool {
        unsafe { IsUserAnAdmin().as_bool() }
    }
    fn run_elevated(&self, args: &str) -> Option<i32> {
        let exe = HSTRING::from(std::env::current_exe().ok()?.as_os_str());
        let args = HSTRING::from(args);
        let mut info = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOASYNC | SEE_MASK_NOCLOSEPROCESS,
            lpVerb: w!("runas"),
            lpFile: PCWSTR(exe.as_ptr()),
            lpParameters: PCWSTR(args.as_ptr()),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        unsafe {
            ShellExecuteExW(&mut info).ok()?;
            let process = Owned::new(info.hProcess);
            Some(wait_for(*process).unwrap_or(1))
        }
    }
    fn start(&self, program: &Path, args: &str, wait: bool) {
        if wait {
            self.run(program, args);
        } else {
            let _ = self.start_process(program, args);
        }
    }
    fn message(&self, text: &str, caption: &str, icon: Icon) {
        message_box(None, text, caption, icon);
    }
    fn confirm(&self, text: &str, caption: &str) -> bool {
        unsafe {
            let (text, caption) = (HSTRING::from(text), HSTRING::from(caption));
            MessageBoxExW(None, &text, &caption, MB_YESNO | MB_ICONQUESTION, GetThreadUILanguage()) == IDYES
        }
    }
    fn choose(&self, initial: Choice, remove: &dyn Fn() -> Removed) -> Answer {
        welcome::ask(UiLang::from_langid(unsafe { GetThreadUILanguage() }), initial, remove, &|owner, folder| pick_folder(owner, folder).ok())
    }
    fn busy(&self, text: &str) -> Box<dyn Any> {
        Box::new(BusyWindow::open(text))
    }
    fn keep_server_off(&self) -> Box<dyn Any> {
        close_settings();
        // The text service looks for this mutex. Somebody else having it is as good.
        Box::new(NamedMutex::create(context::EXCLUSIVE_MUTEX))
    }
    fn take_over(&self, official: &Official, target: &Path, again: bool) -> Outcome {
        let info = context::Context::installed().info;
        let program = context::installation_dir().unwrap_or_else(context::exe_dir);
        let own_schema = Some(OWN_SCHEMA).filter(|id| program.join("data").join(format!("{id}.schema.yaml")).is_file());
        migrate::Job { official, target, again, info, own_schema, pause: &pause_official, log: Arc::new(log) }.run()
    }
    fn log(&self, line: &str) {
        log(line);
    }
    fn print(&self, text: &str) {
        thread_local!(static ATTACHED: Cell<bool> = const { Cell::new(false) });
        unsafe {
            // A windowed program has no console, but may borrow the one it was started from.
            let out = GetStdHandle(STD_OUTPUT_HANDLE).unwrap_or_default();
            if out.is_invalid() && !ATTACHED.replace(true) && AttachConsole(ATTACH_PARENT_PROCESS).is_ok() {
                let access = GENERIC_READ.0 | GENERIC_WRITE.0;
                let share = FILE_SHARE_READ | FILE_SHARE_WRITE;
                let flags = FILE_FLAGS_AND_ATTRIBUTES(0);
                if let Ok(console) = CreateFileW(w!("CONOUT$"), access, share, None, OPEN_EXISTING, flags, None) {
                    let _ = SetStdHandle(STD_OUTPUT_HANDLE, console);
                }
            }
        }
        let _ = std::io::stdout().write_all(text.as_bytes());
        let _ = std::io::stdout().flush();
    }
}

fn pick_folder(owner: HWND, start: &str) -> windows::core::Result<String> {
    unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        dialog.SetOptions(FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST | FOS_PICKFOLDERS)?;
        if let Ok(folder) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(start), None) {
            dialog.SetFolder(&folder)?;
        }
        dialog.Show(Some(owner))?;
        Ok(weasel_deployer::shell::path_of(&dialog.GetResult()?)?.display().to_string())
    }
}

// ---- the server of the official version ----

/// One that runs in this session, under whatever name its folder has.
struct OfficialServer {
    /// `None` when it belongs to somebody with more rights.
    process: Option<Owned<HANDLE>>,
    exe: Option<PathBuf>,
}
impl OfficialServer {
    fn is_alive(&self) -> bool {
        self.process.as_ref().is_none_or(|p| unsafe { WaitForSingleObject(**p, 0) } == WAIT_TIMEOUT)
    }
}

/// Processes of this name in the session of the user.
fn processes(name: &str) -> Vec<u32> {
    let mut found = Vec::new();
    let session = |pid| {
        let mut id = 0;
        unsafe { ProcessIdToSessionId(pid, &mut id) }.is_ok().then_some(id)
    };
    unsafe {
        let ours = session(GetCurrentProcessId());
        let Ok(list) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return found };
        let list = Owned::new(list);
        let mut p = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut next = Process32FirstW(*list, &mut p);
        while next.is_ok() {
            let exe = String::from_utf16_lossy(p.szExeFile.split(|&c| c == 0).next().unwrap_or_default());
            if exe.eq_ignore_ascii_case(name) && session(p.th32ProcessID) == ours {
                found.push(p.th32ProcessID);
            }
            next = Process32NextW(*list, &mut p);
        }
    }
    found
}
fn official_servers() -> Vec<OfficialServer> {
    let one = |id: u32| {
        let access = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE;
        let process = unsafe { OpenProcess(access, false, id).ok().map(|h| Owned::new(h)) };
        OfficialServer { exe: process.as_ref().and_then(|h| image_of(**h)), process }
    };
    processes(OFFICIAL_SERVER_EXE).into_iter().map(one).filter(OfficialServer::is_alive).collect()
}
fn image_of(process: HANDLE) -> Option<PathBuf> {
    let mut buf = vec![0u16; 32768];
    let mut len = buf.len() as u32;
    unsafe { QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).ok()? };
    Some(PathBuf::from(String::from_utf16_lossy(buf.get(..len as usize)?)))
}

/// Ends the server of the official version the way its own scripts do, so that it writes down
/// what it knows. `None` when it does not run.
pub fn pause_official(program: Option<&Path>) -> Option<Pause> {
    let running = official_servers();
    let its_own = running.iter().find_map(|s| s.exe.clone());
    if running.is_empty() {
        return None;
    }
    let installed = program.map(|p| p.join(OFFICIAL_SERVER_EXE)).filter(|exe| exe.is_file());
    let exe = its_own.clone().or(installed.clone())?;
    // the text service in every program would start it again at the next key
    let nobody_starts_it = NamedMutex::create(OFFICIAL_EXCLUSIVE_MUTEX);
    let deadline = Instant::now() + Duration::from_secs(10);
    let messenger = Desktop.start_process(installed.as_ref().unwrap_or(&exe), "/q").ok();
    let alive = || running.iter().any(OfficialServer::is_alive);
    // It has the same name and shall not be taken for a server when it is time to start one.
    let asking = || messenger.as_ref().is_some_and(|m| unsafe { WaitForSingleObject(m.0.hProcess, 0) } == WAIT_TIMEOUT);
    while (alive() || asking()) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    Some(Pause { ended: !alive(), resume: Box::new(Resume { exe, nobody_starts_it }) })
}

/// Starts the official server as it was running before. Also when it has ended only now: then
/// nobody else would.
struct Resume {
    exe: PathBuf,
    nobody_starts_it: Option<NamedMutex>,
}
impl Drop for Resume {
    fn drop(&mut self) {
        self.nobody_starts_it = None;
        if official_servers().is_empty() {
            let _ = Desktop.start_process(&self.exe, "");
        }
    }
}

/// Ends the settings program, which keeps its own file and the mutex to itself. One of version 0.1 may be there since the
/// computer was started, without a window that anybody could see: it was started with the wish to be hidden.
fn close_settings() {
    let running = deployers();
    for p in &running {
        let close = |window: HWND| unsafe { _ = PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        windows_of(p.id).into_iter().for_each(close);
    }
    // one without any window is building files, and that takes a while
    let began = Instant::now();
    for p in running {
        let limit = if p.has_window { 3 } else { 60 };
        while p.is_alive() && began.elapsed() < Duration::from_secs(limit) {
            std::thread::sleep(Duration::from_millis(20));
        }
        if p.is_alive() {
            log("the settings program did not end by itself");
            unsafe {
                let _ = TerminateProcess(*p.handle, 1);
                WaitForSingleObject(*p.handle, 5000);
            }
        }
    }
}
struct RunningDeployer {
    id: u32,
    handle: Owned<HANDLE>,
    has_window: bool,
}
impl RunningDeployer {
    fn is_alive(&self) -> bool {
        unsafe { WaitForSingleObject(*self.handle, 0) == WAIT_TIMEOUT }
    }
}
/// Our own, going by the folder; the official one has another name.
fn deployers() -> Vec<RunningDeployer> {
    let Some(folder) = context::installation_dir() else { return Vec::new() };
    let exe = folder.join(DEPLOYER_EXE);
    let same = |p: &PathBuf| p.to_string_lossy().eq_ignore_ascii_case(&exe.to_string_lossy());
    let one = |id: u32| {
        let access = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE | PROCESS_TERMINATE;
        let handle = unsafe { Owned::new(OpenProcess(access, false, id).ok()?) };
        image_of(*handle).filter(same)?;
        Some(RunningDeployer { id, handle, has_window: !windows_of(id).is_empty() })
    };
    processes(DEPLOYER_EXE).into_iter().filter_map(one).collect()
}
fn windows_of(process: u32) -> Vec<HWND> {
    unsafe extern "system" fn found(window: HWND, to: LPARAM) -> BOOL {
        unsafe {
            let (process, all) = &mut *(to.0 as *mut (u32, Vec<HWND>));
            let mut owner = 0;
            GetWindowThreadProcessId(window, Some(&mut owner));
            // those of the input method and the like are there without the program knowing
            let mut name = [0u16; 64];
            let n = GetClassNameW(window, &mut name) as usize;
            let name = String::from_utf16_lossy(&name[..n]);
            if owner == *process && (name == "#32770" || name == context::WINDOW) {
                all.push(window);
            }
            true.into()
        }
    }
    let mut to = (process, Vec::new());
    let _ = unsafe { EnumWindows(Some(found), LPARAM(&raw mut to as isize)) };
    to.1
}

/// "Please wait", in a thread of its own because everything else here blocks. It also keeps this program in the foreground, so
/// that the windows that follow do not open behind others.
pub struct BusyWindow {
    over: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl BusyWindow {
    pub fn open(text: &str) -> BusyWindow {
        let over = Arc::new(AtomicBool::new(false));
        let mut scene = Waiting { text: text.to_string(), over: over.clone() };
        let lang = unsafe { GetThreadUILanguage() };
        // a new thread would open its windows on the desktop the program was started on
        let desktop = unsafe { GetThreadDesktop(GetCurrentThreadId()) }.map(|d| d.0 as isize);
        let thread = std::thread::spawn(move || {
            let Ok(desktop) = desktop else { return };
            if unsafe { SetThreadDesktop(HDESK(desktop as *mut _)) }.is_err() {
                return;
            }
            weasel_deployer::windows_setup::prepare_thread(lang);
            let title = DISPLAY_NAME.get(UiLang::from_langid(lang));
            weasel_ui::kit::run(&mut scene, weasel_ui::kit::Frame::Window, "WeaselRsWait", title, "zh-cn");
        });
        BusyWindow { over, thread: Some(thread) }
    }
}
impl Drop for BusyWindow {
    fn drop(&mut self) {
        self.over.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// For errors before there is anything else.
pub fn no_layout(lang: UiLang) {
    message_box(None, "SHGetKnownFolderPath", text::INSTALL_FAILED.get(lang), Icon::Error);
}
