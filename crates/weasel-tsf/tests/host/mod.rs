// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! A program to type into. Everything about it is real: the framework activates the text
//! service itself, with its own client id, documents, edit sessions, compositions,
//! compartments and UI elements.
//!
//! Two things are arranged so that nothing needs to be registered or shown:
//! - The framework asks COM for the user's current text service. COM's table of classes for
//!   this process and thread answers first, and answers with ours. The installed one is not
//!   even loaded, which is verified before anything is activated. If the framework does not ask,
//!   the test activates the service itself; see `Route`.
//! - The framework passes on keys, and tells of documents getting the focus, only on the
//!   thread that has the user's input focus. (Checked with a sink of the test's own: opening a
//!   document is announced, focusing it is not.) The tests must not take that focus, so `Host`
//!   makes these two calls itself, the way the framework does, to the sinks it accepted. All
//!   other notifications come from the framework.
//!
//! The program has a window, never shown, like every program one can type into: Windows shuts
//! text input down on a thread whose last window is destroyed, and without a window of its own
//! that would be the candidate window after the first word.
#![allow(dead_code)]
pub mod engine;
pub mod readable;
pub mod store;

use engine::FakeServer;
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Mutex, MutexGuard, Once};
use std::time::Duration;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use store::*;
use weasel_ipc::{Context, Status, UIStyle, from_w};
use weasel_tsf::env::Environment;
use weasel_tsf::ui::{CandidateUi, UiEvent};
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::TextServices::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

// ---- the outside world, recorded instead of touched --------------------------------------

