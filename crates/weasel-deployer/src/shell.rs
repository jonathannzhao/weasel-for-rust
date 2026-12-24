// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The real answers to what dialogs ask: message boxes, file dialogs, Explorer.
use crate::dialog::{Icon, Shell, message_box};
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::*;
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::*;
use windows::core::*;

pub struct WindowsShell;

impl Shell for WindowsShell {
    fn message(&self, owner: HWND, text: &str, caption: &str, icon: Icon) {
        message_box(Some(owner), text, caption, icon);
    }
    fn open_file(&self, owner: HWND, title: &str, filters: &[(String, &str)], name: &str, ext: &str)
    -> Option<PathBuf> {
        file_dialog(&FileOpenDialog, owner, title, filters, name, ext).ok()
    }
    fn save_file(&self, owner: HWND, title: &str, filters: &[(String, &str)], name: &str, ext: &str)
    -> Option<PathBuf> {
        file_dialog(&FileSaveDialog, owner, title, filters, name, ext).ok()
    }
    fn open_files(&self, owner: HWND, title: &str, filters: &[(String, &str)]) -> Vec<PathBuf> {
        open_files(owner, title, filters).unwrap_or_default()
    }
    fn recycle(&self, file: &Path) -> bool {
        recycle(file)
    }
    fn reveal(&self, file: &Path) {
        let _ = reveal(file);
    }
}

/// An error also when the user cancels.
fn file_dialog(
    class: &GUID,
    owner: HWND,
    title: &str,
    filters: &[(String, &str)],
    name: &str,
    ext: &str,
) -> Result<PathBuf> {
    let filters: Vec<(HSTRING, HSTRING)> = filters.iter().map(|(n, p)| (n.as_str().into(), (*p).into())).collect();
    let spec =
        |(n, p): &(HSTRING, HSTRING)| COMDLG_FILTERSPEC { pszName: PCWSTR(n.as_ptr()), pszSpec: PCWSTR(p.as_ptr()) };
    let specs: Vec<COMDLG_FILTERSPEC> = filters.iter().map(spec).collect();
    unsafe {
        let dialog: IFileDialog = CoCreateInstance(class, None, CLSCTX_INPROC_SERVER)?;
        dialog.SetFileTypes(&specs)?;
        dialog.SetTitle(&HSTRING::from(title))?;
        if !name.is_empty() {
            dialog.SetFileName(&HSTRING::from(name))?;
        }
        dialog.SetDefaultExtension(&HSTRING::from(ext))?;
        dialog.Show(Some(owner))?;
        path_of(&dialog.GetResult()?)
    }
}

/// An error also when the user cancels.
fn open_files(owner: HWND, title: &str, filters: &[(String, &str)]) -> Result<Vec<PathBuf>> {
    let filters: Vec<(HSTRING, HSTRING)> = filters.iter().map(|(n, p)| (n.as_str().into(), (*p).into())).collect();
    let spec =
        |(n, p): &(HSTRING, HSTRING)| COMDLG_FILTERSPEC { pszName: PCWSTR(n.as_ptr()), pszSpec: PCWSTR(p.as_ptr()) };
    let specs: Vec<COMDLG_FILTERSPEC> = filters.iter().map(spec).collect();
    unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        dialog.SetOptions(dialog.GetOptions()? | FOS_ALLOWMULTISELECT | FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST)?;
        dialog.SetFileTypes(&specs)?;
        dialog.SetTitle(&HSTRING::from(title))?;
        dialog.Show(Some(owner))?;
        let all = dialog.GetResults()?;
        (0..all.GetCount()?).map(|i| path_of(&all.GetItemAt(i)?)).collect()
    }
}

/// Into the recycle bin, if the drive has one.
fn recycle(file: &Path) -> bool {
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

pub fn path_of(shell_item: &IShellItem) -> Result<PathBuf> {
    unsafe {
        let name = shell_item.GetDisplayName(SIGDN_FILESYSPATH)?;
        let path = PathBuf::from(name.to_string().unwrap_or_default());
        CoTaskMemFree(Some(name.0 as *const _));
        Ok(path)
    }
}

/// Opens the folder with the file selected.
fn reveal(file: &Path) -> Result<()> {
    unsafe {
        let item = ILCreateFromPathW(&HSTRING::from(file.as_os_str()));
        if item.is_null() {
            return Err(Error::from_thread());
        }
        // without a list of children, the item itself is the one to select
        let r = SHOpenFolderAndSelectItems(item, None, 0);
        ILFree(Some(item));
        r
    }
}
