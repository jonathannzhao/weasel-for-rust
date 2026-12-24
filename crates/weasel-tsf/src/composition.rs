// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Carrying out in the document what the engine decided.
//! Port of `Composition.cpp`, `EditSession.cpp`, `TextEditSink.cpp`, `DisplayAttribute.cpp`.
//!
//! The original requests a new edit session for every step from inside the first one. The
//! framework runs such nested requests at once with the same cookie, so here one session does
//! all the steps. That also works in programs that postpone edit sessions, where the original
//! loses the committed text because the composition it wants to fill does not exist yet.
use crate::service::Service;
use crate::sta::{Alive, Sta, guard};
use std::cell::Cell;
use std::mem::ManuallyDrop;
use std::rc::{Rc, Weak};
use weasel_ipc::{Request, Text, TextAttributeType};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::TextServices::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

/// Our composition and the document it is in, which need not be the focused one.
#[derive(Clone)]
pub struct Composition {
    id: u32,
    inner: ITfComposition,
    context: ITfContext,
}

/// How long to wait for the application to lay out its text before showing the candidates
/// at the last known place.
const LAYOUT_PATIENCE_MS: u32 = 30;

type Work = Box<dyn FnOnce(&Rc<Service>, u32)>;

#[implement(ITfEditSession, Agile = false)]
struct EditSession {
    job: Sta<(Weak<Service>, Cell<Option<Work>>)>,
    _alive: Alive,
}
impl ITfEditSession_Impl for EditSession_Impl {
    fn DoEditSession(&self, ec: u32) -> Result<()> {
        guard(|| {
            let (service, work) = self.job.get()?;
            if let (Some(s), Some(work)) = (service.upgrade(), work.take()) {
                work(&s, ec);
            }
            Ok(())
        })
    }
}

/// Each composition gets its own sink, so a late farewell from an old one is never taken for
/// the end of the current one.
#[implement(ITfCompositionSink, Agile = false)]
struct CompositionSink {
    service: Sta<Weak<Service>>,
    id: u32,
    _alive: Alive,
}
impl ITfCompositionSink_Impl for CompositionSink_Impl {
    fn OnCompositionTerminated(&self, _: u32, _: Ref<ITfComposition>) -> Result<()> {
        guard(|| {
            if let Some(s) = self.service.get()?.upgrade() {
                s.on_terminated(self.id);
            }
            Ok(())
        })
    }
}

impl Service {
    /// Asks for access to a document. `Ok(true)`: granted later.
    pub(crate) fn request_edit(
        &self,
        context: &ITfContext,
        flags: TF_CONTEXT_EDIT_CONTEXT_FLAGS,
        work: impl FnOnce(&Rc<Service>, u32) + 'static,
    ) -> Result<bool> {
        let job = Sta::new((self.me.clone(), Cell::new(Some(Box::new(work) as Work))));
        let session: ITfEditSession = EditSession { job, _alive: Alive::new() }.into();
        let hr = unsafe { context.RequestEditSession(self.tid.get(), &session, flags)? };
        if hr == TF_S_ASYNC { Ok(true) } else { hr.ok().map(|_| false) }
    }

    pub(crate) fn has_composition(&self) -> bool {
        self.composition.borrow().is_some()
    }

    /// Port of `_UpdateComposition`: brings the document in line with the engine.
    pub(crate) fn update_composition(&self, context: Option<&ITfContext>) {
        self.update_language_bar();
        let Some(context) = context else { return };
        drop(self.edit_context.replace(Some(context.clone())));
        let composing = self.status.borrow().composing;
        let leftovers = !composing && (self.has_composition() || self.candidates.is_started());
        if !self.link.has_answer() && !leftovers {
            return; // the server was not asked, or there is none
        }
        if !composing && !leftovers && !self.link.has_commit() {
            // Nothing to do in the document, as for every key typed in ASCII mode: do not
            // bother the application with an edit session.
            self.link.take_answer();
            self.committed.set(false);
            return;
        }
        let doc = context.clone();
        let asked = self.request_edit(context, TF_ES_ASYNCDONTCARE | TF_ES_READWRITE, move |s, ec| {
            s.edit_waiting.set(false);
            s.carry_out(&doc, ec);
        });
        self.edit_waiting.set(matches!(asked, Ok(true)));
    }

