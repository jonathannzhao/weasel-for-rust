// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The whole package on a computer on which the official Weasel is installed and in use: ours is
//! installed, takes over the data, is typed into, updated and removed - with the real programs,
//! a real registry and a real disk. All of that is inside Wine, where registry and disk are a
//! folder that nobody misses. On a real Windows this test does nothing.
//!
//! `bash tools/whole.sh` on Linux does everything that is needed for it.
//!
//! One thing Wine cannot do: it has no `RegisterProfile`, the function with which Windows is
//! told about a keyboard. WeaselRsSetup.exe has to give up there and to take everything back,
//! which is a step of its own. For the rest, setup runs inside this test with an older function
//! in that place; removing and `/migrate` are done by the program again.
//!
//! The test is also a program that somebody types into, from the installation to after the
//! removal: Wine's text services framework loads the installed DLL into it.
#[path = "common/official.rs"]
mod official;
/// A document as an application offers it, from the tests of the text service.
#[path = "../../weasel-tsf/tests/host/store.rs"]
mod store;
#[path = "common/wine.rs"]
mod wine;
use official::{contents, words, write};
use rime_config::Config;
use std::any::Any;
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::fs::File;
use std::io::{Read, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::time::{Duration, Instant};
use store::{Doc, OneThread, Store};
use weasel_deployer::dialog::Icon;
use weasel_ipc::{Client, KeyEvent, from_w};
use weasel_setup::plan::*;
use weasel_setup::product::*;
use weasel_setup::real::{Desktop, Machine, layout};
use weasel_setup::migrate::{Official, Outcome};
use weasel_setup::setup::{Answer, Choice, Host, Removed, Setup};
use weasel_setup::system::System;
use weasel_style::UiLang;
use weasel_tsf::ids;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleW};
use windows::Win32::UI::TextServices::*;
use windows::Win32::Foundation::*;
use windows::Win32::UI::Input::KeyboardAndMouse::{MAPVK_VK_TO_VSC, MapVirtualKeyW};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, GUID, IUnknown, Interface, Ref, implement, w};
use wine::inside_wine;

