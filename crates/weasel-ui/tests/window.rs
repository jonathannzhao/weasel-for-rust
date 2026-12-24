// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The real window under real messages. It is shifted far outside of the desktop, so nobody
//! sees it, and whether it ever takes the focus is part of what is tested.

#[path = "../examples/support/mod.rs"]
mod support;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};
use support::*;
use weasel_ipc::types::*;
use weasel_ui::{Ui, UiEvent};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint,
};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetActiveWindow, GetFocus};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, DispatchMessageW, GWL_EXSTYLE, GetForegroundWindow,
    GetWindowLongW, GetWindowRect, IsWindow, IsWindowVisible, MA_NOACTIVATE, MSG, PM_REMOVE,
    PeekMessageW, SW_SHOWNA, SendMessageW, ShowWindow, WINDOW_EX_STYLE, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_MOUSEWHEEL, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::w as wide;

const ASIDE: i32 = 30_000;
const NOBODY: HWND = HWND(std::ptr::null_mut());

struct Stage {
    ui: Ui,
    events: Rc<RefCell<Vec<UiEvent>>>,
}

fn plain_style() -> UIStyle {
    let yaml = Yaml::load(&project_file("testdata/shared19/weasel.yaml"));
    with_layout(style(&yaml, "aqua"), LayoutType::Vertical)
}

fn caret(x: i32, y: i32) -> RECT {
    RECT { left: x, top: y, right: x + 1, bottom: y + 20 }
}

fn pump() {
    let mut msg = MSG::default();
    unsafe {
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            DispatchMessageW(&msg);
        }
    }
}

/// Physical pixels, as the window itself uses them.
fn work_area() -> RECT {
    unsafe {
        let _ = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let monitor = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY);
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        assert!(GetMonitorInfoW(monitor, &mut info).as_bool(), "no monitor");
        info.rcWork
    }
}

impl Stage {
    fn new(change: impl FnOnce(&mut UIStyle)) -> Stage {
        warm_up();
        let work = work_area();
        let mut ui = Ui::new(false);
        *ui.style_mut() = plain_style();
        change(ui.style_mut());
        let events = Rc::new(RefCell::new(Vec::new()));
        let sink = events.clone();
        ui.set_callback(Some(Box::new(move |e| sink.borrow_mut().push(e))));
        assert!(ui.create(NOBODY, false), "no window");
        ui.set_test_shift(ASIDE, 0);
        ui.update_input_position(caret(work.left + 200, work.top + 100));
        Stage { ui, events }
    }

    fn show(&mut self, ctx: &Context) {
        self.ui.update(ctx, &composing());
        self.ui.show();
        assert!(self.ui.is_shown(), "not shown");
        pump();
    }

    fn frames(&self) -> u64 {
        self.ui.test_facts().0
    }

    fn rect(&self, index: usize) -> RECT {
        let n = self.ui.test_facts().1;
        let r = &n[index..index + 4];
        RECT { left: r[0], top: r[1], right: r[2], bottom: r[3] }
    }

    fn candidate(&self, i: usize) -> (i32, i32) {
        middle(self.rect(7 + 12 * 4 + 16 * i))
    }

    /// Size of the picture; the window may have some room to spare.
    fn size(&self) -> (i32, i32) {
        let n = self.ui.test_facts().1;
        (n[0], n[1])
    }

    fn place(&self) -> (i32, i32) {
        let mut r = RECT::default();
        unsafe { GetWindowRect(self.ui.hwnd(), &mut r) }.expect("window");
        let (w, h) = self.size();
        assert!(r.right - r.left >= w && r.bottom - r.top >= h, "the picture does not fit");
        (r.left - ASIDE, r.top)
    }

    fn send(&self, msg: u32, wp: usize, (x, y): (i32, i32)) -> LRESULT {
        let lp = (y as u32) << 16 | x as u32 & 0xffff;
        unsafe { SendMessageW(self.ui.hwnd(), msg, Some(WPARAM(wp)), Some(LPARAM(lp as isize))) }
    }

    fn take(&self) -> Vec<UiEvent> {
        self.events.take()
    }
}

