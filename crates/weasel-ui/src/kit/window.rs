// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Puts a scene on the screen: as a window of its own, or as a menu that goes away when something else is clicked.
use super::paint::{Area, Painter, Tools};
use super::ui::{Input, Key, Memory, Theme, Ui};
use crate::dib::Dib;
use crate::geom::Size;
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::{DVASPECT_CONTENT, FORMATETC, IDataObject, TYMED_HGLOBAL};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Ole::*;
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Controls::{MARGINS, WM_MOUSELEAVE};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

/// The least time between two pictures. Screens show 165 a second and more, and nobody sees a difference, except in how warm
/// the computer gets.
const PICTURE: Duration = Duration::from_millis(15);
/// The same while the user works in another window.
const BEHIND: Duration = Duration::from_millis(60);

/// Does the user work with this window? If there is no such window at all, as on a desktop that is not shown, it is taken for
/// that: the tests measure the worst case there.
fn in_front(hwnd: HWND) -> bool {
    let front = unsafe { GetForegroundWindow() };
    front == hwnd || front.is_invalid()
}

/// What a scene wants from its window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Close,
    Minimize,
}

/// Something that fills a window.
pub trait Scene {
    fn theme(&self) -> Theme;
    /// In units of 1/96 inch.
    fn size(&self) -> (f32, f32);
    /// Draws everything, and answers to the mouse on the way.
    fn draw(&mut self, ui: &mut Ui, commands: &mut Vec<Command>);
    /// Is this a place to take hold of the window?
    fn is_handle(&self, _x: f32, _y: f32) -> bool {
        false
    }
    /// Files are held over the window, or no longer.
    fn dragging(&mut self, _on: bool) {}
    fn dropped(&mut self, _files: Vec<PathBuf>) {}
    /// Another start of the program has sent this instead of opening a second window.
    fn told(&mut self, _text: &str) {}
    /// Windows has changed something: colors, fonts.
    fn settings_changed(&mut self) {}
    /// To be called again after this time even if nothing happens.
    fn wait(&self) -> Option<Duration> {
        None
    }
    /// False: whoever asks the window to close is not heard.
    fn may_close(&self) -> bool {
        true
    }
    /// Called after `wait`; true if there is something new to be drawn.
    fn tick(&mut self) -> bool {
        true
    }
    /// Another program than this one has become the active one. True if the window should go then.
    fn left(&mut self) -> bool {
        false
    }
    /// For dialogs that need an owner.
    fn opened(&mut self, _window: HWND) {}
}

#[derive(Clone, Copy, Debug)]
pub enum Frame {
    /// In the middle of the screen, with a shadow and round corners from Windows.
    Window,
    /// Next to a point of the screen.
    Menu(POINT),
}

enum Event {
    Mouse(f32, f32),
    Gone,
    Down,
    Up,
    Wheel(f32),
    Key(Key),
    Drag(bool),
    Drop(Vec<PathBuf>),
    Told(String),
    Settings,
    Left,
    Paint,
    Close,
}

struct State {
    events: RefCell<Vec<Event>>,
    dib: RefCell<Option<Dib>>,
    size: Cell<(i32, i32)>,
    /// Pixels for a unit.
    scale: Cell<f32>,
    menu: bool,
    /// Asks the scene whether a place is a handle; valid while the loop runs.
    handle: Cell<Option<*const dyn Scene>>,
    busy: Cell<bool>,
}
impl State {
    fn push(&self, e: Event) {
        self.events.borrow_mut().push(e);
    }
}