    /// Port of `WeaselTSF::DoEditSession`.
    fn carry_out(&self, context: &ITfContext, ec: u32) {
        let answer = self.link.take_answer();
        let composing = self.status.borrow().composing;
        self.leave_other_document(context);
        if !answer.commit.is_empty() {
            // A commit and a new preedit can arrive together (auto-commit): finish the old
            // composition here, the new one starts below. The candidate window stays.
            self.commit(context, ec, &answer.commit);
        }
        if answer.fresh {
            self.committed.set(!answer.commit.is_empty());
        }
        if !composing {
            self.end_ui();
            self.end_composition(ec, true); // unless the commit has ended it already
        } else if !self.has_composition() {
            self.start_ui();
            let _ = self.start_composition(context, ec);
        }
        if composing && answer.fresh && answer.inline_preedit {
            let _ = self.show_preedit(ec, &answer.context.preedit);
        }
        let status = self.status.borrow().clone();
        if !composing {
            self.update_ui(&answer.context, &status);
        } else if answer.fresh {
            // Candidates wait for the position of the text, so that they do not flash up at
            // the previous place first.
            self.candidates.set_pending(answer.context, status);
            if self.has_composition() { self.place(context, ec) } else { self.flush_ui() }
        }
    }

    // ---- text ---------------------------------------------------------------------------

    fn commit(&self, context: &ITfContext, ec: u32, text: &[u16]) {
        if !self.has_composition() {
            let _ = self.start_composition(context, ec);
        }
        let inserted = self.current().ok_or(Error::from(E_FAIL)).and_then(|c| unsafe {
            let range = c.inner.GetRange()?;
            range.SetText(ec, 0, text)?;
            // the insertion point goes just past the inserted text
            range.Collapse(ec, TF_ANCHOR_END)?;
            let _ = set_selection(&c.context, ec, &range);
            Ok(())
        });
        self.end_composition(ec, false);
        if inserted.is_err() {
            // The application accepts no composition. The text must not be lost for that.
            let _ = insert_at_selection(context, ec, text);
        }
    }

    fn start_composition(&self, context: &ITfContext, ec: u32) -> Result<()> {
        let id = self.next_composition.get();
        self.next_composition.set(id.wrapping_add(1));
        let sink: ITfCompositionSink =
            CompositionSink { service: Sta::new(self.me.clone()), id, _alive: Alive::new() }.into();
        unsafe {
            let at: ITfInsertAtSelection = context.cast()?;
            let range = at.InsertTextAtSelection(ec, TF_IAS_QUERYONLY, &[])?;
            // fails if the application refuses
            let inner = context.cast::<ITfContextComposition>()?.StartComposition(ec, &range, &sink)?;
            drop(self.composition.replace(Some(Composition { id, inner, context: context.clone() })));
            range.Collapse(ec, TF_ANCHOR_END)?;
            set_selection(context, ec, &range)?;
        }
        self.candidates.forget_position();
        Ok(())
    }

    fn show_preedit(&self, ec: u32, preedit: &Text) -> Result<()> {
        let Some(c) = self.current() else { return Err(E_FAIL.into()) };
        let caret = preedit
            .attributes
            .iter()
            .find(|a| a.ty == TextAttributeType::Highlighted)
            .map_or(-1, |a| a.range.cursor);
        unsafe {
            let range = c.inner.GetRange()?;
            range.SetText(ec, 0, &preedit.str)?;
            if let Some(atom) = self.attribute.get()
                && let Ok(property) = c.context.GetProperty(&GUID_PROP_ATTRIBUTE)
            {
                let _ = property.SetValue(ec, &range, &VARIANT::from(atom as i32));
            }
            if caret < 0 {
                range.Collapse(ec, TF_ANCHOR_END)?;
            } else {
                range.Collapse(ec, TF_ANCHOR_START)?;
                let mut moved = 0;
                range.ShiftStart(ec, caret, &mut moved, std::ptr::null())?;
                // ShiftStart drags the end along only in theory; make sure it is a caret
                range.Collapse(ec, TF_ANCHOR_START)?;
            }
            set_selection(&c.context, ec, &range)
        }
    }

    // ---- ending -------------------------------------------------------------------------

    fn current(&self) -> Option<Composition> {
        self.composition.borrow().clone()
    }

    /// Ends the composition within the current edit session of its own document.
    fn end_composition(&self, ec: u32, clear: bool) {
        // Forget it first: the application may report the end while we are ending it, and
        // that must not look like an interruption from outside.
        if let Some(c) = self.composition.take() {
            finish(&c, ec, clear);
        }
    }

    /// Ends the composition in an edit session of its own. Port of `_EndComposition`.
    pub(crate) fn end_composition_later(&self, clear: bool) {
        let Some(c) = self.composition.take() else { return };
        let context = c.context.clone();
        let _ = self.request_edit(&context, TF_ES_ASYNCDONTCARE | TF_ES_READWRITE, move |_, ec| finish(&c, ec, clear));
    }