/// The project folder. It can be given at run time, because the tests are not always run on the
/// machine they were built on.
pub fn project() -> PathBuf {
    let where_built = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    std::env::var_os("WEASEL_RS_ROOT").map_or(where_built, PathBuf::from)
}
/// A folder inside the project for files that a test needs.
pub fn scratch() -> PathBuf {
    let dir = match std::env::var_os("WEASEL_RS_ROOT") {
        Some(root) => PathBuf::from(root).join("target").join("weasel-tsf").join("tmp"),
        None => PathBuf::from(env!("CARGO_TARGET_TMPDIR")),
    };
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

type Callback = Box<dyn Fn(UiEvent)>;

#[derive(Default)]
pub struct Window {
    pub exists: Cell<bool>,
    pub shown: Cell<bool>,
    pub created: Cell<u32>,
    pub updates: Cell<u32>,
    pub context: RefCell<Context>,
    pub style: RefCell<UIStyle>,
    pub position: Cell<Option<RECT>>,
    /// Position at the time of the last update: candidates must not flash at an old place.
    pub updated_at: Cell<Option<RECT>>,
    pub upside_down: Cell<bool>,
    /// Its message handler is running: nobody may touch the window now, least of all destroy it.
    pub in_handler: Cell<bool>,
    pub callback: RefCell<Option<Callback>>,
    /// The real window, if there is one, and what its message handler reported.
    pub hwnd: Cell<HWND>,
    pub events: RefCell<Vec<UiEvent>>,
    /// The window it was told to belong to.
    pub parent: Cell<HWND>,
}
impl Window {
    pub fn candidates(&self) -> Vec<String> {
        self.context.borrow().cinfo.candies.iter().map(|t| from_w(&t.str)).collect()
    }
    pub fn preedit(&self) -> String {
        from_w(&self.context.borrow().preedit.str)
    }
    pub fn mouse(&self, e: UiEvent) {
        self.deliver(e);
        pump();
    }
    fn deliver(&self, e: UiEvent) {
        self.in_handler.set(true);
        self.callback.borrow().as_ref().expect("a window")(e);
        self.in_handler.set(false);
    }
}

/// Records what the service does with the candidate window. With `real` it also passes
/// everything on to the real window, except the order to show it.
struct RecordingUi {
    seen: Rc<Window>,
    ctx: Context,
    style: UIStyle,
    real: Option<Box<dyn CandidateUi>>,
}
impl RecordingUi {
    fn touch(&self) {
        assert!(!self.seen.in_handler.get(), "changed from inside its own message handler");
    }
    fn note_window(&self) {
        self.seen.hwnd.set(self.hwnd());
    }
}
impl CandidateUi for RecordingUi {
    fn create(&mut self, parent: HWND) -> bool {
        self.seen.exists.set(true);
        self.seen.created.set(self.seen.created.get() + 1);
        self.seen.parent.set(parent);
        let ok = self.real.as_mut().is_none_or(|r| {
            *r.style_mut() = self.style.clone();
            r.create(parent)
        });
        self.note_window();
        ok
    }
    fn destroy(&mut self, full: bool) {
        self.touch();
        self.seen.exists.set(false);
        self.seen.shown.set(false);
        if let Some(r) = &mut self.real {
            r.destroy(full);
        }
        self.note_window();
    }
    fn show(&mut self) {
        self.touch();
        self.seen.shown.set(self.seen.exists.get());
    }
    fn hide(&mut self) {
        self.touch();
        self.seen.shown.set(false);
        if let Some(r) = &mut self.real {
            r.hide();
        }
    }
    fn is_shown(&self) -> bool {
        self.seen.shown.get()
    }
    fn refresh(&mut self) {
        if let Some(r) = &mut self.real {
            r.refresh();
        }
    }
    fn update_input_position(&mut self, rc: RECT) {
        self.seen.position.set(Some(rc));
        if let Some(r) = &mut self.real {
            r.update_input_position(rc);
        }
    }
    fn update(&mut self, ctx: &Context, status: &Status) {
        self.touch();
        self.ctx = ctx.clone();
        *self.seen.context.borrow_mut() = ctx.clone();
        *self.seen.style.borrow_mut() = self.style.clone();
        self.seen.updates.set(self.seen.updates.get() + 1);
        self.seen.updated_at.set(self.seen.position.get());
        if let Some(r) = &mut self.real {
            *r.style_mut() = self.style.clone();
            r.update(ctx, status);
            assert_eq!(from_w(&r.ctx().preedit.str), from_w(&ctx.preedit.str));
        }
    }
    fn ctx(&self) -> &Context {
        &self.ctx
    }
    fn style_mut(&mut self) -> &mut UIStyle {
        &mut self.style
    }
    fn is_reposition(&self) -> bool {
        self.seen.upside_down.get() || self.real.as_ref().is_some_and(|r| r.is_reposition())
    }
    fn set_callback(&mut self, f: Option<Box<dyn Fn(UiEvent)>>) {
        *self.seen.callback.borrow_mut() = f;
        if let Some(r) = &mut self.real {
            let seen = self.seen.clone();
            r.set_callback(Some(Box::new(move |e| {
                seen.events.borrow_mut().push(e);
                seen.deliver(e);
            })));
        }
    }
    fn hwnd(&self) -> HWND {
        self.real.as_ref().map(|r| r.hwnd()).unwrap_or_default()
    }
}

#[derive(Default)]
pub struct TestEnv {
    pub pipe: String,
    pub window: Rc<Window>,
    pub launches: Cell<u32>,
    pub pressed: RefCell<Vec<(u16, bool)>>,
    pub opened: RefCell<Vec<String>>,
    pub closable: Cell<bool>,
    /// Makes the next injected key press blow up.
    pub panic_on_press: Cell<bool>,
    pub real_window: bool,
    pub without_key_sink: Cell<bool>,
    /// With slow programs. The one of the finished product is too short for a busy machine.
    pub patience: Cell<Option<Duration>>,
}
impl Environment for TestEnv {
    fn can_do_without_key_sink(&self) -> bool {
        self.without_key_sink.get()
    }
    fn patience(&self) -> Duration {
        self.patience.get().unwrap_or(Duration::from_secs(5))
    }
    fn pipe_name(&self) -> String {
        self.pipe.clone()
    }
    fn client_app(&self) -> String {
        "testhost.exe".into()
    }
    fn make_ui(&self) -> Box<dyn CandidateUi> {
        let real = self.real_window.then(|| weasel_tsf::env::System.make_ui());
        Box::new(RecordingUi { seen: self.window.clone(), ctx: Context::default(), style: UIStyle::default(), real })
    }
    fn toggles_on_open_close(&self) -> bool {
        self.closable.get()
    }
    fn launch_server(&self) {
        self.launches.set(self.launches.get() + 1);
    }
    fn press_keys(&self, keys: &[(VIRTUAL_KEY, bool)]) {
        if self.panic_on_press.replace(false) {
            panic!("on purpose");
        }
        self.pressed.borrow_mut().extend(keys.iter().map(|k| (k.0.0, k.1)));
    }
    fn open(&self, target: &str) {
        self.opened.borrow_mut().push(target.into());
    }
    fn install_dir(&self) -> Option<PathBuf> {
        Some(PathBuf::from(r"X:\install"))
    }
    fn user_dir(&self) -> PathBuf {
        PathBuf::from(r"X:\no such folder")
    }
    fn complain(&self, message: &str) {
        self.opened.borrow_mut().push(message.into());
    }
}

// ---- making the framework activate our class ----------------------------------------------

#[implement(IClassFactory, Agile = false)]
struct Substitute(OneThread<(IClassFactory, Rc<RefCell<Vec<IUnknown>>>)>);
impl IClassFactory_Impl for Substitute_Impl {
    fn CreateInstance(&self, _: Ref<IUnknown>, iid: *const GUID, out: *mut *mut std::ffi::c_void) -> Result<()> {
        let service: IUnknown = unsafe { self.0.0.0.CreateInstance(None)? };
        self.0.0.1.borrow_mut().push(service.clone());
        unsafe { service.query(iid, out).ok() }
    }
    fn LockServer(&self, _: BOOL) -> Result<()> {
        Ok(())
    }
}

/// Creates what `inner` creates and keeps a reference to each object in the list.
pub fn remembering(inner: IClassFactory) -> (IClassFactory, Rc<RefCell<Vec<IUnknown>>>) {
    let made = Rc::new(RefCell::new(vec![]));
    (Substitute(OneThread((inner, made.clone()))).into(), made)
}

fn installed_service_is_loaded() -> bool {
    [w!("weasel.dll"), w!("weaselx64.dll")].into_iter().any(|m| unsafe { GetModuleHandleW(m) }.is_ok())
}

pub fn current_profile() -> Result<TF_INPUTPROCESSORPROFILE> {
    unsafe {
        let m: ITfInputProcessorProfileMgr =
            CoCreateInstance(&CLSID_TF_InputProcessorProfiles, None, CLSCTX_INPROC_SERVER)?;
        let mut p = TF_INPUTPROCESSORPROFILE::default();
        m.GetActiveProfile(&GUID_TFCAT_TIP_KEYBOARD, &mut p)?;
        Ok(p)
    }
}

pub fn is_wine() -> bool {
    unsafe { GetProcAddress(GetModuleHandleW(w!("ntdll.dll")).unwrap(), s!("wine_get_version")) }.is_some()
}

/// Wine's framework does not stand several threads: forty that used nothing but the framework,
/// without any text service, brought the process down in three runs of eight. The real one has no
/// such trouble.
fn one_at_a_time_under_wine() -> Option<MutexGuard<'static, ()>> {
    static ALONE: Mutex<()> = Mutex::new(());
    is_wine().then(|| ALONE.lock().unwrap_or_else(|failed_test| failed_test.into_inner()))
}

