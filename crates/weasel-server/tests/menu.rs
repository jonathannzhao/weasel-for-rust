// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The menu, really opened, on a desktop that is never shown: every entry is clicked, and every one has to answer with its
//! command. In version 0.1 the entries were there and did nothing, and no test had ever clicked on one.
use std::path::Path;
use std::time::{Duration, Instant};
use weasel_server::menu;
use weasel_server::place::Place;
use weasel_server::server::{MenuState, command};
use windows::Win32::Foundation::*;
use windows::Win32::System::StationsAndDesktops::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

unsafe extern "system" fn found(window: HWND, to: LPARAM) -> BOOL {
    let mut name = [0u16; 32];
    let n = unsafe { GetClassNameW(window, &mut name) } as usize;
    if String::from_utf16_lossy(&name[..n]) == "WeaselRsMenu" && unsafe { IsWindowVisible(window) }.as_bool() {
        unsafe { *(to.0 as *mut isize) = window.0 as isize };
    }
    true.into()
}

/// Opens the menu, clicks there (in units of the menu), and returns the command.
fn click(state: MenuState, x: f32, y: f32) -> Option<u32> {
    std::thread::spawn(move || {
        let name = HSTRING::from(format!("weasel-rs-menu-{}-{x}-{y}", std::process::id()));
        let desktop = unsafe { CreateDesktopW(&name, None, None, DESKTOP_CONTROL_FLAGS(0), 0x1ff, None) }.unwrap();
        unsafe { SetThreadDesktop(desktop) }.unwrap();
        let there = desktop.0 as isize;
        let clicker = std::thread::spawn(move || {
            let (began, mut window) = (Instant::now(), 0isize);
            while window == 0 && began.elapsed() < Duration::from_secs(5) {
                std::thread::sleep(Duration::from_millis(5));
                let _ = unsafe { EnumDesktopWindows(Some(HDESK(there as *mut _)), Some(found), LPARAM(&raw mut window as isize)) };
            }
            let opened = began.elapsed();
            let window = HWND(window as *mut _);
            let mut rc = RECT::default();
            unsafe { GetClientRect(window, &mut rc) }.unwrap();
            let scale = rc.right as f32 / 252.0;
            let at = LPARAM(((y * scale) as isize) << 16 | (x * scale) as isize);
            for m in [WM_MOUSEMOVE, WM_LBUTTONDOWN, WM_LBUTTONUP] {
                unsafe { PostMessageW(Some(window), m, WPARAM(0), at) }.unwrap();
                std::thread::sleep(Duration::from_millis(15));
            }
            opened
        });
        let place = Place { sandbox: false, ..Place::sandbox(Path::new("nowhere")) };
        let chosen = menu::show(&place, state);
        println!("open after {:.0} ms: {chosen:?}", clicker.join().unwrap().as_secs_f64() * 1e3);
        chosen
    })
    .join()
    .unwrap()
}

#[test]
#[ignore = "needs windows: Wine has no display here"]
fn every_entry_answers() {
    let off = MenuState { at: (300, 300), ..Default::default() };
    let on = MenuState { ascii_mode: true, full_shape: true, traditional: true, ..off };
    for (state, x, y, wanted) in [
        (off, 54.0, 49.0, command::ENABLE_ASCII),
        (on, 54.0, 49.0, command::DISABLE_ASCII),
        (off, 126.0, 49.0, command::TRADITIONAL),
        (on, 126.0, 49.0, command::SIMPLIFIED),
        (off, 198.0, 49.0, command::FULL_SHAPE),
        (on, 198.0, 49.0, command::HALF_SHAPE),
        (off, 100.0, 106.0, command::SETTINGS),
        (off, 100.0, 146.0, command::LEARN_TEXTS),
        (off, 100.0, 186.0, command::MIND),
        (off, 47.0, 236.0, command::FORUM),
        (off, 100.0, 236.0, command::USER_CONFIG),
        (off, 152.0, 236.0, command::RESTART),
        (off, 205.0, 236.0, command::QUIT),
    ] {
        // somebody who clicks elsewhere just now closes it, as he should
        let chosen = (0..3).find_map(|_| click(state, x, y));
        assert_eq!(chosen, Some(wanted), "{x} {y}");
    }
}
