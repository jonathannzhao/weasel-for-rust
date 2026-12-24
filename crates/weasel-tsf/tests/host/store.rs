// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! A document as a real application would offer it to the text services framework: text,
//! a selection, locks, layout. `Quirks` switches on the habits of less obliging programs.
#![allow(dead_code)]
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::TextServices::*;
use windows::core::*;

/// COM objects must be `Send + Sync` for the implement macro; the tests stay on one thread.
pub struct OneThread<T>(pub T);
unsafe impl<T> Send for OneThread<T> {}
unsafe impl<T> Sync for OneThread<T> {}
impl<T> std::ops::Deref for OneThread<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}

#[derive(Default)]
pub struct Quirks {
    /// `GetTextExt` says "no layout yet" until `Doc::finish_layout`.
    pub layout_pending: Cell<bool>,
    /// `GetTextExt` always fails.
    pub no_layout_ever: Cell<bool>,
    /// The application is busy: locks are granted later, by `Doc::run_queued`.
    pub locks_later: Cell<bool>,
    /// The application refuses compositions.
    pub refuses_composition: Cell<bool>,
    /// Zero-height rectangles, as the IMM32 emulation gives for empty compositions.
    pub flat_rect: Cell<bool>,
    pub read_only: Cell<bool>,
    /// Only reading at once is granted, everything else later.
    pub writes_later: Cell<bool>,
    /// Nobody may read at once.
    pub refuses_sync: Cell<bool>,
    /// Reading the text takes that long.
    pub slow: Cell<Duration>,
    /// What the program says about its text: `InputScope`s.
    pub scopes: RefCell<Vec<InputScope>>,
    /// Saying so takes that long.
    pub slow_to_say: Cell<Duration>,
    /// "The document is only here for the composition."
    pub transitory: Cell<bool>,
}

#[derive(Default)]
pub struct Doc {
    pub text: RefCell<Vec<u16>>,
    pub sel: Cell<(i32, i32)>,
    pub quirks: Quirks,
    pub hwnd: Cell<HWND>,
    pub origin: Cell<(i32, i32)>,
    sink: RefCell<Option<ITextStoreACPSink>>,
    lock: Cell<u32>,
    queued: Cell<u32>,
    /// Compositions the framework reports as open.
    pub open: RefCell<Vec<ITfCompositionView>>,
    pub starts: Cell<u32>,
    pub locks: Cell<u32>,
    /// How often somebody asked to read at once, and how often the text was read then.
    pub asked: Cell<u32>,
    pub reads: Cell<u32>,
    reading: Cell<bool>,
    scope_wanted: Cell<bool>,
    pub log: RefCell<Vec<String>>,
}

pub const CHAR_WIDTH: i32 = 10;
pub const LINE_HEIGHT: i32 = 20;

