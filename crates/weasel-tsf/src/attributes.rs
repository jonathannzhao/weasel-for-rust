// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! How the preedit looks inside the document: a dotted underline, colors left to the
//! application. Port of `DisplayAttribute*.cpp` and `EnumDisplayAttributeInfo.cpp`.
use crate::ids::GUID_DISPLAY_ATTRIBUTE;
use crate::sta::Alive;
use std::sync::atomic::{AtomicU32, Ordering};
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::UI::TextServices::*;
use windows::core::*;

/// Makes the attribute known; the number returned marks text with it.
pub fn register() -> Result<u32> {
    unsafe {
        let m: ITfCategoryMgr = CoCreateInstance(&CLSID_TF_CategoryMgr, None, CLSCTX_INPROC_SERVER)?;
        m.RegisterGUID(&GUID_DISPLAY_ATTRIBUTE)
    }
}

#[implement(ITfDisplayAttributeInfo, Agile = false)]
pub struct Info(Alive);
impl Info {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Info {
        Info(Alive::new())
    }
}
impl ITfDisplayAttributeInfo_Impl for Info_Impl {
    fn GetGUID(&self) -> Result<GUID> {
        Ok(GUID_DISPLAY_ATTRIBUTE)
    }
    fn GetDescription(&self) -> Result<BSTR> {
        Ok(BSTR::from("Weasel Display Attribute Input"))
    }
    fn GetAttributeInfo(&self, out: *mut TF_DISPLAYATTRIBUTE) -> Result<()> {
        let none = TF_DA_COLOR { r#type: TF_CT_NONE, Anonymous: TF_DA_COLOR_0 { nIndex: 0 } };
        let look = TF_DISPLAYATTRIBUTE {
            crText: none,
            crBk: none,
            lsStyle: TF_LS_DOT,
            fBoldLine: FALSE,
            crLine: none,
            bAttr: TF_ATTR_INPUT,
        };
        if out.is_null() {
            return Err(E_INVALIDARG.into());
        }
        unsafe { out.write(look) };
        Ok(())
    }
    fn SetAttributeInfo(&self, _: *const TF_DISPLAYATTRIBUTE) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn Reset(&self) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
}

/// Lists the one attribute there is.
#[implement(IEnumTfDisplayAttributeInfo, Agile = false)]
pub struct Enumerator {
    at: AtomicU32,
    _alive: Alive,
}
impl Enumerator {
    pub fn new(at: u32) -> Enumerator {
        Enumerator { at: AtomicU32::new(at), _alive: Alive::new() }
    }
}
impl IEnumTfDisplayAttributeInfo_Impl for Enumerator_Impl {
    fn Clone(&self) -> Result<IEnumTfDisplayAttributeInfo> {
        Ok(Enumerator::new(self.at.load(Ordering::Relaxed)).into())
    }
    fn Next(&self, count: u32, out: *mut Option<ITfDisplayAttributeInfo>, fetched: *mut u32) -> Result<()> {
        if count == 0 {
            return Ok(());
        }
        if out.is_null() {
            return Err(E_INVALIDARG.into());
        }
        let one = self.at.swap(1, Ordering::Relaxed) == 0;
        unsafe {
            out.write(one.then(|| Info::new().into()));
            if !fetched.is_null() {
                *fetched = one as u32;
            }
        }
        if one && count == 1 { Ok(()) } else { Err(Error::from_hresult(S_FALSE)) }
    }
    fn Reset(&self) -> Result<()> {
        self.at.store(0, Ordering::Relaxed);
        Ok(())
    }
    fn Skip(&self, count: u32) -> Result<()> {
        if count == 0 {
            return Ok(());
        }
        let past_the_end = self.at.swap(1, Ordering::Relaxed).saturating_add(count) > 1;
        if past_the_end { Err(Error::from_hresult(S_FALSE)) } else { Ok(()) }
    }
}
