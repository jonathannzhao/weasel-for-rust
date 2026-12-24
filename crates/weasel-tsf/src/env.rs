// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Everything the text service does outside the document it types into. It is one trait
//! because these actions reach beyond the process: a test must not start servers, open
//! folders or inject keys into whatever the user happens to be working with.
use crate::ids::*;
use crate::ui::CandidateUi;
use std::path::{Path, PathBuf};
use std::time::Duration;
use windows::Win32::Foundation::*;
use windows::Win32::Security::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::Environment::ExpandEnvironmentStringsW;
use windows::Win32::System::LibraryLoader::GetModuleFileNameW;
use windows::Win32::System::Registry::*;
use windows::Win32::System::SystemServices::SECURITY_MANDATORY_MEDIUM_RID;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

pub trait Environment {
    fn pipe_name(&self) -> String;
    /// Lower-case file name of the application, which selects its `app_options`.
    fn client_app(&self) -> String;
    fn make_ui(&self) -> Box<dyn CandidateUi>;
    /// The user wants the system's open/close switch to turn the input method off entirely
    /// instead of toggling between Chinese and ASCII.
    fn toggles_on_open_close(&self) -> bool;
    /// Starts the server in the background if that makes sense at all. Returns at once.
    fn launch_server(&self);
    /// Injects key presses (`true` = release) into the focused window.
    fn press_keys(&self, keys: &[(VIRTUAL_KEY, bool)]);
    /// Opens a folder or a web page the way a double click would.
    fn open(&self, target: &str);
    fn install_dir(&self) -> Option<PathBuf>;
    fn user_dir(&self) -> PathBuf;
    /// Tells the user about a problem with something he asked for in the menu.
    fn complain(&self, message: &str);
    /// Without key events a text service is of no use, so activation fails if the framework does
    /// not take our key sink. It takes none from a service that a test has activated.
    fn can_do_without_key_sink(&self) -> bool {
        false
    }
    /// A program whose text takes longer to read than this is asked for it less often. A test must
    /// not depend on how busy the machine is.
    fn patience(&self) -> Duration {
        Duration::from_millis(2)
    }
}

/// The real thing.
pub struct System;

impl Environment for System {
    fn pipe_name(&self) -> String {
        weasel_ipc::pipe_name()
    }

    fn client_app(&self) -> String {
        let mut buf = vec![0u16; 1024];
        let n = unsafe { GetModuleFileNameW(None, &mut buf) } as usize;
        let path = String::from_utf16_lossy(&buf[..n.min(buf.len())]);
        path.rsplit(['\\', '/']).next().unwrap_or_default().to_lowercase()
    }

    fn make_ui(&self) -> Box<dyn CandidateUi> {
        #[cfg(feature = "ui")]
        return Box::new(weasel_ui::Ui::new(false));
        #[cfg(not(feature = "ui"))]
        return Box::new(crate::ui::NullUi::default());
    }

    fn toggles_on_open_close(&self) -> bool {
        read_string(HKEY_CURRENT_USER, "ToggleImeOnOpenClose", RRF_RT_REG_SZ).as_deref() == Some("yes")
    }

    fn launch_server(&self) {
        let Some(dir) = self.install_dir() else { return };
        let exe = read_machine(REG_SERVER).unwrap_or_else(|| SERVER_EXE.into());
        if !may_start_programs() || deployer_running() || process_running(&exe) {
            return;
        }
        // The module is pinned (see `dll.rs`), so the code cannot vanish under the thread.
        let _ = std::thread::Builder::new().name("weasel-start-server".into()).spawn(move || unsafe {
            let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
            ShellExecuteW(None, w!("open"), &hstring(&dir.join(exe)), None, &hstring(&dir), SW_HIDE);
            if com.is_ok() {
                CoUninitialize();
            }
        });
    }

