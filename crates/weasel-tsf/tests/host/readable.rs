// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Under Wine a range can be neither copied, moved nor read. There this context gives out ranges
//! of its own for the selection, which read the document the way the framework does. Edit sessions
//! and everything else go to the context of the framework.
use super::store::*;
use std::cell::Cell;
use std::rc::Rc;
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::TextServices::*;
use windows::core::*;
use windows_core::AsImpl;

#[implement(ITfContext, ITfInsertAtSelection, Agile = false)]
pub struct Readable(OneThread<(ITfContext, Rc<Doc>)>);
impl Readable {
    pub fn instead_of(context: ITfContext, doc: Rc<Doc>) -> ITfContext {
        Readable(OneThread((context, doc))).into()
    }
    fn real(&self) -> &ITfContext {
        &self.0.0.0
    }
    fn doc(&self) -> &Rc<Doc> {
        &self.0.0.1
    }
}
impl ITfContext_Impl for Readable_Impl {
    fn RequestEditSession(&self, tid: u32, s: Ref<ITfEditSession>, flags: TF_CONTEXT_EDIT_CONTEXT_FLAGS) -> Result<HRESULT> {
        unsafe { self.real().RequestEditSession(tid, s.ok()?, flags) }
    }
    fn InWriteSession(&self, tid: u32) -> Result<BOOL> {
        unsafe { self.real().InWriteSession(tid) }
    }
    fn GetSelection(&self, _: u32, _: u32, count: u32, out: *mut TF_SELECTION, fetched: *mut u32) -> Result<()> {
        self.doc().need(TS_LF_READ)?;
        assert_eq!(count, 1);
        let range: ITfRange = TextRange(OneThread((self.doc().clone(), Cell::new(self.doc().sel.get())))).into();
        unsafe {
            (*out).range = std::mem::ManuallyDrop::new(Some(range));
            *fetched = 1;
        }
        Ok(())
    }
    fn SetSelection(&self, ec: u32, count: u32, s: *const TF_SELECTION) -> Result<()> {
        unsafe { self.real().SetSelection(ec, std::slice::from_raw_parts(s, count as usize)) }
    }
    fn GetStart(&self, ec: u32) -> Result<ITfRange> {
        unsafe { self.real().GetStart(ec) }
    }
    fn GetEnd(&self, ec: u32) -> Result<ITfRange> {
        unsafe { self.real().GetEnd(ec) }
    }
    fn GetActiveView(&self) -> Result<ITfContextView> {
        unsafe { self.real().GetActiveView() }
    }
    fn EnumViews(&self) -> Result<IEnumTfContextViews> {
        unsafe { self.real().EnumViews() }
    }
    fn GetStatus(&self) -> Result<TS_STATUS> {
        unsafe { self.real().GetStatus() }
    }
    fn GetProperty(&self, which: *const GUID) -> Result<ITfProperty> {
        unsafe { self.real().GetProperty(which) }
    }
    fn GetAppProperty(&self, which: *const GUID) -> Result<ITfReadOnlyProperty> {
        assert_eq!(unsafe { *which }, GUID_PROP_INPUTSCOPE);
        Ok(ScopeOf(OneThread(self.doc().clone())).into())
    }
    fn TrackProperties(&self, _: *const *const GUID, _: u32, _: *const *const GUID, _: u32) -> Result<ITfReadOnlyProperty> {
        Err(E_NOTIMPL.into())
    }
    fn EnumProperties(&self) -> Result<IEnumTfProperties> {
        unsafe { self.real().EnumProperties() }
    }
    fn GetDocumentMgr(&self) -> Result<ITfDocumentMgr> {
        unsafe { self.real().GetDocumentMgr() }
    }
    fn CreateRangeBackup(&self, _: u32, _: Ref<ITfRange>) -> Result<ITfRangeBackup> {
        Err(E_NOTIMPL.into())
    }
}
impl ITfInsertAtSelection_Impl for Readable_Impl {
    fn InsertTextAtSelection(
        &self, ec: u32, flags: INSERT_TEXT_AT_SELECTION_FLAGS, text: &PCWSTR, n: i32,
    ) -> Result<ITfRange> {
        let text = if n > 0 { unsafe { std::slice::from_raw_parts(text.0, n as usize) } } else { &[] };
        unsafe { self.real().cast::<ITfInsertAtSelection>()?.InsertTextAtSelection(ec, flags, text) }
    }
    fn InsertEmbeddedAtSelection(&self, _: u32, _: u32, _: Ref<IDataObject>) -> Result<ITfRange> {
        Err(E_NOTIMPL.into())
    }
}

