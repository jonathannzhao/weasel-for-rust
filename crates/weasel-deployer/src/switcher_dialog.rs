// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! 方案选单设定: which schemas the switcher offers. Port of SwitcherSettingsDialog.cpp.
use crate::context::installation_dir;
use crate::dialog::*;
use crate::levers::SwitcherSettings;
use crate::text::{self, ui_lang};
use std::cell::{Cell, RefCell};
use std::path::Path;
use weasel_style::UiLang;
use windows::Win32::Foundation::*;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

pub const SCHEMA_LIST: u16 = 1000;
pub const SCHEMA_DESCRIPTION: u16 = 1001;
pub const GET_SCHEMATA: u16 = 1002;
pub const HOTKEYS: u16 = 1003;

pub fn template(lang: UiLang) -> Template {
    let t = Template::new(text::SWITCHER_CAPTION.get(lang), lang, 316, 190);
    // the English layout has a wider list and its button on the right
    let (list, details, ok) = match lang {
        UiLang::English => (136, 148, 255),
        _ => (126, 144, 133),
    };
    t.label(text::SWITCHER_PROMPT.get(lang), STATIC, [7, 7, 180, 10])
        .check_list(SCHEMA_LIST, [7, 21, list, 103])
        .label(text::SWITCHER_DETAILS.get(lang), SCHEMA_DESCRIPTION, [details, 21, 316 - 7 - details, 103])
        .label(text::SWITCHER_HOTKEYS.get(lang), STATIC, [7, 132, 302, 10])
        .disabled_edit(HOTKEYS, [7, 147, 302, 12])
        .button(text::GET_SCHEMATA.get(lang), GET_SCHEMATA, [7, 169, 100, 14])
        .default_button(text::OK_MARK.get(lang), OK_BUTTON, [ok, 169, 53, 14])
}

pub struct SwitcherDialog<'a> {
    settings: &'a RefCell<SwitcherSettings>,
    shell: &'a dyn Shell,
    /// Schema ids by row.
    rows: RefCell<Vec<String>>,
    loaded: Cell<bool>,
    modified: Cell<bool>,
}

pub fn show(settings: &RefCell<SwitcherSettings>, shell: &dyn Shell) -> isize {
    modal(None, &template(ui_lang()), &SwitcherDialog::new(settings, shell))
}

impl<'a> SwitcherDialog<'a> {
    pub fn new(settings: &'a RefCell<SwitcherSettings>, shell: &'a dyn Shell) -> Self {
        SwitcherDialog {
            settings,
            shell,
            rows: RefCell::default(),
            loaded: Cell::new(false),
            modified: Cell::new(false),
        }
    }

    fn populate(&self, dlg: HWND) {
        self.loaded.set(false);
        let (rows, hotkeys): (Vec<(String, String, bool)>, String) = {
            let settings = self.settings.borrow();
            let rows = settings.ordered();
            let rows = rows.iter().map(|(s, on)| (s.schema_id.clone(), s.name.clone(), *on)).collect();
            (rows, settings.hotkeys.clone())
        };
        send(dlg, SCHEMA_LIST, LVM_DELETEALLITEMS, 0, 0);
        *self.rows.borrow_mut() = rows.iter().map(|r| r.0.clone()).collect();
        for (i, (_, name, on)) in rows.iter().enumerate() {
            let mut name: Vec<u16> = name.encode_utf16().chain([0]).collect();
            let item = LVITEMW {
                mask: LVIF_TEXT,
                iItem: i as i32,
                pszText: PWSTR(name.as_mut_ptr()),
                ..Default::default()
            };
            send(dlg, SCHEMA_LIST, LVM_INSERTITEMW, 0, &item as *const LVITEMW as isize);
            set_row_checked(dlg, i, *on);
        }
        set_text(dlg, HOTKEYS, &hotkeys);
        self.loaded.set(true);
        self.modified.set(false);
    }

    fn show_details(&self, dlg: HWND, row: usize) {
        let details = {
            let rows = self.rows.borrow();
            let settings = self.settings.borrow();
            let Some(schema) =
                rows.get(row).and_then(|id| settings.available.iter().find(|s| s.schema_id == *id))
            else {
                return;
            };
            let parts = [&schema.name, &schema.author, &schema.description];
            let parts: Vec<&str> = parts.iter().map(|p| p.as_str()).filter(|p| !p.is_empty()).collect();
            parts.join("\n\n")
        };
        set_text(dlg, SCHEMA_DESCRIPTION, &details);
    }

    fn get_schemata(&self, dlg: HWND) {
        let Some(root) = installation_dir() else { return };
        run_package_installer(dlg, &root);
        self.settings.borrow_mut().load();
        self.populate(dlg);
    }

