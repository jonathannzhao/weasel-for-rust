// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The real candidate window. The service drives it here inside real edit sessions, but it is
//! never shown. Only the last test shows it, on a desktop of its own that the user never sees.
#![cfg(feature = "ui")]
mod host;
use host::engine::candidate;
use host::*;
use std::sync::atomic::Ordering::Relaxed;
use weasel_ipc::{CandidateInfo, Context, Request, Status, Text, w};
use weasel_tsf::env::{Environment, System};
use weasel_tsf::ui::{CandidateUi, UiEvent};
use windows::Win32::Foundation::*;
use windows::Win32::System::StationsAndDesktops::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

fn exists(hwnd: HWND) -> bool {
    unsafe { IsWindow(Some(hwnd)) }.as_bool()
}
/// After a word the window is put away: invisible, and nobody's business any more. It may stay
/// for the next word.
fn is_put_away(h: &Host, hwnd: HWND) -> bool {
    h.window.hwnd.get().is_invalid() && !unsafe { IsWindowVisible(hwnd) }.as_bool()
}

#[test]
fn word_after_word_with_the_real_window() {
    for inline in [false, true] {
        let h = Host::with_real_window(|s| s.shared.inline_preedit.store(inline, Relaxed));
        if h.cannot_show(inline) {
            continue;
        }
        for _ in 0..3 {
            h.keys("ni");
            let hwnd = h.window.hwnd.get();
            assert!(exists(hwnd) && h.window.shown.get());
            assert!(!unsafe { IsWindowVisible(hwnd) }.as_bool(), "the test itself never shows it");
            assert!(!h.complete || h.window.parent.get() == h.hwnd, "it is told to belong to the program's window");
            h.keys("hao ");
            assert!(is_put_away(&h, hwnd));
        }
        assert_eq!(h.text(), "你好你好你好");
        assert_eq!(h.window.created.get(), 3);
        assert!(!h.server.shared.requests().contains(&Request::EndSession), "and nobody switched us off");
        h.assert_idle();
    }
}

#[test]
fn mouse_messages_reach_the_server() {
    let h = Host::with_real_window(|_| {});
    h.keys("ni");
    let hwnd = h.window.hwnd.get();
    // the wheel, as Windows delivers it to the window
    let wheel = |clicks: i16| unsafe {
        SendMessageW(hwnd, WM_MOUSEWHEEL, Some(WPARAM(((clicks * 120) as u16 as usize) << 16)), None)
    };
    wheel(-1);
    assert_eq!(h.window.events.take(), [UiEvent { scroll_next: Some(true), ..Default::default() }]);
    assert_eq!(h.window.context.borrow().cinfo.highlighted, 0, "not from inside the message handler");
    pump();
    assert_eq!(h.window.context.borrow().cinfo.highlighted, 1);
    wheel(-1);
    wheel(1);
    pump();
    assert_eq!(h.window.context.borrow().cinfo.highlighted, 1);
    // choosing a candidate commits, and that puts away the window that reported the click
    h.window.mouse(UiEvent { select: Some(3), ..Default::default() });
    assert_eq!(h.text(), candidate("ni", 0, 3));
    assert!(is_put_away(&h, hwnd));
    h.assert_idle();
}

#[test]
fn the_window_goes_when_the_document_or_the_service_goes() {
    let mut h = Host::with_real_window(|_| {});
    let second = h.open_document();
    h.keys("ni");
    let hwnd = h.window.hwnd.get();
    h.focus(second);
    h.keys("hao ");
    assert_eq!(h.text(), "你好");
    assert!(is_put_away(&h, hwnd));
    h.keys("ni");
    let hwnd = h.window.hwnd.get();
    assert!(exists(hwnd));
    drop(h);
    assert!(!exists(hwnd), "switched off in the middle of a word");
}

#[test]
fn the_program_closes_its_window_in_the_middle_of_a_word() {
    let h = Host::with_real_window(|_| {});
    // another window keeps the thread's text input alive
    let other = unsafe {
        CreateWindowExW(WS_EX_NOACTIVATE, w!("STATIC"), None, WS_POPUP, -20000, -20000, 10, 10, None, None, None, None).unwrap()
    };
    h.keys("ni");
    let hwnd = h.window.hwnd.get();
    // An owned window goes with its owner. The candidate window need not be owned: Windows
    // refuses that for some programs, and then it is created without an owner.
    let owned = unsafe { GetWindow(hwnd, GW_OWNER) }.is_ok_and(|o| o == h.hwnd);
    println!("the candidate window is owned by the program's window: {owned}");
    unsafe { DestroyWindow(h.hwnd).unwrap() };
    assert_eq!(exists(hwnd), !owned);
    for d in &h.docs {
        d.doc.hwnd.set(other);
    }
    h.keys("hao ");
    assert_eq!(h.text(), "你好", "typing goes on");
    h.keys("ni");
    let hwnd = h.window.hwnd.get();
    assert!(exists(hwnd), "the next word has a window again");
    assert!(!h.complete || h.window.parent.get() == other);
    h.press(VK_ESCAPE);
    h.assert_idle();
    drop(h);
    unsafe { DestroyWindow(other).unwrap() };
}

