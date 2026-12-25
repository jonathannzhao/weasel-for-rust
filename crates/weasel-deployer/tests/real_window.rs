// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The finished program on a desktop that is never shown: that its window is there whatever the caller has wished, how fast, and
//! how little it needs. In version 0.1 the server started it "hidden", and then no menu entry did anything until the next restart.
//! Only on a real Windows: tools/windows-check.
mod common;
use common::*;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use weasel_deployer::context::Context;
use weasel_ipc::LayoutType;
use windows::Win32::Foundation::*;
use windows::Win32::System::ProcessStatus::*;
use windows::Win32::System::StationsAndDesktops::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

struct Desktop {
    name: Vec<u16>,
    desktop: HDESK,
    root: PathBuf,
    ctx: Context,
}
struct Program(PROCESS_INFORMATION, Instant);

impl Desktop {
    fn new(name: &str) -> Desktop {
        let ctx = our_context(name);
        let root = ctx.dirs.user.join("site");
        std::fs::create_dir_all(root.join("user")).unwrap();
        std::fs::rename(&ctx.dirs.shared, root.join("data")).unwrap();
        std::fs::copy(built(env!("CARGO_BIN_EXE_WeaselRsDeployer")), root.join("WeaselRsDeployer.exe")).unwrap();
        let name: Vec<u16> = format!("weasel-rs-{name}-{}\0", std::process::id()).encode_utf16().collect();
        let desktop = unsafe { CreateDesktopW(PCWSTR(name.as_ptr()), None, None, DESKTOP_CONTROL_FLAGS(0), 0x1ff, None) }.unwrap();
        Desktop { name, desktop, ctx: Context::sandbox(&root), root }
    }
    fn start(&self, args: &str, show: SHOW_WINDOW_CMD) -> Program {
        let exe = self.root.join("WeaselRsDeployer.exe");
        let line = format!("\"{}\" /sandbox \"{}\" {args}\0", exe.display(), self.root.display());
        let mut line: Vec<u16> = line.encode_utf16().collect();
        let mut name = self.name.clone();
        let si = STARTUPINFOW {
            cb: size_of::<STARTUPINFOW>() as u32,
            lpDesktop: PWSTR(name.as_mut_ptr()),
            dwFlags: STARTF_USESHOWWINDOW,
            wShowWindow: show.0 as u16,
            ..Default::default()
        };
        let mut pi = PROCESS_INFORMATION::default();
        let began = Instant::now();
        unsafe { CreateProcessW(None, Some(PWSTR(line.as_mut_ptr())), None, None, false, DETACHED_PROCESS, None, None, &si, &mut pi) }.unwrap();
        Program(pi, began)
    }
    /// The settings window if somebody could see it.
    fn window(&self) -> Option<HWND> {
        unsafe extern "system" fn found(window: HWND, to: LPARAM) -> BOOL {
            unsafe {
                let (class, out) = &mut *(to.0 as *mut (String, Option<HWND>));
                let mut name = [0u16; 128];
                let n = GetClassNameW(window, &mut name) as usize;
                if String::from_utf16_lossy(&name[..n]) == *class && IsWindowVisible(window).as_bool() {
                    *out = Some(window);
                }
                true.into()
            }
        }
        let mut to = (self.ctx.window.clone(), None);
        let _ = unsafe { EnumDesktopWindows(Some(self.desktop), Some(found), LPARAM(&raw mut to as isize)) };
        to.1
    }
    fn wait(&self) -> HWND {
        let began = Instant::now();
        loop {
            if let Some(w) = self.window() {
                return w;
            }
            assert!(began.elapsed() < Duration::from_secs(10), "no window");
            std::thread::sleep(Duration::from_micros(500));
        }
    }
}
impl Drop for Desktop {
    fn drop(&mut self) {
        let _ = unsafe { CloseDesktop(self.desktop) };
        let _ = std::fs::remove_dir_all(Path::new(&self.root).parent().unwrap());
    }
}
impl Program {
    fn end(&self) -> Option<u32> {
        unsafe {
            let mut code = 0;
            let over = WaitForSingleObject(self.0.hProcess, 10_000) == WAIT_OBJECT_0;
            (over && GetExitCodeProcess(self.0.hProcess, &mut code).is_ok()).then_some(code)
        }
    }
    /// Kilobytes: working set, and what belongs to this process alone.
    fn memory(&self) -> (usize, usize) {
        let mut m = PROCESS_MEMORY_COUNTERS_EX::default();
        let size = size_of_val(&m) as u32;
        unsafe { GetProcessMemoryInfo(self.0.hProcess, (&raw mut m).cast(), size) }.unwrap();
        (m.WorkingSetSize / 1024, m.PrivateUsage / 1024)
    }
    fn cpu(&self) -> Duration {
        let mut t = [FILETIME::default(); 4];
        let [a, b, c, d] = &mut t;
        unsafe { GetProcessTimes(self.0.hProcess, a, b, c, d) }.unwrap();
        let of = |t: FILETIME| (t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64;
        Duration::from_nanos((of(t[2]) + of(t[3])) * 100)
    }
}
impl Drop for Program {
    fn drop(&mut self) {
        unsafe {
            let _ = TerminateProcess(self.0.hProcess, 9);
            let _ = CloseHandle(self.0.hThread);
            let _ = CloseHandle(self.0.hProcess);
        }
    }
}
fn close(window: HWND) {
    unsafe { PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0)) }.unwrap();
}