/// `None` when it does not end in time.
fn run(program: &Path, args: &[&str]) -> Option<i32> {
    let mut child = Command::new(program).args(args).spawn().unwrap();
    let deadline = Instant::now() + Duration::from_secs(180);
    while Instant::now() < deadline {
        if let Some(status) = child.try_wait().unwrap() {
            return status.code();
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = child.kill();
    let _ = child.wait();
    None
}
fn reg(args: &[&str]) -> String {
    let out = Command::new("reg").args(args).output().unwrap();
    String::from_utf8_lossy(&out.stdout).into_owned()
}
fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let begin = Instant::now();
    while !done() {
        assert!(begin.elapsed() < Duration::from_secs(60), "waited too long: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}
/// A folder of the project, above the one of this crate.
fn above(name: &str) -> PathBuf {
    let here = std::env::current_dir().unwrap();
    let found = here.ancestors().map(|d| d.join(name)).find(|d| d.is_dir());
    found.unwrap_or_else(|| panic!("there is no {name}; the first lines of this file say how to make it"))
}
fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().flatten() {
        let to = to.join(entry.file_name());
        if entry.path().is_dir() { copy_tree(&entry.path(), &to) } else { assert!(std::fs::copy(entry.path(), to).is_ok()) }
    }
}

// ---- the steps ----

#[derive(Default)]
struct Steps(Vec<(&'static str, bool)>);
impl Steps {
    /// A step that fails does not keep the others from being tried.
    fn step(&mut self, name: &'static str, f: impl FnOnce() -> String) {
        let begin = Instant::now();
        let result = catch_unwind(AssertUnwindSafe(f));
        let text = match &result {
            Ok(text) => text.clone(),
            Err(e) => {
                let why = e.downcast_ref::<String>().cloned();
                why.or(e.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default()
            }
        };
        let verdict = if result.is_ok() { "passed" } else { "FAILED" };
        println!("STEP {verdict} {name} [{:.1} s]: {text}", begin.elapsed().as_secs_f64());
        self.0.push((name, result.is_ok()));
    }
}

// ---- typing into both ----

/// Into the original: what, parameter and session as three numbers, then text.
struct Original(File, u32);
impl Original {
    fn connect() -> Original {
        let name = format!(r"\\.\pipe\{}\WeaselNamedPipe", weasel_ipc::user_name());
        let mut found = None;
        // no session as long as it builds its dictionaries
        wait_until("the original gives a session", || {
            let Ok(pipe) = File::options().read(true).write(true).open(&name) else { return false };
            let mut o = Original(pipe, 0);
            o.1 = o.ask(0x8002, 0, "action=session\nsession.client_app=notepad.exe\nsession.client_type=tsf\n.\n").0;
            let ready = o.1 != 0 && o.ask(0x8004, 'n' as u32, "").1.contains("ctx.preedit");
            if ready {
                o.ask(0x8004, 0xff1b, ""); // escape
                found = Some(o);
            }
            ready
        });
        found.unwrap()
    }
    fn ask(&mut self, what: u32, parameter: u32, body: &str) -> (u32, String) {
        let mut message = Vec::new();
        [what, parameter, self.1].iter().for_each(|v| message.extend(v.to_le_bytes()));
        body.encode_utf16().for_each(|c| message.extend(c.to_le_bytes()));
        let mut answer = vec![0; 1 << 17];
        let n = self.0.write_all(&message).and_then(|()| self.0.read(&mut answer)).unwrap_or(0);
        let number = answer[..4].try_into().map(u32::from_le_bytes).unwrap();
        let text: Vec<u16> = answer[4..n.max(4)].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        (number, String::from_utf16_lossy(&text))
    }
    fn keys(&mut self, text: &str) -> String {
        let answer = text.chars().map(|c| self.ask(0x8004, c as u32, "").1).last().unwrap();
        answer.lines().find_map(|l| l.strip_prefix("commit=")).unwrap_or_default().to_string()
    }
}
/// Into ours, the way the text service does it.
struct Ours(Client);
/// What came with the last key.
struct Reply {
    committed: String,
    candidates: Vec<String>,
    schema: String,
}
impl Ours {
    fn connect() -> Ours {
        let mut client = Client::new();
        wait_until("our server gives a session", || {
            client.connect(None) && client.start_session("notepad.exe").is_some_and(|r| r.result != 0)
        });
        Ours(client)
    }
    fn key(&mut self, keycode: u32) -> Reply {
        let r = self.0.process_key_event(KeyEvent { keycode, mask: 0 }).expect("no answer to a key");
        Reply {
            committed: r.commit.as_deref().map(from_w).unwrap_or_default(),
            candidates: r.cinfo.iter().flat_map(|i| &i.candies).map(|c| from_w(&c.str)).collect(),
            schema: r.status.map(|s| from_w(&s.schema_id)).unwrap_or_default(),
        }
    }
    fn keys(&mut self, text: &str) -> Reply {
        text.chars().map(|c| self.key(c as u32)).last().unwrap()
    }
    /// At the pace of a very quick typist. The server thinks ahead between the keys, and has little time for a key itself: on a
    /// machine that is busy with other things, letters without a pause get simpler answers.
    fn typed(&mut self, text: &str) -> Reply {
        let slowly = text.chars().inspect(|_| std::thread::sleep(Duration::from_millis(40)));
        slowly.map(|c| self.key(c as u32)).last().unwrap()
    }
    /// With F4, by the name in the menu.
    fn choose(&mut self, schema: &str) -> String {
        let mut menu = self.key(0xffc1);
        for _ in 0..10 {
            if let Some(i) = menu.candidates.iter().position(|c| c == schema) {
                let now = self.key('1' as u32 + i as u32).schema;
                // the present one shows its options instead
                return if now == ".default" { self.key(0xff1b).schema } else { now };
            }
            menu = self.key(0xff56); // the next page
        }
        panic!("{schema} is not in the menu");
    }
}
impl Drop for Ours {
    fn drop(&mut self) {
        self.0.end_session();
    }
}

// ---- a program that somebody types into ----

/// Hands out what the installed DLL makes, and keeps a reference to it.
#[implement(IClassFactory, Agile = false)]
struct Remembering(OneThread<(IClassFactory, Rc<RefCell<Vec<IUnknown>>>)>);
impl IClassFactory_Impl for Remembering_Impl {
    fn CreateInstance(&self, _: Ref<IUnknown>, iid: *const GUID, out: *mut *mut std::ffi::c_void) -> windows::core::Result<()> {
        let (installed, made) = &self.0.0;
        let service: IUnknown = unsafe { installed.CreateInstance(None)? };
        made.borrow_mut().push(service.clone());
        unsafe { service.query(iid, out).ok() }
    }
    fn LockServer(&self, _: BOOL) -> windows::core::Result<()> {
        Ok(())
    }
}

/// The framework finds the text service in the registry, loads the installed DLL and switches
/// it on with a client id of its own. The one thing Wine's framework does not do is passing on
/// keys; the program hands them to the DLL itself, in the order in which Windows does it.
struct Application {
    tm: ITfThreadMgr,
    manager: ITfDocumentMgr,
    context: ITfContext,
    doc: Rc<Doc>,
    keys: ITfKeyEventSink,
    class: u32,
    window: HWND,
}
impl Application {
    fn start() -> Application {
        unsafe {
            let installed: IClassFactory = CoGetClassObject(&ids::CLSID_TEXT_SERVICE, CLSCTX_INPROC_SERVER, None).unwrap();
            let made = Rc::new(RefCell::new(vec![]));
            let factory: IClassFactory = Remembering(OneThread((installed, made.clone()))).into();
            let class = CoRegisterClassObject(&ids::CLSID_TEXT_SERVICE, &factory, CLSCTX_INPROC_SERVER, REGCLS_MULTIPLEUSE);
            let window = CreateWindowExW(WS_EX_NOACTIVATE, w!("STATIC"), None, WS_POPUP, 0, 0, 10, 10, None, None, None, None);
            let tm: ITfThreadMgr = CoCreateInstance(&CLSID_TF_ThreadMgr, None, CLSCTX_INPROC_SERVER).unwrap();
            // Wine switches on only what belongs to the language of its user, which is not Chinese,
            // and accepts keys only for a service chosen before the program is active.
            let profiles: ITfInputProcessorProfiles = CoCreateInstance(&CLSID_TF_InputProcessorProfiles, None, CLSCTX_INPROC_SERVER).unwrap();
            let lang = profiles.GetCurrentLanguage().unwrap();
            let name: Vec<u16> = ids::DESCRIPTION.encode_utf16().collect();
            profiles.AddLanguageProfile(&ids::CLSID_TEXT_SERVICE, lang, &ids::GUID_PROFILE, &name, &[], 0).unwrap();
            profiles.EnableLanguageProfile(&ids::CLSID_TEXT_SERVICE, lang, &ids::GUID_PROFILE, true).unwrap();
            profiles.ActivateLanguageProfile(&ids::CLSID_TEXT_SERVICE, lang, &ids::GUID_PROFILE).expect("chosen");
            let program = tm.Activate().unwrap();
            let service = made.take().pop().expect("the framework makes the text service");
            let foreground = tm.cast::<ITfKeystrokeMgr>().unwrap().GetForeground().unwrap();
            assert_eq!(foreground, ids::CLSID_TEXT_SERVICE, "the framework passes keys to it");

            let doc = Doc::new();
            doc.hwnd.set(*window.as_ref().unwrap());
            let acp: ITextStoreACP = Store(OneThread(doc.clone())).into();
            let manager = tm.CreateDocumentMgr().unwrap();
            let (mut context, mut cookie) = (None, 0);
            manager.CreateContext(program, 0, &acp, &mut context, &mut cookie).unwrap();
            let context = context.unwrap();
            manager.Push(&context).unwrap();
            tm.SetFocus(&manager).unwrap();
            service.cast::<ITfThreadMgrEventSink>().unwrap().OnSetFocus(&manager, None).unwrap();
            let keys = service.cast().unwrap();
            Application { tm, manager, context, doc, keys, class: class.unwrap(), window: window.unwrap() }
        }
    }
    /// What the text service does not want, the program does itself.
    fn keys(&self, text: &str) {
        for c in text.chars() {
            let key = c.to_ascii_uppercase() as u32;
            let scan = unsafe { MapVirtualKeyW(key, MAPVK_VK_TO_VSC) } as isize;
            let (key, down, up) = (WPARAM(key as usize), LPARAM(1 | scan << 16), LPARAM(0xc000_0001 | scan << 16));
            unsafe {
                if self.keys.OnTestKeyDown(&self.context, key, down).unwrap().as_bool() {
                    assert!(self.keys.OnKeyDown(&self.context, key, down).unwrap().as_bool());
                } else {
                    self.doc.type_text(&c.to_string());
                }
                if self.keys.OnTestKeyUp(&self.context, key, up).unwrap().as_bool() {
                    let _ = self.keys.OnKeyUp(&self.context, key, up).unwrap();
                }
            }
            self.pump();
        }
    }
    fn pump(&self) {
        let mut m = MSG::default();
        while unsafe { PeekMessageW(&mut m, None, 0, 0, PM_REMOVE) }.as_bool() {
            unsafe { DispatchMessageW(&m) };
        }
    }
    /// What has been written since the last time.
    fn written(&self) -> String {
        let text = self.doc.text();
        self.doc.text.borrow_mut().clear();
        self.doc.sel.set((0, 0));
        text
    }
    /// The candidate windows that the DLL shows in this process.
    fn candidate_windows(&self) -> usize {
        unsafe extern "system" fn look(window: HWND, count: LPARAM) -> BOOL {
            let mut title = [0u16; 32];
            let n = unsafe { GetWindowTextW(window, &mut title) } as usize;
            if String::from_utf16_lossy(&title[..n]) == "WeaselPanel" && unsafe { IsWindowVisible(window) }.as_bool() {
                unsafe { *(count.0 as *mut usize) += 1 };
            }
            true.into()
        }
        let mut count = 0usize;
        let thread = unsafe { windows::Win32::System::Threading::GetCurrentThreadId() };
        let _ = unsafe { EnumThreadWindows(thread, Some(look), LPARAM(&raw mut count as isize)) };
        count
    }
}
impl Drop for Application {
    fn drop(&mut self) {
        unsafe {
            let _ = self.tm.SetFocus(None);
            let _ = self.manager.Pop(TF_POPF_ALL);
            let _ = self.tm.Deactivate();
            let _ = CoRevokeClassObject(self.class);
            let _ = DestroyWindow(self.window);
        }
    }
}
fn our_server_answers() -> bool {
    Client::new().connect(None)
}
fn processes(name: &str) -> usize {
    let list = Command::new("tasklist").output().unwrap();
    String::from_utf8_lossy(&list.stdout).to_lowercase().matches(&name.to_lowercase()).count()
}

/// The records of one of our dictionaries, also while the server has it open.
fn look_into(user: &Path, name: &str, scratch: &Path) -> Vec<(String, i32)> {
    let copy = scratch.join("a look");
    let _ = std::fs::remove_dir_all(&copy);
    std::fs::create_dir_all(copy.join(format!("{name}.userdb"))).unwrap();
    for entry in std::fs::read_dir(user.join(format!("{name}.userdb"))).unwrap().flatten() {
        if entry.file_name() != "LOCK.rs" {
            std::fs::copy(entry.path(), copy.join(format!("{name}.userdb")).join(entry.file_name())).unwrap();
        }
    }
    words(&copy, name)
}
fn schemas_in(list: &Path, key: &str) -> Vec<String> {
    let list = Config::load(list).unwrap().get_list(key).unwrap_or_default();
    list.iter().map(|e| e.get("schema").as_str().unwrap_or("?").to_string()).collect()
}
/// The schema he has chosen last.
fn chosen(user: &Path) -> String {
    Config::load(&user.join("user.yaml")).unwrap().get_string("var/previously_selected_schema").unwrap_or_default()
}
fn bytes_in(folder: &Path) -> u64 {
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    entries.map(|e| if e.path().is_dir() { bytes_in(&e.path()) } else { e.metadata().map_or(0, |m| m.len()) }).sum()
}

/// What setup has written in its last run.
fn newest_log(at: &Layout) -> String {
    log_of(at, "setup")
}
/// About itself, in its log: does Windows keep the model in memory for it, and is all well?
fn what_the_server_says(at: &Layout) -> String {
    let log = log_of(at, "weasel-rs"); // rime.weasel-rs.INFO.<time>.log
    assert!(!log.is_empty() && !log.contains("internal error"), "{log}");
    let memory = log.lines().find(|l| l.contains("may be moved out of memory"));
    format!("its log of {} lines says about the model's memory: {}", log.lines().count(), memory.unwrap_or("nothing"))
}
fn log_of(at: &Layout, program: &str) -> String {
    let files = std::fs::read_dir(&at.logs).into_iter().flatten().flatten().map(|f| f.path());
    let name = format!(".{program}.INFO.");
    let ours = files.filter(|f| f.file_name().is_some_and(|n| n.to_string_lossy().contains(&name)));
    let newest = ours.max_by_key(|f| std::fs::metadata(f).and_then(|m| m.modified()).ok());
    newest.map(|f| std::fs::read_to_string(f).unwrap()).unwrap_or_default()
}

/// What Wine has instead of `RegisterProfile`.
fn the_older_way(on: &[u16], icon: &Path) -> windows::core::Result<()> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let profiles: ITfInputProcessorProfiles = CoCreateInstance(&CLSID_TF_InputProcessorProfiles, None, CLSCTX_INPROC_SERVER)?;
        profiles.Register(&ids::CLSID_TEXT_SERVICE)?;
        let name: Vec<u16> = ids::DESCRIPTION.encode_utf16().collect();
        let icon: Vec<u16> = icon.display().to_string().encode_utf16().collect();
        for lang in ids::LANGUAGES {
            profiles.AddLanguageProfile(&ids::CLSID_TEXT_SERVICE, lang, &ids::GUID_PROFILE, &name, &icon, 0)?;
            profiles.EnableLanguageProfileByDefault(&ids::CLSID_TEXT_SERVICE, lang, &ids::GUID_PROFILE, on.contains(&lang))?;
        }
    }
    Ok(())
}
/// Setup as if it had been started from `package`, on the real machine but for that.
fn setup_here(package: &Path, args: &[&str], host: &dyn Host) -> i32 {
    weasel_deployer::windows_setup::prepare_thread(0x0804); // like the program does
    let machine = RefCell::new(Machine { register_profiles: the_older_way, ..Machine::new() });
    let at = Layout { source: package.into(), ..layout(UiLang::Hans).unwrap() };
    let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    Setup { sys: &machine, host, at }.run(&args)
}

// ---- what is there ----

/// Every key and value below HKLM\SOFTWARE and HKCU, one per line.
fn registry(scratch: &Path) -> BTreeSet<String> {
    let mut all = BTreeSet::new();
    for (i, root) in [r"HKLM\SOFTWARE", "HKCU"].into_iter().enumerate() {
        let file = scratch.join(format!("registry{i}.reg"));
        let status = Command::new("reg").arg("export").arg(root).arg(&file).arg("/y").output().unwrap().status;
        assert!(status.success(), "reg export {root}");
        let bytes = std::fs::read(&file).unwrap();
        let units: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
        let text = String::from_utf16_lossy(&units);
        let mut key = String::new();
        for line in text.lines().map(str::trim_end).filter(|l| !l.is_empty()) {
            if line.starts_with('[') {
                key = line.to_string();
            }
            all.insert(format!("{key} {line}"));
        }
    }
    all
}
fn files() -> BTreeSet<String> {
    fn below(folder: &Path, all: &mut BTreeSet<String>) {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            all.insert(entry.path().display().to_string());
            // links lead out of Wine, into the home folder of the machine
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                below(&entry.path(), all);
            }
        }
    }
    let mut all = BTreeSet::new();
    for folder in [r"C:\Program Files", r"C:\Program Files (x86)", r"C:\ProgramData", r"C:\users", r"C:\windows"] {
        below(Path::new(folder), &mut all);
    }
    all
}
struct Snapshot(BTreeSet<String>, BTreeSet<String>);
fn snapshot(scratch: &Path) -> Snapshot {
    Snapshot(registry(scratch), files())
}

/// What is there now and was not before, and the other way round, by owner.
#[derive(Default)]
struct Left {
    ours: Vec<String>,
    /// Ours, but in use, and on the list of files that Windows deletes when it starts.
    until_restart: Vec<String>,
    /// Empty keys above ours, which every real Windows has already.
    parents: Vec<String>,
    official: Vec<String>,
    wine: Vec<String>,
}
fn left(before: &Snapshot, now: &Snapshot) -> Left {
    let mut left = Left::default();
    let class = ids::braced(&ids::CLSID_TEXT_SERVICE).to_lowercase();
    let profile = ids::braced(&ids::GUID_PROFILE).to_lowercase();
    let names = ["weaselrs", "weasel rs", "rimers", "rime.weasel-rs", "小狼毫 rs", &class, &profile];
    let parents = [r"\software\microsoft\ctf]", r"\software\microsoft\ctf\tip]", r"\windows\windows error reporting]"];
    let session = r"HKLM\System\CurrentControlSet\Control\Session Manager";
    let deleted_at_start = reg(&["query", session, "/v", "PendingFileRenameOperations"]).to_lowercase();
    for (a, b) in [(&before.0, &now.0), (&before.1, &now.1)] {
        for (sign, line) in b.difference(a).map(|l| ('+', l)).chain(a.difference(b).map(|l| ('-', l))) {
            let l = line.to_lowercase();
            let list = if l.ends_with(".old") && deleted_at_start.contains(&l) {
                &mut left.until_restart
            } else if names.iter().any(|n| l.contains(n)) {
                &mut left.ours
            } else if parents.iter().any(|p| l.ends_with(p)) {
                &mut left.parents
            } else if [r"\roaming\rime", r"\temp\rime.weasel", r"\rime\weasel"].iter().any(|n| l.contains(n)) {
                &mut left.official
            } else {
                &mut left.wine
            };
            list.push(format!("{sign} {line}"));
        }
    }
    left
}

// ---- the computer ----

const THEIR_KEY: &str = r"HKLM\SOFTWARE\Rime\Weasel";

/// One on which the official Weasel is installed, and our package lies in a folder.
struct Computer {
    scratch: PathBuf,
    package: PathBuf,
    /// The setup program after installing.
    installed: PathBuf,
    at: Layout,
    /// The programs of the original and its user folder.
    official: PathBuf,
    theirs: PathBuf,
}
impl Computer {
    /// `None` on a real Windows.
    fn new() -> Option<Computer> {
        if !inside_wine() {
            println!("this is a real Windows: nothing done");
            return None;
        }
        // no display is needed, but windows have to exist
        let window = unsafe { CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), None, WS_POPUP, 0, 0, 1, 1, None, None, None, None) };
        window.expect("Wine cannot create windows; tools/whole.sh tells it to do without a display");
        let scratch = PathBuf::from(format!(r"C:\weasel-setup-test-{}", std::process::id()));
        let package = scratch.join("a package 小狼毫");
        copy_tree(&above(r"work\package"), &package);
        let at = layout(UiLang::Hans).unwrap();
        let installed = at.program.join(SETUP_EXE);
        // whatever an interrupted run has left
        if installed.is_file() {
            run(&installed, &["/u"]);
        }
        let _ = std::fs::remove_dir_all(&at.default_user_dir);
        let _ = std::fs::remove_dir_all(&at.logs);
        let theirs = at.official_user_dir.clone();
        let _ = std::fs::remove_dir_all(&theirs);

        let official = PathBuf::from(r"C:\Program Files\Rime\weasel-0.18.0");
        copy_tree(&above(r"oracle\weasel-0.18.0"), &official);
        reg(&["add", THEIR_KEY, "/v", "WeaselRoot", "/d", &official.display().to_string(), "/f", "/reg:32"]);
        reg(&["add", THEIR_KEY, "/v", "ServerExecutable", "/d", "WeaselServer.exe", "/f", "/reg:32"]);
        Some(Computer { scratch, package, installed, at, official, theirs })
    }
    fn their_server(&self) -> PathBuf {
        self.official.join(OFFICIAL_SERVER_EXE)
    }
}
impl Drop for Computer {
    /// Leaves Wine as it was.
    fn drop(&mut self) {
        let _ = Command::new(self.their_server()).arg("/q").status();
        let deadline = Instant::now() + Duration::from_secs(20);
        while processes(OFFICIAL_SERVER_EXE) > 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(100));
        }
        reg(&["delete", THEIR_KEY, "/f", "/reg:32"]);
        for folder in [&self.official, &self.theirs, &self.scratch] {
            let _ = std::fs::remove_dir_all(folder);
        }
    }
}

