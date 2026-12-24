// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! 安装选项: input language and user folder. Port of InstallOptionsDlg.cpp.
use crate::product::*;
use crate::setup::{Answer, Choice, Chosen, Removed};
use crate::text;
use std::cell::{Cell, RefCell};
use weasel_deployer::dialog::*;
use weasel_deployer::text::ui_lang;
use weasel_style::UiLang;
use windows::Win32::Foundation::*;
use windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const PROFILE: u16 = 1001;
pub const REMOVE: u16 = 1002;
pub const DEFAULT_LOCATION: u16 = 1003;
pub const CUSTOM_LOCATION: u16 = 1004;
pub const FOLDER: u16 = 1005;
pub const SELECT: u16 = 1006;

pub fn template(lang: UiLang) -> Template {
    // the wider button leaves room for the English "Modify Folder"
    Template::new(text::CAPTION.get(lang), lang, 235, 138)
        .group_box(text::LANGUAGE.get(lang), [7, 7, 221, 42])
        .drop_down(PROFILE, [17, 23, 201, 120])
        .group_box(text::USER_FOLDER.get(lang), [7, 50, 221, 57])
        .radio(text::DEFAULT_LOCATION.get(lang), DEFAULT_LOCATION, [17, 67, 72, 10], true)
        .radio(text::CUSTOM_LOCATION.get(lang), CUSTOM_LOCATION, [93, 67, 72, 10], false)
        .edit(FOLDER, [17, 85, 145, 12])
        .button(text::SELECT.get(lang), SELECT, [168, 84, 50, 14])
        .default_button(text::INSTALL.get(lang), OK_BUTTON, [17, 115, 60, 14])
        .button(text::REMOVE.get(lang), REMOVE, [168, 115, 50, 14])
}

pub struct OptionsDialog<'a> {
    initial: Choice,
    modify: Cell<bool>,
    remove: &'a dyn Fn() -> Removed,
    /// Asks for a folder, starting at the one given.
    pick_folder: &'a dyn Fn(HWND, &str) -> Option<String>,
    chosen: RefCell<Option<Chosen>>,
}

pub fn show(
    initial: Choice,
    remove: &dyn Fn() -> Removed,
    pick_folder: &dyn Fn(HWND, &str) -> Option<String>,
) -> Answer {
    let dialog = OptionsDialog::new(initial, remove, pick_folder);
    modal(None, &template(ui_lang()), &dialog);
    dialog.answer()
}

impl<'a> OptionsDialog<'a> {
    pub fn new(
        initial: Choice,
        remove: &'a dyn Fn() -> Removed,
        pick_folder: &'a dyn Fn(HWND, &str) -> Option<String>,
    ) -> Self {
        let modify = Cell::new(initial.modify);
        OptionsDialog { initial, modify, remove, pick_folder, chosen: RefCell::new(None) }
    }
    pub fn answer(self) -> Answer {
        self.chosen.into_inner().map_or(Answer::Cancel, Answer::Ok)
    }

    /// Changing the language of an installed version means installing it again.
    fn show_mode(&self, dlg: HWND, can_remove: bool) {
        let label = if self.modify.get() { text::MODIFY } else { text::INSTALL };
        set_text(dlg, OK_BUTTON, label.get(ui_lang()));
        enable(dlg, PROFILE, !self.modify.get());
        enable(dlg, REMOVE, can_remove);
    }
    fn use_custom_folder(&self, dlg: HWND, on: bool) {
        enable(dlg, FOLDER, on);
        enable(dlg, SELECT, on);
        if !on {
            set_text(dlg, FOLDER, "");
        }
    }
}

impl Dialog for OptionsDialog<'_> {
    fn init(&self, dlg: HWND) {
        for profile in PROFILES {
            send_text(dlg, PROFILE, CB_ADDSTRING, 0, profile.label.get(ui_lang()));
        }
        fit_drop_down(dlg, PROFILE);
        set_combo_sel(dlg, PROFILE, PROFILES.iter().position(|p| p.value == self.initial.profile.value));
        let custom = !self.initial.user_dir.is_empty();
        set_checked(dlg, if custom { CUSTOM_LOCATION } else { DEFAULT_LOCATION }, true);
        self.use_custom_folder(dlg, custom);
        set_text(dlg, FOLDER, &self.initial.user_dir);
        self.show_mode(dlg, self.initial.can_remove);
    }

    fn command(&self, dlg: HWND, id: u16, code: u32) {
        match (id, code) {
            (OK_BUTTON, _) => {
                let profile = combo_sel(dlg, PROFILE).and_then(|i| PROFILES.get(i)).unwrap_or(&PROFILES[0]);
                let user_dir = if checked(dlg, CUSTOM_LOCATION) { get_text(dlg, FOLDER) } else { String::new() };
                self.chosen.replace(Some(Chosen { profile, user_dir }));
                end(dlg, OK_BUTTON);
            }
            (REMOVE, BN_CLICKED) => {
                // no second click while this one works
                let _ = unsafe { EnableWindow(dlg, false) };
                let removed = (self.remove)();
                let _ = unsafe { EnableWindow(dlg, true) };
                match removed {
                    Removed::No => {}
                    Removed::MayInstall => {
                        self.modify.set(false);
                        self.show_mode(dlg, false);
                    }
                    Removed::Finished => end(dlg, CANCEL_BUTTON),
                }
            }
            (DEFAULT_LOCATION, BN_CLICKED) => self.use_custom_folder(dlg, false),
            // choosing the second radio button asks for the folder at once
            (CUSTOM_LOCATION | SELECT, BN_CLICKED) => {
                if let Some(folder) = (self.pick_folder)(dlg, &get_text(dlg, FOLDER)) {
                    set_text(dlg, FOLDER, &folder);
                }
                self.use_custom_folder(dlg, true);
                let next = WPARAM(item(dlg, OK_BUTTON).0 as usize);
                unsafe { SendMessageW(dlg, WM_NEXTDLGCTL, Some(next), Some(LPARAM(1))) };
            }
            _ => {}
        }
    }

    fn message(&self, dlg: HWND, msg: u32, _wp: WPARAM, _lp: LPARAM) -> Option<isize> {
        (msg == WM_CLOSE).then(|| {
            end(dlg, CANCEL_BUTTON);
            0
        })
    }
}
