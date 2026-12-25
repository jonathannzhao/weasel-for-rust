// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! A private installation with two tiny table schemas, and clients that type.
#![allow(dead_code)]
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use weasel_ipc::server::{PipeServer, Remote};
use weasel_ipc::*;
use weasel_server::log::Log;
use weasel_server::maintenance::{Levers, Maintenance, deployer};
use weasel_server::place::Place;
use weasel_server::server::{Desk, MenuState, Server, Tip, TrayState};
use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetClassNameW, GetWindowThreadProcessId};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::core::{BOOL, s, w};

pub const RELEASE: u32 = 1 << 14;
pub const CONTROL: u32 = 1 << 2;
pub const BACKSPACE: u32 = 0xff08;
pub const RETURN: u32 = 0xff0d;
pub const ESCAPE: u32 = 0xff1b;
pub const DOWN: u32 = 0xff54;
pub const PAGE_DOWN: u32 = 0xff56;
pub const SHIFT_L: u32 = 0xffe1;
pub const F4: u32 = 0xffc1;

const DEFAULT: &str = "
config_version: '1'
schema_list: [{schema: tiny}, {schema: other}]
switcher: {caption: 〔方案〕, hotkeys: [F4], save_options: []}
menu: {page_size: 5}
ascii_composer:
  switch_key: {Shift_L: commit_code, Shift_R: commit_text, Caps_Lock: noop, Control_L: noop, Control_R: noop}
";
const SWITCHES: &str = "
switches:
  - {name: ascii_mode, reset: 0, states: [中文, 西文]}
  - {name: full_shape, states: [半角, 全角]}
  - {options: [simp, trad], states: [简体, 繁體]}
engine:
  processors: [ascii_composer, key_binder, speller, punctuator, selector, navigator, express_editor]
  segmentors: [ascii_segmentor, abc_segmentor, punct_segmentor, fallback_segmentor]
  translators: [punct_translator, table_translator]
speller: {alphabet: abcdefghijklmnopqrstuvwxyz}
translator: {dictionary: tiny, enable_user_dict: false, enable_sentence: false, enable_completion: true}
punctuator:
  full_shape: {',': {commit: ，}}
  half_shape: {',': {commit: ，}}
key_binder:
  bindings:
    - {when: always, accept: Control+t, toggle: full_shape}
    - {when: always, accept: Control+g, select: other}
";
const DICTIONARY: &str = "---
name: tiny
version: '1'
sort: original
...

你好\tnh
拟好\tnh
你\tn
啊\ta
阿\ta
呵\ta
吖\ta
锕\ta
嗄\ta
腌\ta
𠀀\tx
";
pub const WEASEL: &str = "
config_version: '1'
app_options:
  cmd.exe: {ascii_mode: true}
  GVim.exe: {vim_mode: true}
  inline.exe: {inline_preedit: true}
show_notifications: true
show_notifications_time: 1200
global_ascii: false
style:
  color_scheme: light
  font_face: Microsoft YaHei
  font_point: 14
  inline_preedit: false
  display_tray_icon: true
  layout: {min_width: 160, margin_x: 12, margin_y: 12, border_width: 2, corner_radius: 4, round_corner: 4}
preset_color_schemes:
  light: {back_color: 0xffffff, text_color: 0x000000, border_color: 0xd77800}
  night: {back_color: 0x202020, text_color: 0xf0f0f0}
";

/// Where the tests leave their files. They may have been built on another machine, whose folders
/// do not exist here; then it is next to the test program.
pub fn scratch() -> PathBuf {
    let built = Path::new(env!("CARGO_TARGET_TMPDIR"));
    if built.exists() { built.into() } else { beside_the_test("tmp") }
}
pub fn server_exe() -> PathBuf {
    let built = Path::new(env!("CARGO_BIN_EXE_WeaselRsServer"));
    if built.exists() { built.into() } else { beside_the_test("WeaselRsServer.exe") }
}
fn beside_the_test(name: &str) -> PathBuf {
    std::env::current_exe().unwrap().with_file_name(name)
}

fn test_dir(name: &str) -> PathBuf {
    scratch().join(format!("{name}-{}", std::process::id()))
}