/// Who switches the text service on.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Route {
    /// The framework itself. This works if the user's current input method is one that the
    /// framework creates through COM. (It did for the official Weasel. It did not when the user
    /// switched to Microsoft Pinyin while the tests ran.)
    Framework,
    /// The test, by calling ActivateEx. The only difference is that the framework does not
    /// accept a key sink then, which the tests do not need: they pass the keys on themselves.
    Direct,
}

struct Active {
    route: Route,
    tm: ITfThreadMgr,
    app: u32,
    tid: u32,
    service: IUnknown,
    class: Option<u32>,
    hwnd: HWND,
}

fn window_of_a_program() -> HWND {
    let (style, none) = (WS_POPUP, None); // not WS_VISIBLE
    unsafe {
        CreateWindowExW(WS_EX_NOACTIVATE, w!("STATIC"), None, style, -20000, -20000, 10, 10, none, None, None, None).unwrap()
    }
}

/// If the framework does not create our service, the program's window comes back, if there is one
/// already. It must not be destroyed: with its last window a thread loses its text input.
unsafe fn activate_by_framework(env: &Rc<TestEnv>) -> std::result::Result<Active, Option<HWND>> {
    unsafe {
        let current = current_profile().ok().filter(|p| p.dwProfileType == TF_PROFILETYPE_INPUTPROCESSOR);
        let vehicle = current.ok_or(None)?;
        let (factory, made) = remembering(weasel_tsf::dll::factory_for_tests(env.clone()));
        let class = CoRegisterClassObject(&vehicle.clsid, &factory, CLSCTX_INPROC_SERVER, REGCLS_MULTIPLEUSE).unwrap();
        let probe: IUnknown = CoCreateInstance(&vehicle.clsid, None, CLSCTX_INPROC_SERVER).unwrap();
        assert!(made.take().contains(&probe), "COM must answer with our class");
        drop(probe);
        // Only now: creating a window can make the framework look for the text service.
        let hwnd = window_of_a_program();
        let tm: ITfThreadMgr = CoCreateInstance(&CLSID_TF_ThreadMgr, None, CLSCTX_INPROC_SERVER).unwrap();
        let app = tm.Activate().unwrap();
        if installed_service_is_loaded() {
            let _ = tm.Deactivate();
            panic!("the installed text service was loaded instead of ours");
        }
        let Some(service) = made.take().pop() else {
            let _ = tm.Deactivate();
            let _ = CoRevokeClassObject(class);
            return Err(Some(hwnd));
        };
        let accepted = tm.cast::<ITfKeystrokeMgr>().unwrap().GetForeground().unwrap();
        assert_eq!(accepted, vehicle.clsid, "the framework must have accepted our key sink");
        let tid = tm.cast::<ITfClientId>().unwrap().GetClientId(&vehicle.clsid).unwrap();
        Ok(Active { route: Route::Framework, tm, app, tid, service, class: Some(class), hwnd })
    }
}

