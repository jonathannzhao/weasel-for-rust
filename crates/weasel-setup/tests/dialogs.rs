// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Operates the real options dialog on a desktop that is never shown, and draws it into `out/`.
#[path = "../../weasel-deployer/tests/common/mod.rs"]
mod gui;
use gui::*;
use std::cell::{Cell, RefCell};
use weasel_deployer::dialog::*;
use weasel_setup::options_dialog::*;
use weasel_setup::product::find_profile;
use weasel_setup::real::{BusyDialog, busy_template};
use weasel_setup::setup::{Answer, Choice, Removed};
use weasel_setup::text;
use weasel_style::UiLang;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
use windows::Win32::UI::WindowsAndMessaging::*;

const LANGUAGES: [(u16, UiLang, &str); 3] =
    [(0x0804, UiLang::Hans, "hans"), (0x0404, UiLang::Hant, "hant"), (0x0409, UiLang::English, "en")];

fn choice(profile: &str, dir: &str, modify: bool) -> Choice {
    Choice { profile: find_profile(profile), user_dir: dir.into(), modify, can_remove: modify }
}
fn enabled(dlg: HWND, id: u16) -> bool {
    unsafe { IsWindowEnabled(item(dlg, id)).as_bool() }
}

#[test]
#[ignore = "needs windows: Wine has no display here"]
fn pictures() {
    for (id, lang, name) in LANGUAGES {
        for unscaled in [true, false] {
            let scale = if unscaled { "100" } else { "native" };
            on_hidden_desktop(id, unscaled, || {
                let (remove, pick) = (|| Removed::No, |_: HWND, _: &str| None);
                for (mode, initial) in [("install", choice("hans", "", false)), ("modify", choice("hongkong", r"D:\同步\Rime 小狼毫", true))] {
                    let dialog = OptionsDialog::new(initial, &remove, &pick);
                    with_hidden(&template(lang), &dialog, |dlg| {
                        capture(dlg).save(&format!("options_{mode}_{name}_{scale}.png"));
                    })
                    .unwrap();
                }
                let (sender, _receiver) = std::sync::mpsc::channel();
                with_hidden(&busy_template(text::INSTALLING.get(lang), lang), &BusyDialog(sender), |dlg| {
                    std::thread::sleep(std::time::Duration::from_millis(300));
                    capture(dlg).save(&format!("busy_{name}_{scale}.png"));
                })
                .unwrap();
            });
        }
    }
}

#[test]
#[ignore = "needs windows: Wine has no display here"]
fn choosing_language_and_folder() {
    on_hidden_desktop(0x0804, true, || {
        let picked = RefCell::new(Some(r"D:\rime".to_string()));
        let asked = RefCell::new(Vec::new());
        let pick = |_: HWND, start: &str| {
            asked.borrow_mut().push(start.to_string());
            picked.borrow_mut().take()
        };
        let remove = || Removed::No;
        let dialog = OptionsDialog::new(choice("hans", "", false), &remove, &pick);
        let (_, end) = with_hidden(&template(UiLang::Hans), &dialog, |dlg| {
            assert_eq!(send(dlg, PROFILE, CB_GETCOUNT, 0, 0), 5);
            assert_eq!(combo_text(dlg, PROFILE, 1).as_deref(), Some("中文（繁体，中国台湾）"));
            assert!(enabled(dlg, PROFILE) && !enabled(dlg, REMOVE) && !enabled(dlg, FOLDER) && !enabled(dlg, SELECT));
            assert!(checked(dlg, DEFAULT_LOCATION) && !checked(dlg, CUSTOM_LOCATION));
            assert_eq!(get_text(dlg, OK_BUTTON), "安装");

            // a real click: it selects the radio button and asks for the folder at once
            send(dlg, CUSTOM_LOCATION, BM_CLICK, 0, 0);
            assert!(enabled(dlg, FOLDER) && enabled(dlg, SELECT) && checked(dlg, CUSTOM_LOCATION));
            assert_eq!(get_text(dlg, FOLDER), r"D:\rime");
            send(dlg, DEFAULT_LOCATION, BM_CLICK, 0, 0);
            assert_eq!((get_text(dlg, FOLDER).as_str(), enabled(dlg, FOLDER)), ("", false));
            // cancelling that question still allows typing
            send(dlg, CUSTOM_LOCATION, BM_CLICK, 0, 0);
            set_text(dlg, FOLDER, r"E:\my rime");
            send(dlg, SELECT, BM_CLICK, 0, 0);
            assert_eq!(get_text(dlg, FOLDER), r"E:\my rime");
            set_combo_sel(dlg, PROFILE, Some(4));
            notify(dlg, OK_BUTTON, 0);
        })
        .unwrap();
        assert_eq!(end, Some(OK_BUTTON));
        let Answer::Ok(chosen) = dialog.answer() else { panic!("cancelled") };
        assert_eq!((chosen.profile.value, chosen.user_dir.as_str()), ("singapore", r"E:\my rime"));
        assert_eq!(*asked.borrow(), ["", "", r"E:\my rime"]);
    });
}

