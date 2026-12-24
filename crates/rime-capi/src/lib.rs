// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! The engine behind the C interface of librime, so that one program can drive either of them.
//! It is meant for comparisons and measurements: only the functions that `tools/oracle` calls are
//! there, and all calls have to come from one thread.
#[path = "../../../tools/oracle/src/api.rs"]
mod api;
use api::*;
use rime_config::DistributionInfo;
use rime_core::env::Env;
use rime_core::key::KeyEvent;
use rime_core::schema::Schema;
use rime_core::session::Session;
use rime_core::sym::Sym;
use rime_levers::{Deployer, Traits as DeployerTraits};
use smallvec::SmallVec;
use std::alloc::{Layout, alloc, dealloc};
use std::cell::{Cell, RefCell};
use std::ffi::{CStr, c_char, c_int, c_void};
use std::path::PathBuf;
use std::ptr::null_mut;
use std::rc::Rc;

#[global_allocator]
static ALLOCATOR: fast_alloc::FastAlloc = fast_alloc::FastAlloc;

type Handler = extern "C" fn(*mut c_void, SessionId, *const c_char, *const c_char);

#[derive(Default)]
struct Global {
    traits: RefCell<DeployerTraits>,
    deployer: RefCell<Option<Deployer>>,
    env: RefCell<Option<Rc<Env>>>,
    /// The number of a session is its place here, plus one.
    sessions: RefCell<Vec<Option<Rc<Entry>>>>,
    handler: Cell<Option<(Handler, usize)>>,
    input: RefCell<Vec<u8>>,
}
/// A session, and what was last told about it. Nobody can change its state but the functions here.
struct Entry {
    session: Session,
    /// The last status, and what it was made of.
    status: Cell<*mut u8>,
    status_of: RefCell<Option<(Rc<Schema>, u32, Bool)>>,
    context: RefCell<Option<Context>>,
}
impl Entry {
    /// The status is compared when it is asked for.
    fn forget(&self) {
        if let Some(c) = self.context.take() {
            release(block_of(&c));
        }
    }
}
impl Drop for Entry {
    fn drop(&mut self) {
        self.forget();
        release(self.status.get());
    }
}
thread_local! {
    static GLOBAL: Global = Global::default();
}

fn text<'a>(p: *const c_char) -> &'a str {
    if p.is_null() { "" } else { unsafe { CStr::from_ptr(p) }.to_str().unwrap_or("") }
}
fn log(message: &str) {
    eprintln!("[rime-rs] {message}");
}
fn entry<R>(id: SessionId, f: impl FnOnce(&Entry) -> R) -> Option<R> {
    let s = GLOBAL.with(|g| g.sessions.borrow().get(id.wrapping_sub(1)).cloned().flatten())?;
    Some(f(&s))
}
/// For everything that may change the state.
fn session<R>(id: SessionId, f: impl FnOnce(&Session) -> R) -> Option<R> {
    entry(id, |e| {
        e.forget();
        f(&e.session)
    })
}
fn notify(handler: Option<(Handler, usize)>, id: SessionId, ty: &str, value: &str) {
    if let Some((f, context)) = handler {
        let c = |s: &str| std::ffi::CString::new(s).unwrap_or_default();
        let (ty, value) = (c(ty), c(value));
        f(context as *mut c_void, id, ty.as_ptr(), value.as_ptr());
    }
}

