// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The window itself: creation, placement next to the caret, mouse, timers and drawing.
//!
//! It is a layered window: one call hands Windows a finished picture together with size and
//! position, so what is on the screen is always complete, nothing has to wait for the
//! display, and transparent parts let the mouse through to the program below.
//!
//! Windows calls the window procedure whenever it likes, also from inside our own calls, and
//! the callback may call straight back into the owner of the window. So the state is never
//! borrowed while control is somewhere else, and the window procedure copes with finding it
//! borrowed.

use crate::dib::Dib;
use crate::geom::{Rect, Size};
use crate::layout::{self, Layout, Scaled, Screen, is_transparent};
use crate::paint::{self, Reversal, Scene};
use crate::raster::{self, Pixels, Shapes};
use crate::sys::{self, DpiScope};
use crate::text::TextEngine;
use crate::ui::UiEvent;
use std::cell::{Cell, OnceCell, RefCell};
use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;
use std::sync::{Mutex, PoisonError};
use weasel_ipc::types::{Context, HoverType, LayoutType, Status, UIStyle};
use windows::Win32::Foundation::{
    HANDLE, HINSTANCE, HMODULE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    BitBlt, ClientToScreen, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject,
    GetDC, GetMonitorInfoW, HGDIOBJ, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromRect, MonitorFromWindow, ReleaseDC, SRCCOPY, SelectObject,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
    GetModuleHandleExW,
};
use windows::Win32::System::Ole::CF_BITMAP;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture};
use windows::Win32::UI::WindowsAndMessaging::{
    CREATESTRUCTW, CreateWindowExW, DefWindowProcW, DestroyWindow, GW_HWNDPREV, GWLP_USERDATA,
    GetCursorPos, GetSystemMetrics, GetWindow, GetWindowRect, HWND_TOP,
    HWND_TOPMOST, IDC_ARROW, IsWindow, IsWindowVisible, KillTimer, LoadCursorW, MA_NOACTIVATE,
    PostMessageW, RegisterClassW, SM_CXDRAG, SM_CXICON, SM_CYDRAG, SW_HIDE, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOREDRAW, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW,
    SetTimer, SetWindowPos, ShowWindow, UnregisterClassW, WINDOW_EX_STYLE, WM_APP, WM_DESTROY,
    WM_DISPLAYCHANGE, WM_DPICHANGED, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCCREATE, WM_NCDESTROY, WM_TIMER, WNDCLASSW,
    WS_CLIPSIBLINGS, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{PCWSTR, w};

/// Ends the "pressed" look of the mark one second after a click.
const PRESSED_TIMER: usize = 20241209;
/// Hides a tip.
const HIDE_TIMER: usize = 20241107;
const WM_REFRESH: u32 = WM_APP + 1;

pub type Callback = Rc<dyn Fn(UiEvent)>;

pub struct Panel {
    /// Null, a window in use, or a retired one.
    hwnd: Cell<HWND>,
    /// For everybody else the window is gone; it is only kept, hidden, for the next `create`.
    retired: Cell<bool>,
    /// Taken with the first window, given back after the last one.
    class: OnceCell<Class>,
    in_server: bool,
    /// `SM_CXICON`, taken once like the original does.
    icon_size: i32,
    hide_timer: Cell<bool>,
    refresh_posted: Cell<bool>,
    callback: RefCell<Option<Callback>>,
    state: RefCell<State>,
}

/// Dragging of the preview window in the settings dialog.
#[derive(Default)]
struct Preview {
    on: bool,
    parent: HWND,
    positioned: bool,
    detached: bool,
    /// Pointer and window position when the button went down.
    drag: Option<(POINT, RECT)>,
}

#[derive(Default)]
struct State {
    // What is on show. The owner of the window keeps its own copies and may change them at
    // any time; `refresh` brings the two together.
    ctx: Context,
    status: Status,
    style: UIStyle,

    layout: Layout,
    reversal: Reversal,
    /// The layout does not match the content yet.
    stale: bool,
    /// The window does not show the layout yet.
    undrawn: bool,
    /// Nothing is to be seen (`hide_candidates`).
    blank: bool,

    text: Option<TextEngine>,
    shapes: Shapes,
    dib: Option<Dib>,
    /// Pictures Windows has accepted so far; for tests.
    frames: u64,

    /// Caret rectangle, physical pixels. As in the original its bottom is replaced by the top
    /// of the window once that is known.
    input: Rect,
    /// Caret position that came while the window was hidden.
    pending_move: Option<RECT>,
    /// The window stays above the caret until the candidates are gone.
    sticky: bool,
    reversed: bool,
    monitor: HMONITOR,
    dpi: u32,
    work_area: Rect,
    /// Where the picture has been put last.
    placed: Option<Rect>,
    /// Size of the real window, which may be larger than the picture; see `room_for`.
    window: Size,
    /// The window directly above ours after it had been brought to the top.
    above: Option<HWND>,
    /// Moves the real window aside; for tests only.
    shift: (i32, i32),

    last_count: usize,
    hover: Option<usize>,
    last_cursor: POINT,
    bar_scale: f32,
    preview: Preview,
}

impl State {
    fn scale(&self) -> f32 {
        (f64::from(self.dpi) / 96.0) as f32
    }

    fn px(&self) -> Scaled {
        Scaled::new(&self.style, self.scale())
    }

    fn reversal(&self) -> Option<&Reversal> {
        self.reversed.then_some(&self.reversal)
    }

    fn candidate_box(&self, i: usize) -> Rect {
        paint::candidate_box(&self.layout, self.reversal(), i)
    }

    fn highlighted(&self) -> Option<usize> {
        paint::highlighted(&self.ctx, self.layout.candidates.len())
    }

    fn candidate_at(&self, x: i32, y: i32) -> Option<usize> {
        (0..self.layout.candidates.len()).find(|&i| self.candidate_box(i).contains(x, y))
    }

    /// Finds the monitor of the caret, or of the settings dialog; true if it is another one.
    fn find_monitor(&mut self) -> bool {
        let monitor = unsafe {
            if self.preview.on {
                MonitorFromWindow(self.preview.parent, MONITOR_DEFAULTTONEAREST)
            } else {
                MonitorFromRect(&to_win32(self.input), MONITOR_DEFAULTTONEAREST)
            }
        };
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        if unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
            self.work_area = from_win32(info.rcWork);
        }
        let changed = monitor != self.monitor;
        self.monitor = monitor;
        let dpi = sys::dpi_for_monitor(monitor);
        if dpi != self.dpi {
            self.dpi = dpi;
            self.stale = true;
        }
        changed
    }

    /// Makes the layout match the content.
    fn relayout(&mut self, in_server: bool, icon_size: i32) {
        if !self.stale {
            return;
        }
        let text = self.text.get_or_insert_with(TextEngine::new);
        text.configure(&self.style, self.dpi);
        let scale = (f64::from(self.dpi) / 96.0) as f32;
        let screen = Screen { scale, icon: icon_size, work_area: self.work_area };
        self.layout = layout::compute(&self.style, &self.ctx, &self.status, &screen, text);
        self.reversal = Reversal::new(&self.layout, &self.ctx);
        self.blank = paint::is_blank(&self.style, &self.ctx, &self.status, in_server, scale);
        self.stale = false;
        self.undrawn = true;
    }

    /// `_Reposition`: where the window goes. `moved` tells that the caret position is new.
    fn reposition(&mut self, moved: bool) -> (i32, i32) {
        let px = self.px();
        let l = &self.layout;
        let work = self.work_area;
        let max_x = work.right - l.size.cx;
        let max_y = work.bottom - l.size.cy;
        let no_shadow_color = is_transparent(self.style.shadow_color);
        let mut x = self.input.left;
        let mut y = self.input.bottom;
        if px.shadow_radius != 0 {
            // Line the visible panel up with the caret, not the edge of its shadow.
            x -= if px.shadow_offset_x >= 0 || no_shadow_color { l.offset_x } else { l.offset_x / 2 };
            if moved {
                y -= if px.shadow_offset_y > 0 || no_shadow_color {
                    l.offset_y
                } else {
                    l.offset_y / 2
                };
            }
        }
        if self.style.layout_type == LayoutType::VerticalText
            && !self.style.vertical_text_left_to_right
        {
            // Columns run to the left of the caret.
            x += l.offset_x - l.size.cx;
            if px.shadow_offset_x < 0 {
                x += l.offset_x;
            }
        }
        if moved {
            self.set_reversed(false);
        }
        let l = &self.layout;
        x = x.min(max_x).max(work.left);
        if y > max_y || self.sticky {
            self.sticky = true;
            y = self.input.top - l.size.cy - 6;
            if px.shadow_radius != 0 && px.shadow_offset_y > 0 {
                y -= px.shadow_offset_y;
            }
            if px.shadow_radius > 0 {
                y += if px.shadow_offset_y < 0 || no_shadow_color {
                    l.offset_y
                } else {
                    l.offset_y / 2
                };
            }
            self.set_reversed(paint::can_reverse(&self.style));
        }
        y = y.max(work.top);
        self.input.bottom = y;
        (x, y)
    }

    fn set_reversed(&mut self, on: bool) {
        // Whether this changes the picture is decided at the end of a move, see `settle`.
        self.reversed = on;
    }

    /// `MoveTo`: takes in a new caret position. None if the window can stay where it is.
    fn move_to(&mut self, rc: RECT, in_server: bool, icon_size: i32) -> Option<(i32, i32)> {
        let new_input = Rect::new(rc.left, rc.top, rc.right, rc.bottom + 6);
        let far = |a: i32, b: i32| a.saturating_sub(b).saturating_abs() > 50;
        let release =
            self.ctx.is_empty() || far(rc.left, self.input.left) || far(rc.top, self.input.top);
        if release && self.sticky {
            self.sticky = false;
            self.input = new_input;
        } else if self.style.ascii_tip_follow_cursor
            && self.ctx.is_empty()
            && !self.status.composing
            && self.layout.show_icon
        {
            let mut p = POINT::default();
            let _ = unsafe { GetCursorPos(&mut p) };
            self.input = Rect::new(p.x - icon_size, p.y - icon_size, p.x, p.y);
        } else if rc.left == self.input.left
            && rc.bottom != self.input.bottom
            && rc.bottom.saturating_sub(self.input.bottom).saturating_abs() < 6
            && !self.layout.show_icon
        {
            // The same line with a caret a few pixels taller or shorter: keep still.
            return None;
        } else {
            self.input = new_input;
        }
        let was_reversed = self.reversed;
        let changed = self.find_monitor();
        let mut at = self.reposition(true);
        if changed {
            // Another DPI, and for the full-screen layouts another screen to fill.
            self.stale |= layout::is_fullscreen(self.style.layout_type);
            if self.stale {
                self.relayout(in_server, icon_size);
                at = self.reposition(false);
            }
        }
        if self.reversed != was_reversed {
            self.undrawn = true;
        }
        Some(at)
    }

    /// Size of the real window for a picture. A new size costs Windows more than a new picture,
    /// so it does not follow every change: there is a little room to spare, and what is not
    /// needed stays transparent, for the eye as well as for the mouse.
    fn room_for(&self, picture: Size, hidden: bool) -> Size {
        let up = |v: i32, step: i32| (v.max(1) + step - 1) / step * step;
        let need = Size { cx: up(picture.cx, 64), cy: up(picture.cy, 32) };
        let both = Size { cx: need.cx.max(self.window.cx), cy: need.cy.max(self.window.cy) };
        let area = |s: Size| i64::from(s.cx) * i64::from(s.cy);
        if hidden || area(both) > 4 * area(need) { need } else { both }
    }

    /// Draws the picture into a bitmap that has room for the whole window.
    fn draw(&mut self, icon_size: i32, window: Size) -> windows::core::Result<()> {
        let size = self.layout.size;
        let scale = self.scale();
        let dib = Dib::reserve(&mut self.dib, window)?;
        dib.drawn(size);
        let stride = dib.stride();
        let px = Pixels { data: dib.pixels(), stride, width: size.cx, height: size.cy };
        let text = self.text.as_mut();
        raster::draw(px, &mut self.shapes, text, &self.style, scale, |frame| {
            if self.blank {
                return;
            }
            let reversal = self.reversed.then_some(&self.reversal);
            Scene {
                style: &self.style,
                ctx: &self.ctx,
                status: &self.status,
                layout: &self.layout,
                scale,
                icon_size,
                reversal,
                hover: self.hover,
                bar_scale: self.bar_scale,
            }
            .paint(frame);
            if self.style.back_color as u32 >> 24 == 0 {
                // Text without a background: the mouse has to find the candidates all the same.
                for i in 0..self.layout.candidates.len() {
                    frame.make_solid(paint::candidate_box(&self.layout, reversal, i));
                }
                if let Some((a, b)) = paint::page_arrows(&self.layout, &self.style, reversal) {
                    frame.make_solid(a);
                    frame.make_solid(b);
                }
            }
        });
        Ok(())
    }
}