#[implement(ITfReadOnlyProperty, Agile = false)]
struct ScopeOf(OneThread<Rc<Doc>>);
impl ITfReadOnlyProperty_Impl for ScopeOf_Impl {
    fn GetType(&self) -> Result<GUID> {
        Ok(GUID_PROP_INPUTSCOPE)
    }
    fn EnumRanges(&self, _: u32, _: OutRef<IEnumTfRanges>, _: Ref<ITfRange>) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn GetValue(&self, _: u32, at: Ref<ITfRange>) -> Result<VARIANT> {
        self.0.0.need(TS_LF_READ)?;
        at.ok()?;
        Ok(self.0.0.input_scope().unwrap_or_default())
    }
    fn GetContext(&self) -> Result<ITfContext> {
        Err(E_NOTIMPL.into())
    }
}

#[implement(ITfRange, Agile = false)]
struct TextRange(OneThread<Place>);
/// The document, and both ends.
type Place = (Rc<Doc>, Cell<(i32, i32)>);
impl TextRange {
    fn doc(&self) -> &Doc {
        self.0.0.0.need(TS_LF_READ).expect("a lock");
        &self.0.0.0
    }
    fn ends(&self) -> &Cell<(i32, i32)> {
        &self.0.0.1
    }
}
impl ITfRange_Impl for TextRange_Impl {
    fn GetText(&self, _: u32, _: u32, out: PWSTR, room: u32, got: *mut u32) -> Result<()> {
        let (a, b) = self.ends().get();
        let b = b.min(a + room as i32);
        let text = self.doc().read(a, b)?;
        unsafe {
            std::ptr::copy_nonoverlapping(text.as_ptr(), out.0, text.len());
            *got = text.len() as u32;
        }
        self.ends().set((b, self.ends().get().1));
        Ok(())
    }
    fn ShiftStart(&self, _: u32, by: i32, moved: *mut i32, _: *const TF_HALTCOND) -> Result<()> {
        let (a, b) = self.ends().get();
        let to = (a + by).clamp(0, self.doc().text.borrow().len() as i32);
        unsafe { *moved = to - a };
        self.ends().set((to, b.max(to)));
        Ok(())
    }
    fn ShiftEndToRange(&self, _: u32, other: Ref<ITfRange>, anchor: TfAnchor) -> Result<()> {
        self.doc();
        let other: &TextRange = unsafe { other.ok()?.as_impl() };
        let to = if anchor == TF_ANCHOR_START { other.ends().get().0 } else { other.ends().get().1 };
        self.ends().set((self.ends().get().0.min(to), to));
        Ok(())
    }
    fn Collapse(&self, _: u32, anchor: TfAnchor) -> Result<()> {
        let (a, b) = self.ends().get();
        self.ends().set(if anchor == TF_ANCHOR_START { (a, a) } else { (b, b) });
        Ok(())
    }
    fn Clone(&self) -> Result<ITfRange> {
        Ok(TextRange(OneThread((self.0.0.0.clone(), Cell::new(self.ends().get())))).into())
    }
    fn SetText(&self, _: u32, _: u32, _: &PCWSTR, _: i32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn GetFormattedText(&self, _: u32) -> Result<IDataObject> {
        Err(E_NOTIMPL.into())
    }
    fn GetEmbedded(&self, _: u32, _: *const GUID, _: *const GUID) -> Result<IUnknown> {
        Err(E_NOTIMPL.into())
    }
    fn InsertEmbedded(&self, _: u32, _: u32, _: Ref<IDataObject>) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn ShiftEnd(&self, _: u32, _: i32, _: *mut i32, _: *const TF_HALTCOND) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn ShiftStartToRange(&self, _: u32, _: Ref<ITfRange>, _: TfAnchor) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn ShiftStartRegion(&self, _: u32, _: TfShiftDir) -> Result<BOOL> {
        Err(E_NOTIMPL.into())
    }
    fn ShiftEndRegion(&self, _: u32, _: TfShiftDir) -> Result<BOOL> {
        Err(E_NOTIMPL.into())
    }
    fn IsEmpty(&self, _: u32) -> Result<BOOL> {
        Err(E_NOTIMPL.into())
    }
    fn IsEqualStart(&self, _: u32, _: Ref<ITfRange>, _: TfAnchor) -> Result<BOOL> {
        Err(E_NOTIMPL.into())
    }
    fn IsEqualEnd(&self, _: u32, _: Ref<ITfRange>, _: TfAnchor) -> Result<BOOL> {
        Err(E_NOTIMPL.into())
    }
    fn CompareStart(&self, _: u32, _: Ref<ITfRange>, _: TfAnchor) -> Result<i32> {
        Err(E_NOTIMPL.into())
    }
    fn CompareEnd(&self, _: u32, _: Ref<ITfRange>, _: TfAnchor) -> Result<i32> {
        Err(E_NOTIMPL.into())
    }
    fn AdjustForInsert(&self, _: u32, _: u32) -> Result<BOOL> {
        Err(E_NOTIMPL.into())
    }
    fn GetGravity(&self, _: *mut TfGravity, _: *mut TfGravity) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn SetGravity(&self, _: u32, _: TfGravity, _: TfGravity) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn GetContext(&self) -> Result<ITfContext> {
        Err(E_NOTIMPL.into())
    }
}
