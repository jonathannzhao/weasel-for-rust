// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The windows of setup without a window, and once really, on a desktop that is never shown. PICTURES=<folder> keeps what they
//! look like.
use std::cell::{Cell, RefCell};
use weasel_setup::product::find_profile;
use weasel_setup::setup::{Answer, Choice, Removed};
use weasel_setup::text;
use weasel_setup::welcome::{Waiting, Welcome};
use weasel_style::UiLang;
use weasel_ui::kit::{Command, Input, Still};
use windows::Win32::Foundation::HWND;

fn choice(profile: &str, dir: &str, modify: bool) -> Choice {
    Choice { profile: find_profile(profile), user_dir: dir.into(), modify, can_remove: modify }
}
fn keep(still: &Still, name: &str) {
    if let Some(folder) = std::env::var_os("PICTURES") {
        std::fs::write(std::path::Path::new(&folder).join(name), still.png()).unwrap();
    }
}

#[test]
fn there_is_little_to_read() {
    let (remove, pick) = (|| Removed::No, |_: HWND, _: &str| None);
    for (lang, name, most) in [(UiLang::Hans, "hans", 18), (UiLang::Hant, "hant", 18), (UiLang::English, "en", 50)] {
        for (mode, initial) in [("install", choice("hans", "", false)), ("modify", choice("hongkong", r"D:\同步\Rime 小狼毫", true))] {
            let (mut w, mut still) = (Welcome::new(lang, initial, &remove, &pick), Still::new("zh-cn"));
            still.wait(&mut w, &Input::default(), 1.25, 0.5);
            assert!(still.said <= most, "{} characters", still.said);
            keep(&still, &format!("setup_{mode}_{name}.png"));
        }
    }
    let mut still = Still::new("zh-cn");
    let mut wait = Waiting { text: text::INSTALLING.get(UiLang::Hans).into(), over: Default::default() };
    still.wait(&mut wait, &Input::default(), 1.25, 0.5);
    assert!(still.commands.is_empty());
    keep(&still, "setup_wait.png");
    wait.over.store(true, std::sync::atomic::Ordering::Release);
    still.draw(&mut wait, &Input::default(), 1.0, 0.1);
    assert_eq!(still.commands, [Command::Close]);
}

/// Where things are, in units of the window.
const GO: (f32, f32) = (454.0, 370.0);
const FOLDER: (f32, f32) = (60.0, 370.0);
const REMOVE: (f32, f32) = (308.0, 370.0);
const PLACES: [f32; 5] = [80.0, 190.0, 300.0, 410.0, 520.0];

#[test]
fn choosing_place_and_folder() {
    let picked = RefCell::new(Some(r"D:\rime".to_string()));
    let asked = RefCell::new(Vec::new());
    let pick = |_: HWND, start: &str| {
        asked.borrow_mut().push(start.to_string());
        picked.borrow_mut().take()
    };
    let remove = || Removed::No;
    let (mut w, mut still) = (Welcome::new(UiLang::Hans, choice("hans", "", false), &remove, &pick), Still::new("zh-cn"));
    still.click(&mut w, REMOVE.0, REMOVE.1, 1.0); // nothing is there
    still.click(&mut w, FOLDER.0, FOLDER.1, 1.0);
    still.click(&mut w, FOLDER.0, FOLDER.1, 1.0); // and now he changes his mind
    still.click(&mut w, PLACES[4], 250.0, 1.0);
    assert!(still.commands.is_empty());
    still.click(&mut w, GO.0, GO.1, 1.0);
    assert_eq!(still.commands, [Command::Close]);
    let Answer::Ok(chosen) = w.answer() else { panic!("cancelled") };
    assert_eq!((chosen.profile.value, chosen.user_dir.as_str()), ("singapore", r"D:\rime"));
    assert_eq!(*asked.borrow(), ["", r"D:\rime"]);
}

#[test]
fn removing() {
    let outcome = Cell::new(Removed::No);
    let remove = || outcome.get();
    let pick = |_: HWND, _: &str| None;
    let (mut w, mut still) = (Welcome::new(UiLang::Hans, choice("macau", "", true), &remove, &pick), Still::new("zh-cn"));
    still.click(&mut w, PLACES[0], 250.0, 1.0); // fixed while it is installed
    still.click(&mut w, REMOVE.0, REMOVE.1, 1.0);
    assert!(still.commands.is_empty(), "declined: all as it was");
    outcome.set(Removed::MayInstall);
    still.click(&mut w, REMOVE.0, REMOVE.1, 1.0);
    outcome.set(Removed::Finished);
    still.click(&mut w, REMOVE.0, REMOVE.1, 1.0);
    assert!(still.commands.is_empty(), "there is nothing to remove any more");
    still.click(&mut w, PLACES[1], 250.0, 1.0);
    still.click(&mut w, GO.0, GO.1, 1.0);
    let Answer::Ok(chosen) = w.answer() else { panic!("cancelled") };
    assert_eq!(chosen.profile.value, "hant", "it may be another one now");

    let (mut w, mut still) = (Welcome::new(UiLang::Hans, choice("macau", "", true), &remove, &pick), Still::new("zh-cn"));
    still.click(&mut w, REMOVE.0, REMOVE.1, 1.0);
    assert_eq!(still.commands, [Command::Close]);
    assert!(matches!(w.answer(), Answer::Cancel));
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
    use windows::Win32::Foundation::LPARAM;
    use windows::Win32::System::StationsAndDesktops::*;
    use windows::Win32::UI::WindowsAndMessaging::*;
    unsafe extern "system" fn count(window: HWND, total: LPARAM) -> windows::core::BOOL {
        let mut class = [0u16; 32];
        let n = unsafe { GetClassNameW(window, &mut class) } as usize;
        let ours = String::from_utf16_lossy(&class[..n]) == "WeaselRsWait" && unsafe { IsWindowVisible(window).as_bool() };
        unsafe { *(total.0 as *mut usize) += ours as usize };
        true.into()
    }
    let test = || unsafe {
        let name = windows::core::HSTRING::from(format!("weasel-rs-wait-{}", std::process::id()));
        let desktop = CreateDesktopW(&name, None, None, DESKTOP_CONTROL_FLAGS(0), 0x1ff, None).unwrap();
        SetThreadDesktop(desktop).unwrap();
        let windows = || {
            let mut total = 0usize;
            let _ = EnumDesktopWindows(Some(desktop), Some(count), LPARAM(&raw mut total as isize));
            total
        };
        let window = BusyWindow::open("...");
        let shown = (0..100).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(20));
            windows() == 1
        });
        assert!(shown);
        drop(window);
        assert_eq!(windows(), 0);
    };
    std::thread::spawn(test).join().unwrap();
}