impl Doc {
    pub fn new() -> Rc<Doc> {
        let d = Doc::default();
        // far outside any screen, in case something is ever drawn there
        d.origin.set((-20000, -20000));
        Rc::new(d)
    }
    pub fn text(&self) -> String {
        String::from_utf16_lossy(&self.text.borrow())
    }
    pub fn sink(&self) -> Option<ITextStoreACPSink> {
        self.sink.borrow().clone()
    }
    /// What the application does itself, e.g. for a key nobody consumed.
    pub fn type_text(&self, s: &str) {
        let s: Vec<u16> = s.encode_utf16().collect();
        let (a, b) = self.sel.get();
        self.text.borrow_mut().splice(a as usize..b as usize, s.iter().copied());
        let end = a + s.len() as i32;
        self.sel.set((end, end));
        self.changed(a, b, end);
    }
    pub fn backspace(&self) {
        let (mut a, b) = self.sel.get();
        if a == b {
            a = (a - 1).max(0);
        }
        self.text.borrow_mut().drain(a as usize..b as usize);
        self.sel.set((a, a));
        self.changed(a, b, a);
    }
    fn changed(&self, start: i32, old_end: i32, new_end: i32) {
        if let Some(sink) = self.sink() {
            let change = TS_TEXTCHANGE { acpStart: start, acpOldEnd: old_end, acpNewEnd: new_end };
            unsafe {
                let _ = sink.OnTextChange(TS_ST_NONE, &change);
                let _ = sink.OnSelectionChange();
            }
        }
    }
    /// The user clicks somewhere else in the same document.
    pub fn move_caret(&self, at: i32) {
        self.sel.set((at, at));
        if let Some(sink) = self.sink() {
            let _ = unsafe { sink.OnSelectionChange() };
        }
    }
    pub fn finish_layout(&self) {
        self.quirks.layout_pending.set(false);
        if let Some(sink) = self.sink() {
            let _ = unsafe { sink.OnLayoutChange(TS_LC_CHANGE, 1) };
        }
    }
    /// Grants a lock the application postponed.
    pub fn run_queued(&self) {
        let flags = self.queued.take();
        if flags != 0
            && let Some(sink) = self.sink()
        {
            let _ = self.grant(&sink, flags);
        }
    }
    fn grant(&self, sink: &ITextStoreACPSink, flags: u32) -> HRESULT {
        self.locks.set(self.locks.get() + 1);
        self.lock.set(flags);
        let hr = match unsafe { sink.OnLockGranted(TEXT_STORE_LOCK_FLAGS(flags)) } {
            Ok(()) => S_OK,
            Err(e) => e.code(),
        };
        self.lock.set(0);
        // a write lock asked for during a read lock is granted right afterwards
        let queued = self.queued.take();
        if queued != 0 {
            let _ = self.grant(sink, queued);
        }
        hr
    }
    pub fn need(&self, flags: TEXT_STORE_LOCK_FLAGS) -> Result<()> {
        if self.lock.get() & flags.0 == flags.0 { Ok(()) } else { Err(TS_E_NOLOCK.into()) }
    }
    fn len(&self) -> i32 {
        self.text.borrow().len() as i32
    }
    /// Somebody looks at the text.
    pub fn read(&self, a: i32, b: i32) -> Result<Vec<u16>> {
        self.need(TS_LF_READ)?;
        if self.reading.get() {
            self.reads.set(self.reads.get() + 1);
            std::thread::sleep(self.quirks.slow.get());
        }
        self.text.borrow().get(a as usize..b as usize).map(<[u16]>::to_vec).ok_or(TS_E_INVALIDPOS.into())
    }
    pub fn input_scope(&self) -> Option<VARIANT> {
        std::thread::sleep(self.quirks.slow_to_say.get());
        let scopes = self.quirks.scopes.borrow().clone();
        let scope = (!scopes.is_empty()).then(|| ITfInputScope::from(Scopes(OneThread(scopes))))?;
        Some(VARIANT::from(scope.cast::<IUnknown>().unwrap()))
    }
    pub fn note(&self, s: impl Into<String>) {
        self.log.borrow_mut().push(s.into());
    }
}

/// A program that knows something about its text and cannot say what.
pub const UNREADABLE: InputScope = InputScope(i32::MIN);

