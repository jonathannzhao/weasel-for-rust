// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The candidate window as part of the text services framework: applications that draw the
//! candidates themselves (games, some terminals) get the list through this object, all
//! others get our window. Port of `CandidateList.cpp`.
use crate::key::sym;
use crate::service::Service;
use crate::sta::{Alive, Sta, guard};
use crate::ui::{CandidateUi, UiEvent};
use std::cell::{Cell, RefCell};
use std::rc::Weak;
use weasel_ipc::{Context, INLINE_PREEDIT_CAPABLE, KeyEvent, Request, Status};
use windows::Win32::Foundation::*;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetFocus, VK_SELECT};
use windows::Win32::UI::TextServices::*;
use windows::core::*;

/// Kind of element, the original's value; it is not registered anywhere, so sharing it with
/// the official Weasel does no harm.
const ELEMENT_KIND: GUID = GUID::from_u128(0x36c3c795_7159_45aa_ab12_30229a51dbd3);

pub struct Candidates {
    ui: RefCell<Box<dyn CandidateUi>>,
    started: Cell<bool>,
    /// The framework's number for our element, if it knows about it.
    element: Cell<Option<u32>>,
    /// False if the application shows the candidates itself.
    ours: Cell<bool>,
    warmed_up: Cell<bool>,
    /// The document the window was opened for.
    home: RefCell<Option<ITfContext>>,
    pending: RefCell<Option<(Context, Status)>>,
    placed: Cell<bool>,
    sent_position: Cell<Option<RECT>>,
    position_tested: Cell<bool>,
    /// Orders that came in while the window was busy with another one.
    hide_later: Cell<bool>,
    destroy_later: Cell<Option<bool>>,
    events: RefCell<Vec<UiEvent>>,
}

impl Candidates {
    pub fn new(ui: Box<dyn CandidateUi>) -> Candidates {
        Candidates {
            ui: RefCell::new(ui),
            started: Cell::new(false),
            element: Cell::new(None),
            ours: Cell::new(true),
            warmed_up: Cell::new(false),
            home: RefCell::default(),
            pending: RefCell::default(),
            placed: Cell::new(false),
            sent_position: Cell::new(None),
            position_tested: Cell::new(false),
            hide_later: Cell::new(false),
            destroy_later: Cell::new(None),
            events: RefCell::default(),
        }
    }

    /// Creating, moving or destroying a window can call into the application, and that back
    /// into us. Such an inner call finds the window taken and leaves a note at most.
    fn with<R>(&self, f: impl FnOnce(&mut dyn CandidateUi) -> R) -> Option<R> {
        let mut ui = self.ui.try_borrow_mut().ok()?;
        let r = f(&mut **ui);
        if self.hide_later.take() {
            ui.hide();
        }
        if let Some(full) = self.destroy_later.take() {
            ui.destroy(full);
        }
        Some(r)
    }
    fn look<R>(&self, f: impl FnOnce(&dyn CandidateUi) -> R) -> Option<R> {
        self.ui.try_borrow().ok().map(|ui| f(&**ui))
    }

    pub fn is_started(&self) -> bool {
        self.started.get()
    }
    pub fn is_ours_to_show(&self) -> bool {
        self.ours.get()
    }
    pub fn is_reposition(&self) -> bool {
        self.look(|ui| ui.is_reposition()).unwrap_or(false)
    }
    pub fn document(&self) -> Option<ITfDocumentMgr> {
        let home = self.home.borrow().clone();
        home.and_then(|c| unsafe { c.GetDocumentMgr().ok() })
    }

    pub fn hide(&self) {
        if self.with(|ui| ui.hide()).is_none() {
            self.hide_later.set(true);
        }
    }
    /// The user came back to the document the candidates belong to.
    pub fn show_again(&self) {
        if self.started.get() && self.ours.get() {
            self.with(|ui| ui.show());
        }
    }
    pub fn destroy(&self, full: bool) {
        if full {
            self.warmed_up.set(false);
            drop(self.home.take());
        }
        self.pending.take();
        let done = self.with(|ui| {
            ui.hide();
            ui.destroy(full);
        });
        if done.is_none() {
            self.destroy_later.set(Some(full || self.destroy_later.get() == Some(true)));
        }
    }