#[test]
#[ignore = "needs windows: Wine has no display here"]
fn modifying_and_removing() {
    on_hidden_desktop(0x0804, true, || {
        let outcome = Cell::new(Removed::No);
        let remove = || outcome.get();
        let pick = |_: HWND, _: &str| None;
        let dialog = OptionsDialog::new(choice("macau", r"D:\rime", true), &remove, &pick);
        let (_, end) = with_hidden(&template(UiLang::Hans), &dialog, |dlg| {
            assert!(!enabled(dlg, PROFILE) && enabled(dlg, REMOVE) && enabled(dlg, FOLDER) && enabled(dlg, SELECT));
            assert_eq!((combo_sel(dlg, PROFILE), get_text(dlg, OK_BUTTON).as_str()), (Some(3), "修改文件夹"));
            send(dlg, REMOVE, BM_CLICK, 0, 0);
            assert!(enabled(dlg, REMOVE), "declined: all as it was");
            outcome.set(Removed::MayInstall);
            send(dlg, REMOVE, BM_CLICK, 0, 0);
            assert!(enabled(dlg, PROFILE) && !enabled(dlg, REMOVE));
            assert_eq!(get_text(dlg, OK_BUTTON), "安装");
            enable(dlg, REMOVE, true);
            outcome.set(Removed::Finished);
            send(dlg, REMOVE, BM_CLICK, 0, 0);
        })
        .unwrap();
        assert_eq!(end, Some(CANCEL_BUTTON));
        assert!(matches!(dialog.answer(), Answer::Cancel));
    });
}

#[test]
fn every_text_exists_in_every_language() {
    for (name, label) in text::ALL {
        assert!(!label.hans.is_empty() && !label.hant.is_empty() && !label.en.is_empty(), "{name}");
    }
}

/// Opens and closes with its own thread, on the desktop of whoever asked for it.
#[test]
#[ignore = "needs windows: Wine has no display here"]
fn wait_window() {
    use weasel_setup::real::BusyWindow;
    use windows::Win32::System::StationsAndDesktops::{EnumDesktopWindows, GetThreadDesktop};
    use windows::Win32::System::Threading::GetCurrentThreadId;
    on_hidden_desktop(0x0804, true, || {
        unsafe extern "system" fn count(window: HWND, total: windows::Win32::Foundation::LPARAM) -> windows::core::BOOL {
            let visible = unsafe { IsWindowVisible(window).as_bool() } && {
                let mut class = [0u16; 16];
                let n = unsafe { GetClassNameW(window, &mut class) } as usize;
                String::from_utf16_lossy(&class[..n]) == "#32770" // a dialog
            };
            unsafe { *(total.0 as *mut usize) += visible as usize };
            true.into()
        }
        let dialogs = || unsafe {
            let desktop = GetThreadDesktop(GetCurrentThreadId()).unwrap();
            let mut total = 0usize;
            let _ = EnumDesktopWindows(Some(desktop), Some(count), windows::Win32::Foundation::LPARAM(&mut total as *mut _ as isize));
            total
        };
        assert_eq!(dialogs(), 0);
        let window = BusyWindow::open("...");
        // it reports before it is shown
        let shown = (0..100).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(20));
            dialogs() == 1
        });
        assert!(shown);
        drop(window);
        assert_eq!(dialogs(), 0);
    });
}