fn to_win32(rc: Rect) -> RECT {
    RECT { left: rc.left, top: rc.top, right: rc.right, bottom: rc.bottom }
}

fn from_win32(rc: RECT) -> Rect {
    Rect::new(rc.left, rc.top, rc.right, rc.bottom)
}

/// Programs that are not DPI aware see a scaled-down desktop and report carets in those
/// coordinates. Must be called before entering a `DpiScope`.
fn to_physical(rc: RECT) -> RECT {
    unsafe {
        let monitor = MonitorFromRect(&rc, MONITOR_DEFAULTTONEAREST);
        let frame = || {
            let mut info =
                MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            GetMonitorInfoW(monitor, &mut info).as_bool().then_some(info.rcMonitor)
        };
        let Some(seen) = frame() else { return rc };
        let real = {
            let _dpi = DpiScope::enter();
            frame()
        };
        let Some(real) = real else { return rc };
        if seen == real {
            return rc;
        }
        let map = |v: i32, from: i32, size: i32, to: i32, real_size: i32| {
            if size <= 0 {
                return v;
            }
            (i64::from(v - from) * i64::from(real_size) / i64::from(size)) as i32 + to
        };
        let x = |v| map(v, seen.left, seen.right - seen.left, real.left, real.right - real.left);
        let y = |v| map(v, seen.top, seen.bottom - seen.top, real.top, real.bottom - real.top);
        RECT { left: x(rc.left), top: y(rc.top), right: x(rc.right), bottom: y(rc.bottom) }
    }
}

