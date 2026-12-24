// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! 用户词典管理: moving user dictionaries between machines and to text files. Port of
//! DictManagementDialog.cpp.
use crate::dialog::*;
use crate::levers::Levers;
use crate::text::{self, ui_lang};
use std::cell::RefCell;
use weasel_style::{Label, UiLang};
use windows::Win32::Foundation::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const USER_DICT_LIST: u16 = 1007;
pub const BACKUP: u16 = 1008;
pub const RESTORE: u16 = 1009;
pub const EXPORT: u16 = 1010;
pub const IMPORT: u16 = 1011;

pub fn template(lang: UiLang) -> Template {
    let caption = text::DICT_CAPTION.get(lang);
    if lang == UiLang::English {
        return Template::new(caption, lang, 417, 245)
            .label(text::DICT_LIST.en, STATIC, [7, 7, 108, 10])
            .list_box(USER_DICT_LIST, [7, 23, 108, 214], LBS_SORT)
            .label(text::DICT_SNAPSHOT_HELP.en, STATIC, [128, 23, 281, 28])
            .label(text::DICT_BACKUP_HELP.en, STATIC, [128, 55, 281, 18])
            .label(text::DICT_RESTORE_HELP.en, STATIC, [128, 75, 281, 26])
            .button(text::BACKUP.en, BACKUP, [128, 105, 84, 16])
            .button(text::RESTORE.en, RESTORE, [280, 105, 84, 16])
            .label(text::DICT_TABLE_HELP.en, STATIC, [128, 136, 281, 36])
            .label(text::DICT_IMPORT_HELP.en, STATIC, [128, 176, 281, 36])
            .button(text::EXPORT.en, EXPORT, [128, 220, 84, 16])
            .button(text::IMPORT.en, IMPORT, [280, 220, 84, 16]);
    }
    Template::new(caption, lang, 316, 185)
        .label(text::DICT_LIST.get(lang), STATIC, [7, 7, 108, 10])
        .list_box(USER_DICT_LIST, [7, 23, 108, 155], LBS_SORT)
        .label(text::DICT_SNAPSHOT_HELP.get(lang), STATIC, [128, 23, 181, 45])
        .button(text::BACKUP.get(lang), BACKUP, [128, 73, 84, 14])
        .button(text::RESTORE.get(lang), RESTORE, [225, 73, 84, 14])
        .label(text::DICT_TABLE_HELP.get(lang), STATIC, [128, 98, 181, 46])
        .button(text::EXPORT.get(lang), EXPORT, [128, 148, 84, 14])
        .button(text::IMPORT.get(lang), IMPORT, [225, 148, 84, 14])
}

pub struct DictDialog<'a> {
    levers: &'a RefCell<dyn Levers + 'a>,
    shell: &'a dyn Shell,
}

pub fn show(levers: &RefCell<dyn Levers + '_>, shell: &dyn Shell) -> isize {
    modal(None, &template(ui_lang()), &DictDialog::new(levers, shell))
}

impl<'a> DictDialog<'a> {
    pub fn new(levers: &'a RefCell<dyn Levers + 'a>, shell: &'a dyn Shell) -> Self {
        DictDialog { levers, shell }
    }

    fn tell(&self, dlg: HWND, text: Label, caption: Label, icon: Icon) {
        let lang = ui_lang();
        self.shell.message(dlg, text.get(lang), caption.get(lang), icon);
    }

    fn selected(&self, dlg: HWND, if_none: Label) -> Option<String> {
        let name = list_sel(dlg, USER_DICT_LIST).and_then(|i| list_text(dlg, USER_DICT_LIST, i));
        if name.is_none() {
            self.tell(dlg, if_none, text::SAD, Icon::Information);
        }
        name
    }

    fn backup(&self, dlg: HWND) {
        let Some(dict) = self.selected(dlg, text::SEL_EXPORT_DICT_NAME) else { return };
        let dir = self.levers.borrow().user_data_sync_dir();
        // only the last folder is created: a missing parent means the synchronized drive is gone
        if !dir.exists()
            && let Err(e) = std::fs::create_dir(&dir)
            && e.raw_os_error() == Some(ERROR_PATH_NOT_FOUND.0 as i32)
        {
            return self.tell(dlg, text::ERR_EXPORT_SYNC_UV, text::SAD, Icon::Error);
        }
        let done = self.levers.borrow_mut().backup_user_dict(&dict);
        let file = dir.join(format!("{dict}.userdb.txt"));
        if !done {
            self.tell(dlg, text::ERR_EXPORT_UNKNOWN, text::SAD, Icon::Error);
        } else if !file.exists() {
            self.tell(dlg, text::ERR_EXPORT_SNAP_LOST, text::SAD, Icon::Error);
        } else {
            self.shell.reveal(&file);
        }
    }

