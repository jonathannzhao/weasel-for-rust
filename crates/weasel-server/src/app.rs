// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The program: command line, one instance per user, and the life of the two threads.
//! Port of `WeaselServer.cpp` and `WeaselServerApp::Run`.
use crate::desk::{self, EngineSlot, Line, Window};
use crate::log::Log;
use crate::maintenance::Levers;
use crate::place::{NamedMutex, Place};
use crate::server::{Server, command};
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use weasel_ipc::server::PipeServer;
use weasel_ipc::{Client, Request};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::System::Recovery::{REGISTER_APPLICATION_RESTART_FLAGS, RegisterApplicationRestart};
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_POWER_THROTTLING_CURRENT_VERSION,
    THREAD_POWER_THROTTLING_EXECUTION_SPEED, THREAD_POWER_THROTTLING_STATE, THREAD_PRIORITY_ABOVE_NORMAL,
    ThreadPowerThrottling,
};
use windows::Win32::UI::Input::Ime::ImmDisableIME;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{s, w};

/// An earlier instance writes the user's dictionaries before it goes.
const PREDECESSOR_TIMEOUT: Duration = Duration::from_secs(10);
const ASK_AGAIN: Duration = Duration::from_millis(500);
const POLL: Duration = Duration::from_millis(20);
/// Reading deeply nested configuration files takes stack.
const ENGINE_STACK: usize = 8 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Take the place of an instance that may be running. Anything unknown means this, too.
    Serve { check_update: bool },
    Quit,
    SetAscii(bool),
    OpenUserDir,
    OpenProgramDir,
}

/// The whole command line has to match, in lower case, as in the original.
pub fn parse(args: &[&str]) -> Action {
    match args {
        ["/userdir"] => Action::OpenUserDir,
        ["/weaseldir"] => Action::OpenProgramDir,
        ["/ascii"] => Action::SetAscii(true),
        ["/nascii"] => Action::SetAscii(false),
        ["/q" | "/quit"] => Action::Quit,
        _ => Action::Serve { check_update: args == ["/update"] },
    }
}

pub fn run() -> ExitCode {
    let args: Vec<String> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    // `/sandbox <folder>` in front of the others: a private instance for tests
    let (place, args) = match args.as_slice() {
        ["/sandbox", root, rest @ ..] => (Place::sandbox(Path::new(root)), rest),
        all => (Place::installed(), all),
    };
    // the logon screen has no business with user dictionaries
    if weasel_ipc::user_name().eq_ignore_ascii_case("SYSTEM") {
        return ExitCode::FAILURE;
    }
    unsafe {
        // no input method inside the process that is one
        let _ = ImmDisableIME(u32::MAX);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
    }
    let code = act(place, parse(args));
    unsafe { CoUninitialize() };
    code
}

fn act(place: Place, action: Action) -> ExitCode {
    let explore = |dir: &Path| {
        let _ = std::fs::create_dir_all(dir);
        desk::execute(Some("explore"), &dir.to_string_lossy(), "", SW_SHOWNORMAL);
        ExitCode::SUCCESS
    };
    match action {
        Action::OpenUserDir => return explore(&place.dirs.user),
        Action::OpenProgramDir => return explore(&place.program_dir),
        Action::SetAscii(on) => {
            tell(&place, Request::TrayCommand(if on { command::ENABLE_ASCII } else { command::DISABLE_ASCII }));
            return ExitCode::SUCCESS;
        }
        Action::Quit => {
            tell(&place, Request::ShutdownServer);
            return ExitCode::SUCCESS;
        }
        Action::Serve { check_update: true } => {
            if let Some(page) = &place.update_page {
                desk::execute(Some("open"), page, "", SW_SHOWNORMAL);
            }
        }
        Action::Serve { .. } => {}
    }
    let log = Arc::new(Log::new(&place.log_dir));
    let _instance = match replace_predecessor(&place) {
        Predecessor::Gone(mutex) => mutex,
        Predecessor::JustStarted => return ExitCode::SUCCESS,
        Predecessor::Stays => {
            log.write("another instance is running and does not go");
            return ExitCode::FAILURE;
        }
    };
    let _ = std::fs::create_dir_all(&place.dirs.user);
    if !place.sandbox {
        // Windows starts the program again after a crash and after updates that closed it
        let _ = unsafe { RegisterApplicationRestart(None, REGISTER_APPLICATION_RESTART_FLAGS(0)) };
    }
    serve(Arc::new(place), log)
}

/// Sends one request to a running server; false if there is none.
fn tell(place: &Place, request: Request) -> bool {
    let mut client = Client::with_pipe_name(&place.pipe);
    client.connect(None) && {
        client.send(request);
        true
    }
}

/// An instance that was there before this one.
enum Predecessor {
    Gone(NamedMutex),
    /// It has come up while we were waiting, so there is a fresh server already.
    JustStarted,
    Stays,
}

/// Asks a running instance to quit and waits until it has let go of its files. The mutex is the
/// sign: it goes with the process. An instance that does not answer is on its way out or, when
/// several programs have missed the server at once, still starting. The original leaves it to
/// that one in both cases, and in the first there is no server afterwards.
fn replace_predecessor(place: &Place) -> Predecessor {
    let begin = Instant::now();
    let mut answers = tell(place, Request::ShutdownServer);
    let mut asked = begin;
    loop {
        if let Some(mutex) = NamedMutex::create(&place.instance_mutex) {
            return Predecessor::Gone(mutex);
        }
        let answered = std::mem::replace(&mut answers, Client::with_pipe_name(&place.pipe).connect(None));
        if answers && !answered {
            return Predecessor::JustStarted;
        }
        if answers && asked.elapsed() > ASK_AGAIN {
            tell(place, Request::ShutdownServer);
            asked = Instant::now();
        }
        if begin.elapsed() > PREDECESSOR_TIMEOUT {
            return Predecessor::Stays;
        }
        std::thread::sleep(POLL);
    }
}