fn middle(r: RECT) -> (i32, i32) {
    ((r.left + r.right) / 2, (r.top + r.bottom) / 2)
}

fn hover(i: usize) -> UiEvent {
    UiEvent { hover: Some(i), ..UiEvent::default() }
}

#[test]
fn a_click_selects_a_candidate() {
    let mut s = Stage::new(|_| {});
    s.show(&page(&PLAIN, 0));
    let second = s.candidate(1);
    s.send(WM_LBUTTONDOWN, 1, second);
    // The service moves the highlight in reply to the first event.
    assert_eq!(s.take(), [hover(1)]);
    s.show(&page(&PLAIN, 1));
    s.send(WM_LBUTTONUP, 0, second);
    assert_eq!(s.take(), [UiEvent { select: Some(1), ..UiEvent::default() }]);
    assert!(s.ui.is_shown());

    // Pressed inside, released outside: nothing is chosen, but the mark is redrawn.
    s.send(WM_LBUTTONDOWN, 1, second);
    s.send(WM_LBUTTONUP, 0, (1, 1));
    // Neither does a click beside the candidates do anything.
    s.send(WM_LBUTTONDOWN, 1, (1, 1));
    s.send(WM_LBUTTONUP, 0, (1, 1));
    assert_eq!(s.take(), []);

    // Once the composition is over a click takes the window away.
    s.ui.update(&page(&PLAIN, 1), &Status { schema_id: w("x"), ..Status::default() });
    let second = s.candidate(1);
    s.send(WM_LBUTTONDOWN, 1, second);
    s.send(WM_LBUTTONUP, 0, second);
    assert_eq!(s.take().len(), 1);
    assert!(!s.ui.is_shown() && s.ui.hwnd().is_invalid());
}

#[test]
fn page_arrows_and_wheel() {
    let mut s = Stage::new(|style| (style.prevpage_color, style.nextpage_color) = (-1, -1));
    let mut ctx = page(&PLAIN, 0);
    ctx.cinfo.current_page = 1;
    s.show(&ctx);
    let (prev, next) = (middle(s.rect(7 + 10 * 4)), middle(s.rect(7 + 11 * 4)));
    let turn = |next| UiEvent { next_page: Some(next), ..UiEvent::default() };
    s.send(WM_LBUTTONDOWN, 1, prev);
    s.send(WM_LBUTTONDOWN, 1, next);
    assert_eq!(s.take(), [turn(false), turn(true)]);
    // There is nothing before the first page and nothing after the last one.
    ctx.cinfo.current_page = 0;
    ctx.cinfo.is_last_page = true;
    s.show(&ctx);
    s.send(WM_LBUTTONDOWN, 1, prev);
    s.send(WM_LBUTTONDOWN, 1, next);
    assert_eq!(s.take(), []);

    let notch = |delta: i16| usize::from(delta as u16) << 16;
    s.send(WM_MOUSEWHEEL, notch(-120), (0, 0));
    s.send(WM_MOUSEWHEEL, notch(120), (0, 0));
    let scroll = |down| UiEvent { scroll_next: Some(down), ..UiEvent::default() };
    assert_eq!(s.take(), [scroll(true), scroll(false)]);
}

#[test]
fn hovering() {
    for (kind, events, frames) in [
        (HoverType::None, vec![], 0),
        (HoverType::SemiHilite, vec![], 2),
        (HoverType::Hilite, vec![hover(2)], 0),
    ] {
        let mut s = Stage::new(|style| style.hover_type = kind);
        s.show(&page(&PLAIN, 0));
        let before = s.frames();
        let third = s.candidate(2);
        s.send(WM_MOUSEMOVE, 0, third);
        // Windows repeats the message for a pointer that has not moved.
        s.send(WM_MOUSEMOVE, 0, third);
        s.send(WM_MOUSEMOVE, 0, (1, 1));
        assert_eq!(s.take(), events, "{kind:?}");
        assert_eq!(s.frames() - before, frames, "{kind:?}");
    }
}

