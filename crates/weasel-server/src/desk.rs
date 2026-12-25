// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The main thread: it owns the windows. A hidden top-level window receives what Windows has
//! to say (session end, colors, taskbar) and the orders of the engine thread.
//!
//! Nobody may wait for this thread. `Shell_NotifyIcon` waits for Explorer, and Explorer may be
//! waiting for the engine's answer to a key at that moment.
//!
//! Port of the window half of `WeaselServerImpl.cpp` and of `WeaselServerApp.cpp`.
use crate::leftovers::{self, Watch};
use crate::log::Log;
use crate::place::Place;
use crate::server::{Desk, MenuState, Server, Tip, TrayState, command};
use crate::tray::{self, Tray};
use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use weasel_ipc::Rect;
use weasel_ipc::server::Remote;
use weasel_ui::Ui;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

const WM_ORDERS: u32 = WM_APP + 1;
const WM_TRAY: u32 = WM_APP + 2;
/// A menu of an earlier version has been closed.
const WM_LEFTOVER: u32 = WM_APP + 77;
/// How long Windows' shutdown may be held up to save the user's dictionaries.
const SAVE_TIMEOUT: Duration = Duration::from_secs(4);

enum Order {
    ShowTip(Box<Tip>),
    HideTip,
    MoveTip(Rect),
    Tray(TrayState),
    Command(u32),
    Menu(MenuState),
}

/// The engine thread's end of the line. Sending never waits.
#[derive(Clone)]
pub struct Line {
    orders: Sender<Order>,
    window: Arc<AtomicIsize>,
    /// The window has a message in its queue already.
    called: Arc<AtomicBool>,
}
impl Line {
    fn send(&self, order: Order) {
        if self.orders.send(order).is_ok() && !self.called.swap(true, Ordering::AcqRel) {
            let window = HWND(self.window.load(Ordering::Acquire) as *mut _);
            if unsafe { PostMessageW(Some(window), WM_ORDERS, WPARAM(0), LPARAM(0)) }.is_err() {
                self.called.store(false, Ordering::Release);
            }
        }
    }
    /// The engine thread is gone or wants to go.
    pub fn quit(&self) {
        self.send(Order::Command(command::QUIT));
    }
}
impl Desk for Line {
    fn show_tip(&mut self, tip: Tip) {
        self.send(Order::ShowTip(Box::new(tip)));
    }
    fn hide_tip(&mut self) {
        self.send(Order::HideTip);
    }
    fn move_tip(&mut self, position: Rect) {
        self.send(Order::MoveTip(position));
    }
    fn set_tray(&mut self, state: TrayState) {
        self.send(Order::Tray(state));
    }
    fn command(&mut self, id: u32) {
        self.send(Order::Command(id));
    }
    fn menu(&mut self, state: MenuState) {
        self.send(Order::Menu(state));
    }
}

/// Filled in when the engine thread starts to serve.
pub type EngineSlot = Arc<OnceLock<Remote<Server>>>;

pub struct Window {
    hwnd: Cell<HWND>,
    place: Arc<Place>,
    log: Arc<Log>,
    line: Line,
    orders: Receiver<Order>,
    engine: EngineSlot,
    tips: RefCell<Ui>,
    tray: OnceLock<Tray>,
    dark: Cell<bool>,
    taskbar_created: u32,
    in_menu: Cell<bool>,
    leftovers: Cell<Option<Watch>>,
}

fn to_win32(r: Rect) -> RECT {
    RECT { left: r.left, top: r.top, right: r.right, bottom: r.bottom }
}