fn module() -> HINSTANCE {
    unsafe { GetModuleHandleW(None) }.unwrap_or_default().into()
}
fn place_of(l: LPARAM) -> (i32, i32) {
    (l.0 as i16 as i32, (l.0 >> 16) as i16 as i32)
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        let state = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as isize as *const State;
        let Some(s) = state.as_ref() else { return DefWindowProcW(hwnd, msg, w, l) };
        let at = |l: LPARAM| {
            let (x, y) = place_of(l);
            Event::Mouse(x as f32 / s.scale.get(), y as f32 / s.scale.get())
        };
        match msg {
            WM_NCCALCSIZE if w.0 != 0 && !s.menu => return LRESULT(0),
            WM_NCHITTEST if !s.menu => {
                let (x, y) = place_of(l);
                let mut p = POINT { x, y };
                let _ = ScreenToClient(hwnd, &mut p);
                // While a picture is drawn nobody else looks at the scene. That is on the same thread, so it cannot be now, except
                // for messages that are sent from inside of it.
                if !s.busy.get()
                    && let Some(scene) = s.handle.get()
                    && (*scene).is_handle(p.x as f32 / s.scale.get(), p.y as f32 / s.scale.get())
                {
                    return LRESULT(HTCAPTION as isize);
                }
                return LRESULT(HTCLIENT as isize);
            }
            WM_MOUSEMOVE => {
                s.push(at(l));
                let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                let _ = TrackMouseEvent(&mut t);
            }
            WM_MOUSELEAVE | WM_NCMOUSEMOVE => s.push(Event::Gone),
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                SetCapture(hwnd);
                s.push(at(l));
                s.push(Event::Down);
            }
            WM_LBUTTONUP => {
                let _ = ReleaseCapture();
                s.push(at(l));
                s.push(Event::Up);
            }
            WM_MOUSEWHEEL => s.push(Event::Wheel(-((w.0 >> 16) as i16 as f32) / 120.0)),
            WM_KEYDOWN => {
                let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
                let key = match VIRTUAL_KEY(w.0 as u16) {
                    VK_TAB => if shift { Key::Previous } else { Key::Next },
                    VK_RETURN | VK_SPACE => Key::Press,
                    VK_ESCAPE => Key::Escape,
                    VK_LEFT => Key::Left,
                    VK_RIGHT => Key::Right,
                    VK_UP => Key::Up,
                    VK_DOWN => Key::Down,
                    _ => return DefWindowProcW(hwnd, msg, w, l),
                };
                s.push(Event::Key(key));
            }
            WM_SETCURSOR if l.0 as u32 & 0xffff == HTCLIENT => return LRESULT(1), // the loop does it
            WM_ERASEBKGND => return LRESULT(1),
            WM_PAINT => {
                let mut p = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut p);
                if let Ok(d) = s.dib.try_borrow()
                    && let Some(d) = &*d
                    && !s.menu
                {
                    d.copy_to(dc, s.size.get());
                }
                let _ = EndPaint(hwnd, &p);
            }
            WM_COPYDATA => {
                if let Some(d) = (l.0 as *const COPYDATASTRUCT).as_ref()
                    && !d.lpData.is_null()
                    && d.cbData < 1 << 16
                {
                    let bytes = std::slice::from_raw_parts(d.lpData as *const u8, d.cbData as usize);
                    s.push(Event::Told(String::from_utf8_lossy(bytes).into_owned()));
                    return LRESULT(1);
                }
            }
            WM_DPICHANGED if !s.menu => {
                s.scale.set((w.0 & 0xffff) as f32 / 96.0);
                s.push(Event::Settings);
            }
            WM_SETTINGCHANGE | WM_DWMCOLORIZATIONCOLORCHANGED | WM_FONTCHANGE => s.push(Event::Settings),
            WM_ACTIVATE if w.0 & 0xffff == WA_INACTIVE as usize => s.push(Event::Left),
            WM_NULL => s.push(Event::Paint),
            WM_CLOSE => s.push(Event::Close),
            _ => return DefWindowProcW(hwnd, msg, w, l),
        }
        LRESULT(0)
    }
}