unsafe fn activate_directly(env: &Rc<TestEnv>, hwnd: HWND) -> Active {
    unsafe {
        let tm: ITfThreadMgr = CoCreateInstance(&CLSID_TF_ThreadMgr, None, CLSCTX_INPROC_SERVER).unwrap();
        // the user's own input method stays out of this thread
        let mut app = 0;
        tm.cast::<ITfThreadMgrEx>().unwrap().ActivateEx(&mut app, TF_TMAE_NOACTIVATETIP).unwrap();
        env.without_key_sink.set(true);
        let service: IUnknown = weasel_tsf::dll::factory_for_tests(env.clone()).CreateInstance(None).unwrap();
        service.cast::<ITfTextInputProcessorEx>().unwrap().ActivateEx(&tm, app, 0).expect("ActivateEx");
        Active { route: Route::Direct, tm, app, tid: app, service, class: None, hwnd }
    }
}

pub struct Document {
    pub doc: Rc<Doc>,
    pub manager: ITfDocumentMgr,
    pub context: ITfContext,
    /// The same with text that can be read, see `readable.rs`.
    pub stand_in: ITfContext,
}

/// How a program hands keys to the framework.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Habit {
    /// OnTestKeyDown, and OnKeyDown only if the key was wanted.
    Normal,
    /// OnKeyDown right away (QQ 2012).
    NoTest,
    /// OnTestKeyDown several times for one key (Word 2010).
    TestTwice,
    /// OnKeyDown even after the test said no.
    Always,
}

pub struct Host {
    pub env: Rc<TestEnv>,
    pub window: Rc<Window>,
    pub server: FakeServer,
    pub route: Route,
    /// The framework has compositions and layout. The one of Wine has not, but it runs edit
    /// sessions, which is enough for most tests. The others are marked `ignore` and run by
    /// `on_windows.cmd`.
    pub complete: bool,
    /// Keys come with a context whose text can be read; see `readable.rs`.
    pub stand_in: bool,
    pub tm: ITfThreadMgr,
    /// The program's client id, and the one of the text service.
    pub app: u32,
    pub tid: u32,
    pub service: IUnknown,
    pub keys: ITfKeyEventSink,
    pub docs: Vec<Document>,
    pub habit: Cell<Habit>,
    focused: Cell<usize>,
    class: Option<u32>,
    /// The program's window.
    pub hwnd: HWND,
    /// The last field, so that it is given back last.
    _alone: Option<MutexGuard<'static, ()>>,
}

pub const DOWN: isize = 1;
pub const UP: isize = 0xc000_0001_u32 as isize;