#[implement(ITfInputScope, Agile = false)]
struct Scopes(OneThread<Vec<InputScope>>);
impl ITfInputScope_Impl for Scopes_Impl {
    fn GetInputScopes(&self, out: *mut *mut InputScope, n: *mut u32) -> Result<()> {
        let list = &self.0.0;
        if list.contains(&UNREADABLE) {
            return Err(E_FAIL.into());
        }
        unsafe {
            let copy = CoTaskMemAlloc(size_of_val(&list[..])) as *mut InputScope;
            std::ptr::copy_nonoverlapping(list.as_ptr(), copy, list.len());
            *out = copy;
            *n = list.len() as u32;
        }
        Ok(())
    }
    fn GetPhrase(&self, _: *mut *mut BSTR, _: *mut u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn GetRegularExpression(&self) -> Result<BSTR> {
        Err(E_NOTIMPL.into())
    }
    fn GetSRGS(&self) -> Result<BSTR> {
        Err(E_NOTIMPL.into())
    }
    fn GetXML(&self) -> Result<BSTR> {
        Err(E_NOTIMPL.into())
    }
}

#[implement(ITextStoreACP, ITfContextOwnerCompositionSink, Agile = false)]
pub struct Store(pub OneThread<Rc<Doc>>);

impl ITfContextOwnerCompositionSink_Impl for Store_Impl {
    fn OnStartComposition(&self, view: Ref<ITfCompositionView>) -> Result<BOOL> {
        if self.0.quirks.refuses_composition.get() {
            self.0.note("composition refused");
            return Ok(FALSE);
        }
        self.0.starts.set(self.0.starts.get() + 1);
        self.0.note("composition start");
        self.0.open.borrow_mut().extend(view.cloned());
        Ok(TRUE)
    }
    fn OnUpdateComposition(&self, _: Ref<ITfCompositionView>, _: Ref<ITfRange>) -> Result<()> {
        Ok(())
    }
    fn OnEndComposition(&self, _: Ref<ITfCompositionView>) -> Result<()> {
        self.0.note("composition end");
        self.0.open.borrow_mut().pop();
        Ok(())
    }
}

impl ITextStoreACP_Impl for Store_Impl {
    fn AdviseSink(&self, riid: *const GUID, punk: Ref<IUnknown>, _mask: u32) -> Result<()> {
        if unsafe { *riid } != ITextStoreACPSink::IID {
            return Err(E_INVALIDARG.into());
        }
        *self.0.sink.borrow_mut() = Some(punk.ok()?.cast()?);
        Ok(())
    }
    fn UnadviseSink(&self, _: Ref<IUnknown>) -> Result<()> {
        *self.0.sink.borrow_mut() = None;
        Ok(())
    }
    fn RequestLock(&self, flags: u32) -> Result<HRESULT> {
        let d = &self.0;
        let Some(sink) = d.sink() else { return Err(E_UNEXPECTED.into()) };
        let sync = flags & TS_LF_SYNC != 0;
        let flags = flags & !TS_LF_SYNC;
        let reading = sync && flags == TS_LF_READ.0;
        d.asked.set(d.asked.get() + reading as u32);
        if reading && d.quirks.refuses_sync.get() {
            return Ok(TS_E_SYNCHRONOUS);
        }
        if d.lock.get() != 0 {
            let upgrade = d.lock.get() == TS_LF_READ.0 && flags == TS_LF_READWRITE.0;
            if sync {
                return Ok(TS_E_SYNCHRONOUS);
            }
            if !upgrade {
                return Err(E_FAIL.into());
            }
            d.queued.set(flags);
            return Ok(TS_S_ASYNC);
        }
        if d.quirks.locks_later.get() || (d.quirks.writes_later.get() && !reading) {
            if sync {
                return Ok(TS_E_SYNCHRONOUS);
            }
            d.queued.set(d.queued.get() | flags);
            return Ok(TS_S_ASYNC);
        }
        d.reading.set(reading);
        let done = d.grant(&sink, flags);
        d.reading.set(false);
        Ok(done)
    }
    fn GetStatus(&self) -> Result<TS_STATUS> {
        let dynamic = if self.0.quirks.read_only.get() { TS_SD_READONLY } else { 0 };
        let transitory = if self.0.quirks.transitory.get() { TS_SS_TRANSITORY } else { 0 };
        Ok(TS_STATUS { dwDynamicFlags: dynamic, dwStaticFlags: TS_SS_NOHIDDENTEXT | transitory })
    }
    fn QueryInsert(&self, a: i32, b: i32, _: u32, ra: *mut i32, rb: *mut i32) -> Result<()> {
        if a < 0 || a > b || b > self.0.len() {
            return Err(TS_E_INVALIDPOS.into());
        }
        unsafe {
            *ra = a;
            *rb = b;
        }
        Ok(())
    }
    fn GetSelection(&self, index: u32, count: u32, sel: *mut TS_SELECTION_ACP, fetched: *mut u32) -> Result<()> {
        self.0.need(TS_LF_READ)?;
        unsafe { *fetched = 0 };
        if count == 0 {
            return Ok(());
        }
        if index != 0 && index != TS_DEFAULT_SELECTION {
            return Err(TS_E_NOSELECTION.into());
        }
        let (a, b) = self.0.sel.get();
        unsafe {
            *sel = TS_SELECTION_ACP {
                acpStart: a,
                acpEnd: b,
                style: TS_SELECTIONSTYLE { ase: TS_AE_END, fInterimChar: FALSE },
            };
            *fetched = 1;
        }
        Ok(())
    }
    fn SetSelection(&self, count: u32, sel: *const TS_SELECTION_ACP) -> Result<()> {
        self.0.need(TS_LF_READWRITE)?;
        if count != 1 {
            return Err(E_INVALIDARG.into());
        }
        let sel = unsafe { &*sel };
        if sel.acpStart < 0 || sel.acpEnd < sel.acpStart || sel.acpEnd > self.0.len() {
            return Err(TS_E_INVALIDPOS.into());
        }
        self.0.sel.set((sel.acpStart, sel.acpEnd));
        Ok(())
    }
    fn GetText(
        &self, a: i32, b: i32, plain: PWSTR, want: u32, got: *mut u32, runs: *mut TS_RUNINFO, runs_want: u32,
        runs_got: *mut u32, next: *mut i32,
    ) -> Result<()> {
        let b = if b == -1 { self.0.len() } else { b };
        let part = self.0.read(a, b)?;
        let n = if want == 0 { part.len() } else { part.len().min(want as usize) };
        unsafe {
            if want != 0 {
                std::ptr::copy_nonoverlapping(part.as_ptr(), plain.0, n);
            }
            *got = if want == 0 { 0 } else { n as u32 };
            *runs_got = 0;
            if runs_want > 0 && n > 0 {
                *runs = TS_RUNINFO { uCount: n as u32, r#type: TS_RT_PLAIN };
                *runs_got = 1;
            }
            *next = a + n as i32;
        }
        Ok(())
    }
    fn SetText(&self, _: u32, a: i32, b: i32, text: &PCWSTR, cch: u32) -> Result<TS_TEXTCHANGE> {
        self.0.need(TS_LF_READWRITE)?;
        if self.0.quirks.read_only.get() {
            return Err(TS_E_READONLY.into());
        }
        if a < 0 || a > b || b > self.0.len() {
            return Err(TS_E_INVALIDPOS.into());
        }
        let new = if cch == 0 { &[][..] } else { unsafe { std::slice::from_raw_parts(text.0, cch as usize) } };
        self.0.text.borrow_mut().splice(a as usize..b as usize, new.iter().copied());
        let end = a + cch as i32;
        let fix = |p: i32| if p >= b { p - b + end } else { p.min(end) };
        let (s, e) = self.0.sel.get();
        self.0.sel.set((fix(s), fix(e)));
        Ok(TS_TEXTCHANGE { acpStart: a, acpOldEnd: b, acpNewEnd: end })
    }
    fn GetFormattedText(&self, _: i32, _: i32) -> Result<IDataObject> {
        Err(E_NOTIMPL.into())
    }
    fn GetEmbedded(&self, _: i32, _: *const GUID, _: *const GUID) -> Result<IUnknown> {
        Err(E_NOTIMPL.into())
    }
    fn QueryInsertEmbedded(&self, _: *const GUID, _: *const FORMATETC) -> Result<BOOL> {
        Ok(FALSE)
    }
    fn InsertEmbedded(&self, _: u32, _: i32, _: i32, _: Ref<IDataObject>) -> Result<TS_TEXTCHANGE> {
        Err(E_NOTIMPL.into())
    }
    fn InsertTextAtSelection(
        &self, flags: u32, text: &PCWSTR, cch: u32, ra: *mut i32, rb: *mut i32, change: *mut TS_TEXTCHANGE,
    ) -> Result<()> {
        let (a, b) = self.0.sel.get();
        if flags & TS_IAS_QUERYONLY != 0 {
            self.0.need(TS_LF_READ)?;
            unsafe {
                *ra = a;
                *rb = b;
            }
            return Ok(());
        }
        let done = self.SetText(0, a, b, text, cch)?;
        self.0.sel.set((a, done.acpNewEnd));
        unsafe {
            if !ra.is_null() {
                *ra = a;
                *rb = done.acpNewEnd;
            }
            *change = done;
        }
        Ok(())
    }
    fn InsertEmbeddedAtSelection(
        &self, _: u32, _: Ref<IDataObject>, _: *mut i32, _: *mut i32, _: *mut TS_TEXTCHANGE,
    ) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn RequestSupportedAttrs(&self, _: u32, n: u32, which: *const GUID) -> Result<()> {
        self.RequestAttrsAtPosition(0, n, which, 0)
    }
    fn RequestAttrsAtPosition(&self, _: i32, n: u32, which: *const GUID, _: u32) -> Result<()> {
        let which = if n == 0 { &[] } else { unsafe { std::slice::from_raw_parts(which, n as usize) } };
        self.0.scope_wanted.set(which.contains(&GUID_PROP_INPUTSCOPE));
        Ok(())
    }
    fn RequestAttrsTransitioningAtPosition(&self, _: i32, _: u32, _: *const GUID, _: u32) -> Result<()> {
        Ok(())
    }
    fn FindNextAttrTransition(
        &self, _: i32, _: i32, _: u32, _: *const GUID, _: u32, _: *mut i32, _: *mut BOOL, _: *mut i32,
    ) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn RetrieveRequestedAttrs(&self, room: u32, out: *mut TS_ATTRVAL, fetched: *mut u32) -> Result<()> {
        let value = self.0.input_scope().filter(|_| self.0.scope_wanted.take() && room > 0);
        unsafe {
            *fetched = value.is_some() as u32;
            if let Some(scope) = value {
                out.write(TS_ATTRVAL { idAttr: GUID_PROP_INPUTSCOPE, dwOverlapId: 0, varValue: scope });
            }
        }
        Ok(())
    }
    fn GetEndACP(&self) -> Result<i32> {
        self.0.need(TS_LF_READ)?;
        Ok(self.0.len())
    }
    fn GetActiveView(&self) -> Result<u32> {
        Ok(1)
    }
    fn GetACPFromPoint(&self, _: u32, _: *const POINT, _: u32) -> Result<i32> {
        Err(E_NOTIMPL.into())
    }
    fn GetTextExt(&self, _: u32, a: i32, b: i32, rc: *mut RECT, clipped: *mut BOOL) -> Result<()> {
        self.0.need(TS_LF_READ)?;
        let q = &self.0.quirks;
        if q.no_layout_ever.get() || q.layout_pending.get() {
            return Err(TS_E_NOLAYOUT.into());
        }
        let (x, y) = self.0.origin.get();
        let height = if q.flat_rect.get() { 0 } else { LINE_HEIGHT };
        unsafe {
            *rc = RECT { left: x + a * CHAR_WIDTH, top: y, right: x + b * CHAR_WIDTH, bottom: y + height };
            *clipped = FALSE;
        }
        Ok(())
    }
    fn GetScreenExt(&self, _: u32) -> Result<RECT> {
        let (x, y) = self.0.origin.get();
        Ok(RECT { left: x, top: y, right: x + 800, bottom: y + 600 })
    }
    fn GetWnd(&self, _: u32) -> Result<HWND> {
        Ok(self.0.hwnd.get())
    }
}

type Payload = Box<dyn std::any::Any + Send>;

/// Runs a check that the framework has asked for. If it fails, it must not unwind through the
/// framework (that would end the whole test program): the failure waits in `failed`.
pub fn checked(failed: &Cell<Option<Payload>>, check: impl FnOnce()) {
    if let Err(e) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(check)) {
        failed.set(Some(e));
    }
}
/// Back in the test: fail now if a check has failed.
pub fn report(failed: &Cell<Option<Payload>>) {
    if let Some(e) = failed.take() {
        std::panic::resume_unwind(e);
    }
}

struct Job {
    work: Box<dyn Fn(u32)>,
    failed: Rc<Cell<Option<Payload>>>,
}
#[implement(ITfEditSession, Agile = false)]
struct Session(OneThread<Job>);
impl ITfEditSession_Impl for Session_Impl {
    fn DoEditSession(&self, ec: u32) -> Result<()> {
        let job = &self.0.0;
        checked(&job.failed, || (job.work)(ec));
        Ok(())
    }
}
/// An edit session of the application's own.
pub fn edit(context: &ITfContext, client: u32, f: impl Fn(u32) + 'static) {
    let failed = Rc::new(Cell::new(None));
    let session: ITfEditSession = Session(OneThread(Job { work: Box::new(f), failed: failed.clone() })).into();
    unsafe { context.RequestEditSession(client, &session, TF_ES_SYNC | TF_ES_READWRITE) }.unwrap().ok().unwrap();
    report(&failed);
}