#[test]
#[ignore = "installs for real; does so only inside Wine"]
fn the_whole_package() {
    let Some(computer) = Computer::new() else { return };
    let Computer { scratch, package, installed, at, official, theirs } = &computer;
    let setup = package.join(SETUP_EXE);
    let ours = &at.default_user_dir;
    let (list, state) = (ours.join("default.custom.yaml"), ours.join("user.yaml"));
    let habits = ours.join(format!("{OWN_SCHEMA}.habits"));
    let read = |file: &Path| std::fs::read_to_string(file).unwrap();

    // ---- a computer on which the official one is in use ----
    // the last one is a schema that we do not get to see, like one in the program folder of the original
    let their_list = "patch:\n  schema_list: [{schema: luna_pinyin}, {schema: luna_pinyin_simp}, {schema: elsewhere}]\n  menu/page_size: 7\n";
    write(&theirs.join("default.custom.yaml"), their_list);
    write(&theirs.join("user.yaml"), "var:\n  previously_selected_schema: luna_pinyin\n");
    write(&theirs.join("weasel.custom.yaml"), "patch: {style/font_point: 21}\n");
    write(&theirs.join("custom_phrase.txt"), "一個短語\tygdy\t1\n");
    write(&theirs.join("lua/date.lua"), "return 1");
    // only its settings program makes this one
    write(&theirs.join("build/weasel.yaml"), std::fs::read(official.join("data/weasel.yaml")).unwrap());
    let mut steps = Steps::default();
    let mut child = Command::new(computer.their_server()).spawn().unwrap();
    steps.step("the original runs and learns words", || {
        let mut o = Original::connect();
        let typed = ["tiandi ", "tiandi ", "nihao ", "xuexi "].map(|keys| o.keys(keys));
        assert_eq!(typed, ["天地", "天地", "你好", "學習"]);
        "four words typed into WeaselServer.exe 0.18.0".into()
    });
    let programs_of_theirs = contents(official);
    let before = snapshot(scratch);

    // ---- the program by itself ----
    steps.step("WeaselRsSetup.exe takes a failed installation back", || {
        let code = run(&setup, &["/s"]);
        let log = newest_log(at);
        assert!(code == Some(1) && log.contains("register profiles") && log.contains("0x80004001"), "exit {code:?}\n{log}");
        let left = left(&before, &snapshot(scratch));
        let ours: Vec<_> = left.ours.iter().filter(|l| !l.contains(LOG_FOLDER)).collect();
        assert!(ours.is_empty(), "{ours:#?}");
        "all files, shortcuts and keys gone again after Wine refused RegisterProfile (not implemented)".into()
    });

    // ---- install ----
    steps.step("install", || {
        let code = setup_here(package, &["/s"], &Desktop);
        let log = newest_log(at);
        assert_eq!(code, 0, "{log}");
        // the last thing Windows does and Wine may not
        let about = |l: &&str| ["input methods", "preferred languages"].iter().any(|w| l.contains(w));
        let keyboard = log.lines().find(about).unwrap_or("The keyboard was added to the user's list.");
        format!("setup /s: 0, with an older function in the place of RegisterProfile. {keyboard}")
    });
    let m = Machine::new();
    let text = |key: RegKey, name: &str| match m.get_value(&key, name) {
        Some(RegValue::Text(s) | RegValue::Expand(s)) => s,
        Some(RegValue::Number(n)) => n.to_string(),
        None => "(none)".to_string(),
    };
    steps.step("files", || {
        let (wanted, there) = (contents(package), contents(&at.program));
        for (file, bytes) in &wanted {
            assert!(there.get(file) == Some(bytes), "{}", file.display());
        }
        for file in ["schema.yaml", "dict.yaml", "model"] {
            assert!(wanted.contains_key(&Path::new("data").join(format!("{OWN_SCHEMA}.{file}"))), "{file}");
        }
        format!("all {} of the package are there, {} in all", wanted.len(), there.len())
    });
    steps.step("registry and start menu", || {
        assert_eq!(text(machine(REG_KEY), "WeaselRoot"), at.program.display().to_string());
        assert_eq!(text(machine(REG_KEY), "ServerExecutable"), SERVER_EXE);
        assert_eq!(text(machine(REG_KEY), "UpdatePage"), RELEASES);
        assert_eq!(text(machine(RUN_KEY), RUN_VALUE), format!("\"{}\"", at.program.join(SERVER_EXE).display()));
        assert_eq!(text(machine(DUMPS_KEY), "DumpFolder"), format!(r"%TEMP%\{LOG_FOLDER}"));
        assert_eq!(text(machine(UNINSTALL_KEY), "QuietUninstallString"), format!("\"{}\" /u", installed.display()));
        assert_eq!(text(user(REG_KEY), "Profile"), "hans");
        let menus = [UiLang::Hans, UiLang::Hant, UiLang::English].map(|l| at.start_menu.join(DISPLAY_NAME.get(l)));
        let links: usize = menus.iter().map(|d| m.files_in(d).len()).sum();
        assert_eq!(links, 5);
        "5 entries in the start menu".into()
    });
    steps.step("text service registered", || {
        let class = format!(r"HKLM\SOFTWARE\Classes\CLSID\{}\InprocServer32", ids::braced(&ids::CLSID_TEXT_SERVICE));
        for (view, dll) in [("/reg:64", DLL_64), ("/reg:32", DLL_32)] {
            let out = reg(&["query", &class, "/ve", view]);
            assert!(out.contains(&at.program.join(dll).display().to_string()), "{view}: {out}");
        }
        assert!(m.service_registered());
        let service = ids::braced(&ids::CLSID_TEXT_SERVICE);
        let profile = format!(r"SOFTWARE\Microsoft\CTF\TIP\{service}\LanguageProfile\0x00000804\{}", ids::braced(&ids::GUID_PROFILE));
        assert!(m.key_exists(&machine(&profile)), "no keyboard profile");
        "both DLLs under their view of the registry, and the profile 0804".into()
    });
    steps.step("Windows can create it", || unsafe {
        let service: ITfTextInputProcessor = CoCreateInstance(&ids::CLSID_TEXT_SERVICE, None, CLSCTX_INPROC_SERVER).unwrap();
        let module = GetModuleHandleW(w!("WeaselRs.dll")).expect("the DLL is loaded");
        let mut name = [0u16; 260];
        let n = GetModuleFileNameW(Some(module), &mut name) as usize;
        drop(service);
        format!("CoCreateInstance loaded {}", String::from_utf16_lossy(&name[..n]))
    });
    let log = || newest_log(at);
    let line = |log: &str, what: &str| {
        // setup runs more than once inside this test, with one log
        let found = log.lines().rev().find(|l| l.contains(what)).map(str::trim).map(str::to_string);
        found.unwrap_or_else(|| panic!("not in the log: {what}\n{log}"))
    };
    steps.step("data taken over", || {
        let log = log();
        let ended = line(&log, "the official server ended within");
        let again = line(&log, "the official server is started again");
        let dictionary = line(&log, "dictionary 'luna_pinyin'");
        line(&log, "complete");
        for file in ["weasel.custom.yaml", "custom_phrase.txt", "lua/date.lua"] {
            assert_eq!(std::fs::read(ours.join(file)).unwrap(), std::fs::read(theirs.join(file)).unwrap(), "{file}");
        }
        let id = |folder: &Path| {
            let text = std::fs::read_to_string(folder.join("installation.yaml")).unwrap();
            text.lines().find(|l| l.starts_with("installation_id")).unwrap().to_string()
        };
        assert_ne!(id(ours), id(theirs));
        format!("{ended}; {again}; {dictionary}")
    });
    steps.step("our schema first, the old ones after it", || {
        assert_eq!(read(&list), their_list.replace("[{schema: luna_pinyin}", "[{schema: smart_pinyin}, {schema: luna_pinyin}"));
        assert_eq!(schemas_in(&ours.join("build/default.yaml"), "schema_list"), [OWN_SCHEMA, "luna_pinyin", "luna_pinyin_simp", "elsewhere"]);
        assert_eq!(chosen(ours), OWN_SCHEMA);
        assert_eq!((read(&theirs.join("default.custom.yaml")).as_str(), chosen(theirs).as_str()), (their_list, "luna_pinyin"));
        "in the user's list and in the one in effect; the official folder has its old one".into()
    });
    steps.step("the original goes on", || {
        assert_eq!(child.try_wait().unwrap().and_then(|s| s.code()), Some(0), "the first one was asked to end");
        assert_eq!(processes(OFFICIAL_SERVER_EXE), 1);
        assert_eq!(Original::connect().keys("tiandi "), "天地");
        "a new one runs and is typed into".into()
    });
    steps.step("deployed", || {
        for file in ["default.yaml", "weasel.yaml", "luna_pinyin.schema.yaml", "smart_pinyin.schema.yaml"] {
            assert!(ours.join("build").join(file).is_file(), "{file}");
        }
        for file in ["luna_pinyin.table.bin", "luna_pinyin.prism.bin", "smart_pinyin.table.bin", "smart_pinyin.prism.bin"] {
            assert!([ours.join("build"), at.program.join("data")].iter().any(|d| d.join(file).is_file()), "{file}");
        }
        let weasel = Config::load(&ours.join("build/weasel.yaml")).unwrap();
        assert_eq!(weasel.get_int("style/font_point"), Some(21), "the setting that came along");
        "dictionaries are built and the settings that came along are in effect".into()
    });
    let known = |name: &str, key: &str| look_into(ours, name, scratch).into_iter().find(|w| w.0 == key).map(|w| w.1);
    steps.step("his words are in the new schema", || {
        let now = ["tian di \t天地", "ni hao \t你好", "xue xi \t学习"].map(|key| known(OWN_SCHEMA, key));
        assert_eq!(now, [Some(2), Some(1), Some(1)], "simplified");
        assert_eq!(known("luna_pinyin", "xue xi \t學習"), Some(1), "the old ones stay as they are");
        assert!(log_of(at, "deployer").contains(" 1 failure"), "a schema is missing, which is no reason to forget them");
        "three words with their counts, 學習 as 学习, although one schema of his list is missing".into()
    });
    steps.step("our server runs and types", || {
        wait_until("our server", our_server_answers);
        let mut o = Ours::connect();
        let nihao = o.keys("nihao");
        assert_eq!((nihao.schema.as_str(), nihao.candidates[0].as_str()), (OWN_SCHEMA, "你好"));
        assert_eq!(nihao.candidates.len(), 7, "the page size that came along");
        assert_eq!(o.key(' ' as u32).committed, "你好");
        assert_eq!(o.keys("womenyiqixuexi ").committed, "我们一起学习");
        format!("a new session has smart_pinyin; nihao gives 你好 first, and a sentence is right; {}", what_the_server_says(at))
    });
    steps.step("letters in the wrong order and a word in Latin letters", || {
        let mut o = Ours::connect();
        assert_eq!(o.typed("haungse ").committed, "黄色");
        assert_eq!(o.typed("woyongwindows ").committed, "我用Windows");
        // written when the server has nothing else to do
        let (errors, words) = (ours.join("typing_errors.tsv"), ours.join("english_words.txt"));
        wait_until("the error and the word are written down", || errors.exists() && words.exists());
        let (errors, words) = (read(&errors), read(&words));
        assert!(errors.contains("\thaung\thuang\t选了第1个\t"), "{errors}");
        assert_eq!(words, "Windows\t1\n");
        "haungse gives 黄色, woyongwindows gives 我用Windows, and both are written down".into()
    });
    steps.step("learning from a text and forgetting it", || {
        let deployer = at.program.join(DEPLOYER_EXE);
        let begun = || Ours::connect().typed("lanmei").candidates;
        let term = "蓝莓压路机".to_string();
        assert!(!begun().contains(&term));
        let article = scratch.join("article.txt");
        let text = "蓝莓压路机先开到路口。每次出门都要加满油，蓝莓压路机才肯往前走。\r\n我们用蓝莓压路机压这条路，蓝莓压路机不会自己转弯。";
        // as Notepad writes it
        std::fs::write(&article, format!("\u{feff}{text}")).unwrap();
        assert_eq!(run(&deployer, &["/learn", &article.to_string_lossy()]), Some(0));
        assert!(begun().contains(&term), "{:?}", begun());
        let mut o = Ours::connect();
        assert_eq!(o.typed("lanmeiyaluji ").committed, term);
        // another one, of another kind, while the server has the files of the first one open
        let second = scratch.join("second.md");
        std::fs::write(&second, "# 云朵邮局\n\n**云朵邮局**今天开门，我去云朵邮局寄信。云朵邮局的人说，明天云朵邮局不开。\n").unwrap();
        assert_eq!(run(&deployer, &["/learn", &second.to_string_lossy()]), Some(0));
        assert_eq!(Ours::connect().typed("yunduoyouju ").committed, "云朵邮局");
        assert_eq!(Ours::connect().typed("lanmeiyaluji ").committed, term, "the first one is still known");
        assert!(ours.join("build/my_texts.counts").exists());
        assert!(!log_of(at, "weasel-rs").contains("counted now"), "the server had to count the texts itself");
        std::fs::remove_file(ours.join("texts/second.md.txt")).unwrap();
        std::fs::remove_file(ours.join("texts/article.txt")).unwrap();
        assert_eq!(run(&deployer, &["/deploy"]), Some(0));
        assert!(!begun().contains(&term) && !ours.join("my_texts.dict.yaml").exists() && !ours.join("build/my_texts.txt").exists() && !ours.join("build/my_texts.counts").exists());
        "after a text about it, lanmei offers 蓝莓压路机, a second one in Markdown adds 云朵邮局; without them nothing is left".into()
    });
    steps.step("F4 goes back to the old one and forth again", || {
        let mut o = Ours::connect();
        assert_eq!(o.choose("朙月拼音"), "luna_pinyin");
        assert_eq!(chosen(ours), "luna_pinyin");
        // librime's rule: options stay as they are in a window, and ours has simplified characters
        assert_eq!(o.keys("xuexi ").committed, "学习");
        assert_eq!(Ours::connect().keys("xuexi ").committed, "學習", "a new window");
        // a word that only the old dictionary gets
        assert_eq!(o.keys("xingxing ").committed.chars().count(), 2);
        assert_eq!(o.choose("AI 拼音"), OWN_SCHEMA);
        assert_eq!((o.keys("nihao ").committed.as_str(), chosen(ours).as_str()), ("你好", OWN_SCHEMA));
        "朙月拼音 and AI 拼音 by their names in the menu".into()
    });
    steps.step("a damaged file does not end the server", || {
        // The library that reads this kind of file gives up with a panic. That is caught, if the programs have been built for it.
        let (folder, deployer) = (ours.join("opencc"), at.program.join(DEPLOYER_EXE));
        let mut damaged = std::fs::read(at.program.join(r"data\opencc\TSCharacters.ocd2")).unwrap();
        damaged[1126..1134].fill(0xff);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("d.ocd2"), damaged).unwrap();
        std::fs::write(folder.join("t2s.json"), r#"{"conversion_chain":[{"dict":{"type":"ocd2","file":"d.ocd2"}}]}"#).unwrap();
        assert_eq!(run(&deployer, &["/deploy"]), Some(0));
        let mut o = Ours::connect();
        assert_eq!(o.choose("朙月拼音"), "luna_pinyin");
        assert_eq!(o.keys("xuexi").candidates[0], "學習", "nothing makes simplified characters of them any more");
        assert_eq!(Ours::connect().keys("nihao").candidates[0], "你好", "the same server answers others");
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(run(&deployer, &["/deploy"]), Some(0));
        // a new window begins with traditional characters in the old schema, see above
        let mut o = Ours::connect();
        assert_eq!(o.choose("AI 拼音"), OWN_SCHEMA);
        assert_eq!(o.choose("朙月拼音"), "luna_pinyin");
        assert_eq!(o.keys("xuexi").candidates[0], "学习");
        o.key(0xff1b); // Escape
        assert_eq!(o.choose("AI 拼音"), OWN_SCHEMA);
        "t2s.json with damaged characters: typing goes on, only without the simplified ones, until it is gone".into()
    });
    let mut open = None;
    steps.step("typing into a program", || {
        let program = open.insert(Application::start());
        program.keys("niha");
        let (before, shown) = (program.written(), program.candidate_windows());
        assert!(before.is_empty() || before.is_ascii(), "{before}");
        program.keys("o ");
        assert_eq!((program.written(), program.candidate_windows()), ("你好".into(), 0));
        program.keys("tiandi ");
        assert_eq!(program.written(), "天地");
        format!("two words through the installed DLL into a document, {shown} candidate window while typing")
    });
    // What is his and must stay as it is, whatever we do: his settings and his words. The server
    // has all of them written down when it lets go of the dictionaries.
    let his = || {
        assert_eq!(run(&at.program.join(DEPLOYER_EXE), &["/deploy"]), Some(0));
        let words = [OWN_SCHEMA, "luna_pinyin"].map(|name| look_into(ours, name, scratch));
        (read(&list), read(&ours.join("weasel.custom.yaml")), chosen(ours), words)
    };
    steps.step("deploying again", || {
        let before = his();
        let after = his();
        assert_eq!(after, before);
        let came_later = |words: &[(String, i32)]| words.iter().any(|w| w.0.starts_with("xing xing "));
        assert!(came_later(&after.3[1]) && !came_later(&after.3[0]), "adopted once more");
        assert_eq!(Ours::connect().keys("nihao").schema, OWN_SCHEMA);
        format!("settings and all {} words are the same; a word the old dictionary has learnt since does not come over", after.3[0].len())
    });

    // ---- he changes things, then an update here and more words there ----
    let his_list = "# 我的次序\npatch:\n  schema_list:\n    - schema: luna_pinyin   # 用惯了\n    - schema: smart_pinyin\n    - schema: elsewhere\n  menu/page_size: 6\n";
    steps.step("update while both are running", || {
        write(&list, his_list);
        his(); // which deploys
        assert_eq!(Ours::connect().choose("朙月拼音"), "luna_pinyin");
        // a file the next version no longer has, and one of the user's
        write(&at.program.join("data/my own.yaml"), "x: 1\n");
        std::fs::remove_file(package.join(r"data\opencc\jp2t.json")).unwrap();
        write(&package.join("data/weasel.yaml"), "config_version: '9'\nstyle: {font_point: 15}\n");
        let (before, learnt) = (his(), std::fs::read(&habits).expect("habits are written down"));
        assert_eq!(setup_here(package, &["/s"], &Desktop), 0, "{}", newest_log(at));
        assert!(std::fs::read(&habits).unwrap().starts_with(&learnt), "his habits");
        assert!(!at.program.join(r"data\opencc\jp2t.json").exists() && at.program.join("data/my own.yaml").is_file());
        assert_eq!(std::fs::read(at.program.join("data/weasel.yaml")).unwrap(), std::fs::read(package.join("data/weasel.yaml")).unwrap());
        std::fs::remove_file(at.program.join("data/my own.yaml")).unwrap();
        line(&log(), "skipped: our user folder has data already");
        assert_eq!(his(), before);
        assert_eq!((before.0.as_str(), before.2.as_str()), (his_list, "luna_pinyin"));
        let mut o = Ours::connect();
        assert_eq!(o.keys("nihao").schema, "luna_pinyin", "what he has chosen, not what we would like");
        o.key(0xff1b); // escape
        assert_eq!(o.choose("AI 拼音"), OWN_SCHEMA);
        "files replaced; his list, his schema, his words and habits kept, nothing taken over twice".into()
    });
    steps.step("typing goes on in the open program", || {
        let program = open.as_ref().expect("a program");
        program.keys("nihao ");
        assert_eq!(program.written(), "你好");
        "the old DLL in it has found the new server".into()
    });
    steps.step("/migrate merges", || {
        let mut o = Original::connect();
        assert_eq!(o.keys("yueliang ").chars().count(), 2);
        drop(o);
        // from who knows where; it looks newer than ours
        write(&theirs.join(habits.file_name().unwrap()), b"WRhabi01");
        let before = (his(), std::fs::read(&habits).expect("habits are written down"));
        assert!(before.1.len() > 8 && before.1.starts_with(b"WRhabi01"));
        assert_eq!(run(installed, &["/migrate", "quiet"]), Some(0));
        let line = line(&log(), "dictionary 'luna_pinyin'");
        let after = (his(), std::fs::read(&habits).unwrap());
        assert_eq!((&after.0.0, &after.0.1, &after.0.2, &after.0.3[0]), (&before.0.0, &before.0.1, &before.0.2, &before.0.3[0]));
        assert!(after.1.len() >= before.1.len() && after.1.starts_with(&before.1[..8]), "our habits");
        assert_eq!(Ours::connect().keys("nihao ").committed, "你好");
        format!("{line}; his settings and {} bytes of habits are the same", after.1.len())
    });

    // ---- remove, started from the installed program like Windows does ----
    steps.step("remove", || {
        assert_eq!(run(installed, &["/u"]), Some(0));
        assert!(!our_server_answers() && processes(SERVER_EXE) == 0, "our server is still there");
        assert!(!at.program.exists(), "{} is still there", at.program.display());
        assert!(!m.service_registered());
        "exit 0, server ended, program folder gone, text service unregistered".into()
    });
    steps.step("the open program goes on without us", || {
        let program = open.as_ref().expect("a program");
        let begin = Instant::now();
        program.keys("nihao ");
        assert_eq!((program.written(), program.candidate_windows()), ("nihao ".into(), 0));
        let time = begin.elapsed();
        assert!(time < Duration::from_secs(2), "{time:?}");
        format!("letters are letters again, six keys in {} ms", time.as_millis())
    });
    drop(open);
    steps.step("the user's data stay", || {
        let (old, new) = (words(ours, "luna_pinyin"), words(ours, OWN_SCHEMA));
        let commits = |words: &[(String, i32)], key: &str| words.iter().find(|w| w.0 == key).map(|w| w.1);
        assert_eq!(commits(&old, "tian di \t天地"), Some(3), "twice before, once after it was taken over");
        assert_eq!(commits(&new, "tian di \t天地"), Some(3), "twice there, once here");
        assert!(commits(&new, "ni hao \t你好").is_some_and(|c| c > 4), "one from there, more of our own");
        assert_eq!((read(&list).as_str(), state.is_file()), (his_list, true));
        let habits = std::fs::metadata(&habits).expect("habits").len();
        format!("{} records in the old dictionary, {} in the new one, {habits} bytes of habits, his list", old.len(), new.len())
    });
    steps.step("the original is untouched", || {
        assert!(contents(official) == programs_of_theirs, "its programs");
        assert_eq!(processes(OFFICIAL_SERVER_EXE), 1);
        assert_eq!(Original::connect().keys("tiandi "), "天地");
        assert_eq!((read(&theirs.join("default.custom.yaml")).as_str(), chosen(theirs).as_str()), (their_list, "luna_pinyin"));
        assert!(reg(&["query", THEIR_KEY, "/v", "WeaselRoot", "/reg:32"]).contains(&official.display().to_string()));
        "same files, same settings, same registry, still running".into()
    });
    let _ = std::fs::remove_dir_all(ours);
    let compare = |steps: &mut Steps, name| {
        let left = left(&before, &snapshot(scratch));
        let groups = [
            ("of the original, which was in use: its logs and dictionaries", &left.official),
            ("of Wine itself, mostly the colors of its console", &left.wine),
            ("empty keys above ours, which every real Windows has already", &left.parents),
            ("of ours in use, to be deleted by Windows when it starts", &left.until_restart),
        ];
        for (what, lines) in groups {
            println!("  {} {what}", lines.len());
            let short = lines.iter().filter(|l| !l.contains("ColorTable")).take(40);
            short.for_each(|l| println!("    {}", l.chars().take(160).collect::<String>()));
        }
        steps.step(name, || {
            assert!(left.ours.is_empty(), "{:#?}", left.ours);
            format!("registry and disk have nothing of ours but {} files in use", left.until_restart.len())
        });
    };
    compare(&mut steps, "nothing of ours is left");

    // ---- the two parts of the elevated instance, as separate programs ----
    steps.step("the elevated part alone", || {
        let code = setup_here(package, &["/machine-install", "hant", "eng", "quiet"], &Desktop);
        assert_eq!(code, 0, "{}", newest_log(at));
        assert_eq!(text(user(REG_KEY), "Profile"), "(none)", "nothing of the user");
        assert_eq!(text(machine(UNINSTALL_KEY), "DisplayName"), "Weasel for Rust");
        assert_eq!(run(&setup, &["/machine-uninstall", "quiet"]), Some(0));
        "installs and removes without touching the user's settings".into()
    });
    compare(&mut steps, "nothing of ours is left after that either");

    let failed: Vec<_> = steps.0.iter().filter(|s| !s.1).map(|s| s.0).collect();
    println!("{} steps passed, {} failed", steps.0.len() - failed.len(), failed.len());
    assert!(failed.is_empty(), "{failed:?}");
}