impl Host {
    pub fn new() -> Host {
        Host::with(|_| {})
    }
    /// `prepare` runs before the server starts and the service is activated.
    pub fn with(prepare: impl FnOnce(&mut FakeServer)) -> Host {
        Host::build(true, false, prepare)
    }
    pub fn without_server() -> Host {
        Host::build(false, false, |_| {})
    }
    /// A program whose text can be read, also under Wine.
    pub fn readable() -> Host {
        let mut host = Host::new();
        host.stand_in = is_wine();
        host
    }
    /// The candidate window of the finished product, but it is never shown.
    pub fn with_real_window(prepare: impl FnOnce(&mut FakeServer)) -> Host {
        Host::build(true, true, prepare)
    }
    fn build(start: bool, real_window: bool, prepare: impl FnOnce(&mut FakeServer)) -> Host {
        let alone = one_at_a_time_under_wine();
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let pipe = format!(r"\\.\pipe\weasel-rs-tsf-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let mut server = FakeServer::new(&pipe);
        prepare(&mut server);
        if start {
            server.start();
        }
        let env = Rc::new(TestEnv { pipe, real_window, ..Default::default() });
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap();
            // What the framework does not do once it will not do the next time either.
            static FRAMEWORK_DOES_NOT: AtomicBool = AtomicBool::new(false);
            let wanted = std::env::var("TSF_TEST_ROUTE").unwrap_or_default();
            let active = if wanted == "direct" || FRAMEWORK_DOES_NOT.load(Ordering::Relaxed) {
                Err(None)
            } else {
                activate_by_framework(&env)
            };
            let Active { route, tm, app, tid, service, class, hwnd } = active.unwrap_or_else(|window| {
                assert_ne!(wanted, "framework", "the framework did not create our service");
                FRAMEWORK_DOES_NOT.store(true, Ordering::Relaxed);
                activate_directly(&env, window.unwrap_or_else(window_of_a_program))
            });
            static SAY_IT_ONCE: Once = Once::new();
            SAY_IT_ONCE.call_once(|| eprintln!("text service activated by: {route:?}"));
            let mut host = Host {
                window: env.window.clone(),
                keys: service.cast().unwrap(),
                env,
                server,
                route,
                complete: false,
                stand_in: false,
                tm,
                app,
                tid,
                service,
                docs: vec![],
                habit: Cell::new(Habit::Normal),
                focused: Cell::new(0),
                class,
                hwnd,
                _alone: alone,
            };
            host.open_document();
            host.complete = host.context().cast::<ITfContextComposition>().is_ok();
            host.focus(0);
            host
        }
    }

    pub fn open_document(&mut self) -> usize {
        self.open_document_with(|_| {})
    }
    /// What a program is like must be clear before the framework gets to know its document.
    pub fn open_document_with(&mut self, prepare: impl FnOnce(&Doc)) -> usize {
        unsafe {
            let doc = Doc::new();
            prepare(&doc);
            let n = self.docs.len() as i32;
            doc.origin.set((-20000 + n * 1000, -20000));
            doc.hwnd.set(self.hwnd);
            let acp: ITextStoreACP = Store(OneThread(doc.clone())).into();
            let manager = self.tm.CreateDocumentMgr().unwrap();
            let (mut context, mut cookie) = (None, 0);
            manager.CreateContext(self.app, 0, &acp, &mut context, &mut cookie).unwrap();
            let context = context.unwrap();
            manager.Push(&context).unwrap();
            let stand_in = readable::Readable::instead_of(context.clone(), doc.clone());
            self.docs.push(Document { doc, manager, context, stand_in });
            self.docs.len() - 1
        }
    }
    pub fn focus(&self, i: usize) {
        let previous = unsafe { self.tm.GetFocus() }.ok();
        self.focused.set(i);
        unsafe {
            self.tm.SetFocus(&self.docs[i].manager).unwrap();
            let sink: ITfThreadMgrEventSink = self.service.cast().unwrap();
            sink.OnSetFocus(&self.docs[i].manager, previous.as_ref()).unwrap();
        }
    }
    /// Whether that many compositions are open, as far as the framework can tell.
    pub fn has_compositions(&self, n: usize) -> bool {
        !self.complete || self.compositions() == n
    }
    /// Letters inside the document need compositions.
    pub fn cannot_show(&self, inline: bool) -> bool {
        inline && !self.complete
    }
    pub fn doc(&self) -> &Rc<Doc> {
        &self.docs[self.focused.get()].doc
    }
    pub fn context(&self) -> ITfContext {
        self.docs[self.focused.get()].context.clone()
    }
    pub fn text(&self) -> String {
        self.doc().text()
    }

