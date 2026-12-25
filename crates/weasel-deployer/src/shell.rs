// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! What Windows itself asks and shows: choosing files and folders, opening a page or a folder.
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::*;
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::*;

/// Any number of files; none if the user changes his mind.
pub fn choose_files(owner: HWND, filters: &[(String, &str)]) -> Vec<PathBuf> {
    let filters: Vec<(HSTRING, HSTRING)> = filters.iter().map(|(n, p)| (n.as_str().into(), (*p).into())).collect();
    let spec = |(n, p): &(HSTRING, HSTRING)| COMDLG_FILTERSPEC { pszName: PCWSTR(n.as_ptr()), pszSpec: PCWSTR(p.as_ptr()) };
    let specs: Vec<COMDLG_FILTERSPEC> = filters.iter().map(spec).collect();
    let ask = || -> Result<Vec<PathBuf>> {
        unsafe {
            let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
            dialog.SetOptions(dialog.GetOptions()? | FOS_ALLOWMULTISELECT | FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST)?;
            dialog.SetFileTypes(&specs)?;
            dialog.Show(Some(owner))?;
            let all = dialog.GetResults()?;
            (0..all.GetCount()?).map(|i| path_of(&all.GetItemAt(i)?)).collect()
        }
    };
    ask().unwrap_or_default()
}

pub fn choose_folder(owner: HWND) -> Option<PathBuf> {
    let ask = || -> Result<PathBuf> {
        unsafe {
            let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
            dialog.SetOptions(dialog.GetOptions()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM)?;
            dialog.Show(Some(owner))?;
            path_of(&dialog.GetResult()?)
        }
    };
    ask().ok()
}

pub fn path_of(shell_item: &IShellItem) -> Result<PathBuf> {
    unsafe {
        let name = shell_item.GetDisplayName(SIGDN_FILESYSPATH)?;
        let path = PathBuf::from(name.to_string().unwrap_or_default());
        CoTaskMemFree(Some(name.0 as *const _));
        Ok(path)
    }
}

/// A page in the browser, or a folder in Explorer.
pub fn open(target: &str) {
    unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(target), None, None, SW_SHOWNORMAL) };
}

/// Into the recycle bin, if the drive has one, so that the user can take it back.
pub fn recycle(file: &Path) -> bool {
    // the list of files ends with two zeros
    let from: Vec<u16> = file.as_os_str().to_string_lossy().encode_utf16().chain([0, 0]).collect();
    let mut what = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: PCWSTR(from.as_ptr()),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI).0 as u16,
        ..Default::default()
    };
    unsafe { SHFileOperationW(&mut what) == 0 && !what.fAnyOperationsAborted.as_bool() && !file.exists() }
}