    pub fn set_pending(&self, context: Context, status: Status) {
        *self.pending.borrow_mut() = Some((context, status));
    }
    pub fn has_pending(&self) -> bool {
        self.pending.borrow().is_some()
    }

    /// True for the first position ever reported if it has no height.
    pub fn first_flat_rect(&self, rc: &RECT) -> bool {
        !self.position_tested.replace(true) && rc.top == rc.bottom
    }
    /// Returns whether the server has to be told.
    pub fn note_position(&self, rc: RECT) -> bool {
        self.sent_position.replace(Some(rc)) != Some(rc)
    }
    /// Another program may have told the server its own position by now.
    pub fn forget_position(&self) {
        self.sent_position.set(None);
        self.placed.set(false);
    }
    pub fn is_placed(&self) -> bool {
        self.placed.get()
    }
    pub fn move_to(&self, rc: RECT) {
        self.placed.set(true);
        self.with(|ui| ui.update_input_position(rc));
    }
}

impl Service {
    /// Port of `CCandidateList::StartUI`.
    pub(crate) fn start_ui(&self) {
        let c = &self.candidates;
        if c.started.get() {
            return;
        }
        let Some(tm) = self.thread_mgr() else { return };
        let element: ITfIntegratableCandidateListUIElement =
            Element { service: Sta::new(self.me.clone()), _alive: Alive::new() }.into();
        // Asked anew for every word: a program may stop drawing the candidates itself.
        let mut show = TRUE;
        let mut id = 0;
        let begun = tm.cast::<ITfUIElementMgr>().and_then(|m| unsafe {
            m.BeginUIElement(&element.cast::<ITfUIElement>()?, &mut show, &mut id)
        });
        // If the framework does not want to know, the user still wants to see candidates.
        c.element.set(begun.is_ok().then_some(id));
        c.ours.set(begun.is_err() || show.as_bool());
        c.started.set(true);
        if !c.ours.get() {
            return;
        }
        let parent = self.active_window();
        let style = self.style.borrow().clone();
        let me = self.me.clone();
        c.with(|ui| {
            *ui.style_mut() = style;
            ui.set_callback(Some(Box::new(move |e| {
                if let Some(s) = me.upgrade() {
                    s.queue_ui_event(e);
                }
            })));
            if ui.create(parent) && !c.warmed_up.replace(true) {
                // have the drawing resources ready before the first real frame
                ui.refresh();
                ui.hide();
            }
        });
    }

    /// Port of `CCandidateList::EndUI`.
    pub(crate) fn end_ui(&self) {
        let c = &self.candidates;
        if !c.started.replace(false) {
            return;
        }
        if let (Some(id), Some(tm)) = (c.element.take(), self.thread_mgr())
            && let Ok(m) = tm.cast::<ITfUIElementMgr>()
        {
            let _ = unsafe { m.EndUIElement(id) };
        }
        c.destroy(false);
    }

    /// Port of `CCandidateList::UpdateUI`.
    pub(crate) fn update_ui(&self, context: &Context, status: &Status) {
        let c = &self.candidates;
        c.with(|ui| {
            let style = ui.style_mut();
            if style.inline_preedit {
                style.client_caps |= INLINE_PREEDIT_CAPABLE;
            } else {
                style.client_caps &= !INLINE_PREEDIT_CAPABLE;
            }
            ui.update(context, status);
        });
        if let (Some(id), Some(tm)) = (c.element.get(), self.thread_mgr())
            && let Ok(m) = tm.cast::<ITfUIElementMgr>()
        {
            // the application reads the new list from `Element` during this call
            let _ = unsafe { m.UpdateUIElement(id) };
        }
        if status.composing && c.ours.get() && c.started.get() {
            c.with(|ui| ui.show());
        } else {
            c.hide();
        }
    }

    pub(crate) fn flush_ui(&self) {
        let pending = self.candidates.pending.take();
        if let Some((context, status)) = pending {
            self.update_ui(&context, &status);
        }
    }