    fn press_keys(&self, keys: &[(VIRTUAL_KEY, bool)]) {
        let inputs: Vec<INPUT> = keys
            .iter()
            .map(|&(vk, up)| INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: vk,
                        dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) },
                        ..Default::default()
                    },
                },
            })
            .collect();
        unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
    }

    fn open(&self, target: &str) {
        unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(target), None, None, SW_SHOWNORMAL) };
    }

    fn install_dir(&self) -> Option<PathBuf> {
        read_machine(REG_ROOT).filter(|s| !s.is_empty()).map(PathBuf::from)
    }

    fn user_dir(&self) -> PathBuf {
        match read_string(HKEY_CURRENT_USER, "RimeUserDir", RRF_RT_REG_SZ).filter(|s| !s.is_empty()) {
            Some(dir) => PathBuf::from(dir),
            None => PathBuf::from(expand(DEFAULT_USER_DIR)),
        }
    }

    fn complain(&self, message: &str) {
        unsafe { MessageBoxW(None, &HSTRING::from(message), &HSTRING::from(DESCRIPTION), MB_ICONERROR | MB_OK) };
    }
}

fn hstring(p: &Path) -> HSTRING {
    HSTRING::from(p)
}

/// The installation is described in the 64-bit half of the registry; a 32-bit-only setup
/// would have written the other one.
fn read_machine(name: &str) -> Option<String> {
    [RRF_SUBKEY_WOW6464KEY, RRF_SUBKEY_WOW6432KEY]
        .into_iter()
        .find_map(|view| read_string(HKEY_LOCAL_MACHINE, name, RRF_RT_REG_SZ | view))
}

fn read_string(root: HKEY, name: &str, flags: REG_ROUTINE_FLAGS) -> Option<String> {
    let mut buf = vec![0u16; 1024];
    let mut size = (buf.len() * 2) as u32;
    let r = unsafe {
        RegGetValueW(
            root,
            &HSTRING::from(REG_KEY),
            &HSTRING::from(name),
            flags,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    r.is_ok().then(|| {
        buf.truncate(size as usize / 2);
        while buf.last() == Some(&0) {
            buf.pop();
        }
        String::from_utf16_lossy(&buf)
    })
}

/// Expands `%NAME%`.
pub fn expand(s: &str) -> String {
    let mut buf = vec![0u16; 1024];
    let n = unsafe { ExpandEnvironmentStringsW(&HSTRING::from(s), Some(&mut buf)) } as usize;
    if n == 0 || n > buf.len() { s.to_string() } else { String::from_utf16_lossy(&buf[..n - 1]) }
}

/// The user's choice of language for menus: "chs", "cht" or "eng", if any.
pub fn chosen_language() -> Option<String> {
    read_string(HKEY_CURRENT_USER, "Language", RRF_RT_REG_SZ)
}

/// A server started by a sandboxed program would sit in its sandbox, and one started on the
/// logon screen would run as SYSTEM. Neither may happen.
fn may_start_programs() -> bool {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let query = |class, buf: &mut [u64; 32]| {
            let mut n = 0;
            GetTokenInformation(token, class, Some(buf.as_mut_ptr().cast()), size_of_val(buf) as u32, &mut n).is_ok()
        };
        let mut buf = [0u64; 32];
        let contained = !query(TokenIsAppContainer, &mut buf) || buf[0] as u32 != 0;
        let system = !query(TokenUser, &mut buf) || {
            let user = &*buf.as_ptr().cast::<TOKEN_USER>();
            IsWellKnownSid(user.User.Sid, WinLocalSystemSid).as_bool()
        };
        let low = !query(TokenIntegrityLevel, &mut buf) || {
            let sid = (*buf.as_ptr().cast::<TOKEN_MANDATORY_LABEL>()).Label.Sid;
            let last = (*GetSidSubAuthorityCount(sid)).saturating_sub(1) as u32;
            *GetSidSubAuthority(sid, last) < SECURITY_MANDATORY_MEDIUM_RID as u32
        };
        let _ = CloseHandle(token);
        !contained && !system && !low
    }
}

fn deployer_running() -> bool {
    match unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, &HSTRING::from(DEPLOYER_MUTEX)) } {
        Ok(h) => {
            let _ = unsafe { CloseHandle(h) };
            true
        }
        // it exists but belongs to an elevated process
        Err(e) => e.code() == HRESULT::from(ERROR_ACCESS_DENIED),
    }
}

fn process_running(exe: &str) -> bool {
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return false };
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snapshot, &mut entry).is_ok();
        let mut found = false;
        while more && !found {
            let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
            found = String::from_utf16_lossy(&entry.szExeFile[..len]).eq_ignore_ascii_case(exe);
            more = Process32NextW(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
        found
    }
}