// ---- how long and how much ----

/// Notes how long setup waits for the things that take time.
#[derive(Default)]
struct Stopwatch(RefCell<Vec<(String, Duration)>>);
impl Stopwatch {
    fn time<T>(&self, what: &str, f: impl FnOnce() -> T) -> T {
        let begin = Instant::now();
        let result = f();
        self.0.borrow_mut().push((what.to_string(), begin.elapsed()));
        result
    }
}
impl Host for Stopwatch {
    fn is_elevated(&self) -> bool {
        Desktop.is_elevated()
    }
    fn run_elevated(&self, args: &str) -> Option<i32> {
        Desktop.run_elevated(args)
    }
    fn start(&self, program: &Path, args: &str, wait: bool) {
        self.time(&program.file_name().unwrap().to_string_lossy(), || Desktop.start(program, args, wait));
    }
    fn message(&self, text: &str, caption: &str, icon: Icon) {
        Desktop.message(text, caption, icon);
    }
    fn confirm(&self, text: &str, caption: &str) -> bool {
        Desktop.confirm(text, caption)
    }
    fn choose(&self, initial: Choice, remove: &dyn Fn() -> Removed) -> Answer {
        Desktop.choose(initial, remove)
    }
    fn busy(&self, text: &str) -> Box<dyn Any> {
        Desktop.busy(text)
    }
    fn keep_server_off(&self) -> Box<dyn Any> {
        Desktop.keep_server_off()
    }
    fn take_over(&self, official: &Official, target: &Path, again: bool) -> Outcome {
        self.time("taking over his data", || Desktop.take_over(official, target, again))
    }
    fn print(&self, text: &str) {
        Desktop.print(text);
    }
    fn log(&self, line: &str) {
        Desktop.log(line);
    }
}