    fn accept(&self, dlg: HWND) {
        let rows = self.rows.borrow().clone();
        if self.modified.get() && !rows.is_empty() {
            let selection: Vec<String> =
                rows.into_iter().enumerate().filter(|(i, _)| row_checked(dlg, *i)).map(|(_, id)| id).collect();
            if selection.is_empty() {
                let lang = ui_lang();
                let (text, caption) = (text::ERR_AT_LEAST_ONE_SEL.get(lang), text::NOT_REGULAR.get(lang));
                self.shell.message(dlg, text, caption, Icon::Warning);
                return;
            }
            self.settings.borrow_mut().select(selection);
        }
        end(dlg, OK_BUTTON);
    }

    fn fit_column(&self, dlg: HWND) {
        let mut rc = RECT::default();
        if unsafe { GetClientRect(item(dlg, SCHEMA_LIST), &mut rc) }.is_ok() {
            let width = rc.right - rc.left - scale(dlg, 20); // room for the scroll bar
            send(dlg, SCHEMA_LIST, LVM_SETCOLUMNWIDTH, 0, width as isize);
        }
    }
}

const CHECKED: u32 = 2;
const UNCHECKED: u32 = 1;
/// Check boxes are state images 1 (off) and 2 (on), stored in bits 12 to 15.
pub fn set_row_checked(dlg: HWND, row: usize, on: bool) {
    let item = LVITEMW {
        state: LIST_VIEW_ITEM_STATE_FLAGS(if on { CHECKED } else { UNCHECKED } << 12),
        stateMask: LVIS_STATEIMAGEMASK,
        ..Default::default()
    };
    send(dlg, SCHEMA_LIST, LVM_SETITEMSTATE, row, &item as *const LVITEMW as isize);
}
pub fn row_checked(dlg: HWND, row: usize) -> bool {
    let state = send(dlg, SCHEMA_LIST, LVM_GETITEMSTATE, row, LVIS_STATEIMAGEMASK.0 as isize) as u32;
    state >> 12 == CHECKED
}

impl Dialog for SwitcherDialog<'_> {
    fn init(&self, dlg: HWND) {
        let ex = LVS_EX_CHECKBOXES | LVS_EX_FULLROWSELECT;
        send(dlg, SCHEMA_LIST, LVM_SETEXTENDEDLISTVIEWSTYLE, 0, ex as isize);
        let mut title: Vec<u16> = text::SCHEMA_NAME.get(ui_lang()).encode_utf16().chain([0]).collect();
        let column = LVCOLUMNW { mask: LVCF_TEXT, pszText: PWSTR(title.as_mut_ptr()), ..Default::default() };
        send(dlg, SCHEMA_LIST, LVM_INSERTCOLUMNW, 0, &column as *const LVCOLUMNW as isize);
        self.populate(dlg);
        self.fit_column(dlg);
    }

    fn command(&self, dlg: HWND, id: u16, _code: u32) {
        match id {
            OK_BUTTON => self.accept(dlg),
            GET_SCHEMATA => self.get_schemata(dlg),
            _ => {}
        }
    }

    fn message(&self, dlg: HWND, msg: u32, _wp: WPARAM, lp: LPARAM) -> Option<isize> {
        match msg {
            WM_CLOSE => end(dlg, CANCEL_BUTTON),
            WM_RESCALED => self.fit_column(dlg),
            WM_NOTIFY => {
                let header = unsafe { &*(lp.0 as *const NMHDR) };
                if header.idFrom != SCHEMA_LIST as usize || header.code != LVN_ITEMCHANGED || !self.loaded.get() {
                    return None;
                }
                let change = unsafe { &*(lp.0 as *const NMLISTVIEW) };
                let changed = change.uNewState ^ change.uOldState;
                if changed & LVIS_STATEIMAGEMASK.0 != 0 {
                    self.modified.set(true);
                } else if changed & change.uNewState & LVIS_SELECTED.0 != 0
                    && let Ok(row) = usize::try_from(change.iItem)
                {
                    self.show_details(dlg, row);
                }
            }
            _ => return None,
        }
        Some(0)
    }
}

/// Opens the Rime package installer in a console window and waits until that is closed.
fn run_package_installer(dlg: HWND, root: &Path) {
    use std::os::windows::process::CommandExt;
    const CREATE_NEW_CONSOLE: u32 = 0x10;
    let batch = root.join("rime-install.bat");
    let mut command = std::process::Command::new("cmd.exe");
    // cmd strips the outer pair of quotes and keeps the inner one
    command.raw_arg(format!("/k \"\"{}\"\"", batch.display())).creation_flags(CREATE_NEW_CONSOLE);
    let Ok(mut child) = command.spawn() else { return };
    // The original stops handling messages while it waits; this keeps the window alive but
    // unusable, so nothing can change under the list.
    enable_window(dlg, false);
    while let Ok(None) = child.try_wait() {
        pump_messages(50);
    }
    enable_window(dlg, true);
    let _ = unsafe { SetForegroundWindow(dlg) };
}
fn enable_window(dlg: HWND, on: bool) {
    let _ = unsafe { windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow(dlg, on) };
}
fn pump_messages(wait_ms: u32) {
    unsafe {
        MsgWaitForMultipleObjects(None, false, wait_ms, QS_ALLINPUT);
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