    /// One key event, passed on the way the program does it. Returns whether it was consumed.
    pub fn send(&self, vk: VIRTUAL_KEY, lparam: isize) -> bool {
        let (w, l) = (WPARAM(vk.0 as usize), LPARAM(lparam));
        let up = lparam as u32 & 0x8000_0000 != 0;
        let c = if self.stand_in { self.docs[self.focused.get()].stand_in.clone() } else { self.context() };
        let test = || unsafe { if up { self.keys.OnTestKeyUp(&c, w, l) } else { self.keys.OnTestKeyDown(&c, w, l) } }.unwrap().as_bool();
        let real = || unsafe { if up { self.keys.OnKeyUp(&c, w, l) } else { self.keys.OnKeyDown(&c, w, l) } }.unwrap().as_bool();
        match self.habit.get() {
            Habit::Normal => test() && real(),
            Habit::NoTest => real(),
            Habit::TestTwice => {
                let first = test();
                assert_eq!(test(), first, "the second question must get the same answer");
                first && real()
            }
            Habit::Always => {
                let wanted = test();
                let eaten = real();
                assert_eq!(eaten, wanted, "both calls must agree");
                eaten
            }
        }
    }

    /// Presses and releases a key. If nobody wants it, the program does what it always does.
    pub fn press(&self, vk: VIRTUAL_KEY) -> bool {
        let scan = unsafe { MapVirtualKeyW(vk.0 as u32, MAPVK_VK_TO_VSC) } as isize;
        let eaten = self.send(vk, DOWN | scan << 16);
        if !eaten {
            self.default_action(vk);
        }
        self.send(vk, UP | scan << 16);
        eaten
    }
    fn default_action(&self, vk: VIRTUAL_KEY) {
        let d = self.doc();
        match vk {
            VK_BACK => d.backspace(),
            VK_RETURN => d.type_text("\n"),
            VK_LEFT => d.move_caret((d.sel.get().0 - 1).max(0)),
            VK_RIGHT => d.move_caret((d.sel.get().1 + 1).min(d.text.borrow().len() as i32)),
            _ => {
                let c = unsafe { MapVirtualKeyW(vk.0 as u32, MAPVK_VK_TO_CHAR) } as u8 as char;
                if !c.is_control() && c != '\0' {
                    d.type_text(&c.to_ascii_lowercase().to_string());
                }
            }
        }
    }
    /// Types letters, digits, spaces and commas.
    pub fn keys(&self, s: &str) {
        for c in s.chars() {
            self.press(match c {
                ',' => VK_OEM_COMMA,
                c => VIRTUAL_KEY(c.to_ascii_uppercase() as u16),
            });
        }
    }
    /// Holds modifiers down for the text service to see.
    pub fn hold(&self, keys: &[VIRTUAL_KEY]) {
        let mut state = [0u8; 256];
        for k in keys {
            state[k.0 as usize] = if *k == VK_CAPITAL { 1 } else { 0x80 };
        }
        unsafe { SetKeyboardState(&state).unwrap() };
    }

    /// Nothing may be left over once a word is finished.
    pub fn assert_idle(&self) {
        assert!(!self.window.shown.get(), "the candidate window is still there");
        for d in &self.docs {
            assert!(d.doc.open.borrow().is_empty(), "a composition is still open in {:?}", d.doc.text());
        }
    }
    pub fn compositions(&self) -> usize {
        self.docs.iter().map(|d| d.doc.open.borrow().len()).sum()
    }
}
impl Drop for Host {
    fn drop(&mut self) {
        unsafe {
            let _ = self.tm.SetFocus(None);
            for d in &self.docs {
                let _ = d.manager.Pop(TF_POPF_ALL);
            }
            if self.route == Route::Direct {
                let _ = self.service.cast::<ITfTextInputProcessor>().unwrap().Deactivate();
            }
            let _ = self.tm.Deactivate();
            if let Some(class) = self.class {
                let _ = CoRevokeClassObject(class);
            }
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

/// The middle one and the 99th percentile, in microseconds.
pub fn typical(times: &mut [Duration]) -> (f64, f64) {
    times.sort_unstable();
    let at = |part: usize| times.get(times.len() * part / 100).map_or(f64::NAN, |t| t.as_secs_f64() * 1e6);
    (at(50), at(99))
}

pub fn pump() {
    unsafe {
        let mut m = MSG::default();
        while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
            DispatchMessageW(&m);
        }
    }
}
pub fn pump_for(ms: u64) {
    let end = std::time::Instant::now() + Duration::from_millis(ms);
    while std::time::Instant::now() < end {
        pump();
        std::thread::sleep(Duration::from_millis(1));
    }
}