/// From starting setup to the first word, and the space on the disk. It runs in Wine and on some
/// other computer, so it tells the order of magnitude and what takes the time.
/// WEASEL_REAL_USER names a copy of a real user folder; of what is in it only numbers are shown.
#[test]
#[ignore = "installs for real; does so only inside Wine"]
fn how_long_it_takes() {
    let Some(computer) = Computer::new() else { return };
    let Computer { package, installed, at, theirs, .. } = &computer;
    let real = std::env::var_os("WEASEL_REAL_USER").map(PathBuf::from);
    let mb = |bytes: u64| bytes as f64 / 1e6;
    println!("SIZE the package: {:.1} MB", mb(bytes_in(package)));
    for round in 1..=3 {
        if let Some(real) = &real {
            let _ = std::fs::remove_dir_all(theirs);
            copy_tree(real, theirs);
        }
        let watch = Stopwatch::default();
        let begin = Instant::now();
        let code = setup_here(package, &["/s"], &watch);
        let done = begin.elapsed();
        assert!([0, 2].contains(&code), "{code}\n{}", newest_log(at));
        let mut o = Ours::connect();
        let first = o.keys("nihao");
        let typed = begin.elapsed();
        assert_eq!(first.schema, OWN_SCHEMA);
        assert_eq!(first.candidates[0], "你好");
        drop(o);
        // numbers and names of schemas, no words
        println!("  {}", what_the_server_says(at));
        let deployed = log_of(at, "deployer");
        let about = |l: &&str| l.contains("finished updating schemas") || l.contains("begins with the words of");
        deployed.lines().filter(about).for_each(|l| println!("  {}", l.trim()));
        assert!(deployed.contains(" 0 failure"), "{deployed}");
        let seconds = |d: Duration| format!("{:.2} s", d.as_secs_f64());
        let parts: Vec<_> = watch.0.take().iter().map(|(what, d)| format!("{what} {}", seconds(*d))).collect();
        println!("TIME round {round}: the first candidates after {}; setup alone {}, of that {}", seconds(typed), seconds(done), parts.join(", "));
        if round == 1 {
            let ours = &at.default_user_dir;
            println!("SIZE the program folder: {:.1} MB", mb(bytes_in(&at.program)));
            println!("SIZE the user folder: {:.1} MB, of that built files {:.1} MB", mb(bytes_in(ours)), mb(bytes_in(&ours.join("build"))));
            let mut files: Vec<(usize, PathBuf)> = contents(ours).into_iter().map(|(file, bytes)| (bytes.len(), file)).collect();
            files.sort();
            files.iter().rev().take(16).for_each(|(n, file)| println!("SIZE   {:6.1} MB {}", mb(*n as u64), file.display()));
            let begin = Instant::now();
            assert_eq!(run(&at.program.join(DEPLOYER_EXE), &["/deploy"]), Some(0));
            println!("TIME deploying again without changes: {}", seconds(begin.elapsed()));
        }
        assert_eq!(run(installed, &["/u"]), Some(0));
        std::fs::remove_dir_all(&at.default_user_dir).unwrap();
    }
}