fn point(x: i32, y: i32) -> Option<LPARAM> {
    Some(LPARAM(((y as u16 as u32) << 16 | x as u16 as u32) as isize))
}
/// Clicks into the window from top to bottom until `done`.
fn click_until(hwnd: HWND, mut done: impl FnMut() -> bool) -> bool {
    let mut rc = RECT::default();
    unsafe { GetClientRect(hwnd, &mut rc).unwrap() };
    for y in (0..rc.bottom).step_by(4) {
        for x in (0..rc.right).step_by(8) {
            unsafe {
                SendMessageW(hwnd, WM_LBUTTONDOWN, Some(WPARAM(1)), point(x, y));
                SendMessageW(hwnd, WM_LBUTTONUP, None, point(x, y));
            }
            if done() {
                return true;
            }
        }
    }
    false
}

#[test]
#[ignore = "needs a display, see on_windows.cmd"]
fn on_a_desktop_of_its_own_it_appears_and_reports_the_mouse() {
    // A new thread, because a thread that has windows cannot change its desktop.
    std::thread::spawn(|| unsafe {
        let name = HSTRING::from(format!("weasel-tsf-test-{}", std::process::id()));
        let before = GetThreadDesktop(GetCurrentThreadId()).unwrap();
        let access = (GENERIC_READ | GENERIC_WRITE | GENERIC_EXECUTE).0;
        let desktop = CreateDesktopW(&name, None, None, DESKTOP_CONTROL_FLAGS(0), access, None).unwrap();
        SetThreadDesktop(desktop).unwrap();

        let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::<UiEvent>::new()));
        let mut ui: Box<dyn CandidateUi> = System.make_ui();
        let e = events.clone();
        ui.set_callback(Some(Box::new(move |event| e.borrow_mut().push(event))));
        {
            // the server always sends a style; without a font there is nothing to show
            let s = ui.style_mut();
            for face in [&mut s.font_face, &mut s.label_font_face, &mut s.comment_font_face] {
                *face = w("Microsoft YaHei");
            }
            (s.font_point, s.label_font_point, s.comment_font_point) = (14, 14, 14);
        }
        assert!(ui.create(HWND::default()));
        assert!(!ui.is_shown());
        let cinfo = CandidateInfo {
            comments: vec![Text::default(); 3],
            labels: ["1", "2", "3"].map(|s| Text::new(w(s))).into(),
            candies: ["你好", "你", "尼"].map(|s| Text::new(w(s))).into(),
            is_last_page: true,
            ..Default::default()
        };
        let context = Context { preedit: Text::new(w("nihao")), cinfo, ..Default::default() };
        ui.update(&context, &Status { composing: true, ..Default::default() });
        ui.update_input_position(RECT { left: 100, top: 100, right: 100, bottom: 120 });
        ui.show();
        pump_for(50);
        let hwnd = ui.hwnd();
        assert!(ui.is_shown() && IsWindowVisible(hwnd).as_bool());
        let mut rc = RECT::default();
        GetWindowRect(hwnd, &mut rc).unwrap();
        assert!(rc.right - rc.left > 20 && rc.bottom - rc.top > 20, "{rc:?}");
        assert!(GetFocus().is_invalid() && GetActiveWindow().is_invalid(), "showing it activates nothing");

        SendMessageW(hwnd, WM_MOUSEWHEEL, Some(WPARAM(120 << 16)), None);
        assert_eq!(events.take(), [UiEvent { scroll_next: Some(false), ..Default::default() }]);
        // A click on the highlighted candidate chooses it. A click on another one first asks for
        // the highlight; the service moves it before the button comes up again.
        assert!(click_until(hwnd, || events.borrow().iter().any(|e| e.select == Some(0))), "{:?}", events.borrow());
        assert!(click_until(hwnd, || events.borrow().iter().any(|e| e.hover == Some(1))), "{:?}", events.borrow());

        ui.hide();
        assert!(!IsWindowVisible(hwnd).as_bool());
        ui.destroy(true);
        assert!(!exists(hwnd) && ui.hwnd().is_invalid());
        drop(ui);
        pump();
        SetThreadDesktop(before).unwrap();
        CloseDesktop(desktop).unwrap();
    })
    .join()
    .unwrap();
}