// ---- things that must not be released inside DllMain ----------------------------------

struct Parked {
    _text: Option<TextEngine>,
    _dib: Option<Dib>,
}

thread_local! {
    /// Graphics objects of windows that went away under the loader lock, waiting for a better
    /// moment. Never destroyed with the thread, because that is the same bad moment.
    static PARKED: RefCell<ManuallyDrop<Vec<Parked>>> =
        const { RefCell::new(ManuallyDrop::new(Vec::new())) };
}

fn release_parked() {
    if sys::loader_lock_held() {
        return;
    }
    let parked = PARKED.with(|p| match p.try_borrow_mut() {
        Ok(mut p) => std::mem::take(&mut **p),
        Err(_) => Vec::new(),
    });
    drop(parked);
}

// ---- window class -------------------------------------------------------------------

fn module() -> HINSTANCE {
    let mut module = HMODULE::default();
    let address = window_proc as *const () as *const u16;
    let flags =
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
    let _ = unsafe { GetModuleHandleExW(flags, PCWSTR(address), &mut module) };
    module.into()
}

/// The address is part of the name: a class outlives the DLL that registered it, and must not
/// be found again by a copy of the DLL loaded to another place.
fn class_name() -> Vec<u16> {
    format!("WeaselRsPanel.{:x}\0", window_proc as *const () as usize).encode_utf16().collect()
}

/// Panels that need the window class. The first one registers it and the last one removes it,
/// both under this lock, so that no thread loses the class it is about to use.
static CLASS_USERS: Mutex<usize> = Mutex::new(0);