#[test]
fn a_tip_goes_away_by_itself() {
    let mut s = Stage::new(|_| {});
    let tip = Context { aux: Text::new(w("tip")), ..Context::default() };
    s.ui.update(&tip, &Status::default());
    s.ui.show_with_timeout(50);
    assert!(s.ui.is_shown() && s.ui.is_counting_down());
    let start = Instant::now();
    while s.ui.is_shown() && start.elapsed() < Duration::from_secs(10) {
        pump();
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(start.elapsed() >= Duration::from_millis(40), "{:?}", start.elapsed());
    assert!(!s.ui.is_shown() && !s.ui.is_counting_down());
}

#[test]
fn it_never_takes_the_focus() {
    let mut s = Stage::new(|_| {});
    let foreground = unsafe { GetForegroundWindow() };
    for i in 0..3 {
        s.show(&page(&PLAIN, i));
        s.ui.hide();
        s.show(&page(&PLAIN, i));
        let hwnd = s.ui.hwnd();
        let third = s.candidate(2);
        assert_eq!(s.send(WM_MOUSEACTIVATE, 0, (0, 0)).0, MA_NOACTIVATE as isize);
        s.send(WM_LBUTTONDOWN, 1, third);
        s.send(WM_LBUTTONUP, 0, third);
        pump();
        unsafe {
            assert_ne!(GetForegroundWindow(), hwnd);
            assert_ne!(GetActiveWindow(), hwnd);
            assert_ne!(GetFocus(), hwnd);
        }
    }
    let style = WINDOW_EX_STYLE(unsafe { GetWindowLongW(s.ui.hwnd(), GWL_EXSTYLE) } as u32);
    for bit in [WS_EX_NOACTIVATE, WS_EX_TOPMOST, WS_EX_TOOLWINDOW, WS_EX_LAYERED] {
        assert!(style.contains(bit), "{bit:?} is missing from {style:?}");
    }
    println!("foreground window before {foreground:?}, after {:?}", unsafe {
        GetForegroundWindow()
    });
}

#[test]
fn placement_at_the_edges_of_the_screen() {
    let work = work_area();
    let mut s = Stage::new(|style| style.shadow_radius = 0);
    s.show(&page(&PLAIN, 0));
    // Below the caret, with its left edge in line.
    assert_eq!(s.place(), (work.left + 200, work.top + 100 + 20 + 6));

    // No room below: above, and there it stays while the page gets shorter.
    let low = caret(work.left + 200, work.bottom - 60);
    s.ui.update_input_position(low);
    assert_eq!(s.place(), (low.left, low.top - s.size().1 - 6));
    let long = s.size().1;
    s.show(&page(&PLAIN[..1], 0));
    assert!(s.size().1 < long);
    assert_eq!(s.place(), (low.left, low.top - s.size().1 - 6));
    assert!(!s.ui.is_reposition());

    // At the right edge it moves to the left.
    s.ui.update_input_position(caret(work.right - 5, work.top + 100));
    let (x, _) = s.place();
    assert_eq!(x + s.size().0, work.right);

    // A caret that only got a little taller does not make it jump.
    let place = s.place();
    let frames = s.frames();
    let mut taller = caret(work.right - 5, work.top + 100);
    taller.bottom += 3;
    s.ui.update_input_position(taller);
    assert_eq!((s.place(), s.frames()), (place, frames));
}

#[test]
fn lines_in_reverse_order_above_the_caret() {
    let work = work_area();
    let mut s = Stage::new(|style| {
        style.shadow_radius = 0;
        style.vertical_auto_reverse = true;
    });
    s.show(&page(&PLAIN, 0));
    assert!(!s.ui.is_reposition());
    let frames = s.frames();
    s.ui.update_input_position(caret(work.left + 200, work.bottom - 60));
    assert!(s.ui.is_reposition());
    assert_eq!(s.frames(), frames + 1, "the reversed picture has to be drawn");
    // The preedit has taken the place at the bottom, and the first candidate is the next line.
    let line = s.rect(7 + 12 * 4).top - s.rect(7 + 4).top;
    let (x, y) = s.candidate(4);
    s.send(WM_LBUTTONDOWN, 1, (x, y - line));
    s.send(WM_LBUTTONUP, 0, (x, y - line));
    assert_eq!(s.take(), [UiEvent { select: Some(0), ..UiEvent::default() }]);
    s.send(WM_LBUTTONDOWN, 1, (x, y));
    s.send(WM_LBUTTONUP, 0, (x, y));
    assert_eq!(s.take(), []);
    s.ui.update_input_position(caret(work.left + 200, work.top + 100));
    assert!(!s.ui.is_reposition());
}

#[test]
fn nothing_is_drawn_twice() {
    let mut s = Stage::new(|_| {});
    let ctx = page(&PLAIN, 0);
    // A hidden window only takes notes.
    s.ui.update(&ctx, &composing());
    assert_eq!(s.frames(), 0);
    s.show(&ctx);
    assert_eq!(s.frames(), 1);
    for _ in 0..5 {
        s.show(&ctx);
        s.ui.refresh();
    }
    assert_eq!(s.frames(), 1);
    // Moving the window does not need a new picture either.
    let work = work_area();
    s.ui.update_input_position(caret(work.left + 300, work.top + 100));
    assert_eq!((s.frames(), s.place().0), (1, work.left + 300 - offset(&s)));
    s.show(&page(&PLAIN, 1));
    assert_eq!(s.frames(), 2);
    // Hidden and shown again without a change.
    s.ui.hide();
    s.ui.show();
    assert_eq!(s.frames(), 2);
}

/// How far the visible panel is inside of the picture, if a shadow needs room.
fn offset(s: &Stage) -> i32 {
    if s.ui.style().shadow_radius == 0 { 0 } else { s.ui.test_facts().1[2] }
}

#[test]
fn a_window_serves_again_for_the_same_owner() {
    unsafe {
        let mut s = Stage::new(|_| {});
        s.show(&page(&PLAIN, 0));
        let first = s.ui.hwnd();
        s.ui.destroy(false);
        assert!(s.ui.hwnd().is_invalid() && !s.ui.is_shown());
        assert!(!IsWindowVisible(first).as_bool());
        // Whatever is still on its way to the window has no effect.
        SendMessageW(first, WM_LBUTTONDOWN, Some(WPARAM(1)), Some(LPARAM(0x0030_0030)));
        s.ui.show();
        assert!(!IsWindowVisible(first).as_bool());

        assert!(s.ui.create(NOBODY, false));
        assert_eq!(s.ui.hwnd(), first);
        s.show(&page(&PLAIN, 1));

        // Another owner needs another window, and takes it along when it goes.
        let owner = owner();
        s.ui.destroy(false);
        assert!(s.ui.create(owner, false));
        let second = s.ui.hwnd();
        assert!(second != first && !IsWindow(Some(first)).as_bool());
        s.show(&page(&PLAIN, 2));
        DestroyWindow(owner).expect("destroy");
        assert!(!IsWindow(Some(second)).as_bool());
        assert!(!s.ui.is_shown() && s.ui.hwnd().is_invalid());
        s.ui.update(&page(&PLAIN, 3), &composing());
        s.ui.update_input_position(caret(1, 1));
        s.ui.show();
        s.ui.hide();
        assert!(s.ui.create(NOBODY, false));
        s.show(&page(&PLAIN, 4));

        let last = s.ui.hwnd();
        s.ui.destroy(true);
        assert!(!IsWindow(Some(last)).as_bool());
        // A retired window does not outlive its `Ui` either.
        assert!(s.ui.create(NOBODY, false));
        let last = s.ui.hwnd();
        s.ui.destroy(false);
        drop(s);
        assert!(!IsWindow(Some(last)).as_bool());
    }
}

fn owner() -> HWND {
    unsafe {
        let hwnd = CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            wide!("STATIC"),
            wide!("owner"),
            WS_POPUP,
            ASIDE,
            500,
            300,
            100,
            None,
            None,
            None,
            None,
        )
        .expect("owner");
        let _ = ShowWindow(hwnd, SW_SHOWNA);
        hwnd
    }
}