/// The program itself, in a sandbox. It does not outlive the test.
pub struct Process(pub Child);
impl Process {
    pub fn start(place: &Place, args: &[&str]) -> Process {
        Process(Command::new(server_exe()).arg("/sandbox").arg(&place.program_dir).args(args).spawn().unwrap())
    }
    pub fn wait(&mut self) -> ExitStatus {
        let begin = Instant::now();
        loop {
            if let Some(status) = self.0.try_wait().unwrap() {
                return status;
            }
            assert!(begin.elapsed() < Duration::from_secs(15), "the process does not end");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    pub fn is_alive(&mut self) -> bool {
        self.0.try_wait().unwrap().is_none()
    }
}
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Folders of a private installation, removed at the end.
pub struct Site {
    pub place: Arc<Place>,
    pub log: Arc<Log>,
    keep: bool,
}
impl Site {
    pub fn new(name: &str) -> Site {
        Self::with(name, WEASEL)
    }
    /// With another weasel.yaml.
    pub fn with(name: &str, weasel: &str) -> Site {
        let root = test_dir(name);
        let _ = std::fs::remove_dir_all(&root);
        let place = Arc::new(Place::sandbox(&root));
        let (shared, user) = (&place.dirs.shared, &place.dirs.user);
        std::fs::create_dir_all(shared).unwrap();
        std::fs::create_dir_all(user).unwrap();
        let schema = |id: &str, name: &str, more: &str| {
            format!("schema: {{schema_id: {id}, name: {name}, version: '1'}}\n{SWITCHES}\n{more}")
        };
        for (file, text) in [
            ("default.yaml", DEFAULT),
            ("weasel.yaml", weasel),
            ("tiny.dict.yaml", DICTIONARY),
            ("tiny.schema.yaml", &schema("tiny", "小表", "")),
            ("other.schema.yaml", &schema("other", "另一個", "style: {horizontal: true, color_scheme: night}")),
        ] {
            std::fs::write(shared.join(file), text).unwrap();
        }
        let site = Site { log: Arc::new(Log::new(&place.log_dir)), place, keep: false };
        site.deploy();
        site
    }
    /// A folder with a full installation, which stays.
    pub fn existing(root: &Path) -> Site {
        let place = Arc::new(Place::sandbox(root));
        Site { log: Arc::new(Log::new(&place.log_dir)), place, keep: true }
    }
    /// Deploys files that may have been written within the same second as the last ones, which a
    /// deployment takes for the same.
    pub fn deploy_anew(&self) {
        let _ = std::fs::remove_dir_all(&self.place.dirs.staging);
        self.deploy();
    }
    /// What the settings program does for `/deploy`.
    pub fn deploy(&self) {
        let mut d = deployer(&self.place, &self.log);
        assert!(d.deploy_workspace(), "deployment failed:\n{}", self.log_text());
        assert!(d.config_file_update("weasel.yaml", "config_version"));
    }
    pub fn log_text(&self) -> String {
        let files = std::fs::read_dir(&self.place.log_dir).into_iter().flatten().flatten();
        files.map(|f| std::fs::read_to_string(f.path()).unwrap_or_default()).collect()
    }
    pub fn start(&self) -> Running {
        self.start_with(Levers)
    }
    pub fn start_with(&self, maintenance: impl Maintenance + Send + 'static) -> Running {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (place, log, desk) = (self.place.clone(), self.log.clone(), Recorder(seen.clone()));
        let (tx, rx) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            let mut server = Server::new(place.clone(), log, Box::new(desk), Box::new(maintenance));
            server.initialize();
            server.show_initial_state();
            let mut pipe = PipeServer::new(&place.pipe).unwrap();
            tx.send(pipe.remote()).unwrap();
            pipe.run(&mut server);
            server.finalize();
        });
        Running { remote: rx.recv().unwrap(), thread: Some(thread), seen, pipe: self.place.pipe.clone() }
    }
}
impl Drop for Site {
    fn drop(&mut self) {
        if !self.keep && !std::thread::panicking() {
            let _ = std::fs::remove_dir_all(&self.place.program_dir);
        }
    }
}

/// An order to the window thread.
#[derive(Clone, Debug, PartialEq)]
pub enum Seen {
    Tip(Box<Tip>),
    Hide,
    Move(Rect),
    Tray(TrayState),
    Command(u32),
    Menu(MenuState),
}
struct Recorder(Arc<Mutex<Vec<Seen>>>);
impl Recorder {
    fn note(&self, s: Seen) {
        self.0.lock().unwrap().push(s);
    }
}
impl Desk for Recorder {
    fn show_tip(&mut self, tip: Tip) {
        self.note(Seen::Tip(Box::new(tip)));
    }
    fn hide_tip(&mut self) {
        self.note(Seen::Hide);
    }
    fn move_tip(&mut self, position: Rect) {
        self.note(Seen::Move(position));
    }
    fn set_tray(&mut self, state: TrayState) {
        self.note(Seen::Tray(state));
    }
    fn command(&mut self, id: u32) {
        self.note(Seen::Command(id));
    }
    fn menu(&mut self, state: MenuState) {
        self.note(Seen::Menu(state));
    }
}