    /// The window that owns the candidate window; in immersive programs it stays invisible
    /// unless this is the active view. Port of `_GetActiveWnd`.
    fn active_window(&self) -> HWND {
        let context = self.focused_document().and_then(|d| unsafe { d.GetTop().ok() });
        let window = context.as_ref().and_then(|c| unsafe { c.GetActiveView().ok()?.GetWnd().ok() });
        drop(self.candidates.home.replace(context));
        match window {
            Some(w) if !w.is_invalid() => w,
            _ => unsafe { GetFocus() },
        }
    }

    // ---- mouse --------------------------------------------------------------------------

    /// Called from inside the candidate window's own message handler. Acting on it could
    /// destroy that window, so it has to wait until the handler is done.
    fn queue_ui_event(&self, e: UiEvent) {
        {
            let mut events = self.candidates.events.borrow_mut();
            match events.last_mut() {
                Some(last) if last.hover.is_some() && e.hover.is_some() => *last = e,
                _ => events.push(e),
            }
        }
        self.post_work();
    }

    pub(crate) fn handle_ui_events(&self) {
        for e in self.candidates.events.take() {
            if let Some(i) = e.select {
                self.select_candidate(i);
            } else if let Some(i) = e.hover {
                if self.candidates.highlighted() != i {
                    self.ask_and_receive(Request::HighlightCandidateOnCurrentPage(i as u32));
                }
            } else if let Some(down) = e.scroll_next {
                self.scroll(down);
            } else if let Some(next) = e.next_page {
                self.ask_and_receive(Request::ChangePage { backward: !next });
            }
        }
    }

    fn ask_and_receive(&self, request: Request) -> bool {
        let answered = match self.ask(request) {
            Some(r) if r.status.is_some() => {
                self.receive(r);
                true
            }
            _ => false,
        };
        let context = self.edit_context.borrow().clone();
        self.update_composition(context.as_ref());
        answered
    }

    fn select_candidate(&self, i: usize) {
        if !self.ask_and_receive(Request::SelectCandidateOnCurrentPage(i as u32)) {
            // The original's server does not answer with the result; pressing a key that means
            // nothing to the engine fetches it.
            self.env.press_keys(&[(VK_SELECT, false), (VK_SELECT, true)]);
        }
    }

    fn scroll(&self, down: bool) {
        if self.style.borrow().paging_on_scroll {
            self.ask_and_receive(Request::ChangePage { backward: !down });
            return;
        }
        let up_side_down = self.candidates.is_reposition();
        let step = if down != up_side_down { 1 } else { -1 };
        let index = self.candidates.highlighted() as i64 + step;
        if (0..self.candidates.count() as i64).contains(&index) {
            self.ask_and_receive(Request::HighlightCandidateOnCurrentPage(index as u32));
        } else {
            let keycode = if index < 0 { sym::UP } else { sym::DOWN };
            self.ask_and_receive(Request::ProcessKeyEvent(KeyEvent { keycode, mask: 0 }));
        }
    }
}

impl Candidates {
    fn highlighted(&self) -> usize {
        self.look(|ui| ui.ctx().cinfo.highlighted.max(0) as usize).unwrap_or(0)
    }
    fn count(&self) -> usize {
        self.look(|ui| ui.ctx().cinfo.candies.len()).unwrap_or(0)
    }
}

/// The object applications and the framework see.
#[implement(ITfIntegratableCandidateListUIElement, ITfCandidateListUIElementBehavior, Agile = false)]
struct Element {
    service: Sta<Weak<Service>>,
    _alive: Alive,
}
impl Element_Impl {
    fn with<R>(&self, f: impl FnOnce(&Service) -> Result<R>) -> Result<R> {
        guard(|| f(&*self.service.get()?.upgrade().ok_or(Error::from(E_FAIL))?))
    }
}

