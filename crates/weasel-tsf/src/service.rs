// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The text service object: activation, the event sinks, and the rules for keys.
//! Port of `WeaselTSF.cpp`, `KeyEventSink.cpp` and `ThreadMgrEventSink.cpp`.
//!
//! The framework calls back into us while we are calling it (an edit session runs inside the
//! request for it, ending a composition reports its end, ...). Therefore all state is in
//! cells, and no borrow is ever held across a call that leaves the DLL. Releasing somebody
//! else's object is such a call: take it out of its cell first, then drop it.
use crate::attributes;
use crate::before::Pauses;
use crate::candidates::Candidates;
use crate::composition::Composition;
use crate::env::Environment;
use crate::key::{self, KeyInfo, mask, sym};
use crate::langbar::Button;
use crate::link::Link;
use crate::sta::{Alive, Sta, guard};
use crate::worker::Worker;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};
use weasel_ipc::{KeyEvent, Request, Status, UIStyle};
use windows::Win32::Foundation::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::TextServices::*;
use windows::core::*;
use windows_core::{ComObject, IUnknownImpl};

/// TF_CLIENTID_NULL, absent from the windows crate.
const NO_CLIENT: u32 = 0;

pub struct Service {
    pub(crate) me: Weak<Service>,
    pub(crate) env: Rc<dyn Environment>,
    pub(crate) link: Link,
    pub(crate) status: RefCell<Status>,
    /// The look the server asks for. The window gets its own copy when it is created.
    pub(crate) style: RefCell<UIStyle>,

    thread_mgr: RefCell<Option<ITfThreadMgr>>,
    pub(crate) tid: Cell<u32>,
    flags: Cell<u32>,
    /// Sinks on the thread manager and its compartments, undone on deactivation.
    pub(crate) advised: RefCell<Vec<(ITfSource, u32)>>,
    has_key_sink: Cell<bool>,
    watched: RefCell<Option<Watched>>,
    pub(crate) button: RefCell<Option<ComObject<Button>>>,
    pub(crate) attribute: Cell<Option<u32>>,
    /// `_isToOpenClose`: the system's open/close switch turns us off instead of toggling.
    pub(crate) closable: Cell<bool>,
    /// A change of that switch is being dealt with.
    pub(crate) handling_switch: Cell<bool>,

    /// The key was sent to the server by OnTestKeyDown; OnKeyDown must not send it again.
    tested_down: Cell<bool>,
    tested_up: Cell<bool>,
    previous: Cell<(KeyEvent, bool)>,
    /// When we pressed Caps Lock ourselves, until the release of it has come back to us.
    own_caps_lock: Cell<Option<Instant>>,
    pub(crate) committed: Cell<bool>,
    /// Documents not to be asked for their text for the time being.
    pub(crate) pauses: Pauses,

    pub(crate) composition: RefCell<Option<Composition>>,
    pub(crate) next_composition: Cell<u32>,
    /// The document of the last key, `_pEditSessionContext`.
    pub(crate) edit_context: RefCell<Option<ITfContext>>,
    /// An edit session was postponed by the application and has not run yet.
    pub(crate) edit_waiting: Cell<bool>,
    pub(crate) candidates: Candidates,
    pub(crate) worker: RefCell<Option<Worker>>,
}

/// The document whose edits and layout changes we follow.
struct Watched {
    context: ITfContext,
    source: ITfSource,
    cookies: Vec<u32>,
}

impl Service {
    pub fn new(env: Rc<dyn Environment>) -> Rc<Service> {
        Rc::new_cyclic(|me| Service {
            me: me.clone(),
            link: Link::new(env.pipe_name(), env.client_app()),
            candidates: Candidates::new(env.make_ui()),
            env,
            status: RefCell::default(),
            style: RefCell::default(),
            thread_mgr: RefCell::default(),
            tid: Cell::new(NO_CLIENT),
            flags: Cell::new(0),
            advised: RefCell::default(),
            has_key_sink: Cell::new(false),
            watched: RefCell::default(),
            button: RefCell::default(),
            attribute: Cell::new(None),
            closable: Cell::new(false),
            handling_switch: Cell::new(false),
            tested_down: Cell::new(false),
            tested_up: Cell::new(false),
            previous: Cell::default(),
            own_caps_lock: Cell::new(None),
            committed: Cell::new(false),
            pauses: Pauses::default(),
            composition: RefCell::default(),
            next_composition: Cell::new(1),
            edit_context: RefCell::default(),
            edit_waiting: Cell::new(false),
            worker: RefCell::default(),
        })
    }