extern "C" fn setup(t: *mut Traits) {
    let Some(t) = (unsafe { t.as_ref() }) else { return };
    let dir = |p| Some(PathBuf::from(text(p))).filter(|p: &PathBuf| !p.as_os_str().is_empty());
    GLOBAL.with(|g| {
        *g.traits.borrow_mut() = DeployerTraits {
            shared_data_dir: dir(t.shared_data_dir).unwrap_or_default(),
            user_data_dir: dir(t.user_data_dir).unwrap_or_default(),
            prebuilt_data_dir: None,
            staging_dir: dir(t.staging_dir),
            distribution: DistributionInfo {
                name: text(t.distribution_name).into(),
                code_name: text(t.distribution_code_name).into(),
                version: text(t.distribution_version).into(),
            },
            app_name: text(t.app_name).into(),
            log_dir: dir(t.log_dir),
        }
    });
}
extern "C" fn set_notification_handler(handler: Option<Handler>, context: *mut c_void) {
    GLOBAL.with(|g| g.handler.set(handler.map(|h| (h, context as usize))));
}
extern "C" fn initialize(t: *mut Traits) {
    if !t.is_null() {
        setup(t);
    }
    GLOBAL.with(|g| *g.deployer.borrow_mut() = Some(Deployer::new(g.traits.borrow().clone()).with_logger(log)));
}
extern "C" fn finalize() {
    cleanup_all_sessions();
    GLOBAL.with(|g| {
        join_maintenance_thread();
        *g.env.borrow_mut() = None;
        *g.deployer.borrow_mut() = None;
    });
}
extern "C" fn start_maintenance(full: Bool) -> Bool {
    cleanup_all_sessions();
    GLOBAL.with(|g| {
        *g.env.borrow_mut() = None;
        let handler = g.handler.get();
        let mut d = g.deployer.borrow_mut();
        d.as_mut().is_some_and(|d| d.start_maintenance(full != 0, move |ty, v| notify(handler, 0, ty, v))) as Bool
    })
}
extern "C" fn is_maintenance_mode() -> Bool {
    GLOBAL.with(|g| g.deployer.borrow().as_ref().is_some_and(|d| d.is_maintenance_mode()) as Bool)
}
extern "C" fn join_maintenance_thread() {
    GLOBAL.with(|g| {
        if let Some(d) = g.deployer.borrow_mut().as_mut() {
            d.join_maintenance_thread();
        }
    });
}
extern "C" fn deployer_initialize(t: *mut Traits) {
    initialize(t);
}
extern "C" fn prebuild() -> Bool {
    GLOBAL.with(|g| g.deployer.borrow().as_ref().is_some_and(|d| d.prebuild_all_schemas()) as Bool)
}
extern "C" fn deploy() -> Bool {
    GLOBAL.with(|g| g.deployer.borrow_mut().as_mut().is_some_and(|d| d.deploy_workspace()) as Bool)
}
extern "C" fn sync_user_data() -> Bool {
    cleanup_all_sessions();
    GLOBAL.with(|g| {
        *g.env.borrow_mut() = None;
        let handler = g.handler.get();
        g.deployer.borrow_mut().as_mut().is_some_and(|d| d.sync_user_data(move |ty, v| notify(handler, 0, ty, v))) as Bool
    })
}
extern "C" fn run_task(name: *const c_char) -> Bool {
    GLOBAL.with(|g| g.deployer.borrow_mut().as_mut().is_some_and(|d| d.run_task(text(name))) as Bool)
}
extern "C" fn create_session() -> SessionId {
    GLOBAL.with(|g| {
        let env = g.env.borrow_mut().get_or_insert_with(|| {
            let t = g.traits.borrow();
            Env::new(
                g.deployer.borrow().as_ref().map(|d| d.dirs.clone()).unwrap_or_else(|| Deployer::new(t.clone()).dirs.clone()),
                log,
            )
        }).clone();
        let id = g.sessions.borrow().len() + 1;
        let handler = g.handler.get();
        let s = Session::new(&env, Rc::new(move |ty, v| notify(handler, id, ty, v)));
        g.sessions.borrow_mut().push(Some(Rc::new(Entry { session: s, status: Default::default(), status_of: Default::default(), context: Default::default() })));
        id
    })
}
extern "C" fn destroy_session(id: SessionId) -> Bool {
    let s = GLOBAL.with(|g| g.sessions.borrow_mut().get_mut(id.wrapping_sub(1)).and_then(|s| s.take()));
    s.is_some() as Bool
}
extern "C" fn cleanup_all_sessions() {
    let all = GLOBAL.with(|g| {
        let n = g.sessions.borrow().len();
        (0..n).filter_map(|i| g.sessions.borrow_mut()[i].take()).collect::<Vec<_>>()
    });
    drop(all);
}
extern "C" fn process_key(id: SessionId, code: c_int, mask: c_int) -> Bool {
    session(id, |s| s.process_key(KeyEvent::new(code as u32, mask as u32))).unwrap_or(false) as Bool
}
extern "C" fn commit_composition(id: SessionId) -> Bool {
    session(id, |s| s.commit_composition()).unwrap_or(false) as Bool
}
extern "C" fn clear_composition(id: SessionId) {
    session(id, |s| s.clear_composition());
}

