// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Programs that are still open from before an update show the menu that they had then. It has to go, and no other one.
//! On a desktop that is never shown; the old program is this test once more, as a process of its own.
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use weasel_server::leftovers::{Watch, may_be_there};
use windows::Win32::Foundation::*;
use windows::Win32::System::StationsAndDesktops::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

/// The first three are the menus of the versions up to 0.1.0, of the one after them, and of the official Weasel in English.
const MENUS: [(&str, bool, &[(u32, &str)]); 6] = [
    ("0.1.0", true, &[(40008, "输入法设定 (&S)"), (40010, "用户词典管理 (&D)"), (40012, "用户资料同步 (&N)"), (0, ""), (40007, "用户文件夹 (&C)"), (40002, "重新部署 (&R)"), (0, ""), (40015, "重启算法服务 (&E)"), (40001, "退出算法服务 (&Q)")]),
    ("0.2.0", true, &[(40008, "设置 (&S)"), (40102, "导入文章 (&A)"), (0, ""), (40015, "重启 (&E)"), (40001, "退出 (&Q)")]),
    ("traditional", true, &[(40008, "輸入法設定 (&S)"), (40015, "重啓算法服務 (&E)"), (40001, "退出算法服務 (&Q)")]),
    ("a browser", false, &[(40008, "Back"), (40015, "Reload"), (40001, "Save as")]),
    ("an editor", false, &[(1, "复制"), (2, "粘贴")]),
    ("another tray", false, &[(40001, "退出 (&Q)"), (40002, "设置")]),
];

fn desktop(name: &str) -> HDESK {
    let d = unsafe { CreateDesktopW(&HSTRING::from(name), None, None, DESKTOP_CONTROL_FLAGS(0), 0x1ff, None) }.unwrap();
    unsafe { SetThreadDesktop(d) }.unwrap();
    d
}

/// `stubborn`: like a window that keeps `WM_CANCELMODE` for itself.
unsafe extern "system" fn stubborn(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if m == WM_CANCELMODE { LRESULT(0) } else { unsafe { DefWindowProcW(h, m, w, l) } }
}

unsafe extern "system" fn usual(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(h, m, w, l) }
}

/// The old program: shows a menu, and says how long it was open and what was chosen.
#[test]
#[ignore = "a part of the other test"]
fn old_program() {
    let Ok(what) = std::env::var("OLD_MENU") else { return };
    let mut what = what.split('|');
    let (name, which, keeps) = (what.next().unwrap(), what.next().unwrap().parse::<usize>().unwrap(), what.next() == Some("stubborn"));
    std::thread::scope(|s| {
        s.spawn(|| unsafe {
            desktop(name);
            let class = w!("OldProgram");
            let c = WNDCLASSW { lpfnWndProc: Some(if keeps { stubborn } else { usual }), lpszClassName: class, ..Default::default() };
            RegisterClassW(&c);
            let owner = CreateWindowExW(Default::default(), class, class, WS_POPUP | WS_VISIBLE, 0, 0, 50, 50, None, None, None, None).unwrap();
            let menu = CreatePopupMenu().unwrap();
            for (id, text) in MENUS[which].2 {
                let _ = if *id == 0 { AppendMenuW(menu, MF_SEPARATOR, 0, None) } else { AppendMenuW(menu, MF_STRING, *id as usize, &HSTRING::from(*text)) };
            }
            // nobody is there to close the others
            SetTimer(Some(owner), 1, 700, Some(enough));
            let began = Instant::now();
            let chosen = TrackPopupMenuEx(menu, (TPM_NONOTIFY | TPM_RETURNCMD).0, 100, 100, owner, None).0;
            println!("OPEN {} {chosen}", began.elapsed().as_millis());
        });
    });
}
unsafe extern "system" fn enough(_: HWND, _: u32, _: usize, _: u32) {
    let _ = unsafe { EndMenu() };
}

#[test]
fn only_programs_from_before_the_installation_matter() {
    let dir = std::env::temp_dir().join(format!("weasel-rs-leftovers-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    assert!(may_be_there(&dir), "nobody knows");
    let list = std::fs::File::create(dir.join("installed-files.txt")).unwrap();
    assert!(may_be_there(&dir), "installed just now");
    // no computer runs for that long
    list.set_modified(std::time::SystemTime::now() - Duration::from_secs(20 * 365 * 86400)).unwrap();
    assert!(!may_be_there(&dir), "every program has been started since");
    drop(list);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
#[ignore = "needs windows: Wine has no display here"]
fn old_menus_go_and_others_stay() {
    std::thread::spawn(|| {
        let name = format!("weasel-rs-leftovers-{}", std::process::id());
        desktop(&name);
        const TOLD: u32 = WM_APP + 9;
        let window = unsafe { CreateWindowExW(Default::default(), w!("STATIC"), w!(""), WS_POPUP, 0, 0, 0, 0, None, None, None, None) }.unwrap();
        let _watch = Watch::new(window, TOLD).expect("a hook");
        for (i, (which, ours, _)) in MENUS.iter().enumerate() {
            for keeps in ["", "stubborn"] {
                let mut old = Command::new(std::env::current_exe().unwrap())
                    .args(["--ignored", "--exact", "old_program", "--nocapture"])
                    .env("OLD_MENU", format!("{name}|{i}|{keeps}"))
                    .stdout(Stdio::piped())
                    .spawn()
                    .unwrap();
                let (began, mut told) = (Instant::now(), 0);
                while began.elapsed() < Duration::from_secs(10) {
                    let mut m = MSG::default();
                    while unsafe { PeekMessageW(&mut m, None, 0, 0, PM_REMOVE) }.as_bool() {
                        told += (m.message == TOLD) as usize;
                        unsafe { DispatchMessageW(&m) };
                    }
                    if old.try_wait().unwrap().is_some() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(1));
                }
                let mut m = MSG::default();
                while unsafe { PeekMessageW(&mut m, None, 0, 0, PM_REMOVE) }.as_bool() {
                    told += (m.message == TOLD) as usize;
                }
                let said = String::from_utf8_lossy(&old.wait_with_output().unwrap().stdout).into_owned();
                let line = said.lines().find_map(|l| l.split("OPEN ").nth(1)).unwrap_or_else(|| panic!("{which}: {said}")).to_string();
                let open: u128 = line.split(' ').next().unwrap().parse().unwrap();
                println!("{which} {keeps}: open for {open} ms");
                assert_eq!(told, *ours as usize, "{which} {keeps}: {said}");
                assert!(line.ends_with(" 0"), "nothing is chosen: {said}");
                assert_eq!(open < 400, *ours, "{which} {keeps}: {open} ms");
            }
        }
    })
    .join()
    .unwrap();
}