    pub(crate) fn thread_mgr(&self) -> Option<ITfThreadMgr> {
        self.thread_mgr.borrow().clone()
    }

    /// The logon screen or an elevation prompt: no menus, no folders, no new processes.
    pub(crate) fn is_secure_mode(&self) -> bool {
        self.flags.get() & TF_TMF_SECUREMODE != 0
    }

    pub(crate) fn focused_document(&self) -> Option<ITfDocumentMgr> {
        unsafe { self.thread_mgr()?.GetFocus().ok() }
    }

    // ---- activation ---------------------------------------------------------------------

    fn activate(&self, tm: &ITfThreadMgr, tid: u32, flags: u32, sink: &IUnknown) -> Result<()> {
        if self.thread_mgr().is_some() {
            self.deactivate();
        }
        drop(self.thread_mgr.replace(Some(tm.clone())));
        self.tid.set(tid);
        self.flags.set(flags);
        self.advise(tm, &ITfThreadMgrEventSink::IID, sink)?;
        if let Some(doc) = self.focused_document() {
            self.watch_document(Some(&doc), sink);
        }
        let keys: ITfKeystrokeMgr = tm.cast()?;
        match unsafe { keys.AdviseKeyEventSink(tid, &sink.cast::<ITfKeyEventSink>()?, true) } {
            Err(e) if !self.env.can_do_without_key_sink() => return Err(e),
            accepted => self.has_key_sink.set(accepted.is_ok()),
        }
        // From here on nothing is worth giving up typing for. Some programs, among them ones
        // drawing with OpenGL, offer no display attributes.
        self.attribute.set(attributes::register().ok());
        let _ = self.add_button();
        if !self.is_keyboard_open() {
            let _ = self.set_keyboard_open(true);
        }
        self.watch_compartments();
        let _ = self.advise(tm, &ITfThreadFocusSink::IID, sink);
        self.ensure_session();
        Ok(())
    }

    fn deactivate(&self) {
        // Close our composition while we still may; its text stays, as when the framework
        // takes it over. The engine's side goes away with the session.
        self.end_ui();
        self.end_composition_later(false);
        self.link.end_session();
        self.status.borrow_mut().composing = false;
        self.unwatch_document();
        for (source, cookie) in self.advised.take() {
            let _ = unsafe { source.UnadviseSink(cookie) };
        }
        if let Some(tm) = self.thread_mgr()
            && self.has_key_sink.replace(false)
            && let Ok(keys) = tm.cast::<ITfKeystrokeMgr>()
        {
            let _ = unsafe { keys.UnadviseKeyEventSink(self.tid.get()) };
        }
        self.remove_button();
        self.candidates.destroy(true);
        drop(self.worker.take());
        drop(self.edit_context.take());
        drop(self.thread_mgr.take());
        self.tid.set(NO_CLIENT);
        self.edit_waiting.set(false);
        self.tested_down.set(false);
        self.tested_up.set(false);
        self.own_caps_lock.set(None);
    }

    pub(crate) fn advise(&self, on: &impl Interface, iid: &GUID, sink: &IUnknown) -> Result<()> {
        let source: ITfSource = on.cast()?;
        let cookie = unsafe { source.AdviseSink(iid, sink)? };
        self.advised.borrow_mut().push((source, cookie));
        Ok(())
    }

    fn unwatch_document(&self) {
        if let Some(old) = self.watched.take() {
            for cookie in old.cookies {
                let _ = unsafe { old.source.UnadviseSink(cookie) };
            }
        }
    }