// ---- results: everything in one block of memory, shared by all who asked the same question ----
/// Size and number of users (u32 each) come first.
const HEAD: usize = 16;
struct Block {
    base: *mut u8,
    at: usize,
}
impl Block {
    fn new(size: usize) -> Block {
        let size = (HEAD + size).next_multiple_of(16);
        let base = unsafe { alloc(Layout::from_size_align_unchecked(size, 16)) };
        assert!(!base.is_null());
        unsafe { (base as *mut [u32; 2]).write([size as u32, 1]) };
        Block { base, at: HEAD }
    }
    fn string(&mut self, s: &str) -> *mut c_char {
        unsafe {
            let p = self.base.add(self.at);
            std::ptr::copy_nonoverlapping(s.as_ptr(), p, s.len());
            *p.add(s.len()) = 0;
            self.at += s.len() + 1;
            p as *mut c_char
        }
    }
    fn array<T>(&mut self, n: usize) -> *mut T {
        self.at = self.at.next_multiple_of(8);
        let p = unsafe { self.base.add(self.at) };
        self.at += n * size_of::<T>();
        p as *mut T
    }
}
fn share(base: *mut u8) {
    if !base.is_null() {
        unsafe { (*(base as *mut [u32; 2]))[1] += 1 };
    }
}
fn release(base: *mut u8) {
    if !base.is_null() {
        unsafe {
            let h = &mut *(base as *mut [u32; 2]);
            h[1] -= 1;
            if h[1] == 0 {
                dealloc(base, Layout::from_size_align_unchecked(h[0] as usize, 16));
            }
        }
    }
}
/// `first`: the thing that was put into the block first.
fn block<T>(first: *mut T) -> *mut u8 {
    if first.is_null() { null_mut() } else { unsafe { (first as *mut u8).sub(HEAD) } }
}
fn block_of(c: &Context) -> *mut u8 {
    if c.menu.candidates.is_null() { block(c.composition.preedit) } else { block(c.menu.candidates) }
}
/// RIME_STRUCT_CLEAR
unsafe fn clear<T>(p: *mut T) {
    unsafe {
        let size = *(p as *mut c_int);
        std::ptr::write_bytes((p as *mut u8).add(size_of::<c_int>()), 0, size as usize);
    }
}