/// Takes files that are dragged over the window.
#[implement(IDropTarget, Agile = false)]
struct Target {
    state: Owner,
}
struct Owner(*const State);
// OLE calls the target on the thread that has registered it, which is the one of the window.
unsafe impl Send for Owner {}
unsafe impl Sync for Owner {}
fn files_of(data: Ref<IDataObject>) -> Vec<PathBuf> {
    let format = FORMATETC { cfFormat: CF_HDROP.0, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex: -1, tymed: TYMED_HGLOBAL.0 as u32 };
    unsafe {
        let Some(mut medium) = data.as_ref().and_then(|d| d.GetData(&format).ok()) else { return Vec::new() };
        let drop = HDROP(medium.u.hGlobal.0);
        let n = DragQueryFileW(drop, u32::MAX, None);
        let one = |i| {
            let mut name = vec![0u16; DragQueryFileW(drop, i, None) as usize + 1];
            let n = DragQueryFileW(drop, i, Some(&mut name)) as usize;
            PathBuf::from(String::from_utf16_lossy(&name[..n]))
        };
        let files = (0..n).map(one).collect();
        ReleaseStgMedium(&mut medium);
        files
    }
}
impl Target_Impl {
    fn push(&self, e: Event) {
        // the window takes back the registration before the state goes
        if let Some(s) = unsafe { self.state.0.as_ref() } {
            s.push(e);
        }
    }
}
impl IDropTarget_Impl for Target_Impl {
    fn DragEnter(&self, data: Ref<IDataObject>, _: MODIFIERKEYS_FLAGS, _: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        let any = !files_of(data).is_empty();
        self.push(Event::Drag(any));
        unsafe { *effect = if any { DROPEFFECT_COPY } else { DROPEFFECT_NONE } };
        Ok(())
    }
    fn DragOver(&self, _: MODIFIERKEYS_FLAGS, _: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        unsafe { *effect = DROPEFFECT_COPY };
        Ok(())
    }
    fn DragLeave(&self) -> Result<()> {
        self.push(Event::Drag(false));
        Ok(())
    }
    fn Drop(&self, data: Ref<IDataObject>, _: MODIFIERKEYS_FLAGS, _: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        self.push(Event::Drag(false));
        self.push(Event::Drop(files_of(data)));
        unsafe { *effect = DROPEFFECT_COPY };
        Ok(())
    }
}

/// The work area of the screen with this point, and its scale.
fn screen_at(p: POINT) -> (RECT, f32) {
    unsafe {
        let monitor = MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(monitor, &mut info);
        let dpi = crate::sys::dpi_for_monitor(monitor);
        (info.rcWork, dpi as f32 / 96.0)
    }
}

