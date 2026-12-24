// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Compartments: the framework's shared variables for "keyboard open", "input mode" and so
//! on. Port of `Compartment.cpp`.
use crate::ids::menu;
use crate::service::Service;
use crate::sta::{Alive, Sta, guard};
use std::cell::Cell;
use std::rc::Weak;
use weasel_ipc::Request;
use windows::Win32::System::Variant::*;
use windows::Win32::UI::TextServices::*;
use windows::core::*;

#[implement(ITfCompartmentEventSink, Agile = false)]
struct Watcher {
    service: Sta<Weak<Service>>,
    _alive: Alive,
}
impl ITfCompartmentEventSink_Impl for Watcher_Impl {
    fn OnChange(&self, which: *const GUID) -> Result<()> {
        guard(|| {
            if let (Some(s), Some(which)) = (self.service.get()?.upgrade(), unsafe { which.as_ref() }) {
                s.on_compartment_change(which);
            }
            Ok(())
        })
    }
}

fn compartment(of: &impl Interface, which: &GUID) -> Result<ITfCompartment> {
    unsafe { of.cast::<ITfCompartmentMgr>()?.GetCompartment(which) }
}

/// Reading an empty compartment succeeds; only an integer counts as a value.
fn value(c: &ITfCompartment) -> Option<i32> {
    let v = unsafe { c.GetValue() }.ok()?;
    (v.vt() == VT_I4).then(|| unsafe { v.Anonymous.Anonymous.Anonymous.lVal })
}

/// Marks something as going on until it is dropped, also by a panic.
struct Busy<'a>(&'a Cell<bool>);
impl Busy<'_> {
    /// `None` if it is going on already.
    fn enter(flag: &Cell<bool>) -> Option<Busy<'_>> {
        (!flag.replace(true)).then_some(Busy(flag))
    }
}
impl Drop for Busy<'_> {
    fn drop(&mut self) {
        self.0.set(false);
    }
}

impl Service {
    fn thread_value(&self, which: &GUID) -> Option<i32> {
        value(&compartment(&self.thread_mgr()?, which).ok()?)
    }
    fn set_thread_value(&self, which: &GUID, v: i32) -> Result<()> {
        let tm = self.thread_mgr().ok_or(Error::from(windows::Win32::Foundation::E_FAIL))?;
        unsafe { compartment(&tm, which)?.SetValue(self.tid.get(), &VARIANT::from(v)) }
    }

    /// Port of `_IsKeyboardDisabled`: password boxes and places without a document.
    pub(crate) fn is_keyboard_disabled(&self) -> bool {
        let Some(context) = self.focused_document().and_then(|d| unsafe { d.GetTop().ok() }) else { return true };
        let mut disabled = false;
        // Like the original, the second compartment has the last word if both are set.
        for which in [&GUID_COMPARTMENT_KEYBOARD_DISABLED, &GUID_COMPARTMENT_EMPTYCONTEXT] {
            if let Some(v) = compartment(&context, which).ok().and_then(|c| value(&c)) {
                disabled = v != 0;
            }
        }
        disabled
    }

    pub(crate) fn is_keyboard_open(&self) -> bool {
        self.thread_value(&GUID_COMPARTMENT_KEYBOARD_OPENCLOSE).is_some_and(|v| v != 0)
    }
    pub(crate) fn set_keyboard_open(&self, open: bool) -> Result<()> {
        self.set_thread_value(&GUID_COMPARTMENT_KEYBOARD_OPENCLOSE, open as i32)
    }

    pub(crate) fn watch_compartments(&self) {
        let Some(tm) = self.thread_mgr() else { return };
        for which in [&GUID_COMPARTMENT_KEYBOARD_OPENCLOSE, &GUID_COMPARTMENT_KEYBOARD_INPUTMODE_CONVERSION] {
            let sink: ITfCompartmentEventSink =
                Watcher { service: Sta::new(self.me.clone()), _alive: Alive::new() }.into();
            let _ = compartment(&tm, which)
                .and_then(|c| self.advise(&c, &ITfCompartmentEventSink::IID, &sink.cast::<IUnknown>()?));
        }
    }

    /// Tells the system which mode we are in, for the indicator in the taskbar.
    pub(crate) fn publish_mode(&self, ascii: bool, full_shape: bool) {
        let which = &GUID_COMPARTMENT_KEYBOARD_INPUTMODE_CONVERSION;
        let old = self.thread_value(which);
        let mut flags = old.unwrap_or(0) as u32 & !(TF_CONVERSIONMODE_NATIVE | TF_CONVERSIONMODE_FULLSHAPE);
        if !ascii {
            flags |= TF_CONVERSIONMODE_NATIVE;
        }
        if full_shape {
            flags |= TF_CONVERSIONMODE_FULLSHAPE;
        }
        if old != Some(flags as i32) {
            let _ = self.set_thread_value(which, flags as i32);
        }
    }

    /// Port of `_HandleCompartment`.
    fn on_compartment_change(&self, which: &GUID) {
        if *which == GUID_COMPARTMENT_KEYBOARD_INPUTMODE_CONVERSION {
            if self.is_keyboard_open() {
                self.update_language_bar();
            }
            return;
        }
        if *which != GUID_COMPARTMENT_KEYBOARD_OPENCLOSE {
            return;
        }
        // We set the switch ourselves below. Windows refuses that during the notification. Where
        // it is not refused, we are told of our own change, and that must not go on for ever.
        let Some(_busy) = Busy::enter(&self.handling_switch) else { return };
        let has_document = self.edit_context.borrow().is_some();
        if self.closable.get() {
            let open = self.is_keyboard_open();
            if !open && has_document {
                self.drop_composition();
            }
            self.enable_button(open);
        } else {
            // Ctrl+Space and the like: the keyboard stays open, the mode toggles instead.
            let ascii = {
                let mut status = self.status.borrow_mut();
                status.ascii_mode = !status.ascii_mode;
                status.ascii_mode
            };
            // Every change toggles, whatever the value, so it does not matter whether this works.
            let _ = self.set_keyboard_open(true);
            self.enable_button(true);
            self.menu_command(if ascii { menu::ENABLE_ASCII } else { menu::DISABLE_ASCII });
            if has_document {
                self.drop_composition();
            }
        }
        self.update_language_bar();
    }

    /// Clears what is being composed, on both sides. The original leaves the text in the
    /// document until the release of the hot key arrives; some programs swallow that.
    fn drop_composition(&self) {
        if let Some(r) = self.ask(Request::ClearComposition) {
            self.receive_state(r);
        }
        self.status.borrow_mut().composing = false;
        self.end_ui();
        self.end_composition_later(true);
    }
}