extern "C" fn get_commit(id: SessionId, commit: *mut Commit) -> Bool {
    unsafe { clear(commit) };
    // what was told about the state stays true
    let take = |s: &Session| s.take_commit_with(|t| unsafe { (*commit).text = Block::new(t.len() + 1).string(t) });
    entry(id, |e| take(&e.session)).unwrap_or(false) as Bool
}
extern "C" fn free_commit(commit: *mut Commit) -> Bool {
    unsafe {
        release(block((*commit).text));
        clear(commit);
    }
    1
}
extern "C" fn get_context(id: SessionId, context: *mut Context) -> Bool {
    entry(id, |e| {
        let known = &mut *e.context.borrow_mut();
        let c = known.get_or_insert_with(|| describe(&e.session));
        share(block_of(c));
        unsafe {
            context.write(Context { data_size: (*context).data_size, composition: c.composition, menu: c.menu, ..*c });
        }
    })
    .map_or_else(
        || {
            unsafe { clear(context) };
            0
        },
        |_| 1,
    )
}
fn describe(s: &Session) -> Context {
    let mut c: Context = init();
    let v = s.context();
    let mut size = 0;
    if let Some(p) = &v.preedit {
        size += p.text.len() + v.commit_text_preview.len() + 2;
    }
    let mut texts: SmallVec<[(&str, &str); 10]> = SmallVec::new();
    let (mut keys, mut labels): (&str, &[String]) = ("", &[]);
    if let Some(m) = &v.menu {
        (keys, labels) = (m.select_keys(), m.select_labels());
        size += 24 + keys.len() + 1 + labels.iter().map(|l| 8 + l.len() + 1).sum::<usize>();
        texts.extend(m.candidates.iter().map(|c| (c.text_str(), c.comment_str())));
        size += texts.iter().map(|t| size_of::<Candidate>() + t.0.len() + t.1.len() + 2).sum::<usize>();
        c.menu.page_size = m.page_size as c_int;
        c.menu.page_no = m.page_no as c_int;
        c.menu.is_last_page = m.is_last_page as Bool;
        c.menu.highlighted_candidate_index = m.highlighted as c_int;
        c.menu.num_candidates = texts.len() as c_int;
    }
    if size == 0 {
        return c;
    }
    let mut b = Block::new(size);
    // `block_of` looks for the block at the candidates, else at the preedit
    if !texts.is_empty() {
        c.menu.candidates = b.array::<Candidate>(texts.len());
        for (i, (text, comment)) in texts.iter().enumerate() {
            let text = b.string(text);
            let comment = if comment.is_empty() { null_mut() } else { b.string(comment) };
            unsafe { c.menu.candidates.add(i).write(Candidate { text, comment, reserved: null_mut() }) };
        }
        if !keys.is_empty() {
            c.menu.select_keys = b.string(keys);
        }
        if !labels.is_empty() {
            c.select_labels = b.array(labels.len());
            for (i, l) in labels.iter().enumerate() {
                unsafe { *c.select_labels.add(i) = b.string(l) };
            }
        }
    }
    if let Some(p) = &v.preedit {
        c.composition.length = p.text.len() as c_int;
        c.composition.preedit = b.string(&p.text);
        c.composition.cursor_pos = p.caret_pos as c_int;
        c.composition.sel_start = p.sel_start as c_int;
        c.composition.sel_end = p.sel_end as c_int;
        if !v.commit_text_preview.is_empty() {
            c.commit_text_preview = b.string(&v.commit_text_preview);
        }
    }
    if b.at == HEAD {
        release(b.base);
    }
    c
}
extern "C" fn free_context(context: *mut Context) -> Bool {
    unsafe {
        release(block_of(&*context));
        clear(context);
    }
    1
}
extern "C" fn get_status(id: SessionId, status: *mut Status) -> Bool {
    // the answer itself, followed by its strings
    entry(id, |e| {
        let now = (e.session.schema(), e.session.status_bits(), is_maintenance_mode());
        let mut known = e.status_of.borrow_mut();
        if known.as_ref().is_none_or(|k| !Rc::ptr_eq(&k.0, &now.0) || (k.1, k.2) != (now.1, now.2)) {
            let v = e.session.status();
            let mut b = Block::new(size_of::<Status>() + v.schema_id.len() + v.schema_name.len() + 2);
            let p = b.array::<Status>(1);
            let mut t: Status = init();
            t.schema_id = b.string(&v.schema_id);
            t.schema_name = b.string(&v.schema_name);
            t.is_disabled = now.2;
            t.is_composing = v.is_composing as Bool;
            t.is_ascii_mode = v.is_ascii_mode as Bool;
            t.is_full_shape = v.is_full_shape as Bool;
            t.is_simplified = v.is_simplified as Bool;
            t.is_traditional = v.is_traditional as Bool;
            t.is_ascii_punct = v.is_ascii_punct as Bool;
            unsafe { p.write(t) };
            release(e.status.replace(b.base));
            *known = Some(now);
        }
        share(e.status.get());
        unsafe { std::ptr::copy_nonoverlapping(e.status.get().add(HEAD) as *const Status, status, 1) };
    })
    .map_or_else(
        || {
            unsafe { clear(status) };
            0
        },
        |_| 1,
    )
}
extern "C" fn free_status(status: *mut Status) -> Bool {
    unsafe {
        // the strings come after the answer in its block
        let s = (*status).schema_id;
        if !s.is_null() {
            release((s as *mut u8).sub(HEAD + size_of::<Status>()));
        }
        clear(status);
    }
    1
}
extern "C" fn set_option(id: SessionId, name: *const c_char, value: Bool) {
    session(id, |s| s.engine.set_option(text(name), value != 0));
}
extern "C" fn get_option(id: SessionId, name: *const c_char) -> Bool {
    session(id, |s| s.engine.get_option(Sym::new(text(name)))).unwrap_or(false) as Bool
}
extern "C" fn select_schema(id: SessionId, schema: *const c_char) -> Bool {
    session(id, |s| s.select_schema(text(schema))).is_some() as Bool
}
extern "C" fn get_input(id: SessionId) -> *const c_char {
    GLOBAL.with(|g| {
        let mut b = g.input.borrow_mut();
        b.clear();
        entry(id, |e| b.extend_from_slice(e.session.active().input().as_bytes()));
        b.push(0);
        b.as_ptr() as *const c_char
    })
}
extern "C" fn get_caret_pos(id: SessionId) -> usize {
    entry(id, |e| e.session.active().caret_pos()).unwrap_or(0)
}
extern "C" fn get_version() -> *const c_char {
    c"1.19.0-rs".as_ptr()
}