/// The server's engine half on a thread of the test.
pub struct Running {
    pub remote: Remote<Server>,
    thread: Option<JoinHandle<()>>,
    seen: Arc<Mutex<Vec<Seen>>>,
    pipe: String,
}
impl Running {
    /// The orders since the last call.
    pub fn seen(&self) -> Vec<Seen> {
        std::mem::take(&mut self.seen.lock().unwrap())
    }
    /// Texts of the tips since the last call.
    pub fn tips(&self) -> Vec<String> {
        let tips = self.seen().into_iter().filter_map(|s| match s {
            Seen::Tip(t) => Some(from_w(&t.context.aux.str)),
            _ => None,
        });
        tips.collect()
    }
    pub fn program(&self, app: &str) -> Typist {
        Typist::connect(&self.pipe, app).0
    }
    pub fn program_and_welcome(&self, app: &str) -> (Typist, Response) {
        Typist::connect(&self.pipe, app)
    }
    /// Runs something on the engine thread.
    pub fn with<R: Send + 'static>(&self, f: impl FnOnce(&mut Server) -> R + Send + 'static) -> R {
        let (tx, rx) = std::sync::mpsc::channel();
        self.remote.post(move |s| tx.send(f(s)).unwrap());
        rx.recv_timeout(Duration::from_secs(20)).unwrap()
    }
    pub fn stop(&mut self) {
        self.remote.stop();
        if let Some(t) = self.thread.take() {
            t.join().unwrap();
        }
    }
}
impl Drop for Running {
    fn drop(&mut self) {
        self.remote.stop();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// A program with a text service in it.
pub struct Typist(pub Client);
impl Typist {
    pub fn connect(pipe: &str, app: &str) -> (Typist, Response) {
        let mut client = connect(pipe);
        let welcome = client.start_session(app).expect("an answer");
        (Typist(client), welcome)
    }
    pub fn key(&mut self, keycode: u32, mask: u32) -> Response {
        self.0.process_key_event(KeyEvent { keycode, mask }).expect("the server answers")
    }
    /// Presses and releases a key; the answer to the press.
    pub fn press(&mut self, keycode: u32) -> Response {
        let answer = self.key(keycode, 0);
        self.key(keycode, RELEASE);
        answer
    }
    /// Types characters; the answer to the last press.
    pub fn keys(&mut self, text: &str) -> Response {
        text.chars().map(|c| self.press(c as u32)).last().expect("some text")
    }
    pub fn send(&mut self, request: Request) -> Response {
        self.0.send(request).expect("the server answers")
    }
    /// The state without doing anything, the way the text service asks for it.
    pub fn state(&mut self) -> Response {
        self.key(0, 0)
    }
}

pub fn connect(pipe: &str) -> Client {
    connect_within(pipe, Duration::from_secs(15))
}
pub fn connect_within(pipe: &str, limit: Duration) -> Client {
    let begin = Instant::now();
    loop {
        // a new one each time, because a client waits after a failure
        let mut c = Client::with_pipe_name(pipe);
        if c.connect(None) {
            return c;
        }
        assert!(begin.elapsed() < limit, "no server at {pipe}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

pub fn commit(r: &Response) -> Option<String> {
    r.commit.as_deref().map(from_w)
}
pub fn preedit(r: &Response) -> Option<String> {
    r.preedit.as_ref().map(|t| from_w(&t.str))
}
fn texts(t: &[Text]) -> Vec<String> {
    t.iter().map(|t| from_w(&t.str)).collect()
}
pub fn candidates(r: &Response) -> Vec<String> {
    r.cinfo.as_ref().map(|c| texts(&c.candies)).unwrap_or_default()
}
pub fn labels(r: &Response) -> Vec<String> {
    r.cinfo.as_ref().map(|c| texts(&c.labels)).unwrap_or_default()
}
pub fn comments(r: &Response) -> Vec<String> {
    r.cinfo.as_ref().map(|c| texts(&c.comments)).unwrap_or_default()
}
pub fn status(r: &Response) -> &Status {
    r.status.as_ref().expect("a status")
}
pub fn schema(r: &Response) -> String {
    from_w(&status(r).schema_id)
}

pub fn wait_until(what: &str, mut f: impl FnMut() -> bool) {
    let begin = Instant::now();
    while !f() {
        assert!(begin.elapsed() < Duration::from_secs(5), "{what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The top-level windows of a process whose class begins with `class`.
pub fn windows_of(process: &Process, class: &str) -> Vec<HWND> {
    unsafe extern "system" fn collect(h: HWND, list: LPARAM) -> BOOL {
        unsafe { (*(list.0 as *mut Vec<HWND>)).push(h) };
        true.into()
    }
    let mut all: Vec<HWND> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(collect), LPARAM(&raw mut all as isize));
    }
    all.retain(|h| {
        let (mut pid, mut name) = (0, [0u16; 128]);
        let n = unsafe {
            GetWindowThreadProcessId(*h, Some(&mut pid));
            GetClassNameW(*h, &mut name)
        };
        pid == process.0.id() && from_w(&name[..n as usize]).starts_with(class)
    });
    all
}

/// Under Wine nobody works, so what a real Windows uses is free for a test.
pub fn is_wine() -> bool {
    let version = unsafe { GetModuleHandleW(w!("ntdll.dll")).ok().and_then(|m| GetProcAddress(m, s!("wine_get_version"))) };
    version.is_some()
}

pub fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().flatten() {
        let target = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}