/// Keeps the window class registered.
struct Class;

impl Class {
    fn enlist() -> Class {
        let name = class_name();
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: module(),
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default(),
            lpszClassName: PCWSTR(name.as_ptr()),
            ..Default::default()
        };
        let mut users = CLASS_USERS.lock().unwrap_or_else(PoisonError::into_inner);
        *users += 1;
        // Fails if the class is there already, which is just as good.
        unsafe { RegisterClassW(&class) };
        Class
    }
}

impl Drop for Class {
    fn drop(&mut self) {
        // At the end of a program the other threads are gone, one of them perhaps with the lock.
        if sys::loader_lock_held() {
            return;
        }
        let (name, module) = (class_name(), module());
        let mut users = CLASS_USERS.lock().unwrap_or_else(PoisonError::into_inner);
        *users = users.saturating_sub(1);
        if *users == 0 {
            let _ = unsafe { UnregisterClassW(PCWSTR(name.as_ptr()), Some(module)) };
        }
    }
}

fn create_window(panel: &Panel, parent: HWND, preview: bool) -> HWND {
    let _dpi = DpiScope::enter();
    let name = class_name();
    let name = PCWSTR(name.as_ptr());
    let instance = module();
    let mut ex_style: WINDOW_EX_STYLE =
        WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED;
    if !preview {
        ex_style |= WS_EX_TOPMOST;
    }
    // Some hosts hand out a window that cannot be an owner; an unowned one still works.
    for parent in [Some(parent).filter(|p| !p.is_invalid()), None] {
        unsafe {
            let created = CreateWindowExW(
                ex_style,
                name,
                w!("WeaselPanel"),
                WS_POPUP | WS_CLIPSIBLINGS,
                0,
                0,
                10,
                10,
                parent,
                None,
                Some(instance),
                Some((panel as *const Panel).cast::<c_void>()),
            );
            if let Ok(hwnd) = created {
                return hwnd;
            }
        }
    }
    HWND::default()
}