struct Shared(Api);
unsafe impl Sync for Shared {}
const NONE: *const c_void = std::ptr::null();
static API: Shared = Shared(Api {
    data_size: (size_of::<Api>() - size_of::<c_int>()) as c_int,
    setup,
    set_notification_handler,
    initialize,
    finalize,
    start_maintenance,
    is_maintenance_mode,
    join_maintenance_thread,
    deployer_initialize,
    prebuild,
    deploy,
    deploy_schema: NONE,
    deploy_config_file: NONE,
    sync_user_data,
    create_session,
    find_session: NONE,
    destroy_session,
    cleanup_stale_sessions: NONE,
    cleanup_all_sessions,
    process_key,
    commit_composition,
    clear_composition,
    get_commit,
    free_commit,
    get_context,
    free_context,
    get_status,
    free_status,
    set_option,
    get_option,
    set_property: NONE,
    get_property: NONE,
    get_schema_list: NONE,
    free_schema_list: NONE,
    get_current_schema: NONE,
    select_schema,
    schema_open: NONE,
    config_open: NONE,
    config_close: NONE,
    config_get_bool: NONE,
    config_get_int: NONE,
    config_get_double: NONE,
    config_get_string: NONE,
    config_get_cstring: NONE,
    config_update_signature: NONE,
    config_begin_map: NONE,
    config_next: NONE,
    config_end: NONE,
    simulate_key_sequence: NONE,
    register_module: NONE,
    find_module: NONE,
    run_task,
    get_shared_data_dir: NONE,
    get_user_data_dir: NONE,
    get_sync_dir: NONE,
    get_user_id: NONE,
    get_user_data_sync_dir: NONE,
    config_init: NONE,
    config_load_string: NONE,
    config_set_bool: NONE,
    config_set_int: NONE,
    config_set_double: NONE,
    config_set_string: NONE,
    config_get_item: NONE,
    config_set_item: NONE,
    config_clear: NONE,
    config_create_list: NONE,
    config_create_map: NONE,
    config_list_size: NONE,
    config_begin_list: NONE,
    get_input,
    get_caret_pos,
    select_candidate: NONE,
    get_version,
});

#[unsafe(no_mangle)]
pub extern "C" fn rime_get_api() -> *const c_void {
    &API.0 as *const Api as *const c_void
}