impl Window {
    /// `None` if Windows refuses, as it does without a desktop.
    pub fn create(place: Arc<Place>, log: Arc<Log>) -> Option<Box<Window>> {
        let (tx, rx) = channel();
        let window = Box::new(Window {
            hwnd: Cell::new(HWND::default()),
            line: Line { orders: tx, window: Arc::default(), called: Arc::default() },
            orders: rx,
            engine: EngineSlot::default(),
            tips: RefCell::new(Ui::new(true)),
            tray: OnceLock::new(),
            dark: Cell::new(place.is_dark_mode()),
            taskbar_created: unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) },
            in_menu: Cell::new(false),
            leftovers: Cell::new(None),
            place,
            log,
        });
        let class_name = w!("WeaselRsServerWindow");
        let hwnd = unsafe {
            let class = WNDCLASSW {
                lpfnWndProc: Some(window_proc),
                hInstance: tray::module(),
                lpszClassName: class_name,
                ..Default::default()
            };
            RegisterClassW(&class);
            // Never shown, but not a message-only window: those do not get broadcasts. Not
            // disabled like the original's, because it also stands behind the tray menu, which
            // closes only if its window can become the active one.
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                class_name,
                class_name,
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(tray::module()),
                None,
            )
            .ok()?
        };
        window.hwnd.set(hwnd);
        window.line.window.store(hwnd.0 as isize, Ordering::Release);
        let _ = window.tray.set(Tray::new(hwnd, WM_TRAY, &window.place, &window.log));
        {
            let mut tips = window.tips.borrow_mut();
            tips.create(hwnd, false);
            if window.place.sandbox {
                tips.set_test_shift(0, 30_000);
            }
        }
        // from here on messages find their way to the object, which stays where it is
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, &raw const *window as isize) };
        if !window.place.sandbox && leftovers::may_be_there(&window.place.program_dir) {
            window.leftovers.set(Watch::new(hwnd, WM_LEFTOVER));
        }
        Some(window)
    }

    pub fn line(&self) -> Line {
        self.line.clone()
    }
    pub fn engine_slot(&self) -> EngineSlot {
        self.engine.clone()
    }

    /// Handles messages until somebody wants the program to end.
    pub fn run(&self) {
        let mut msg = MSG::default();
        // -1 means an error that will not go away
        while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }

    pub fn destroy(&self) {
        self.leftovers.set(None);
        if let Some(t) = self.tray.get() {
            t.remove();
        }
        self.tips.borrow_mut().destroy(true);
        let hwnd = self.hwnd.replace(HWND::default());
        if !hwnd.is_invalid() {
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                let _ = DestroyWindow(hwnd);
            }
        }
    }

    fn message(&self, msg: u32, w: WPARAM, l: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_ORDERS => {
                // first the flag: an order that comes in now calls again
                self.line.called.store(false, Ordering::Release);
                while let Ok(order) = self.orders.try_recv() {
                    self.obey(order);
                }
            }
            WM_TRAY => {
                match self.tray.get().and_then(|t| t.clicked(w, l)) {
                    Some(command::MENU) => self.menu_at_mouse(),
                    Some(id) => self.command(id),
                    None => {}
                }
            }
            WM_LEFTOVER => self.menu_at_mouse(),
            WM_COMMAND => self.command(w.0 as u32 & 0xffff),
            WM_SETTINGCHANGE | WM_DWMCOLORIZATIONCOLORCHANGED => {
                let dark = self.place.is_dark_mode();
                if self.dark.replace(dark) != dark
                    && let Some(engine) = self.engine.get()
                {
                    engine.post(move |s| s.update_color_theme(dark));
                }
                return None;
            }
            WM_QUERYENDSESSION => return Some(LRESULT(1)),
            // The original also gives up when the user has cancelled the shutdown after all.
            WM_ENDSESSION if w.0 != 0 => self.save_and_quit(),
            WM_CLOSE => self.command(command::QUIT),
            _ if msg == self.taskbar_created && msg != 0 => {
                if let Some(t) = self.tray.get() {
                    t.taskbar_created();
                }
            }
            _ => return None,
        }
        Some(LRESULT(0))
    }

    fn menu_at_mouse(&self) {
        // the engine knows what the switches show
        let mut p = Default::default();
        let _ = unsafe { GetCursorPos(&mut p) };
        match self.engine.get() {
            Some(engine) => engine.post(move |s| s.ask_for_menu(0, (p.x, p.y))),
            None => self.obey(Order::Menu(MenuState { at: (p.x, p.y), ..Default::default() })),
        }
    }

    fn obey(&self, order: Order) {
        match order {
            Order::ShowTip(tip) => {
                let mut ui = self.tips.borrow_mut();
                *ui.style_mut() = tip.style;
                if let Some(rc) = tip.position {
                    ui.update_input_position(to_win32(rc));
                }
                ui.update(&tip.context, &tip.status);
                // the same text once more must be drawn, too
                ui.refresh();
                ui.show_with_timeout(tip.milliseconds);
            }
            Order::HideTip => self.tips.borrow_mut().hide(),
            Order::MoveTip(rc) => self.tips.borrow_mut().update_input_position(to_win32(rc)),
            Order::Tray(state) => {
                if let Some(t) = self.tray.get() {
                    t.refresh(&state);
                }
            }
            Order::Command(id) => self.command(id),
            // the menu handles messages itself while it is open, and those bring further orders
            Order::Menu(state) => {
                if !self.in_menu.replace(true) {
                    if let Some(id) = crate::menu::show(&self.place, state) {
                        self.command(id);
                    }
                    self.in_menu.set(false);
                }
            }
        }
    }

    /// Once this returns, Windows may end the process at any moment.
    fn save_and_quit(&self) {
        if let Some(engine) = self.engine.get() {
            let (done, wait) = channel();
            engine.post(move |s| {
                s.close();
                let _ = done.send(());
            });
            let _ = wait.recv_timeout(SAVE_TIMEOUT);
        }
        unsafe { PostQuitMessage(0) };
    }

    /// Port of `SetupMenuHandlers`.
    fn command(&self, id: u32) {
        let p = &self.place;
        let deployer = |args: &str| self.start(&p.deployer(), args);
        let page = |name: &str| self.start(&p.deployer(), &format!("/show {name}"));
        match id {
            command::QUIT => unsafe { PostQuitMessage(0) },
            command::DEPLOY => deployer("/deploy"),
            command::SETTINGS => page("look"),
            // the menu of a program that was opened before the last update still has these
            command::DICT_MANAGEMENT | command::SYNC => page("backup"),
            command::LEARN_TEXTS => page("learn"),
            command::MIND => page("mind"),
            command::WIKI => self.open("https://rime.im/docs/"),
            command::HOMEPAGE => self.open("https://rime.im/"),
            command::FORUM => self.open("https://github.com/jonathannzhao/weasel-for-rust/issues"),
            command::CHECK_UPDATE => {
                if let Some(page) = &p.update_page {
                    self.open(page);
                }
            }
            command::INSTALL_DIR => self.explore(&p.program_dir),
            command::USER_CONFIG => self.explore(&p.dirs.user),
            command::LOG_DIR => self.explore(&p.log_dir),
            command::TYPING_ERRORS => {
                if let Some(engine) = self.engine.get() {
                    let (done, wait) = channel();
                    engine.post(move |s| {
                        s.write_down_errors();
                        let _ = done.send(());
                    });
                    let _ = wait.recv_timeout(SAVE_TIMEOUT);
                }
                match crate::errors::write_report(&p.dirs.user) {
                    Ok(file) => self.open(&file.to_string_lossy()),
                    Err(e) => self.log.write(&format!("cannot write down the typing errors: {e}")),
                }
            }
            command::ENABLE_ASCII | command::DISABLE_ASCII => self.set("ascii_mode", id == command::ENABLE_ASCII),
            command::FULL_SHAPE | command::HALF_SHAPE => self.set("full_shape", id == command::FULL_SHAPE),
            command::TRADITIONAL | command::SIMPLIFIED => {
                if let Some(engine) = self.engine.get() {
                    engine.post(move |s| s.set_script(id == command::TRADITIONAL));
                }
            }
            command::RESTART => {
                // the new one asks this one to go
                if let Ok(program) = std::env::current_exe() {
                    self.start(&program, "");
                }
            }
            _ => {}
        }
    }

    fn set(&self, option: &'static str, on: bool) {
        if let Some(engine) = self.engine.get() {
            engine.post(move |s| s.set_option(0, option, on));
        }
    }
    /// Never hidden: what a program is told here is what its first window does. The settings were invisible for a day because of
    /// that, and as only one of them may run, nothing in the menu did anything any more.
    fn start(&self, program: &Path, args: &str) {
        self.shell(None, &program.to_string_lossy(), args, SW_SHOWNORMAL);
    }
    fn open(&self, target: &str) {
        self.shell(Some("open"), target, "", SW_SHOWNORMAL);
    }
    fn explore(&self, dir: &Path) {
        let _ = std::fs::create_dir_all(dir);
        self.shell(Some("explore"), &dir.to_string_lossy(), "", SW_SHOWNORMAL);
    }
    fn shell(&self, verb: Option<&str>, target: &str, args: &str, show: SHOW_WINDOW_CMD) {
        if self.place.sandbox {
            self.log.write(&format!("would run: {} {target} {args}", verb.unwrap_or("start")));
        } else if !execute(verb, target, args, show) {
            self.log.write(&format!("cannot start {target} {args}"));
        }
    }
}
impl Drop for Window {
    fn drop(&mut self) {
        self.destroy();
    }
}

/// ShellExecute; true if it worked.
pub fn execute(verb: Option<&str>, target: &str, args: &str, show: SHOW_WINDOW_CMD) -> bool {
    let (verb, args) = (verb.map(HSTRING::from), HSTRING::from(args));
    let verb = verb.as_ref().map_or(PCWSTR::null(), |v| PCWSTR(v.as_ptr()));
    unsafe { ShellExecuteW(None, verb, &HSTRING::from(target), &args, None, show) }.0 as usize > 32
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        let window = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Window;
        if !window.is_null()
            && let Ok(Some(r)) = catch_unwind(AssertUnwindSafe(|| (*window).message(msg, w, l)))
        {
            return r;
        }
        DefWindowProcW(hwnd, msg, w, l)
    }
}