    /// Port of `_InitTextEditSink`.
    fn watch_document(&self, doc: Option<&ITfDocumentMgr>, sink: &IUnknown) {
        self.unwatch_document();
        let Some(Ok(context)) = doc.map(|d| unsafe { d.GetTop() }) else { return };
        let Ok(source) = context.cast::<ITfSource>() else { return };
        let cookies: Vec<u32> = [&ITfTextEditSink::IID, &ITfTextLayoutSink::IID]
            .into_iter()
            .filter_map(|iid| unsafe { source.AdviseSink(iid, sink).ok() })
            .collect();
        if !cookies.is_empty() {
            drop(self.watched.replace(Some(Watched { context, source, cookies })));
        }
    }

    pub(crate) fn is_watched(&self, context: &ITfContext) -> bool {
        self.watched.borrow().as_ref().is_some_and(|w| w.context == *context)
    }

    // ---- keys ---------------------------------------------------------------------------

    /* From the original:
     *   Some apps send strange OnTestKeyDown/OnKeyDown combinations: some send OnKeyDown()
     *   only (QQ2012), some send multiple OnTestKeyDown() for a single key (Word 2010 x64).
     *   We assume every key event will eventually cause an OnKeyDown() call.
     */
    fn on_test_key(&self, context: Option<&ITfContext>, w: WPARAM, l: LPARAM, up: bool) -> bool {
        let (mine, other) = if up { (&self.tested_up, &self.tested_down) } else { (&self.tested_down, &self.tested_up) };
        other.set(false);
        if mine.get() {
            return true;
        }
        let eaten = self.process_key(context, w, l);
        self.update_composition(context);
        if eaten {
            mine.set(true);
        }
        eaten
    }

    fn on_key(&self, context: Option<&ITfContext>, w: WPARAM, l: LPARAM, up: bool) -> bool {
        let (mine, other) = if up { (&self.tested_up, &self.tested_down) } else { (&self.tested_down, &self.tested_up) };
        other.set(false);
        if mine.replace(false) {
            return true;
        }
        let eaten = self.process_key(context, w, l);
        // A release does not ask for another edit session while one is waiting: the waiting
        // one will find the newest state.
        if !up || !self.edit_waiting.get() {
            self.update_composition(context);
        }
        eaten
    }

    /// Port of `_ProcessKeyEvent`. The result is whether the application must not see the key.
    fn process_key(&self, context: Option<&ITfContext>, w: WPARAM, l: LPARAM) -> bool {
        if (self.closable.get() && !self.is_keyboard_open()) || self.is_keyboard_disabled() {
            return false;
        }
        let mut state = [0u8; 256];
        if unsafe { GetKeyboardState(&mut state) }.is_err() {
            return false;
        }
        let Some(mut key) = key::convert(w.0 as u16, KeyInfo(l.0 as u32), &state) else { return false };
        if self.candidates.is_reposition() {
            // the window above the caret lists its candidates bottom-up
            key.keycode = match key.keycode {
                sym::UP => sym::DOWN,
                sym::DOWN => sym::UP,
                k => k,
            };
        }
        let mut eaten = false;
        let is_caps_lock = key.keycode == sym::CAPS_LOCK;
        let is_release = key.mask & mask::RELEASE != 0;
        let own = is_caps_lock && self.awaits_own_caps_lock();
        if own && is_release {
            self.own_caps_lock.set(None);
        }
        // Our own press of Caps Lock is not the engine's business. The original counts calls
        // until it has come. But a program that asks twice about a key uses up the count with
        // its first question, and all other keys are held back too, for good if a key remapper
        // swallows our press.
        if !own || is_release {
            match self.ask_key(key, context) {
                Some(e) => eaten = e,
                None => return false,
            }
        }
        if is_caps_lock && is_release && !own {
            eaten = self.after_caps_lock(eaten);
        }
        self.previous.set((key, eaten));
        eaten
    }