fn serve(place: Arc<Place>, log: Arc<Log>) -> ExitCode {
    // Only the place of an internal error: its message can quote what the user has typed.
    let trace = log.clone();
    std::panic::set_hook(Box::new(move |info| {
        if let Some(at) = info.location() {
            trace.write(&format!("internal error at {}:{}", at.file(), at.line()));
        }
    }));
    let Some(window) = Window::create(place.clone(), log.clone()) else {
        log.write("cannot create a window");
        return ExitCode::FAILURE;
    };
    let stop = Arc::new(AtomicBool::new(false));
    let engine = {
        let (line, slot, stop, log) = (window.line(), window.engine_slot(), stop.clone(), log.clone());
        std::thread::Builder::new()
            .name("engine".into())
            .stack_size(ENGINE_STACK)
            .spawn(move || engine_thread(place, log, line, slot, &stop))
    };
    let Ok(engine) = engine else {
        log.write("cannot start the engine thread");
        return ExitCode::FAILURE;
    };
    window.run();
    // Either the thread sees the flag before it starts to serve, or its remote control is here.
    stop.store(true, Ordering::SeqCst);
    if let Some(remote) = window.engine_slot().get() {
        remote.stop();
    }
    window.destroy();
    match engine.join() {
        Ok(true) => ExitCode::SUCCESS,
        _ => ExitCode::FAILURE,
    }
}

/// Whatever ends the engine thread ends the program: a server without an engine would make
/// every program wait for nothing.
struct QuitWithMe(Line);
impl Drop for QuitWithMe {
    fn drop(&mut self) {
        self.0.quit();
    }
}

fn engine_thread(place: Arc<Place>, log: Arc<Log>, line: Line, slot: EngineSlot, stop: &AtomicBool) -> bool {
    let _quit = QuitWithMe(line.clone());
    hurry();
    let mut server = Server::new(place.clone(), log.clone(), Box::new(line), Box::new(Levers));
    server.initialize();
    server.show_initial_state();
    // Only now: until there is somebody to answer, programs shall find no server at all.
    let Some(mut pipe) = open_pipe(&place.pipe, &log, stop) else {
        server.finalize();
        return false;
    };
    let _ = slot.set(pipe.remote());
    if !stop.load(Ordering::SeqCst) {
        pipe.run(&mut server);
    }
    server.finalize();
    true
}

/// Keys must not wait for a compiler that keeps all processors busy. Nor shall Windows save power
/// on this thread, as it does in programs that show no window. A few milliseconds per key at
/// most do no harm to anybody else.
fn hurry() {
    let full_speed = THREAD_POWER_THROTTLING_STATE {
        Version: THREAD_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: THREAD_POWER_THROTTLING_EXECUTION_SPEED,
        StateMask: 0,
    };
    let size = size_of_val(&full_speed) as u32;
    unsafe {
        let thread = GetCurrentThread();
        let _ = SetThreadPriority(thread, THREAD_PRIORITY_ABOVE_NORMAL);
        // Dynamically resolved: SetThreadInformation was added in Windows 8 and
        // ThreadPowerThrottling in Windows 10 1709 (earlier versions do not throttle).
        type SetThreadInfoFn = unsafe extern "system" fn(
            windows::Win32::Foundation::HANDLE,
            windows::Win32::System::Threading::THREAD_INFORMATION_CLASS,
            *const std::ffi::c_void,
            u32,
        ) -> windows::core::BOOL;
        if let Ok(k32) = GetModuleHandleW(w!("kernel32.dll"))
            && let Some(proc) = GetProcAddress(k32, s!("SetThreadInformation"))
        {
            let set_info: SetThreadInfoFn = std::mem::transmute(proc);
            let _ = set_info(thread, ThreadPowerThrottling, (&raw const full_speed).cast(), size);
        }
    }
}

/// The name may be taken for a moment after an earlier instance has gone.
fn open_pipe(name: &str, log: &Log, stop: &AtomicBool) -> Option<PipeServer<Server>> {
    let begin = Instant::now();
    loop {
        match PipeServer::new(name) {
            Ok(pipe) => return Some(pipe),
            Err(e) if begin.elapsed() > PREDECESSOR_TIMEOUT => {
                log.write(&format!("cannot open the pipe: {e}"));
                return None;
            }
            Err(_) if stop.load(Ordering::SeqCst) => return None,
            Err(_) => std::thread::sleep(POLL),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_lines() {
        assert_eq!(parse(&["/userdir"]), Action::OpenUserDir);
        assert_eq!(parse(&["/weaseldir"]), Action::OpenProgramDir);
        assert_eq!(parse(&["/ascii"]), Action::SetAscii(true));
        assert_eq!(parse(&["/nascii"]), Action::SetAscii(false));
        assert_eq!(parse(&["/q"]), Action::Quit);
        assert_eq!(parse(&["/quit"]), Action::Quit);
        assert_eq!(parse(&["/update"]), Action::Serve { check_update: true });
        for other in [&[][..], &["/restart"], &["/quit", "now"], &["/QUIT"]] {
            assert_eq!(parse(other), Action::Serve { check_update: false }, "{other:?}");
        }
    }
}