#[test]
fn the_callback_may_destroy_the_window() {
    let mut s = Stage::new(|_| {});
    s.show(&page(&PLAIN, 0));
    let hwnd = s.ui.hwnd();
    let gone = hwnd.0 as usize;
    s.ui.set_callback(Some(Box::new(move |_| {
        let _ = unsafe { DestroyWindow(HWND(gone as *mut _)) };
    })));
    let second = s.candidate(1);
    s.send(WM_LBUTTONDOWN, 1, second);
    assert!(s.ui.hwnd().is_invalid());
    assert!(s.ui.create(NOBODY, false));
    s.show(&page(&PLAIN, 0));
}

#[test]
fn the_preview_sits_above_its_dialog() {
    let mut s = Stage::new(|_| {});
    s.ui.destroy(true);
    let owner = owner();
    assert!(s.ui.create(owner, true));
    s.show(&page(&PLAIN, 0));
    let mut r = RECT::default();
    unsafe { GetWindowRect(s.ui.hwnd(), &mut r) }.expect("window");
    let (w, h) = s.size();
    assert_eq!((r.left, r.top), (ASIDE + (300 - w) / 2, 500 - h));
    // Clicks do not choose anything here.
    let second = s.candidate(1);
    s.send(WM_MOUSEWHEEL, 120 << 16, second);
    assert_eq!(s.take(), []);
    let style = WINDOW_EX_STYLE(unsafe { GetWindowLongW(s.ui.hwnd(), GWL_EXSTYLE) } as u32);
    assert!(!style.contains(WS_EX_TOPMOST));
    let _ = unsafe { DestroyWindow(owner) };
}