    /// When the engine consumed Caps Lock to switch modes, the light must not stay on: press
    /// the key once more ourselves and keep that press from the engine.
    fn after_caps_lock(&self, eaten: bool) -> bool {
        let (previous, previous_eaten) = self.previous.get();
        if previous.keycode != sym::CAPS_LOCK || !previous_eaten {
            return eaten;
        }
        if unsafe { GetKeyState(VK_CAPITAL.0 as i32) } & 1 != 0
            && (self.committed.get() || (!eaten && self.status.borrow().composing))
        {
            self.own_caps_lock.set(Some(Instant::now()));
            self.env.press_keys(&[(VK_CAPITAL, false), (VK_CAPITAL, true)]);
        }
        true
    }
    /// Not for long: injected keys can get lost.
    fn awaits_own_caps_lock(&self) -> bool {
        self.own_caps_lock.get().is_some_and(|since| since.elapsed() < Duration::from_secs(1))
    }

    // ---- focus --------------------------------------------------------------------------

    fn on_key_focus(&self, foreground: bool) {
        self.candidates.forget_position();
        if foreground {
            if let Some(r) = self.ask(Request::FocusIn { client_caps: 0 }) {
                self.receive_state(r);
            }
        } else {
            // A key announced but not delivered by now never will be. The original remembers it
            // and swallows the first key after coming back.
            self.tested_down.set(false);
            self.tested_up.set(false);
            self.ask(Request::FocusOut);
            self.abort_composition(true);
        }
    }

    fn on_document_focus(&self, doc: Option<&ITfDocumentMgr>, sink: &IUnknown) {
        self.watch_document(doc, sink);
        self.pauses.look_again();
        self.candidates.forget_position();
        let Some(home) = self.candidates.document() else { return };
        if doc == Some(&home) { self.candidates.show_again() } else { self.candidates.hide() }
    }

    fn on_thread_focus(&self) {
        self.closable.set(self.env.toggles_on_open_close());
        self.pauses.look_again();
        self.candidates.forget_position();
        // A key event without a key is how the original asks for the current state.
        if let Some(r) = self.ask(Request::ProcessKeyEvent(KeyEvent::default())) {
            self.receive_state(r);
            self.update_language_bar();
        }
    }
}

/// The class Windows creates.
//
// The original also has the method of ITfActiveLanguageProfileNotifySink, but neither offers
// that interface nor asks to be notified, so it is never called and not ported.
#[implement(
    ITfTextInputProcessorEx, ITfThreadMgrEventSink, ITfTextEditSink, ITfTextLayoutSink, ITfKeyEventSink,
    ITfThreadFocusSink, ITfDisplayAttributeProvider, Agile = false
)]
pub struct TextService {
    service: Sta<Rc<Service>>,
    _alive: Alive,
}
impl TextService {
    pub fn new(env: Rc<dyn Environment>) -> TextService {
        TextService { service: Sta::new(Service::new(env)), _alive: Alive::new() }
    }
}

impl ITfTextInputProcessor_Impl for TextService_Impl {
    fn Activate(&self, tm: Ref<ITfThreadMgr>, tid: u32) -> Result<()> {
        self.ActivateEx(tm, tid, 0)
    }
    fn Deactivate(&self) -> Result<()> {
        guard(|| {
            self.service.get()?.deactivate();
            Ok(())
        })
    }
}
impl ITfTextInputProcessorEx_Impl for TextService_Impl {
    fn ActivateEx(&self, tm: Ref<ITfThreadMgr>, tid: u32, flags: u32) -> Result<()> {
        let sink: IUnknown = self.to_interface();
        let done = guard(|| self.service.get()?.activate(tm.ok()?, tid, flags, &sink));
        if done.is_err() {
            let _ = self.Deactivate();
            return Err(E_FAIL.into());
        }
        Ok(())
    }
}