/// What a key costs a program: from asking to our answer, through the pipe, with the installed
/// server and data. WEASEL_REAL_USER as above, WEASEL_KEYS is a file with a kind and keys in each
/// line, WEASEL_OTHER_SERVERS a list of other builds of the server, which take turns with ours.
#[test]
#[ignore = "installs for real; does so only inside Wine"]
fn how_fast_it_answers() {
    let Some(computer) = Computer::new() else { return };
    let Computer { scratch, package, at, theirs, .. } = &computer;
    let given = |name: &str| std::env::var_os(name).map(PathBuf::from);
    let _ = std::fs::remove_dir_all(theirs);
    copy_tree(&given("WEASEL_REAL_USER").expect("WEASEL_REAL_USER"), theirs);
    let keys = std::fs::read_to_string(given("WEASEL_KEYS").expect("WEASEL_KEYS")).unwrap();
    let inputs = keys.lines().filter(|l| !l.starts_with('#')).filter_map(|l| l.split_once('\t'));
    let inputs: Vec<(&str, String)> = inputs.map(|(kind, keys)| (kind, keys.replace("{space}", " "))).collect();
    // somebody who types makes pauses; what the server does in them is not waited for
    let pause = std::env::var("WEASEL_PAUSE").ok().and_then(|p| p.parse().ok()).map_or(Duration::from_millis(10), Duration::from_millis);

    let code = setup_here(package, &["/s"], &Desktop);
    assert!([0, 2].contains(&code), "{code}");
    let (server, user) = (at.program.join(SERVER_EXE), &at.default_user_dir);
    let end = || {
        run(&server, &["/q"]);
        wait_until("our server ends", || processes(SERVER_EXE) == 0);
    };
    drop(Ours::connect()); // one that has only begun does not hear it
    end();
    // Typing changes these, so every run begins with them as they are now, without the files of the
    // original, which nobody reads any more.
    let (fresh, learnt) = (scratch.join("fresh"), [OWN_SCHEMA, "luna_pinyin"].map(|name| format!("{name}.userdb")));
    for folder in &learnt {
        copy_tree(&user.join(folder), &fresh.join(folder));
        for (file, _) in contents(&fresh.join(folder)) {
            if !file.to_string_lossy().ends_with(".bin") {
                std::fs::remove_file(fresh.join(folder).join(file)).unwrap();
            }
        }
    }
    let mut builds = vec![("ours".to_string(), package.join(SERVER_EXE))];
    for other in std::env::split_paths(&std::env::var_os("WEASEL_OTHER_SERVERS").unwrap_or_default()) {
        builds.push((other.file_stem().unwrap().to_string_lossy().into_owned(), other));
    }
    for (schema, name) in [(OWN_SCHEMA, "AI 拼音"), ("luna_pinyin_simp", "朙月拼音·简化字")] {
        let mut times = vec![Vec::new(); builds.len()];
        for turn in 0..2 * builds.len() {
            // there and back, so that neither has the better place
            let which = turn.min(2 * builds.len() - 1 - turn);
            for folder in &learnt {
                std::fs::remove_dir_all(user.join(folder)).unwrap();
                copy_tree(&fresh.join(folder), &user.join(folder));
            }
            let _ = std::fs::remove_file(user.join(format!("{OWN_SCHEMA}.habits")));
            std::fs::copy(&builds[which].1, &server).unwrap();
            let mut child = Command::new(&server).spawn().unwrap();
            let mut o = Ours::connect();
            assert_eq!(o.choose(name), schema);
            for (kind, keys) in &inputs {
                for key in keys.chars() {
                    let begin = Instant::now();
                    let answer = o.0.process_key_event(KeyEvent { keycode: key as u32, mask: 0 });
                    times[which].push((*kind, begin.elapsed().as_secs_f64() * 1e3));
                    assert!(answer.is_some(), "no answer");
                    std::thread::sleep(pause);
                }
            }
            drop(o);
            end();
            let _ = child.wait();
        }
        let mut kinds: Vec<&str> = Vec::new();
        inputs.iter().for_each(|(kind, _)| if !kinds.contains(kind) { kinds.push(kind) });
        kinds.push("all");
        for kind in kinds {
            for (times, build) in times.iter().zip(&builds) {
                let mut t: Vec<f64> = times.iter().filter(|t| kind == "all" || t.0 == kind).map(|t| t.1).collect();
                t.sort_by(f64::total_cmp);
                let at = |p: f64| t[((t.len() - 1) as f64 * p) as usize];
                let mean = t.iter().sum::<f64>() / t.len() as f64;
                println!(
                    "KEYS {schema:16} {kind:8} {:13} mean {mean:6.3} ms  p50 {:6.3}  p90 {:6.3}  p99 {:6.3}  max {:6.3}  ({} keys)",
                    build.0, at(0.5), at(0.9), at(0.99), at(1.0), t.len()
                );
            }
        }
    }
}