/// Shows the scene and answers to the user until the scene or he closes it. `class`: the name by which another start of the
/// program finds the window. False if Windows gives no window.
pub fn run(scene: &mut dyn Scene, frame: Frame, class: &str, title: &str, locale: &'static str) -> bool {
    let menu = matches!(frame, Frame::Menu(_));
    let mut at = POINT::default();
    match frame {
        Frame::Menu(p) => at = p,
        Frame::Window => _ = unsafe { GetCursorPos(&mut at) },
    }
    let (work, mut scale) = screen_at(at);
    let (w, h) = scene.size();
    let (room_w, room_h) = ((work.right - work.left).max(1) as f32, (work.bottom - work.top).max(1) as f32);
    let fit = |scale: f32| scale.min(room_w * 0.98 / w).min(room_h * 0.98 / h);
    scale = fit(scale);
    let state = State {
        events: RefCell::default(),
        dib: RefCell::default(),
        size: Cell::default(),
        scale: Cell::new(scale),
        menu,
        handle: Cell::new(None),
        busy: Cell::new(false),
    };
    let pixels = |v: f32, scale: f32| (v * scale).round() as i32;
    let (cx, cy) = (pixels(w, scale), pixels(h, scale));
    let (x, y) = match frame {
        Frame::Window => (work.left + (work.right - work.left - cx) / 2, work.top + (work.bottom - work.top - cy) / 2),
        // above and to the left of the mouse if there is no room below and to the right
        Frame::Menu(p) => (
            if p.x + cx > work.right { p.x - cx } else { p.x }.clamp(work.left, (work.right - cx).max(work.left)),
            if p.y + cy > work.bottom { p.y - cy } else { p.y }.clamp(work.top, (work.bottom - cy).max(work.top)),
        ),
    };
    let class = HSTRING::from(class);
    let hwnd = unsafe {
        let c = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(procedure),
            hInstance: module(),
            lpszClassName: PCWSTR(class.as_ptr()),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hIcon: LoadIconW(Some(module()), PCWSTR(1 as *const u16)).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassExW(&c);
        let dwm = !menu && DwmIsCompositionEnabled().is_ok_and(|b| b.as_bool());
        let (style, more) = match (menu, dwm) {
            (true, _) => (WS_POPUP, WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED),
            // On Windows 7 Aero / Windows 10 / 11 (DWM enabled), WS_THICKFRAME + WM_NCCALCSIZE=0
            // yields native shadow and rounded corners. On Windows 7 Classic/Basic (DWM off),
            // WS_POPUP + WS_BORDER avoids unpainted classic chrome over our custom title bar.
            (false, true) => (WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_THICKFRAME, WS_EX_APPWINDOW),
            (false, false) => (WS_POPUP | WS_SYSMENU | WS_MINIMIZEBOX | WS_BORDER, WS_EX_APPWINDOW),
        };
        CreateWindowExW(more, &class, &HSTRING::from(title), style, x, y, cx, cy, None, None, Some(module()), None)
    };
    let Ok(hwnd) = hwnd else { return false };
    scene.opened(hwnd);
    let target: Option<IDropTarget> = (!menu).then(|| Target { state: Owner(&state) }.into());
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, &raw const state as isize as _);
        if let Some(t) = &target {
            if DwmIsCompositionEnabled().is_ok_and(|b| b.as_bool()) {
                // the shadow and the round corners of Windows, around a window that is ours up to its edge
                let _ = DwmExtendFrameIntoClientArea(hwnd, &MARGINS { cxLeftWidth: 0, cxRightWidth: 0, cyTopHeight: 1, cyBottomHeight: 0 });
                let round = DWMWCP_ROUND;
                let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, (&raw const round).cast(), size_of_val(&round) as u32);
            }
            let _ = SetWindowPos(hwnd, None, x, y, cx, cy, SWP_FRAMECHANGED | SWP_NOZORDER | SWP_NOACTIVATE);
            let _ = RegisterDragDrop(hwnd, t);
        }
    }

    let mut tools = Tools::new(locale);
    let (mut memory, mut input) = (Memory::default(), Input::default());
    let (began, mut last) = (Instant::now(), Instant::now());
    let mut dirty = true;
    let mut shown = false;
    let mut hand = false;
    // when the scene wants its next picture, and the next one of a part of it
    let (mut due, mut due_part): (Option<Instant>, Option<Instant>) = (None, None);
    let mut moved: Option<Area> = None;
    // only that part of the picture changes this time
    let mut only: Option<Area> = None;
    let mut commands: Vec<Command> = Vec::new();
    'open: loop {
        // a picture for each event that is not just a movement: a click consists of two of them
        let mut events: std::collections::VecDeque<Event> = std::mem::take(&mut *state.events.borrow_mut()).into();
        while let Some(e) = events.pop_front() {
            if let Event::Mouse(x, y) = e {
                // a mouse that moves between things, or on one of them, changes nothing
                if !input.inside || input.down || memory.spot(input.x, input.y) != memory.spot(x, y) {
                    (dirty, only) = (true, None);
                }
                (input.x, input.y, input.inside) = (x, y, true);
                continue;
            }
            (dirty, only) = (true, None);
            match e {
                Event::Mouse(..) => {}
                Event::Gone => input.inside = false,
                Event::Down => (input.down, input.pressed) = (true, true),
                Event::Up => (input.down, input.released) = (false, true),
                Event::Wheel(n) => input.wheel += n,
                Event::Key(k) => input.keys.push(k),
                Event::Drag(on) => scene.dragging(on),
                Event::Drop(files) => scene.dropped(files),
                Event::Told(text) => {
                    scene.told(&text);
                    unsafe {
                        if IsIconic(hwnd).as_bool() {
                            let _ = ShowWindow(hwnd, SW_RESTORE);
                        }
                        let _ = SetForegroundWindow(hwnd);
                    }
                }
                Event::Settings => {
                    scene.settings_changed();
                    if !menu {
                        let dpi = crate::sys::dpi_for_window(hwnd).max(96) as f32 / 96.0;
                        state.scale.set(fit(dpi));
                    }
                }
                Event::Left => {
                    input.inside = false;
                    if scene.left() {
                        break 'open;
                    }
                }
                Event::Paint => {}
                Event::Close if scene.may_close() => break 'open,
                Event::Close => {}
            }
            if input.pressed || input.released || !input.keys.is_empty() {
                break;
            }
        }
        let more = !events.is_empty();
        if more {
            let new = std::mem::take(&mut *state.events.borrow_mut());
            events.extend(new);
            *state.events.borrow_mut() = events.into();
        }
        if dirty {
            // a mouse may report a thousand movements a second
            let rest = PICTURE.saturating_sub(last.elapsed());
            if shown && !rest.is_zero() && !(input.pressed || input.released) {
                std::thread::sleep(rest);
            }
            let scale = state.scale.get();
            let (w, h) = scene.size();
            let size = (pixels(w, scale), pixels(h, scale));
            let (moving, moving_part);
            {
                let mut dib = state.dib.borrow_mut();
                let Ok(d) = Dib::reserve(&mut dib, Size { cx: size.0, cy: size.1 }) else { break };
                let stride = d.stride();
                let theme = scene.theme();
                let dt = last.elapsed().as_secs_f32().min(0.05);
                last = Instant::now();
                if menu {
                    d.pixels().fill(0);
                }
                state.busy.set(true);
                let mut ui = Ui {
                    p: Painter::new(d.pixels(), stride, size, scale, &mut tools),
                    input: &input,
                    memory: &mut memory,
                    theme,
                    dt,
                    now: began.elapsed().as_secs_f64(),
                    again: false,
                    soon: f32::INFINITY,
                    hand: false,
                    deaf: false,
                    said: 0,
                    within: None,
                    again_part: false,
                    soon_part: f32::INFINITY,
                    moved: None,
                    tip: None,
                };
                let part = only.filter(|_| !menu && shown).map(|a| ui.p.around(a));
                if let Some(p) = part {
                    ui.p.only(p);
                }
                ui.begin();
                scene.draw(&mut ui, &mut commands);
                ui.end();
                (moving, moving_part, moved) = (ui.again, ui.again_part, ui.moved);
                let time = |s: f32| s.is_finite().then(|| last + Duration::from_secs_f32(s));
                (due, due_part) = (time(ui.soon), time(ui.soon_part));
                if ui.hand != hand || !shown {
                    hand = ui.hand;
                    unsafe { SetCursor(LoadCursorW(None, if hand { IDC_HAND } else { IDC_ARROW }).ok()) };
                }
                state.busy.set(false);
                let resized = state.size.replace(size) != size;
                unsafe {
                    if menu {
                        let _ = d.show(hwnd, None, Size { cx: size.0, cy: size.1 });
                    } else {
                        if resized && shown {
                            let _ = SetWindowPos(hwnd, None, 0, 0, size.0, size.1, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
                        }
                        let dc = GetDC(Some(hwnd));
                        match part {
                            Some(p) if !resized => d.copy_part(dc, p),
                            _ => d.copy_to(dc, size),
                        }
                        ReleaseDC(Some(hwnd), dc);
                    }
                }
            }
            (input.pressed, input.released, input.wheel) = (false, false, 0.0);
            input.keys.clear();
            state.handle.set(Some(unsafe { std::mem::transmute::<*const (dyn Scene + '_), *const (dyn Scene + 'static)>(&raw const *scene) }));
            if !shown {
                shown = true;
                // Not `ShowWindow`: the first call of that does what the caller of the program has asked for, and a caller that
                // says "hidden" gives a window that nobody ever sees.
                unsafe {
                    let _ = SetWindowPos(hwnd, Some(if menu { HWND_TOPMOST } else { HWND_TOP }), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW);
                    let _ = SetForegroundWindow(hwnd);
                }
            }
            for c in commands.drain(..) {
                match c {
                    Command::Close => break 'open,
                    Command::Minimize => _ = unsafe { ShowWindow(hwnd, SW_MINIMIZE) },
                }
            }
            dirty = moving || moving_part || more;
            only = moved.filter(|_| !moving && !more);
        }
        let mut msg = MSG::default();
        unsafe {
            let mut any = false;
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    // for the loop around this one, if there is any
                    PostQuitMessage(msg.wParam.0 as i32);
                    break 'open;
                }
                any = true;
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            if any {
                continue;
            }
            if dirty {
                let pace = if menu || in_front(hwnd) { PICTURE / 2 } else { BEHIND };
                let rest = pace.saturating_sub(last.elapsed()).as_micros().div_ceil(1000) as u32;
                if rest > 0 && MsgWaitForMultipleObjectsEx(None, rest, QS_ALLINPUT, MWMO_INPUTAVAILABLE) != WAIT_TIMEOUT {
                    continue;
                }
                // the next picture of the screen
                if DwmFlush().is_err() {
                    std::thread::sleep(Duration::from_millis(15));
                }
                continue;
            }
            // `Left` is not sent to a menu that never became active
            if IsIconic(hwnd).as_bool() {
                (due, due_part) = (None, None);
            }
            // nobody looks at details that move while he works somewhere else
            let least = Duration::from_millis(if menu || in_front(hwnd) { 0 } else { 250 });
            let (whole, partial) = (due.filter(|d| due_part.is_none_or(|p| *d <= p)), due_part);
            let picture = whole.or(partial).map(|d| d.saturating_duration_since(Instant::now()).max(least));
            let ask = scene.wait().or(menu.then_some(Duration::from_millis(50)));
            let wait = picture.into_iter().chain(ask).min();
            let ms = wait.map_or(u32::MAX, |w| w.as_micros().div_ceil(1000) as u32);
            if MsgWaitForMultipleObjectsEx(None, ms, QS_ALLINPUT, MWMO_INPUTAVAILABLE) == WAIT_TIMEOUT {
                if menu {
                    let mut p = POINT::default();
                    let mut r = RECT::default();
                    let _ = GetCursorPos(&mut p);
                    let _ = GetWindowRect(hwnd, &mut r);
                    let pressed = [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON].iter().any(|k| GetAsyncKeyState(k.0 as i32) < 0);
                    if (pressed && !PtInRect(&r, p).as_bool()) || GetAsyncKeyState(VK_ESCAPE.0 as i32) < 0 {
                        break 'open;
                    }
                }
                let ticked = scene.wait().is_some() && scene.tick();
                dirty = ticked || picture.is_some_and(|p| Some(p) == wait);
                only = if ticked || whole.is_some() { None } else { moved };
            }
        }
    }
    state.handle.set(None);
    unsafe {
        if target.is_some() {
            let _ = RevokeDragDrop(hwnd);
        }
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        let _ = DestroyWindow(hwnd);
    }
    true
}