    /// The user went to another document of the same thread and types on. The old composition
    /// cannot be reached with the new document's cookie, so close it over there. The engine
    /// goes on composing at the new place, as it does when the application interrupts us.
    fn leave_other_document(&self, context: &ITfContext) {
        if self.current().is_some_and(|c| c.context != *context) {
            self.end_composition_later(true);
        }
    }

    /// The application ended a composition. Port of `OnCompositionTerminated`.
    fn on_terminated(&self, id: u32) {
        if self.current().is_none_or(|c| c.id != id) {
            return; // one we just closed ourselves
        }
        // Programs like to end the empty composition we use when the preedit is not shown
        // inline. The engine keeps its state and the next key starts a new composition.
        drop(self.composition.take());
        if !self.status.borrow().composing {
            self.abort_composition(true);
        }
    }

    /// Port of `_AbortComposition`.
    pub(crate) fn abort_composition(&self, clear: bool) {
        if let Some(r) = self.ask(Request::ClearComposition) {
            self.receive_state(r);
        }
        self.status.borrow_mut().composing = false;
        self.link.take_answer();
        self.end_ui();
        self.end_composition_later(clear);
        self.committed.set(true);
        self.candidates.destroy(false);
    }

    /// If the caret left the composition, stop composing. Port of `OnEndEdit`.
    pub(crate) fn on_end_edit(&self, context: &ITfContext, ec: u32, record: &ITfEditRecord) {
        let Some(c) = self.current() else { return };
        // An edit in another document says nothing about our composition.
        if c.context != *context || !unsafe { record.GetSelectionStatus() }.is_ok_and(|b| b.as_bool()) {
            return;
        }
        let Ok(selection) = get_selection(context, ec) else { return };
        let Ok(range) = (unsafe { c.inner.GetRange() }) else { return };
        let covered = unsafe {
            range.CompareStart(ec, &selection, TF_ANCHOR_START).is_ok_and(|r| r <= 0)
                && range.CompareEnd(ec, &selection, TF_ANCHOR_END).is_ok_and(|r| r >= 0)
        };
        if !covered {
            self.end_ui();
            self.end_composition_later(true);
        }
    }

    // ---- position -----------------------------------------------------------------------

    pub(crate) fn on_layout_change(&self, context: &ITfContext) {
        if !self.has_composition() || !self.is_watched(context) {
            return;
        }
        let doc = context.clone();
        let _ = self.request_edit(context, TF_ES_ASYNCDONTCARE | TF_ES_READ, move |s, ec| {
            if let Some(rc) = s.text_rect(&doc, ec) {
                s.set_position(rc);
            }
        });
    }

    /// Puts the candidate window next to the text and shows what is pending.
    fn place(&self, context: &ITfContext, ec: u32) {
        if let Some(rc) = self.text_rect(context, ec) {
            self.set_position(rc);
        }
        if !self.candidates.has_pending() {
            return;
        }
        if !self.candidates.is_ours_to_show() {
            // the application draws the candidates and knows where its text is
            self.flush_ui();
            return;
        }
        // Most programs cannot tell the position before they have handled the new text. Ask
        // again when the lock is gone; after that `on_layout_change` or the timer takes over.
        let doc = context.clone();
        let later = self.request_edit(context, TF_ES_ASYNC | TF_ES_READ, move |s, ec| {
            if s.candidates.has_pending()
                && let Some(rc) = s.text_rect(&doc, ec)
            {
                s.set_position(rc);
            }
            s.show_soon();
        });
        if later.is_err() {
            self.show_soon();
        }
    }

    fn show_soon(&self) {
        if self.candidates.has_pending() && !self.start_timer(LAYOUT_PATIENCE_MS) {
            self.show_anyway();
        }
    }

    /// The application never told where its text is. The original keeps the candidates hidden
    /// for good in that case; showing them near the caret is more useful.
    pub(crate) fn show_anyway(&self) {
        if !self.candidates.has_pending() {
            return;
        }
        if !self.candidates.is_placed()
            && let Some(rc) = self.fallback_rect()
        {
            self.candidates.move_to(rc);
        }
        self.flush_ui();
    }