impl ITfKeyEventSink_Impl for TextService_Impl {
    fn OnSetFocus(&self, foreground: BOOL) -> Result<()> {
        guard(|| {
            self.service.get()?.on_key_focus(foreground.as_bool());
            Ok(())
        })
    }
    fn OnTestKeyDown(&self, c: Ref<ITfContext>, w: WPARAM, l: LPARAM) -> Result<BOOL> {
        self.key(|s| s.on_test_key(c.as_ref(), w, l, false))
    }
    fn OnTestKeyUp(&self, c: Ref<ITfContext>, w: WPARAM, l: LPARAM) -> Result<BOOL> {
        self.key(|s| s.on_test_key(c.as_ref(), w, l, true))
    }
    fn OnKeyDown(&self, c: Ref<ITfContext>, w: WPARAM, l: LPARAM) -> Result<BOOL> {
        self.key(|s| s.on_key(c.as_ref(), w, l, false))
    }
    fn OnKeyUp(&self, c: Ref<ITfContext>, w: WPARAM, l: LPARAM) -> Result<BOOL> {
        self.key(|s| s.on_key(c.as_ref(), w, l, true))
    }
    fn OnPreservedKey(&self, _: Ref<ITfContext>, _: *const GUID) -> Result<BOOL> {
        Ok(FALSE)
    }
}
impl TextService_Impl {
    /// Whatever goes wrong in here, the answer to the application is "not mine".
    fn key(&self, f: impl FnOnce(&Service) -> bool) -> Result<BOOL> {
        let eaten = guard(|| Ok(f(self.service.get()?)));
        if eaten.is_err()
            && let Ok(s) = self.service.get()
        {
            s.tested_down.set(false);
            s.tested_up.set(false);
        }
        Ok(eaten.unwrap_or(false).into())
    }
}

impl ITfThreadMgrEventSink_Impl for TextService_Impl {
    fn OnInitDocumentMgr(&self, _: Ref<ITfDocumentMgr>) -> Result<()> {
        Ok(())
    }
    fn OnUninitDocumentMgr(&self, _: Ref<ITfDocumentMgr>) -> Result<()> {
        Ok(())
    }
    fn OnSetFocus(&self, doc: Ref<ITfDocumentMgr>, _: Ref<ITfDocumentMgr>) -> Result<()> {
        let sink: IUnknown = self.to_interface();
        guard(|| {
            self.service.get()?.on_document_focus(doc.as_ref(), &sink);
            Ok(())
        })
    }
    fn OnPushContext(&self, _: Ref<ITfContext>) -> Result<()> {
        Ok(())
    }
    fn OnPopContext(&self, c: Ref<ITfContext>) -> Result<()> {
        guard(|| {
            self.service.get()?.pauses.forget(c.ok()?);
            Ok(())
        })
    }
}

impl ITfThreadFocusSink_Impl for TextService_Impl {
    fn OnSetThreadFocus(&self) -> Result<()> {
        guard(|| {
            self.service.get()?.on_thread_focus();
            Ok(())
        })
    }
    fn OnKillThreadFocus(&self) -> Result<()> {
        guard(|| {
            self.service.get()?.abort_composition(true);
            Ok(())
        })
    }
}

impl ITfTextEditSink_Impl for TextService_Impl {
    fn OnEndEdit(&self, c: Ref<ITfContext>, ec: u32, record: Ref<ITfEditRecord>) -> Result<()> {
        guard(|| {
            self.service.get()?.on_end_edit(c.ok()?, ec, record.ok()?);
            Ok(())
        })
    }
}

impl ITfTextLayoutSink_Impl for TextService_Impl {
    fn OnLayoutChange(&self, c: Ref<ITfContext>, code: TfLayoutCode, _: Ref<ITfContextView>) -> Result<()> {
        guard(|| {
            if code == TF_LC_CHANGE {
                self.service.get()?.on_layout_change(c.ok()?);
            }
            Ok(())
        })
    }
}

impl ITfDisplayAttributeProvider_Impl for TextService_Impl {
    fn EnumDisplayAttributeInfo(&self) -> Result<IEnumTfDisplayAttributeInfo> {
        Ok(attributes::Enumerator::new(0).into())
    }
    fn GetDisplayAttributeInfo(&self, guid: *const GUID) -> Result<ITfDisplayAttributeInfo> {
        if guid.is_null() || unsafe { *guid } != crate::ids::GUID_DISPLAY_ATTRIBUTE {
            return Err(E_INVALIDARG.into());
        }
        Ok(attributes::Info::new().into())
    }
}