#[test]
#[ignore = "needs windows: Wine has no display here"]
fn it_is_seen_however_it_is_started() {
    let d = Desktop::new("hidden");
    for show in [SW_HIDE, SW_SHOWNORMAL, SW_SHOWMINNOACTIVE] {
        for args in ["", "/show mind", "/dict", "/learn", "/nonsense"] {
            let p = d.start(args, show);
            close(d.wait());
            assert_eq!(p.end(), Some(0), "{args}");
            assert!(d.window().is_none());
        }
    }
}

#[test]
#[ignore = "needs windows: Wine has no display here"]
fn a_second_start_brings_the_first_window_back() {
    let d = Desktop::new("second");
    let first = d.start("/show look", SW_SHOWNORMAL);
    let window = d.wait();
    let second = d.start("/show learn", SW_HIDE);
    assert_eq!(second.end(), Some(0), "it hands over and goes");
    assert_eq!(d.window(), Some(window));
    // work without a window goes on beside it
    assert_eq!(d.start("/set look.size 20", SW_HIDE).end(), Some(0));
    let custom = std::fs::read_to_string(d.root.join(r"user\weasel.custom.yaml")).unwrap();
    assert!(custom.contains("font_point"), "{custom}");
    close(window);
    assert_eq!(first.end(), Some(0));
}

/// What was promised: there at once, and small.
#[test]
#[ignore = "needs windows: Wine has no display here"]
fn fast_and_small() {
    let d = Desktop::new("fast");
    let mut times = Vec::new();
    for _ in 0..12 {
        let p = d.start("", SW_SHOWNORMAL);
        let window = d.wait();
        times.push(p.1.elapsed().as_secs_f64() * 1e3);
        close(window);
        p.end();
    }
    let first = times.remove(0);
    times.sort_by(f64::total_cmp);
    println!("window there after {:.0} ms (median of {}), slowest {:.0}, the very first {first:.0}", times[times.len() / 2], times.len(), times[times.len() - 1]);
    for page in ["look", "type", "learn", "mind", "backup"] {
        let p = d.start(&format!("/show {page}"), SW_SHOWNORMAL);
        let window = d.wait();
        std::thread::sleep(Duration::from_millis(2500));
        let (cpu, began) = (p.cpu(), Instant::now());
        // as long as an example on the page about AI stays
        std::thread::sleep(Duration::from_millis(4500));
        let busy = (p.cpu() - cpu).as_secs_f64() / began.elapsed().as_secs_f64() * 100.0;
        // somebody moves the mouse about all the time
        let mut rc = RECT::default();
        unsafe { GetClientRect(window, &mut rc) }.unwrap();
        let (cpu, began) = (p.cpu(), Instant::now());
        for i in 0..1000 {
            let (x, y) = (rc.right * ((i * 7) % 1000) / 1000, rc.bottom * ((i * 3) % 1000) / 1000);
            unsafe { PostMessageW(Some(window), WM_MOUSEMOVE, WPARAM(0), LPARAM((y << 16 | x) as isize)) }.unwrap();
            std::thread::sleep(Duration::from_millis(1));
        }
        let moving = (p.cpu() - cpu).as_secs_f64() / began.elapsed().as_secs_f64() * 100.0;
        let (set, own) = p.memory();
        println!("{page}: {}x{}, {:.1} MB in memory, {:.1} MB of its own, {busy:.1}% of a core, {moving:.0}% while the mouse moves", rc.right, rc.bottom, set as f64 / 1024.0, own as f64 / 1024.0);
        // it was a whole core once: a picture of the whole window for each of the 165 a second that the screen shows
        assert!(busy < 20.0, "{busy}");
        assert!(own < 60 * 1024, "{own} KB");
        close(window);
        p.end();
    }
    assert!(times[times.len() / 2] < 250.0, "too slow");
}