    /// Port of `CGetTextExtentEditSession`: the start of the composition on the screen.
    fn text_rect(&self, context: &ITfContext, ec: u32) -> Option<RECT> {
        let selection = get_selection(context, ec).ok()?;
        let range = match self.current().map(|c| unsafe { c.inner.GetRange() }) {
            Some(Ok(range)) => {
                let _ = unsafe { range.Collapse(ec, TF_ANCHOR_START) };
                range
            }
            _ => selection,
        };
        let mut rc = RECT::default();
        let mut clipped = BOOL::default();
        unsafe {
            let view = context.GetActiveView().ok()?;
            view.GetTextExt(ec, &range, &mut rc, &mut clipped).ok()?;
        }
        if rc.left == 0 && rc.top == 0 {
            return None;
        }
        if self.style.borrow().enhanced_position {
            keep_near_window(&mut rc);
        }
        Some(rc)
    }

    /// Port of `_SetCompositionPosition`.
    fn set_position(&self, rc: RECT) {
        if self.candidates.first_flat_rect(&rc) {
            // The IMM32 emulation answers like this for an empty composition. Not a place yet.
            return;
        }
        if self.candidates.note_position(rc) {
            let r = weasel_ipc::Rect { left: rc.left, top: rc.top, right: rc.right, bottom: rc.bottom };
            self.ask(Request::UpdateInputPosition(r));
        }
        self.candidates.move_to(rc);
        self.flush_ui();
    }

    fn fallback_rect(&self) -> Option<RECT> {
        unsafe {
            let mut info = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() };
            if GetGUIThreadInfo(GetCurrentThreadId(), &mut info).is_ok() && !info.hwndCaret.is_invalid() {
                let rc = info.rcCaret;
                let mut p = POINT { x: rc.left, y: rc.top };
                if ClientToScreen(info.hwndCaret, &mut p).as_bool() {
                    return Some(RECT {
                        left: p.x,
                        top: p.y,
                        right: p.x + rc.right - rc.left,
                        bottom: p.y + rc.bottom - rc.top,
                    });
                }
            }
            let context = self.edit_context.borrow().clone()?;
            let rc = context.GetActiveView().ok()?.GetScreenExt().ok()?;
            Some(RECT { left: rc.left, top: rc.bottom, right: rc.left, bottom: rc.bottom })
        }
    }
}

/// Port of `CEndCompositionEditSession`.
fn finish(c: &Composition, ec: u32, clear: bool) {
    unsafe {
        if let Ok(range) = c.inner.GetRange() {
            if let Ok(property) = c.context.GetProperty(&GUID_PROP_ATTRIBUTE) {
                let _ = property.Clear(ec, &range);
            }
            if clear {
                let _ = range.SetText(ec, 0, &[]);
            }
        }
        let _ = c.inner.EndComposition(ec);
    }
}

fn insert_at_selection(context: &ITfContext, ec: u32, text: &[u16]) -> Result<()> {
    unsafe {
        let at: ITfInsertAtSelection = context.cast()?;
        let range = at.InsertTextAtSelection(ec, INSERT_TEXT_AT_SELECTION_FLAGS(0), text)?;
        range.Collapse(ec, TF_ANCHOR_END)?;
        set_selection(context, ec, &range)
    }
}

fn set_selection(context: &ITfContext, ec: u32, range: &ITfRange) -> Result<()> {
    let mut selection = TF_SELECTION {
        range: ManuallyDrop::new(Some(range.clone())),
        style: TF_SELECTIONSTYLE { ase: TF_AE_NONE, fInterimChar: FALSE },
    };
    unsafe {
        let done = context.SetSelection(ec, std::slice::from_ref(&selection));
        ManuallyDrop::drop(&mut selection.range);
        done
    }
}

pub(crate) fn get_selection(context: &ITfContext, ec: u32) -> Result<ITfRange> {
    let mut selection = [TF_SELECTION::default()];
    let mut fetched = 0;
    unsafe {
        context.GetSelection(ec, TF_DEFAULT_SELECTION, &mut selection, &mut fetched)?;
        ManuallyDrop::take(&mut selection[0].range).filter(|_| fetched == 1).ok_or(TF_E_NOSELECTION.into())
    }
}

/// `style/enhanced_position`: some programs give positions that are not on the screen. If the
/// place is outside the foreground window, measure from the window instead.
fn keep_near_window(rc: &mut RECT) {
    unsafe {
        let mut w = RECT::default();
        if GetWindowRect(GetForegroundWindow(), &mut w).is_err() {
            return;
        }
        if rc.left < w.left || rc.left > w.right || rc.top < w.top || rc.top > w.bottom {
            let mut caret = POINT::default();
            if GetCaretPos(&mut caret).is_err() {
                caret = POINT::default();
            }
            let (dx, dy) = (w.left - rc.left + caret.x, w.top - rc.top + caret.y);
            rc.left += dx;
            rc.right += dx;
            rc.top += dy;
            rc.bottom += dy;
        }
    }
}