#[cfg(target_pointer_width = "64")]
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowLongPtrW as get_window_long, SetWindowLongPtrW as set_window_long,
};
#[cfg(target_pointer_width = "32")]
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowLongW as get_window_long, SetWindowLongW as set_window_long,
};

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let handled = catch_unwind(AssertUnwindSafe(|| unsafe {
        if msg == WM_NCCREATE {
            let create = &*(lp.0 as *const CREATESTRUCTW);
            let panel = create.lpCreateParams.cast::<Panel>();
            // The window keeps its panel alive until WM_NCDESTROY.
            Rc::increment_strong_count(panel);
            set_window_long(hwnd, GWLP_USERDATA, panel as _);
            return None;
        }
        let panel = get_window_long(hwnd, GWLP_USERDATA) as *const Panel;
        if panel.is_null() {
            return None;
        }
        if msg == WM_NCDESTROY {
            set_window_long(hwnd, GWLP_USERDATA, 0);
            let panel = Rc::from_raw(panel);
            panel.window_gone(hwnd);
            return None;
        }
        // One more reference for the time of the message: the callback may destroy the window
        // and its owner.
        Rc::increment_strong_count(panel);
        let panel = Rc::from_raw(panel);
        panel.message(hwnd, msg, wp, lp)
    }));
    match handled {
        Ok(Some(result)) => result,
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

impl Panel {
    pub fn new(in_server: bool) -> Rc<Panel> {
        release_parked();
        Rc::new(Panel {
            hwnd: Cell::new(HWND::default()),
            retired: Cell::new(false),
            class: OnceCell::new(),
            in_server,
            icon_size: unsafe { GetSystemMetrics(SM_CXICON) }.max(1),
            hide_timer: Cell::new(false),
            refresh_posted: Cell::new(false),
            callback: RefCell::new(None),
            state: RefCell::new(State { dpi: 96, bar_scale: 1.0, ..State::default() }),
        })
    }

    pub fn hwnd(&self) -> Option<HWND> {
        self.any_window().filter(|_| !self.retired.get())
    }

    /// The window, whether in use or retired.
    fn any_window(&self) -> Option<HWND> {
        let hwnd = self.hwnd.get();
        (!hwnd.is_invalid() && unsafe { IsWindow(Some(hwnd)) }.as_bool()).then_some(hwnd)
    }

    pub fn is_visible(&self) -> bool {
        self.hwnd().is_some_and(|h| unsafe { IsWindowVisible(h) }.as_bool())
    }

    pub fn is_counting_down(&self) -> bool {
        self.hide_timer.get()
    }

    pub fn is_reversed(&self) -> bool {
        self.state.try_borrow().is_ok_and(|s| s.reversed)
    }

    pub fn set_callback(&self, callback: Option<Callback>) {
        let old = self.callback.replace(callback);
        drop(old);
    }

    pub fn set_shift(&self, dx: i32, dy: i32) {
        if let Ok(mut s) = self.state.try_borrow_mut() {
            s.shift = (dx, dy);
        }
    }

    pub fn set_preview(&self, on: bool) {
        if let Ok(mut s) = self.state.try_borrow_mut() {
            s.preview.on = on;
        }
    }

    pub fn create(self: &Rc<Self>, parent: HWND, preview: bool) -> bool {
        if sys::loader_lock_held() {
            return false;
        }
        release_parked();
        if self.hwnd().is_some() {
            return true;
        }
        // A preview window differs in its style, and an owner cannot be exchanged.
        let same = self.state.try_borrow().is_ok_and(|s| {
            !preview && !s.preview.on && s.preview.parent == parent
        });
        if !same {
            self.destroy_window();
        }
        if let Ok(mut s) = self.state.try_borrow_mut() {
            s.preview = Preview { on: preview, parent, ..Preview::default() };
            s.hover = None;
            s.last_cursor = POINT { x: -1, y: -1 };
            let _dpi = DpiScope::enter();
            let _ = unsafe { GetCursorPos(&mut s.last_cursor) };
        }
        self.retired.set(false);
        if self.any_window().is_none() {
            self.class.get_or_init(Class::enlist);
            self.hwnd.set(create_window(self, parent, preview));
        }
        !self.hwnd.get().is_invalid()
    }

    /// Takes the window out of use. The text service does this after every composition, and
    /// creating a window takes longer than everything a key needs, so it is only hidden and
    /// serves again if the next one has the same owner.
    pub fn retire_window(&self) {
        let Some(hwnd) = self.hwnd() else { return };
        self.hide();
        self.stop_timers();
        if unsafe { GetCapture() } == hwnd {
            let _ = unsafe { ReleaseCapture() };
        }
        self.forget_place();
        self.retired.set(true);
    }

    pub fn destroy_window(&self) {
        self.stop_timers();
        if let Some(hwnd) = self.any_window() {
            let _ = unsafe { DestroyWindow(hwnd) };
        }
        self.hwnd.set(HWND::default());
        self.retired.set(false);
    }

    /// The next window starts without the history of this one.
    fn forget_place(&self) {
        if let Ok(mut s) = self.state.try_borrow_mut() {
            s.hover = None;
            s.bar_scale = 1.0;
            s.sticky = false;
            s.preview.drag = None;
            s.placed = None;
            s.above = None;
        }
        self.refresh_posted.set(false);
    }

    /// Gives fonts, pictures and devices back.
    pub fn release(&self) {
        let Ok(mut s) = self.state.try_borrow_mut() else { return };
        let parked = Parked { _text: s.text.take(), _dib: s.dib.take() };
        s.shapes = Shapes::default();
        s.stale = true;
        drop(s);
        if sys::loader_lock_held() {
            PARKED.with(|p| match p.try_borrow_mut() {
                Ok(mut p) => p.push(parked),
                Err(_) => std::mem::forget(parked),
            });
        }
    }

    /// The window is gone, by our own hand or together with its owner.
    fn window_gone(&self, hwnd: HWND) {
        self.stop_timers();
        if self.hwnd.get() == hwnd {
            self.hwnd.set(HWND::default());
            self.retired.set(false);
        }
        self.forget_place();
        if let Ok(mut s) = self.state.try_borrow_mut() {
            s.window = Size::default();
            s.undrawn = true;
        }
    }

    fn stop_timers(&self) {
        let hwnd = self.hwnd.get();
        self.hide_timer.set(false);
        if !hwnd.is_invalid() {
            for id in [PRESSED_TIMER, HIDE_TIMER] {
                // Killing a timer that is not running does nothing.
                let _ = unsafe { KillTimer(Some(hwnd), id) };
            }
        }
    }

    /// Pictures shown so far and the rectangles of the current one.
    pub fn facts(&self) -> (u64, Vec<i32>) {
        let state = self.state.try_borrow();
        state.map_or((0, Vec::new()), |s| (s.frames, crate::offscreen::numbers(&s.layout)))
    }

    /// Takes over new content; the window follows at once if it is visible, and as soon as it
    /// is shown if not.
    pub fn refresh(&self, ctx: &Context, status: &Status, style: &UIStyle) {
        let Some(hwnd) = self.hwnd() else { return };
        if sys::loader_lock_held() {
            return;
        }
        match self.state.try_borrow_mut() {
            Ok(mut s) => {
                if s.ctx != *ctx {
                    s.ctx = ctx.clone();
                    s.stale = true;
                }
                if s.status != *status {
                    s.status = status.clone();
                    s.stale = true;
                }
                if s.style != *style {
                    s.style = style.clone();
                    s.stale = true;
                }
                // The first layout, also of empty content, has to be computed some time.
                s.stale |= s.layout.size.cx == 0;
                let count = s.ctx.cinfo.candies.len();
                if s.last_count > 0 && count == 0 {
                    s.sticky = false;
                }
                s.last_count = count;
            }
            Err(_) => return self.post_refresh(hwnd),
        }
        if self.is_visible() {
            self.settle(hwnd, None, false);
        }
    }

    fn post_refresh(&self, hwnd: HWND) {
        if !self.refresh_posted.get() {
            let posted = unsafe { PostMessageW(Some(hwnd), WM_REFRESH, WPARAM(0), LPARAM(0)) };
            self.refresh_posted.set(posted.is_ok());
        }
    }

    pub fn move_to(&self, rc: RECT) {
        let Some(hwnd) = self.hwnd() else { return };
        if sys::loader_lock_held() {
            return;
        }
        let rc = to_physical(rc);
        if self.is_visible() {
            self.settle(hwnd, Some(rc), false);
        } else if let Ok(mut s) = self.state.try_borrow_mut() {
            // Nobody sees the window; one computation when it is shown is enough.
            s.pending_move = Some(rc);
        }
    }

    pub fn show(&self) {
        let Some(hwnd) = self.hwnd() else { return };
        if sys::loader_lock_held() {
            return;
        }
        self.settle(hwnd, None, true);
    }

    pub fn hide(&self) {
        let Some(hwnd) = self.hwnd() else { return };
        if !sys::loader_lock_held() && unsafe { IsWindowVisible(hwnd) }.as_bool() {
            let _ = unsafe { ShowWindow(hwnd, SW_HIDE) };
        }
    }

    pub fn show_with_timeout(&self, ms: u32) {
        let Some(hwnd) = self.hwnd() else { return };
        self.show();
        let id = unsafe { SetTimer(Some(hwnd), HIDE_TIMER, ms, None) };
        self.hide_timer.set(id != 0);
    }

    /// Brings layout, picture, size and position up to date, doing only what is needed.
    fn settle(&self, hwnd: HWND, move_to: Option<RECT>, show: bool) {
        let _dpi = DpiScope::enter();
        let hidden = !unsafe { IsWindowVisible(hwnd) }.as_bool();
        let (at, window, picture, preview);
        {
            let Ok(mut state) = self.state.try_borrow_mut() else {
                return self.post_refresh(hwnd);
            };
            let s = &mut *state;
            if s.monitor.is_invalid() || s.stale {
                s.find_monitor();
            }
            let was_reversed = s.reversed;
            let new_layout = s.stale || s.placed.is_none();
            s.relayout(self.in_server, self.icon_size);
            let mut corner = None;
            preview = s.preview.on;
            if !preview {
                if let Some(rc) = move_to.or(s.pending_move.take()) {
                    corner = s.move_to(rc, self.in_server, self.icon_size);
                }
                if corner.is_none() && new_layout {
                    corner = Some(s.reposition(false));
                }
            } else if !s.preview.positioned && !s.preview.detached {
                corner = self.preview_position(s);
                s.preview.positioned = corner.is_some();
            }
            s.undrawn |= s.reversed != was_reversed;
            let size = s.layout.size;
            if size.cx <= 0 || size.cy <= 0 {
                return;
            }
            let before = s.placed.map(|r| (r.left, r.top));
            let (x, y) = match corner {
                Some((x, y)) => (x + s.shift.0, y + s.shift.1),
                None => before.unwrap_or_default(),
            };
            window = s.room_for(size, hidden);
            if s.undrawn && s.draw(self.icon_size, window).is_err() {
                return;
            }
            // Out of the state while Windows works with it; that can call the window procedure.
            picture = if s.undrawn { s.dib.take() } else { None };
            s.undrawn = false;
            s.placed = Some(Rect::at(x, y, size));
            at = (before != Some((x, y))).then_some(POINT { x, y });
        }
        if let Some(dib) = picture {
            let shown = dib.show(hwnd, at, window);
            if let Ok(mut s) = self.state.try_borrow_mut() {
                if shown.is_ok() {
                    s.frames += 1;
                    s.window = window;
                } else {
                    // Tried again, position included, with the next change.
                    s.undrawn = true;
                    s.placed = None;
                }
                s.dib.get_or_insert(dib);
            }
        } else if let Some(p) = at {
            let flags = SWP_NOACTIVATE | SWP_NOREDRAW | SWP_NOZORDER | SWP_NOSIZE;
            let _ = unsafe { SetWindowPos(hwnd, None, p.x, p.y, 0, 0, flags) };
        }
        self.raise(hwnd, show && hidden, preview);
    }

    /// Shows the window, and keeps it above windows that have come to the top since.
    fn raise(&self, hwnd: HWND, showing: bool, preview: bool) {
        let above = || unsafe { GetWindow(hwnd, GW_HWNDPREV) }.ok();
        let known = self.state.try_borrow().is_ok_and(|s| s.above == above());
        if !showing && (known || preview) {
            return;
        }
        let mut flags = SWP_NOACTIVATE | SWP_NOREDRAW | SWP_NOMOVE | SWP_NOSIZE;
        if showing {
            flags |= SWP_SHOWWINDOW;
        }
        let place = if preview {
            flags |= SWP_NOOWNERZORDER;
            HWND_TOP
        } else {
            HWND_TOPMOST
        };
        let _ = unsafe { SetWindowPos(hwnd, Some(place), 0, 0, 0, 0, flags) };
        if let Ok(mut s) = self.state.try_borrow_mut() {
            s.above = above();
        }
    }

    /// Redraws after a change that leaves the layout alone.
    fn repaint(&self, hwnd: HWND) {
        if let Ok(mut s) = self.state.try_borrow_mut() {
            s.undrawn = true;
        }
        if self.is_visible() {
            self.settle(hwnd, None, false);
        }
    }

    /// Centred above the settings dialog.
    fn preview_position(&self, s: &State) -> Option<(i32, i32)> {
        let mut parent = RECT::default();
        unsafe { GetWindowRect(s.preview.parent, &mut parent) }.ok()?;
        let size = s.layout.size;
        Some((
            parent.left + (parent.right - parent.left - size.cx) / 2,
            parent.top - size.cy,
        ))
    }

    pub fn reposition_preview(&self) {
        let Some(hwnd) = self.hwnd() else { return };
        let _dpi = DpiScope::enter();
        let (x, y) = {
            let Ok(mut s) = self.state.try_borrow_mut() else { return };
            if !s.preview.on || s.preview.detached || s.layout.size.cx == 0 {
                return;
            }
            let Some((x, y)) = self.preview_position(&s) else { return };
            s.preview.positioned = true;
            let size = s.layout.size;
            if s.placed == Some(Rect::at(x, y, size)) {
                return;
            }
            s.placed = Some(Rect::at(x, y, size));
            (x, y)
        };
        let flags = SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER;
        let _ = unsafe { SetWindowPos(hwnd, Some(HWND_TOP), x, y, 0, 0, flags) };
    }

    // ---- messages ---------------------------------------------------------------------

    fn call(&self, event: UiEvent) {
        let callback = self.callback.try_borrow().ok().and_then(|c| c.clone());
        if let Some(callback) = callback {
            callback(event);
        }
    }

    fn message(&self, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        let (x, y) = (lp.0 as i16 as i32, (lp.0 >> 16) as i16 as i32);
        match msg {
            WM_REFRESH => {
                self.refresh_posted.set(false);
                if self.is_visible() {
                    self.settle(hwnd, None, false);
                }
            }
            WM_MOUSEACTIVATE => return Some(LRESULT(MA_NOACTIVATE as isize)),
            WM_MOUSEMOVE => self.mouse_move(hwnd, x, y),
            WM_LBUTTONDOWN => self.button_down(hwnd, x, y),
            WM_LBUTTONUP => self.button_up(hwnd, x, y),
            WM_MOUSEWHEEL => {
                let delta = (wp.0 >> 16) as i16;
                let preview = self.state.try_borrow().is_ok_and(|s| s.preview.on);
                if delta != 0 && !preview {
                    self.call(UiEvent { scroll_next: Some(delta < 0), ..UiEvent::default() });
                }
            }
            WM_DPICHANGED | WM_DISPLAYCHANGE => {
                // While we move the window ourselves the new DPI is known already. The
                // rectangle Windows suggests is a guess; the layout knows better.
                if let Ok(mut s) = self.state.try_borrow_mut() {
                    let dpi = s.dpi;
                    s.find_monitor();
                    if s.dpi == dpi {
                        return Some(LRESULT(0));
                    }
                }
                self.post_refresh(hwnd);
            }
            WM_TIMER => match wp.0 {
                PRESSED_TIMER => {
                    let _ = unsafe { KillTimer(Some(hwnd), PRESSED_TIMER) };
                    if let Ok(mut s) = self.state.try_borrow_mut() {
                        s.bar_scale = 1.0;
                    }
                    self.repaint(hwnd);
                }
                HIDE_TIMER => {
                    let _ = unsafe { KillTimer(Some(hwnd), HIDE_TIMER) };
                    self.hide_timer.set(false);
                    self.hide();
                }
                _ => return None,
            },
            WM_DESTROY => {
                if unsafe { GetCapture() } == hwnd {
                    let _ = unsafe { ReleaseCapture() };
                }
            }
            _ => return None,
        }
        Some(LRESULT(0))
    }

    fn mouse_move(&self, hwnd: HWND, x: i32, y: i32) {
        let mut hover_on = None;
        let mut redraw = false;
        {
            let Ok(mut state) = self.state.try_borrow_mut() else { return };
            let s = &mut *state;
            if s.preview.on {
                if let Some((start, window)) = s.preview.drag {
                    let mut p = POINT::default();
                    let _ = unsafe { GetCursorPos(&mut p) };
                    let (left, top) = (window.left + p.x - start.x, window.top + p.y - start.y);
                    if let Some(old) = s.placed {
                        s.placed = Some(old.moved(left - old.left, top - old.top));
                    }
                    drop(state);
                    let flags = SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER;
                    let _ = unsafe { SetWindowPos(hwnd, None, left, top, 0, 0, flags) };
                }
                return;
            }
            if s.style.hover_type == HoverType::None {
                return;
            }
            // Windows sends this message also when the window moves under a resting pointer.
            let mut cursor = POINT { x, y };
            let _ = unsafe { ClientToScreen(hwnd, &mut cursor) };
            if cursor == s.last_cursor {
                return;
            }
            s.last_cursor = cursor;
            let on = s.candidate_at(x, y);
            let before = s.hover;
            match on {
                None => s.hover = None,
                Some(i) if Some(i) == s.highlighted() => {
                    if s.style.hover_type == HoverType::SemiHilite {
                        s.hover = None;
                    }
                }
                Some(i) if s.style.hover_type == HoverType::Hilite => hover_on = Some(i),
                Some(i) => s.hover = Some(i),
            }
            redraw |= s.hover != before;
        }
        if redraw {
            self.repaint(hwnd);
        }
        if hover_on.is_some() {
            self.call(UiEvent { hover: hover_on, ..UiEvent::default() });
        }
    }

    fn button_down(&self, hwnd: HWND, x: i32, y: i32) {
        let mut event = None;
        let mut pressed = false;
        let mut capture = None;
        {
            let Ok(mut state) = self.state.try_borrow_mut() else { return };
            let s = &mut *state;
            if s.preview.on {
                let (mut p, mut rc) = (POINT::default(), RECT::default());
                unsafe {
                    let _ = GetCursorPos(&mut p);
                    let _ = GetWindowRect(hwnd, &mut rc);
                }
                s.preview.drag = Some((p, rc));
                s.preview.detached = true;
                drop(state);
                unsafe { SetCapture(hwnd) };
                return;
            }
            if s.blank || s.layout.candidates.is_empty() {
                return;
            }
            if s.style.click_to_capture {
                capture = Some(capture_area(s, x, y));
            }
            let info = &s.ctx.cinfo;
            if let Some((prev, next)) = paint::page_arrows(&s.layout, &s.style, s.reversal()) {
                if info.current_page != 0 && prev.contains(x, y) {
                    event = Some(UiEvent { next_page: Some(false), ..UiEvent::default() });
                } else if !info.is_last_page && next.contains(x, y) {
                    event = Some(UiEvent { next_page: Some(true), ..UiEvent::default() });
                }
            }
            if event.is_none()
                && let Some(i) = s.candidate_at(x, y)
            {
                s.bar_scale = 0.8;
                pressed = true;
                if usize::try_from(info.highlighted) != Ok(i) {
                    event = Some(UiEvent { hover: Some(i), ..UiEvent::default() });
                }
            }
        }
        if let Some(rc) = capture {
            copy_to_clipboard(hwnd, rc);
        }
        match event {
            Some(event) => self.call(event),
            None if pressed => self.repaint(hwnd),
            None => {}
        }
        // The callback may have destroyed the window.
        if pressed && self.hwnd() == Some(hwnd) {
            unsafe { SetTimer(Some(hwnd), PRESSED_TIMER, 1000, None) };
        }
    }

    fn button_up(&self, hwnd: HWND, x: i32, y: i32) {
        let selected;
        {
            let Ok(mut state) = self.state.try_borrow_mut() else { return };
            let s = &mut *state;
            if s.preview.on {
                let Some((start, _)) = s.preview.drag.take() else { return };
                let mut p = POINT::default();
                let near = unsafe {
                    let _ = GetCursorPos(&mut p);
                    (p.x - start.x).abs() < GetSystemMetrics(SM_CXDRAG)
                        && (p.y - start.y).abs() < GetSystemMetrics(SM_CYDRAG)
                };
                if near {
                    // A click without a drag puts the preview back to its dialog.
                    s.preview.detached = false;
                }
                drop(state);
                let _ = unsafe { ReleaseCapture() };
                if near {
                    self.reposition_preview();
                }
                return;
            }
            if s.blank || s.layout.candidates.is_empty() {
                return;
            }
            let Some(i) = s.highlighted() else { return };
            s.bar_scale = 1.0;
            selected = s.candidate_box(i).contains(x, y).then_some(i);
        }
        let _ = unsafe { KillTimer(Some(hwnd), PRESSED_TIMER) };
        let Some(i) = selected else {
            self.repaint(hwnd);
            return;
        };
        let has_callback = self.callback.try_borrow().is_ok_and(|c| c.is_some());
        if !has_callback {
            return;
        }
        self.call(UiEvent { select: Some(i), ..UiEvent::default() });
        let composing = self.state.try_borrow().is_ok_and(|s| s.status.composing);
        if !composing {
            self.retire_window();
        }
    }

}

/// What a click copies: the highlighted candidate if it is hit, else the whole panel with a
/// little of the room around it.
fn capture_area(s: &State, x: i32, y: i32) -> Rect {
    if let Some(i) = s.highlighted() {
        let rc = s.candidate_box(i);
        if rc.contains(x, y) {
            return rc;
        }
    }
    let rc = Rect::at(0, 0, s.layout.size);
    let px = s.px();
    if !is_transparent(s.style.shadow_color) || px.shadow_radius == 0 {
        return rc;
    }
    let gap = if s.style.shadow_offset_x == 0 && s.style.shadow_offset_y == 0 {
        2 * px.shadow_radius
    } else {
        px.shadow_radius + px.shadow_radius / 2
    };
    let extra = |padding: i32, offset: i32, margin: i32| {
        (padding + offset.abs() + gap - margin.abs()).max(0)
    };
    let dx = extra(px.hilite_padding_x, px.shadow_offset_x, px.margin_x);
    let dy = extra(px.hilite_padding_y, px.shadow_offset_y, px.margin_y);
    rc.inflated(dx - s.layout.offset_x, dy - s.layout.offset_y)
}

/// Copies a part of the window, as it appears on the screen, to the clipboard.
fn copy_to_clipboard(hwnd: HWND, rc: Rect) {
    if rc.width() <= 0 || rc.height() <= 0 {
        return;
    }
    unsafe {
        let mut origin = POINT { x: rc.left, y: rc.top };
        let _ = ClientToScreen(hwnd, &mut origin);
        if OpenClipboard(Some(hwnd)).is_err() {
            return;
        }
        let screen = GetDC(None);
        let memory = CreateCompatibleDC(Some(screen));
        let bitmap = CreateCompatibleBitmap(screen, rc.width(), rc.height());
        if !memory.is_invalid() && !bitmap.is_invalid() {
            let old: HGDIOBJ = SelectObject(memory, bitmap.into());
            let _ = BitBlt(
                memory,
                0,
                0,
                rc.width(),
                rc.height(),
                Some(screen),
                origin.x,
                origin.y,
                SRCCOPY,
            );
            SelectObject(memory, old);
            let _ = EmptyClipboard();
            // On success the clipboard owns the bitmap.
            if SetClipboardData(CF_BITMAP.0.into(), Some(HANDLE(bitmap.0))).is_err() {
                let _ = DeleteObject(bitmap.into());
            }
        } else if !bitmap.is_invalid() {
            let _ = DeleteObject(bitmap.into());
        }
        let _ = DeleteDC(memory);
        ReleaseDC(None, screen);
        let _ = CloseClipboard();
    }
}