/// The whole way: a click on a picture, and the next key in a program shows it. Needs WeaselRsServer.exe beside the test.
#[test]
#[ignore = "needs windows: Wine has no display here"]
fn a_click_reaches_the_programs() {
    let server = std::env::current_exe().unwrap().with_file_name("WeaselRsServer.exe");
    if !server.is_file() {
        println!("skipped: no {}", server.display());
        return;
    }
    let d = Desktop::new("click");
    // a schema that is built in a moment
    let look = d.root.join("data/weasel.yaml");
    let ours = std::fs::read(&look).unwrap();
    small_shared_data(&d.root.join("data"));
    std::fs::write(&look, ours).unwrap();
    assert_eq!(d.start("/deploy", SW_HIDE).end(), Some(0));
    let exe = d.root.join("WeaselRsServer.exe");
    std::fs::copy(server, &exe).unwrap();
    let mut child = std::process::Command::new(&exe).arg("/sandbox").arg(&d.root).spawn().unwrap();
    let mut client = weasel_ipc::Client::with_pipe_name(&d.ctx.pipe);
    let began = Instant::now();
    while !client.connect(None) && began.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(20));
    }
    let first = client.start_session("notepad.exe").expect("a session").style.expect("a look");
    assert!(first.layout_type != LayoutType::Horizontal && first.font_point == 13);

    let program = d.start("/show look", SW_HIDE);
    let window = d.wait();
    std::thread::sleep(Duration::from_millis(300));
    let mut rc = RECT::default();
    unsafe { GetClientRect(window, &mut rc) }.unwrap();
    let scale = rc.right as f32 / 940.0;
    let click = |x: f32, y: f32| {
        let at = LPARAM(((y * scale) as isize) << 16 | (x * scale) as isize);
        for m in [WM_MOUSEMOVE, WM_LBUTTONDOWN, WM_LBUTTONUP] {
            unsafe { PostMessageW(Some(window), m, WPARAM(0), at) }.unwrap();
            std::thread::sleep(Duration::from_millis(40));
        }
    };
    click(325.0, 380.0); // side by side
    let clicked = Instant::now();
    let mut style = None;
    while style.is_none() && clicked.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(10));
        style = client.process_key_event(weasel_ipc::KeyEvent { keycode: 't' as u32, mask: 0 }).and_then(|r| r.style);
        client.process_key_event(weasel_ipc::KeyEvent { keycode: 0xff1b, mask: 0 });
    }
    let took = clicked.elapsed();
    let style = style.expect("the new look comes with a key");
    println!("a click is in the programs after {:.0} ms", took.as_secs_f64() * 1e3);
    assert!(style.layout_type == LayoutType::Horizontal);
    close(window);
    assert_eq!(program.end(), Some(0));
    let _ = child.kill();
    let _ = child.wait();
}