impl ITfUIElement_Impl for Element_Impl {
    fn GetDescription(&self) -> Result<BSTR> {
        Ok(BSTR::from("Candidate List"))
    }
    fn GetGUID(&self) -> Result<GUID> {
        Ok(ELEMENT_KIND)
    }
    fn Show(&self, show: BOOL) -> Result<()> {
        self.with(|s| {
            if show.as_bool() {
                s.candidates.with(|ui| ui.show());
            } else {
                s.candidates.hide();
            }
            Ok(())
        })
    }
    fn IsShown(&self) -> Result<BOOL> {
        self.with(|s| Ok(s.candidates.look(|ui| ui.is_shown()).unwrap_or(false).into()))
    }
}
impl ITfCandidateListUIElement_Impl for Element_Impl {
    fn GetUpdatedFlags(&self) -> Result<u32> {
        Ok(TF_CLUIE_DOCUMENTMGR | TF_CLUIE_COUNT | TF_CLUIE_SELECTION | TF_CLUIE_STRING | TF_CLUIE_CURRENTPAGE)
    }
    fn GetDocumentMgr(&self) -> Result<ITfDocumentMgr> {
        self.with(|s| s.focused_document().ok_or(E_FAIL.into()))
    }
    fn GetCount(&self) -> Result<u32> {
        self.with(|s| Ok(s.candidates.count() as u32))
    }
    fn GetSelection(&self) -> Result<u32> {
        self.with(|s| Ok(s.candidates.highlighted() as u32))
    }
    fn GetString(&self, index: u32) -> Result<BSTR> {
        self.with(|s| {
            let text = s.candidates.look(|ui| ui.ctx().cinfo.candies.get(index as usize).map(|t| t.str.clone()));
            // the original counts the terminating zero as part of the string
            text.flatten().map(|t| BSTR::from_wide(&t)).ok_or(E_INVALIDARG.into())
        })
    }
    fn GetPageIndex(&self, index: *mut u32, size: u32, count: *mut u32) -> Result<()> {
        // To the framework there is always one page; the engine turns pages by itself.
        if count.is_null() {
            return Err(E_INVALIDARG.into());
        }
        unsafe {
            *count = 1;
            if !index.is_null() {
                if size < 1 {
                    return Err(E_INVALIDARG.into());
                }
                *index = 0;
            }
        }
        Ok(())
    }
    fn SetPageIndex(&self, index: *const u32, _: u32) -> Result<()> {
        if index.is_null() { Err(E_INVALIDARG.into()) } else { Ok(()) }
    }
    fn GetCurrentPage(&self) -> Result<u32> {
        Ok(0)
    }
}
impl ITfCandidateListUIElementBehavior_Impl for Element_Impl {
    /// Moves the highlight here only; the engine is not told, as in the original.
    fn SetSelection(&self, index: u32) -> Result<()> {
        self.with(|s| {
            let status = s.status.borrow().clone();
            s.candidates.with(|ui| {
                let mut context = ui.ctx().clone();
                context.cinfo.highlighted = index as i32;
                ui.update(&context, &status);
            });
            Ok(())
        })
    }
    fn Finalize(&self) -> Result<()> {
        self.with(|s| {
            s.candidates.destroy(false);
            Ok(())
        })
    }
    fn Abort(&self) -> Result<()> {
        self.with(|s| {
            s.abort_composition(true);
            Ok(())
        })
    }
}
impl ITfIntegratableCandidateListUIElement_Impl for Element_Impl {
    fn SetIntegrationStyle(&self, _: &GUID) -> Result<()> {
        Ok(())
    }
    fn GetSelectionStyle(&self) -> Result<TfIntegratableCandidateListSelectionStyle> {
        Ok(STYLE_ACTIVE_SELECTION)
    }
    fn OnKeyDown(&self, _: WPARAM, _: LPARAM) -> Result<BOOL> {
        Ok(TRUE)
    }
    fn ShowCandidateNumbers(&self) -> Result<BOOL> {
        Ok(TRUE)
    }
    fn FinalizeExactCompositionString(&self) -> Result<()> {
        let _ = self.with(|s| {
            s.abort_composition(false);
            Ok(())
        });
        Err(E_NOTIMPL.into())
    }
}