    fn restore(&self, dlg: HWND) {
        let lang = ui_lang();
        let filters = [
            (format!("{} (*.userdb.txt)", text::DICT_SNAPSHOT.get(lang)), "*.userdb.txt"),
            (format!("{} (*.userdb.kct.snapshot)", text::KCSS_DICT_SNAPSHOT.get(lang)), "*.userdb.kct.snapshot"),
            (text::ALL_FILES.get(lang).to_string(), "*.*"),
        ];
        let Some(file) = self.shell.open_file(dlg, text::OPEN.get(lang), &filters, "", "snapshot") else { return };
        let done = self.levers.borrow_mut().restore_user_dict(&file);
        if done {
            self.tell(dlg, text::ERR_SUCCESS, text::HAPPY, Icon::Information);
        } else {
            self.tell(dlg, text::ERR_UNKNOWN, text::SAD, Icon::Error);
        }
    }

    fn table_filters(lang: UiLang) -> [(String, &'static str); 2] {
        [
            (format!("{} (*.txt)", text::TXT_FILES.get(lang)), "*.txt"),
            (text::ALL_FILES.get(lang).to_string(), "*.*"),
        ]
    }

    fn report(&self, dlg: HWND, what: Label, count: usize) {
        let lang = ui_lang();
        let report = format!("{} {count} {}", what.get(lang), text::RECORD_COUNT.get(lang));
        self.shell.message(dlg, &report, text::HAPPY.get(lang), Icon::Information);
    }

    fn export(&self, dlg: HWND) {
        let lang = ui_lang();
        let Some(dict) = self.selected(dlg, text::SEL_EXPORT_DICT_NAME) else { return };
        let name = format!("{dict}_export.txt");
        let Some(file) =
            self.shell.save_file(dlg, text::SAVE_AS.get(lang), &Self::table_filters(lang), &name, "txt")
        else {
            return;
        };
        let count = self.levers.borrow_mut().export_user_dict(&dict, &file);
        match count {
            None => self.tell(dlg, text::ERR_UNKNOWN, text::SAD, Icon::Error),
            Some(_) if !file.exists() => self.tell(dlg, text::ERR_EXPORT_FILE_LOST, text::SAD, Icon::Error),
            Some(n) => {
                self.report(dlg, text::EXPORTED, n);
                self.shell.reveal(&file);
            }
        }
    }

    fn import(&self, dlg: HWND) {
        let lang = ui_lang();
        let Some(dict) = self.selected(dlg, text::SEL_IMPORT_DICT_NAME) else { return };
        let name = format!("{dict}_export.txt");
        let Some(file) = self.shell.open_file(dlg, text::OPEN.get(lang), &Self::table_filters(lang), &name, "txt")
        else {
            return;
        };
        let count = self.levers.borrow_mut().import_user_dict(&dict, &file);
        match count {
            None => self.tell(dlg, text::ERR_UNKNOWN, text::SAD, Icon::Error),
            Some(n) => self.report(dlg, text::IMPORTED, n),
        }
    }

    fn enable_buttons(&self, dlg: HWND) {
        let any = list_sel(dlg, USER_DICT_LIST).is_some();
        for id in [BACKUP, EXPORT, IMPORT] {
            enable(dlg, id, any);
        }
    }
}

impl Dialog for DictDialog<'_> {
    fn init(&self, dlg: HWND) {
        let dicts = self.levers.borrow_mut().user_dict_list();
        for d in &dicts {
            send_text(dlg, USER_DICT_LIST, LB_ADDSTRING, 0, d);
        }
        set_list_sel(dlg, USER_DICT_LIST, None);
        self.enable_buttons(dlg);
    }

    fn command(&self, dlg: HWND, id: u16, code: u32) {
        match id {
            USER_DICT_LIST if code == LBN_SELCHANGE => self.enable_buttons(dlg),
            BACKUP => self.backup(dlg),
            RESTORE => self.restore(dlg),
            EXPORT => self.export(dlg),
            IMPORT => self.import(dlg),
            _ => {}
        }
    }

    fn message(&self, dlg: HWND, msg: u32, _: WPARAM, _: LPARAM) -> Option<isize> {
        if msg == WM_CLOSE {
            end(dlg, CANCEL_BUTTON);
            return Some(0);
        }
        None
    }
}