#[test]
fn every_layout_comes_to_the_screen() {
    for layout in 0..6 {
        let mut s = Stage::new(|style| {
            style.layout_type = LayoutType::from(layout);
            style.shadow_radius = 6;
            style.shadow_color = 0x8000_0000u32 as i32;
        });
        for words in [&PLAIN, &MIXED] {
            s.show(&page(words, 3));
        }
        assert_eq!(s.frames(), 2, "layout {layout}");
        let (w, h) = s.size();
        assert!(w > 20 && h > 20, "layout {layout}: {w}x{h}");
    }
}

#[test]
fn a_slip_in_the_configuration_does_no_harm() {
    let slips: [fn(&mut UIStyle); 8] = [
        |s| s.border = 100_000,
        |s| (s.border, s.border_color) = (900, -1),
        |s| (s.round_corner, s.round_corner_ex) = (1_000_000, 1_000_000),
        |s| (s.shadow_radius, s.shadow_color) = (100_000, -1),
        |s| (s.shadow_radius, s.shadow_color, s.round_corner_ex) = (300, -1, 100_000),
        |s| (s.margin_x, s.margin_y, s.spacing) = (i32::MAX, i32::MAX, i32::MAX),
        |s| (s.min_width, s.min_height) = (60_000, 60_000),
        |s| (s.font_point, s.label_font_point) = (2_000, i32::MIN),
    ];
    for (i, slip) in slips.into_iter().enumerate() {
        let mut s = Stage::new(slip);
        s.ui.update(&page(&PLAIN, 1), &composing());
        s.ui.show();
        s.ui.update(&page(&PLAIN, 2), &composing());
        pump();
        // Corrected, the window is back at once.
        *s.ui.style_mut() = plain_style();
        s.show(&page(&PLAIN, 3));
        let (w, h) = s.size();
        assert!((50..1000).contains(&w) && (50..1000).contains(&h), "slip {i}: {w}x{h}");
    }
}

#[test]
fn threads_do_not_take_the_window_class_from_each_other() {
    warm_up();
    std::thread::scope(|scope| {
        for thread in 0..8 {
            scope.spawn(move || {
                for round in 0..150 {
                    let mut ui = Ui::new(false);
                    assert!(ui.create(NOBODY, false), "thread {thread}, round {round}: no window");
                    ui.destroy(true);
                }
            });
        }
    });
}
