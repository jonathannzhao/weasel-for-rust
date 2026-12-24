// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Ground rules for objects that live inside somebody else's process: they stay on the
//! thread that created them, they keep the DLL loaded, and no panic ever leaves them.
use std::mem::ManuallyDrop;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicI32, Ordering};
use windows::Win32::Foundation::*;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::core::*;

/// COM calls an apartment-threaded object only on its own thread. This makes sure of it: any
/// other thread gets an error instead of a data race.
pub struct Sta<T> {
    owner: u32,
    value: ManuallyDrop<T>,
}
// SAFETY: `get` and `drop` touch the value on the owning thread only.
unsafe impl<T> Send for Sta<T> {}
unsafe impl<T> Sync for Sta<T> {}

impl<T> Sta<T> {
    pub fn new(value: T) -> Self {
        Sta { owner: unsafe { GetCurrentThreadId() }, value: ManuallyDrop::new(value) }
    }
    pub fn get(&self) -> Result<&T> {
        if self.owner == unsafe { GetCurrentThreadId() } { Ok(&self.value) } else { Err(RPC_E_WRONG_THREAD.into()) }
    }
}
impl<T> Drop for Sta<T> {
    fn drop(&mut self) {
        // The last reference released elsewhere: leaking is harmless, dropping is not.
        if self.owner == unsafe { GetCurrentThreadId() } {
            let _ = guard(|| {
                unsafe { ManuallyDrop::drop(&mut self.value) };
                Ok(())
            });
        }
    }
}

/// Every call from outside runs in here. A panic must not unwind into the application, and
/// aborting would take its unsaved documents along.
pub fn guard<T>(f: impl FnOnce() -> Result<T>) -> Result<T> {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(r) => r,
        Err(payload) => {
            // dropping a payload can in theory panic again
            std::mem::forget(payload);
            Err(E_FAIL.into())
        }
    }
}

static OBJECTS: AtomicI32 = AtomicI32::new(0);

/// A field of every COM object handed out; `DllCanUnloadNow` looks at the number.
pub struct Alive(());
impl Alive {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Alive {
        OBJECTS.fetch_add(1, Ordering::Relaxed);
        Alive(())
    }
}
impl Drop for Alive {
    fn drop(&mut self) {
        OBJECTS.fetch_sub(1, Ordering::Relaxed);
    }
}
/// COM objects of this module that are still referenced.
pub fn objects_alive() -> i32 {
    OBJECTS.load(Ordering::Relaxed)
}
