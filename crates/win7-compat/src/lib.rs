// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Runtime-dispatched import shims so binaries built with modern Rust (`std`) and `windows-core`
//! run on Windows 7 SP1 while keeping native Windows 10/11 kernel paths at zero steady-state cost.
//!
//! How it works:
//! Rust `std` and `windows-link` (`kind = "raw-dylib"`) reference Win8/Win10+ APIs indirectly
//! through `__imp_<Symbol>` pointers (on i686: `__imp__<Symbol>@<bytes>`). By defining those
//! pointers in writable `.data` here, the linker resolves all references locally and drops the
//! Win8/Win10+ DLLs (`api-ms-win-core-synch-l1-2-0.dll`, `bcryptprimitives.dll`, `combase.dll`,
//! `api-ms-win-core-winrt-*.dll`, `api-ms-win-shcore-stream-winrt-*.dll`) and Win8+ kernel32
//! exports (`GetSystemTimePreciseAsFileTime`) from the PE import table.
//!
//! On the first call to each symbol, a tiny resolver looks up the real OS function via
//! `GetProcAddress` and atomically overwrites the `__imp_*` slot:
//! - On Windows 10/11, every subsequent call jumps directly to the native OS function with zero
//!   extra branches, zero locks, and zero overhead.
//! - On Windows 7 SP1, missing APIs patch their slot once to a clean Win7-native implementation
//!   (`SRWLOCK` + `CONDITION_VARIABLE` futex table, `BCryptGenRandom`, `GetSystemTimeAsFileTime`,
//!   `ole32.dll`, or graceful WinRT `REGDB_E_CLASSNOTREG` / `E_NOTIMPL`).

#[cfg(windows)]
mod imp {
    use core::ffi::{c_char, c_void};
    use core::ptr::null_mut;
    use core::sync::atomic::{AtomicPtr, AtomicU8, AtomicU16, AtomicU32, AtomicU64, Ordering, fence};

    type BOOL = i32;
    type DWORD = u32;
    type HRESULT = i32;
    type HMODULE = *mut c_void;

    const TRUE: BOOL = 1;
    const FALSE: BOOL = 0;
    const INFINITE: DWORD = 0xFFFF_FFFF;
    const ERROR_INVALID_PARAMETER: DWORD = 87;
    const ERROR_TIMEOUT: DWORD = 1460;
    const E_NOTIMPL: HRESULT = 0x8000_4001u32 as i32;
    const REGDB_E_CLASSNOTREG: HRESULT = 0x8004_0154u32 as i32;
    const LOAD_LIBRARY_SEARCH_SYSTEM32: DWORD = 0x0000_0800;
    const LOAD_WITH_ALTERED_SEARCH_PATH: DWORD = 0x0000_0008;
    const BCRYPT_USE_SYSTEM_PREFERRED_RNG: DWORD = 0x0000_0002;

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct FILETIME {
        pub low: u32,
        pub high: u32,
    }

    #[repr(C)]
    struct SRWLOCK(*mut c_void);
    impl SRWLOCK {
        const INIT: Self = Self(null_mut());
    }
    unsafe impl Sync for SRWLOCK {}

    #[repr(C)]
    struct CONDITION_VARIABLE(*mut c_void);
    impl CONDITION_VARIABLE {
        const INIT: Self = Self(null_mut());
    }

    // All imports below are native to Windows 7 RTM (Vista+) in kernel32.dll.
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn AcquireSRWLockExclusive(lock: *mut SRWLOCK);
        fn ReleaseSRWLockExclusive(lock: *mut SRWLOCK);
        fn SleepConditionVariableSRW(
            cv: *mut CONDITION_VARIABLE,
            lock: *mut SRWLOCK,
            ms: DWORD,
            flags: DWORD,
        ) -> BOOL;
        fn WakeConditionVariable(cv: *mut CONDITION_VARIABLE);
        fn GetTickCount64() -> u64;
        fn GetLastError() -> DWORD;
        fn SetLastError(err: DWORD);
        fn GetModuleHandleW(name: *const u16) -> HMODULE;
        fn GetProcAddress(module: HMODULE, name: *const c_char) -> *mut c_void;
        fn LoadLibraryExW(name: *const u16, file: *mut c_void, flags: DWORD) -> HMODULE;
        fn GetSystemDirectoryW(buf: *mut u16, size: u32) -> u32;
        fn GetSystemTimeAsFileTime(ft: *mut FILETIME);
    }

    /// Loads a Windows system DLL safely on Win7 (with or without KB2533623), Win10, and Win11.
    pub fn load_system_dll(name: &[u16]) -> HMODULE {
        unsafe {
            let loaded = GetModuleHandleW(name.as_ptr());
            if !loaded.is_null() {
                return loaded;
            }
            let h = LoadLibraryExW(name.as_ptr(), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
            if !h.is_null() {
                return h;
            }
            // Unpatched Windows 7 SP1 (without KB2533623) rejects LOAD_LIBRARY_SEARCH_SYSTEM32.
            let mut dir = [0u16; 260];
            let n = GetSystemDirectoryW(dir.as_mut_ptr(), dir.len() as u32) as usize;
            if n == 0 || n >= dir.len() {
                return null_mut();
            }
            let mut full = [0u16; 320];
            let need = n + 1 + name.len();
            if need > full.len() {
                return null_mut();
            }
            full[..n].copy_from_slice(&dir[..n]);
            full[n] = b'\\' as u16;
            full[n + 1..need].copy_from_slice(name);
            LoadLibraryExW(full.as_ptr(), null_mut(), LOAD_WITH_ALTERED_SEARCH_PATH)
        }
    }

    fn proc_in_loaded(dll: &[u16], name: &[u8]) -> *mut c_void {
        unsafe {
            let h = GetModuleHandleW(dll.as_ptr());
            if h.is_null() { null_mut() } else { GetProcAddress(h, name.as_ptr().cast()) }
        }
    }

    fn proc_in_system(dll: &[u16], name: &[u8]) -> *mut c_void {
        unsafe {
            let h = load_system_dll(dll);
            if h.is_null() { null_mut() } else { GetProcAddress(h, name.as_ptr().cast()) }
        }
    }

    // UTF-16 NUL-terminated system DLL names.
    const KERNEL32: &[u16] = &[
        b'k' as u16, b'e' as u16, b'r' as u16, b'n' as u16, b'e' as u16, b'l' as u16,
        b'3' as u16, b'2' as u16, b'.' as u16, b'd' as u16, b'l' as u16, b'l' as u16, 0,
    ];
    const KERNELBASE: &[u16] = &[
        b'k' as u16, b'e' as u16, b'r' as u16, b'n' as u16, b'e' as u16, b'l' as u16,
        b'b' as u16, b'a' as u16, b's' as u16, b'e' as u16, b'.' as u16, b'd' as u16,
        b'l' as u16, b'l' as u16, 0,
    ];
    const SYNCH_APISET: &[u16] = &[
        b'a' as u16, b'p' as u16, b'i' as u16, b'-' as u16, b'm' as u16, b's' as u16,
        b'-' as u16, b'w' as u16, b'i' as u16, b'n' as u16, b'-' as u16, b'c' as u16,
        b'o' as u16, b'r' as u16, b'e' as u16, b'-' as u16, b's' as u16, b'y' as u16,
        b'n' as u16, b'c' as u16, b'h' as u16, b'-' as u16, b'l' as u16, b'1' as u16,
        b'-' as u16, b'2' as u16, b'-' as u16, b'0' as u16, b'.' as u16, b'd' as u16,
        b'l' as u16, b'l' as u16, 0,
    ];
    const BCRYPTPRIMITIVES: &[u16] = &[
        b'b' as u16, b'c' as u16, b'r' as u16, b'y' as u16, b'p' as u16, b't' as u16,
        b'p' as u16, b'r' as u16, b'i' as u16, b'm' as u16, b'i' as u16, b't' as u16,
        b'i' as u16, b'v' as u16, b'e' as u16, b's' as u16, b'.' as u16, b'd' as u16,
        b'l' as u16, b'l' as u16, 0,
    ];
    const BCRYPT: &[u16] = &[
        b'b' as u16, b'c' as u16, b'r' as u16, b'y' as u16, b'p' as u16, b't' as u16,
        b'.' as u16, b'd' as u16, b'l' as u16, b'l' as u16, 0,
    ];
    const COMBASE: &[u16] = &[
        b'c' as u16, b'o' as u16, b'm' as u16, b'b' as u16, b'a' as u16, b's' as u16,
        b'e' as u16, b'.' as u16, b'd' as u16, b'l' as u16, b'l' as u16, 0,
    ];
    const OLE32: &[u16] = &[
        b'o' as u16, b'l' as u16, b'e' as u16, b'3' as u16, b'2' as u16, b'.' as u16,
        b'd' as u16, b'l' as u16, b'l' as u16, 0,
    ];
    const SHCORE: &[u16] = &[
        b's' as u16, b'h' as u16, b'c' as u16, b'o' as u16, b'r' as u16, b'e' as u16,
        b'.' as u16, b'd' as u16, b'l' as u16, b'l' as u16, 0,
    ];

    // ---- 1. Win7 futex fallback (SRWLOCK + per-waiter CONDITION_VARIABLE) ----

    const SHARDS: usize = 64;

    struct Waiter {
        addr: usize,
        cv: CONDITION_VARIABLE,
        woken: bool,
        linked: bool,
        prev: *mut Waiter,
        next: *mut Waiter,
    }

    struct Shard {
        lock: SRWLOCK,
        head: *mut Waiter,
        tail: *mut Waiter,
    }
    unsafe impl Sync for Shard {}

    impl Shard {
        const fn new() -> Self {
            Self { lock: SRWLOCK::INIT, head: null_mut(), tail: null_mut() }
        }
        unsafe fn push(&mut self, w: *mut Waiter) {
            unsafe {
                (*w).prev = self.tail;
                (*w).next = null_mut();
                (*w).linked = true;
                if self.tail.is_null() {
                    self.head = w;
                } else {
                    (*self.tail).next = w;
                }
                self.tail = w;
            }
        }
        unsafe fn unlink(&mut self, w: *mut Waiter) {
            unsafe {
                if !(*w).linked {
                    return;
                }
                let prev = (*w).prev;
                let next = (*w).next;
                if prev.is_null() {
                    self.head = next;
                } else {
                    (*prev).next = next;
                }
                if next.is_null() {
                    self.tail = prev;
                } else {
                    (*next).prev = prev;
                }
                (*w).prev = null_mut();
                (*w).next = null_mut();
                (*w).linked = false;
            }
        }
    }

    // Mutable static array of shards; every access holds the shard's own SRWLOCK.
    struct Table(core::cell::UnsafeCell<[Shard; SHARDS]>);
    unsafe impl Sync for Table {}

    static FUTEX_TABLE: Table = Table(core::cell::UnsafeCell::new([const { Shard::new() }; SHARDS]));

    #[inline]
    fn shard_of(addr: usize) -> *mut Shard {
        let idx = ((addr >> 4).wrapping_mul(0x9E37_79B9) ^ (addr >> 12)) & (SHARDS - 1);
        unsafe { (*FUTEX_TABLE.0.get()).as_mut_ptr().add(idx) }
    }

    #[inline]
    unsafe fn values_equal(addr: *const c_void, cmp: *const c_void, size: usize) -> bool {
        unsafe {
            match size {
                1 => {
                    let a = (*(addr as *const AtomicU8)).load(Ordering::Acquire);
                    a == *(cmp as *const u8)
                }
                2 => {
                    let a = if (addr as usize).is_multiple_of(2) {
                        (*(addr as *const AtomicU16)).load(Ordering::Acquire)
                    } else {
                        core::ptr::read_unaligned(addr as *const u16)
                    };
                    a == core::ptr::read_unaligned(cmp as *const u16)
                }
                4 => {
                    let a = if (addr as usize).is_multiple_of(4) {
                        (*(addr as *const AtomicU32)).load(Ordering::Acquire)
                    } else {
                        core::ptr::read_unaligned(addr as *const u32)
                    };
                    a == core::ptr::read_unaligned(cmp as *const u32)
                }
                8 => {
                    let a = if (addr as usize).is_multiple_of(8) {
                        (*(addr as *const AtomicU64)).load(Ordering::Acquire)
                    } else {
                        core::ptr::read_unaligned(addr as *const u64)
                    };
                    a == core::ptr::read_unaligned(cmp as *const u64)
                }
                _ => false,
            }
        }
    }

    pub unsafe extern "system" fn win7_wait_on_address(
        addr: *const c_void,
        cmp: *const c_void,
        size: usize,
        ms: DWORD,
    ) -> BOOL {
        if addr.is_null() || cmp.is_null() || !matches!(size, 1 | 2 | 4 | 8) {
            unsafe { SetLastError(ERROR_INVALID_PARAMETER) };
            return FALSE;
        }
        let key = addr as usize;
        let shard = shard_of(key);
        unsafe {
            AcquireSRWLockExclusive(&raw mut (*shard).lock);
            fence(Ordering::SeqCst);
            if !values_equal(addr, cmp, size) {
                ReleaseSRWLockExclusive(&raw mut (*shard).lock);
                return TRUE;
            }
            if ms == 0 {
                ReleaseSRWLockExclusive(&raw mut (*shard).lock);
                SetLastError(ERROR_TIMEOUT);
                return FALSE;
            }
            let mut waiter = Waiter {
                addr: key,
                cv: CONDITION_VARIABLE::INIT,
                woken: false,
                linked: false,
                prev: null_mut(),
                next: null_mut(),
            };
            let wptr: *mut Waiter = &raw mut waiter;
            (*shard).push(wptr);
            let deadline = (ms != INFINITE).then(|| GetTickCount64().saturating_add(ms as u64));
            let mut timed_out = false;
            while !(*wptr).woken {
                let rem = match deadline {
                    None => INFINITE,
                    Some(end) => {
                        let now = GetTickCount64();
                        if now >= end {
                            timed_out = true;
                            break;
                        }
                        (end - now).min((INFINITE - 1) as u64) as DWORD
                    }
                };
                let ok = SleepConditionVariableSRW(&raw mut (*wptr).cv, &raw mut (*shard).lock, rem, 0);
                if (*wptr).woken {
                    break;
                }
                if ok == 0 && GetLastError() == ERROR_TIMEOUT {
                    timed_out = true;
                    break;
                }
                if !values_equal(addr, cmp, size) {
                    break;
                }
            }
            (*shard).unlink(wptr);
            let woken = (*wptr).woken || !timed_out;
            ReleaseSRWLockExclusive(&raw mut (*shard).lock);
            if woken {
                TRUE
            } else {
                SetLastError(ERROR_TIMEOUT);
                FALSE
            }
        }
    }

    pub unsafe extern "system" fn win7_wake_by_address_single(addr: *const c_void) {
        if addr.is_null() {
            return;
        }
        let key = addr as usize;
        let shard = shard_of(key);
        unsafe {
            fence(Ordering::SeqCst);
            AcquireSRWLockExclusive(&raw mut (*shard).lock);
            let mut cur = (*shard).head;
            while !cur.is_null() {
                if (*cur).addr == key {
                    (*shard).unlink(cur);
                    (*cur).woken = true;
                    // Signalled under the shard lock so `cur` cannot exit and drop its stack CV.
                    WakeConditionVariable(&raw mut (*cur).cv);
                    break;
                }
                cur = (*cur).next;
            }
            ReleaseSRWLockExclusive(&raw mut (*shard).lock);
        }
    }

    pub unsafe extern "system" fn win7_wake_by_address_all(addr: *const c_void) {
        if addr.is_null() {
            return;
        }
        let key = addr as usize;
        let shard = shard_of(key);
        unsafe {
            fence(Ordering::SeqCst);
            AcquireSRWLockExclusive(&raw mut (*shard).lock);
            let mut cur = (*shard).head;
            while !cur.is_null() {
                let next = (*cur).next;
                if (*cur).addr == key {
                    (*shard).unlink(cur);
                    (*cur).woken = true;
                    WakeConditionVariable(&raw mut (*cur).cv);
                }
                cur = next;
            }
            ReleaseSRWLockExclusive(&raw mut (*shard).lock);
        }
    }

    // ---- 2. Win7 fallbacks for RNG, time, COM, WinRT ----

    type WaitOnAddressFn = unsafe extern "system" fn(*const c_void, *const c_void, usize, DWORD) -> BOOL;
    type WakeByAddressFn = unsafe extern "system" fn(*const c_void);
    type ProcessPrngFn = unsafe extern "system" fn(*mut u8, usize) -> BOOL;
    type GetSystemTimeFn = unsafe extern "system" fn(*mut FILETIME);
    type CoCreateFtmFn = unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT;
    type CoTaskMemFreeFn = unsafe extern "system" fn(*const c_void);
    type CoIncrementMtaFn = unsafe extern "system" fn(*mut *mut c_void) -> HRESULT;
    type RoOriginateErrorWFn = unsafe extern "system" fn(HRESULT, u32, *const u16) -> BOOL;
    type RoGetActivationFactoryFn = unsafe extern "system" fn(*mut c_void, *const c_void, *mut *mut c_void) -> HRESULT;
    type CreateRasOnFileFn = unsafe extern "system" fn(*const u16, DWORD, *const c_void, *mut *mut c_void) -> HRESULT;
    type BCryptGenRandomFn = unsafe extern "system" fn(*mut c_void, *mut u8, DWORD, DWORD) -> i32;

    static BCRYPT_GEN_RANDOM: AtomicPtr<c_void> = AtomicPtr::new(null_mut());

    pub unsafe extern "system" fn win7_process_prng(mut data: *mut u8, mut len: usize) -> BOOL {
        let mut p = BCRYPT_GEN_RANDOM.load(Ordering::Acquire);
        if p.is_null() {
            p = proc_in_system(BCRYPT, b"BCryptGenRandom\0");
            if p.is_null() {
                return FALSE;
            }
            BCRYPT_GEN_RANDOM.store(p, Ordering::Release);
        }
        let gen_random: BCryptGenRandomFn = unsafe { core::mem::transmute(p) };
        while len > 0 {
            let chunk = len.min(u32::MAX as usize) as DWORD;
            if unsafe { gen_random(null_mut(), data, chunk, BCRYPT_USE_SYSTEM_PREFERRED_RNG) } < 0 {
                return FALSE;
            }
            data = unsafe { data.add(chunk as usize) };
            len -= chunk as usize;
        }
        TRUE
    }

    unsafe extern "system" fn win7_co_increment_mta(_cookie: *mut *mut c_void) -> HRESULT {
        E_NOTIMPL
    }

    unsafe extern "system" fn win7_ro_originate_error_w(_err: HRESULT, _len: u32, _msg: *const u16) -> BOOL {
        FALSE
    }

    unsafe extern "system" fn win7_ro_get_activation_factory(
        _class: *mut c_void,
        _iid: *const c_void,
        out: *mut *mut c_void,
    ) -> HRESULT {
        if !out.is_null() {
            unsafe { *out = null_mut() };
        }
        REGDB_E_CLASSNOTREG
    }

    unsafe extern "system" fn win7_create_ras_on_file(
        _path: *const u16,
        _mode: DWORD,
        _iid: *const c_void,
        out: *mut *mut c_void,
    ) -> HRESULT {
        if !out.is_null() {
            unsafe { *out = null_mut() };
        }
        E_NOTIMPL
    }

    // ---- 3. One-time self-patching resolvers ----

    #[cfg(target_arch = "x86_64")]
    unsafe extern "C" {
        #[link_name = "\x01__imp_WaitOnAddress"]
        static SLOT_WAIT_ON_ADDRESS: AtomicPtr<c_void>;
        #[link_name = "\x01__imp_WakeByAddressSingle"]
        static SLOT_WAKE_SINGLE: AtomicPtr<c_void>;
        #[link_name = "\x01__imp_WakeByAddressAll"]
        static SLOT_WAKE_ALL: AtomicPtr<c_void>;
        #[link_name = "\x01__imp_ProcessPrng"]
        static SLOT_PROCESS_PRNG: AtomicPtr<c_void>;
        #[link_name = "\x01__imp_GetSystemTimePreciseAsFileTime"]
        static SLOT_PRECISE_TIME: AtomicPtr<c_void>;
        #[link_name = "\x01__imp_CoCreateFreeThreadedMarshaler"]
        static SLOT_CO_CREATE_FTM: AtomicPtr<c_void>;
        #[link_name = "\x01__imp_CoTaskMemFree"]
        static SLOT_CO_TASK_MEM_FREE: AtomicPtr<c_void>;
        #[link_name = "\x01__imp_CoIncrementMTAUsage"]
        static SLOT_CO_INCREMENT_MTA: AtomicPtr<c_void>;
        #[link_name = "\x01__imp_RoOriginateErrorW"]
        static SLOT_RO_ORIGINATE_ERROR_W: AtomicPtr<c_void>;
        #[link_name = "\x01__imp_RoGetActivationFactory"]
        static SLOT_RO_GET_ACTIVATION_FACTORY: AtomicPtr<c_void>;
        #[link_name = "\x01__imp_CreateRandomAccessStreamOnFile"]
        static SLOT_CREATE_RAS_ON_FILE: AtomicPtr<c_void>;
    }

    #[cfg(target_arch = "x86")]
    unsafe extern "C" {
        #[link_name = "\x01__imp__WaitOnAddress@16"]
        static SLOT_WAIT_ON_ADDRESS: AtomicPtr<c_void>;
        #[link_name = "\x01__imp__WakeByAddressSingle@4"]
        static SLOT_WAKE_SINGLE: AtomicPtr<c_void>;
        #[link_name = "\x01__imp__WakeByAddressAll@4"]
        static SLOT_WAKE_ALL: AtomicPtr<c_void>;
        #[link_name = "\x01__imp__ProcessPrng@8"]
        static SLOT_PROCESS_PRNG: AtomicPtr<c_void>;
        #[link_name = "\x01__imp__GetSystemTimePreciseAsFileTime@4"]
        static SLOT_PRECISE_TIME: AtomicPtr<c_void>;
        #[link_name = "\x01__imp__CoCreateFreeThreadedMarshaler@8"]
        static SLOT_CO_CREATE_FTM: AtomicPtr<c_void>;
        #[link_name = "\x01__imp__CoTaskMemFree@4"]
        static SLOT_CO_TASK_MEM_FREE: AtomicPtr<c_void>;
        #[link_name = "\x01__imp__CoIncrementMTAUsage@4"]
        static SLOT_CO_INCREMENT_MTA: AtomicPtr<c_void>;
        #[link_name = "\x01__imp__RoOriginateErrorW@12"]
        static SLOT_RO_ORIGINATE_ERROR_W: AtomicPtr<c_void>;
        #[link_name = "\x01__imp__RoGetActivationFactory@12"]
        static SLOT_RO_GET_ACTIVATION_FACTORY: AtomicPtr<c_void>;
        #[link_name = "\x01__imp__CreateRandomAccessStreamOnFile@16"]
        static SLOT_CREATE_RAS_ON_FILE: AtomicPtr<c_void>;
    }

    /// Resolves WaitOnAddress + WakeByAddressSingle + WakeByAddressAll together so all three
    /// always use either the native Win8+ kernel implementation or the Win7 fallback.
    /// Uses `GetModuleHandleW` only (never `LoadLibrary`), so it is safe under the loader lock.
    fn resolve_synch() -> (WaitOnAddressFn, WakeByAddressFn, WakeByAddressFn) {
        let find = |name: &[u8]| {
            let p = proc_in_loaded(KERNELBASE, name);
            if !p.is_null() { p } else { proc_in_loaded(SYNCH_APISET, name) }
        };
        let wait = find(b"WaitOnAddress\0");
        let single = find(b"WakeByAddressSingle\0");
        let all = find(b"WakeByAddressAll\0");
        let (wait_p, single_p, all_p) = if !wait.is_null() && !single.is_null() && !all.is_null() {
            (wait, single, all)
        } else {
            (
                win7_wait_on_address as *const () as *mut c_void,
                win7_wake_by_address_single as *const () as *mut c_void,
                win7_wake_by_address_all as *const () as *mut c_void,
            )
        };
        unsafe {
            SLOT_WAIT_ON_ADDRESS.store(wait_p, Ordering::Release);
            SLOT_WAKE_SINGLE.store(single_p, Ordering::Release);
            SLOT_WAKE_ALL.store(all_p, Ordering::Release);
            (
                core::mem::transmute::<*mut c_void, WaitOnAddressFn>(wait_p),
                core::mem::transmute::<*mut c_void, WakeByAddressFn>(single_p),
                core::mem::transmute::<*mut c_void, WakeByAddressFn>(all_p),
            )
        }
    }

    pub unsafe extern "system" fn resolve_wait_on_address(
        addr: *const c_void,
        cmp: *const c_void,
        size: usize,
        ms: DWORD,
    ) -> BOOL {
        let (f, _, _) = resolve_synch();
        unsafe { f(addr, cmp, size, ms) }
    }

    pub unsafe extern "system" fn resolve_wake_single(addr: *const c_void) {
        let (_, f, _) = resolve_synch();
        unsafe { f(addr) }
    }

    pub unsafe extern "system" fn resolve_wake_all(addr: *const c_void) {
        let (_, _, f) = resolve_synch();
        unsafe { f(addr) }
    }

    pub unsafe extern "system" fn resolve_process_prng(data: *mut u8, len: usize) -> BOOL {
        let mut p = proc_in_system(BCRYPTPRIMITIVES, b"ProcessPrng\0");
        if p.is_null() {
            p = win7_process_prng as *const () as *mut c_void;
        }
        unsafe {
            SLOT_PROCESS_PRNG.store(p, Ordering::Release);
            let f: ProcessPrngFn = core::mem::transmute(p);
            f(data, len)
        }
    }

    pub unsafe extern "system" fn resolve_precise_time(ft: *mut FILETIME) {
        let mut p = proc_in_loaded(KERNEL32, b"GetSystemTimePreciseAsFileTime\0");
        if p.is_null() {
            p = GetSystemTimeAsFileTime as *const () as *mut c_void;
        }
        unsafe {
            SLOT_PRECISE_TIME.store(p, Ordering::Release);
            let f: GetSystemTimeFn = core::mem::transmute(p);
            f(ft)
        }
    }

    pub unsafe extern "system" fn resolve_co_create_ftm(
        outer: *mut c_void,
        out: *mut *mut c_void,
    ) -> HRESULT {
        let mut p = proc_in_loaded(COMBASE, b"CoCreateFreeThreadedMarshaler\0");
        if p.is_null() {
            p = proc_in_system(OLE32, b"CoCreateFreeThreadedMarshaler\0");
        }
        if p.is_null() {
            if !out.is_null() {
                unsafe { *out = null_mut() };
            }
            return E_NOTIMPL;
        }
        unsafe {
            SLOT_CO_CREATE_FTM.store(p, Ordering::Release);
            let f: CoCreateFtmFn = core::mem::transmute(p);
            f(outer, out)
        }
    }

    pub unsafe extern "system" fn resolve_co_task_mem_free(pv: *const c_void) {
        let mut p = proc_in_loaded(COMBASE, b"CoTaskMemFree\0");
        if p.is_null() {
            p = proc_in_system(OLE32, b"CoTaskMemFree\0");
        }
        if p.is_null() {
            return;
        }
        unsafe {
            SLOT_CO_TASK_MEM_FREE.store(p, Ordering::Release);
            let f: CoTaskMemFreeFn = core::mem::transmute(p);
            f(pv)
        }
    }

    pub unsafe extern "system" fn resolve_co_increment_mta(cookie: *mut *mut c_void) -> HRESULT {
        let mut p = proc_in_system(COMBASE, b"CoIncrementMTAUsage\0");
        if p.is_null() {
            p = win7_co_increment_mta as *const () as *mut c_void;
        }
        unsafe {
            SLOT_CO_INCREMENT_MTA.store(p, Ordering::Release);
            let f: CoIncrementMtaFn = core::mem::transmute(p);
            f(cookie)
        }
    }

    pub unsafe extern "system" fn resolve_ro_originate_error_w(
        err: HRESULT,
        len: u32,
        msg: *const u16,
    ) -> BOOL {
        // Never call LoadLibrary just to record an error; if combase is already loaded, use it.
        let mut p = proc_in_loaded(COMBASE, b"RoOriginateErrorW\0");
        if p.is_null() {
            p = win7_ro_originate_error_w as *const () as *mut c_void;
        }
        unsafe {
            SLOT_RO_ORIGINATE_ERROR_W.store(p, Ordering::Release);
            let f: RoOriginateErrorWFn = core::mem::transmute(p);
            f(err, len, msg)
        }
    }

    pub unsafe extern "system" fn resolve_ro_get_activation_factory(
        class: *mut c_void,
        iid: *const c_void,
        out: *mut *mut c_void,
    ) -> HRESULT {
        let mut p = proc_in_system(COMBASE, b"RoGetActivationFactory\0");
        if p.is_null() {
            p = win7_ro_get_activation_factory as *const () as *mut c_void;
        }
        unsafe {
            SLOT_RO_GET_ACTIVATION_FACTORY.store(p, Ordering::Release);
            let f: RoGetActivationFactoryFn = core::mem::transmute(p);
            f(class, iid, out)
        }
    }

    pub unsafe extern "system" fn resolve_create_ras_on_file(
        path: *const u16,
        mode: DWORD,
        iid: *const c_void,
        out: *mut *mut c_void,
    ) -> HRESULT {
        let mut p = proc_in_system(SHCORE, b"CreateRandomAccessStreamOnFile\0");
        if p.is_null() {
            p = win7_create_ras_on_file as *const () as *mut c_void;
        }
        unsafe {
            SLOT_CREATE_RAS_ON_FILE.store(p, Ordering::Release);
            let f: CreateRasOnFileFn = core::mem::transmute(p);
            f(path, mode, iid, out)
        }
    }

    /// True if Windows WinRT activation (`RoGetActivationFactory`) is available (Windows 8+).
    pub fn has_winrt() -> bool {
        !proc_in_system(COMBASE, b"RoGetActivationFactory\0").is_null()
    }
}

#[cfg(windows)]
#[doc(hidden)]
pub mod __private {
    pub use super::imp::{
        resolve_co_create_ftm, resolve_co_increment_mta, resolve_co_task_mem_free,
        resolve_create_ras_on_file, resolve_precise_time, resolve_process_prng,
        resolve_ro_get_activation_factory, resolve_ro_originate_error_w, resolve_wait_on_address,
        resolve_wake_all, resolve_wake_single,
    };
}

/// Emits writable COMDAT `__imp_*` IAT shim slots directly into the calling binary or `cdylib`.
///
/// Defining these slots in the root binary/DLL object file guarantees the linker resolves them
/// before scanning `windows.rlib`, `windows-sys.rlib`, or `std.rlib` in every build profile
/// (`debug`, `release`, `tsf`, `dist`) on both `lld-link` and MSVC `link.exe`.
#[macro_export]
macro_rules! install {
    () => {
        #[cfg(all(windows, target_arch = "x86_64"))]
        ::core::arch::global_asm!(
            ".section .data$win7_WaitOnAddress,\"dw\",discard,__imp_WaitOnAddress",
            ".p2align 3",
            ".globl __imp_WaitOnAddress",
            "__imp_WaitOnAddress:",
            ".quad {wait}",

            ".section .data$win7_WakeByAddressSingle,\"dw\",discard,__imp_WakeByAddressSingle",
            ".p2align 3",
            ".globl __imp_WakeByAddressSingle",
            "__imp_WakeByAddressSingle:",
            ".quad {wake_single}",

            ".section .data$win7_WakeByAddressAll,\"dw\",discard,__imp_WakeByAddressAll",
            ".p2align 3",
            ".globl __imp_WakeByAddressAll",
            "__imp_WakeByAddressAll:",
            ".quad {wake_all}",

            ".section .data$win7_ProcessPrng,\"dw\",discard,__imp_ProcessPrng",
            ".p2align 3",
            ".globl __imp_ProcessPrng",
            "__imp_ProcessPrng:",
            ".quad {prng}",

            ".section .data$win7_GetSystemTimePreciseAsFileTime,\"dw\",discard,__imp_GetSystemTimePreciseAsFileTime",
            ".p2align 3",
            ".globl __imp_GetSystemTimePreciseAsFileTime",
            "__imp_GetSystemTimePreciseAsFileTime:",
            ".quad {precise_time}",

            ".section .data$win7_CoCreateFreeThreadedMarshaler,\"dw\",discard,__imp_CoCreateFreeThreadedMarshaler",
            ".p2align 3",
            ".globl __imp_CoCreateFreeThreadedMarshaler",
            "__imp_CoCreateFreeThreadedMarshaler:",
            ".quad {co_create_ftm}",

            ".section .data$win7_CoTaskMemFree,\"dw\",discard,__imp_CoTaskMemFree",
            ".p2align 3",
            ".globl __imp_CoTaskMemFree",
            "__imp_CoTaskMemFree:",
            ".quad {co_task_mem_free}",

            ".section .data$win7_CoIncrementMTAUsage,\"dw\",discard,__imp_CoIncrementMTAUsage",
            ".p2align 3",
            ".globl __imp_CoIncrementMTAUsage",
            "__imp_CoIncrementMTAUsage:",
            ".quad {co_increment_mta}",

            ".section .data$win7_RoOriginateErrorW,\"dw\",discard,__imp_RoOriginateErrorW",
            ".p2align 3",
            ".globl __imp_RoOriginateErrorW",
            "__imp_RoOriginateErrorW:",
            ".quad {ro_originate}",

            ".section .data$win7_RoGetActivationFactory,\"dw\",discard,__imp_RoGetActivationFactory",
            ".p2align 3",
            ".globl __imp_RoGetActivationFactory",
            "__imp_RoGetActivationFactory:",
            ".quad {ro_factory}",

            ".section .data$win7_CreateRandomAccessStreamOnFile,\"dw\",discard,__imp_CreateRandomAccessStreamOnFile",
            ".p2align 3",
            ".globl __imp_CreateRandomAccessStreamOnFile",
            "__imp_CreateRandomAccessStreamOnFile:",
            ".quad {ras_on_file}",

            wait = sym $crate::__private::resolve_wait_on_address,
            wake_single = sym $crate::__private::resolve_wake_single,
            wake_all = sym $crate::__private::resolve_wake_all,
            prng = sym $crate::__private::resolve_process_prng,
            precise_time = sym $crate::__private::resolve_precise_time,
            co_create_ftm = sym $crate::__private::resolve_co_create_ftm,
            co_task_mem_free = sym $crate::__private::resolve_co_task_mem_free,
            co_increment_mta = sym $crate::__private::resolve_co_increment_mta,
            ro_originate = sym $crate::__private::resolve_ro_originate_error_w,
            ro_factory = sym $crate::__private::resolve_ro_get_activation_factory,
            ras_on_file = sym $crate::__private::resolve_create_ras_on_file,
        );

        #[cfg(all(windows, target_arch = "x86"))]
        ::core::arch::global_asm!(
            ".section .data$win7_WaitOnAddress,\"dw\",discard,__imp__WaitOnAddress@16",
            ".p2align 2",
            ".globl __imp__WaitOnAddress@16",
            "__imp__WaitOnAddress@16:",
            ".long {wait}",

            ".section .data$win7_WakeByAddressSingle,\"dw\",discard,__imp__WakeByAddressSingle@4",
            ".p2align 2",
            ".globl __imp__WakeByAddressSingle@4",
            "__imp__WakeByAddressSingle@4:",
            ".long {wake_single}",

            ".section .data$win7_WakeByAddressAll,\"dw\",discard,__imp__WakeByAddressAll@4",
            ".p2align 2",
            ".globl __imp__WakeByAddressAll@4",
            "__imp__WakeByAddressAll@4:",
            ".long {wake_all}",

            ".section .data$win7_ProcessPrng,\"dw\",discard,__imp__ProcessPrng@8",
            ".p2align 2",
            ".globl __imp__ProcessPrng@8",
            "__imp__ProcessPrng@8:",
            ".long {prng}",

            ".section .data$win7_GetSystemTimePreciseAsFileTime,\"dw\",discard,__imp__GetSystemTimePreciseAsFileTime@4",
            ".p2align 2",
            ".globl __imp__GetSystemTimePreciseAsFileTime@4",
            "__imp__GetSystemTimePreciseAsFileTime@4:",
            ".long {precise_time}",

            ".section .data$win7_CoCreateFreeThreadedMarshaler,\"dw\",discard,__imp__CoCreateFreeThreadedMarshaler@8",
            ".p2align 2",
            ".globl __imp__CoCreateFreeThreadedMarshaler@8",
            "__imp__CoCreateFreeThreadedMarshaler@8:",
            ".long {co_create_ftm}",

            ".section .data$win7_CoTaskMemFree,\"dw\",discard,__imp__CoTaskMemFree@4",
            ".p2align 2",
            ".globl __imp__CoTaskMemFree@4",
            "__imp__CoTaskMemFree@4:",
            ".long {co_task_mem_free}",

            ".section .data$win7_CoIncrementMTAUsage,\"dw\",discard,__imp__CoIncrementMTAUsage@4",
            ".p2align 2",
            ".globl __imp__CoIncrementMTAUsage@4",
            "__imp__CoIncrementMTAUsage@4:",
            ".long {co_increment_mta}",

            ".section .data$win7_RoOriginateErrorW,\"dw\",discard,__imp__RoOriginateErrorW@12",
            ".p2align 2",
            ".globl __imp__RoOriginateErrorW@12",
            "__imp__RoOriginateErrorW@12:",
            ".long {ro_originate}",

            ".section .data$win7_RoGetActivationFactory,\"dw\",discard,__imp__RoGetActivationFactory@12",
            ".p2align 2",
            ".globl __imp__RoGetActivationFactory@12",
            "__imp__RoGetActivationFactory@12:",
            ".long {ro_factory}",

            ".section .data$win7_CreateRandomAccessStreamOnFile,\"dw\",discard,__imp__CreateRandomAccessStreamOnFile@16",
            ".p2align 2",
            ".globl __imp__CreateRandomAccessStreamOnFile@16",
            "__imp__CreateRandomAccessStreamOnFile@16:",
            ".long {ras_on_file}",

            wait = sym $crate::__private::resolve_wait_on_address,
            wake_single = sym $crate::__private::resolve_wake_single,
            wake_all = sym $crate::__private::resolve_wake_all,
            prng = sym $crate::__private::resolve_process_prng,
            precise_time = sym $crate::__private::resolve_precise_time,
            co_create_ftm = sym $crate::__private::resolve_co_create_ftm,
            co_task_mem_free = sym $crate::__private::resolve_co_task_mem_free,
            co_increment_mta = sym $crate::__private::resolve_co_increment_mta,
            ro_originate = sym $crate::__private::resolve_ro_originate_error_w,
            ro_factory = sym $crate::__private::resolve_ro_get_activation_factory,
            ras_on_file = sym $crate::__private::resolve_create_ras_on_file,
        );
    };
}

/// True if Windows WinRT activation is present on this OS (Windows 8/10/11).
pub fn has_winrt() -> bool {
    #[cfg(windows)]
    return imp::has_winrt();
    #[cfg(not(windows))]
    false
}

#[cfg(all(test, windows))]
crate::install!();

#[cfg(all(test, windows))]
mod tests {
    use super::imp::*;
    use core::ffi::c_void;
    use core::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::thread;
    use std::time::{Duration, Instant};

    #[test]
    fn win7_futex_sizes_and_immediate_return() {
        let v1: u8 = 7;
        let other1: u8 = 8;
        assert_eq!(unsafe { win7_wait_on_address((&raw const v1).cast(), (&raw const other1).cast(), 1, 100) }, 1);
        let v2: u16 = 0x1234;
        let other2: u16 = 0x1235;
        assert_eq!(unsafe { win7_wait_on_address((&raw const v2).cast(), (&raw const other2).cast(), 2, 100) }, 1);
        let v4: u32 = 42;
        let other4: u32 = 43;
        assert_eq!(unsafe { win7_wait_on_address((&raw const v4).cast(), (&raw const other4).cast(), 4, 100) }, 1);
        let v8: u64 = 0xDEAD_BEEF_CAFE_BABEu64;
        let other8: u64 = 0;
        assert_eq!(unsafe { win7_wait_on_address((&raw const v8).cast(), (&raw const other8).cast(), 8, 100) }, 1);
        // Invalid size fails immediately.
        assert_eq!(unsafe { win7_wait_on_address((&raw const v4).cast(), (&raw const v4).cast(), 3, 10) }, 0);
        // Zero timeout fails immediately when equal.
        assert_eq!(unsafe { win7_wait_on_address((&raw const v4).cast(), (&raw const v4).cast(), 4, 0) }, 0);
    }

    #[test]
    fn win7_futex_timeout_expires() {
        let v: u32 = 1;
        let cmp: u32 = 1;
        let t0 = Instant::now();
        let ok = unsafe { win7_wait_on_address((&raw const v).cast(), (&raw const cmp).cast(), 4, 30) };
        assert_eq!(ok, 0);
        assert!(t0.elapsed() >= Duration::from_millis(20));
    }

    #[test]
    fn win7_futex_wake_single_and_all() {
        let state = Arc::new(AtomicU32::new(0));
        let woken = Arc::new(AtomicUsize::new(0));
        let mut threads = Vec::new();
        for _ in 0..4 {
            let (s, w) = (state.clone(), woken.clone());
            threads.push(thread::spawn(move || {
                while s.load(Ordering::Acquire) == 0 {
                    let expected = 0u32;
                    let ok = unsafe {
                        win7_wait_on_address(
                            s.as_ptr().cast::<c_void>(),
                            (&raw const expected).cast(),
                            4,
                            5000,
                        )
                    };
                    assert_eq!(ok, 1);
                }
                w.fetch_add(1, Ordering::AcqRel);
            }));
        }
        thread::sleep(Duration::from_millis(20));
        // Wake one while value is still 0 (tests targeted wakeup) then release all.
        unsafe { win7_wake_by_address_single(state.as_ptr().cast()) };
        thread::sleep(Duration::from_millis(10));
        state.store(1, Ordering::Release);
        unsafe { win7_wake_by_address_all(state.as_ptr().cast()) };
        for t in threads {
            t.join().unwrap();
        }
        assert_eq!(woken.load(Ordering::Acquire), 4);
    }

    #[test]
    fn win7_futex_no_lost_wakeups_under_contention() {
        // Two distinct addresses (which may collide in shards) woken concurrently.
        let a = Arc::new(AtomicU32::new(0));
        let b = Arc::new(AtomicU32::new(0));
        let (a1, b1) = (a.clone(), b.clone());
        let ta = thread::spawn(move || {
            for round in 1..=200u32 {
                let mut cur = a1.load(Ordering::Acquire);
                while cur < round {
                    unsafe {
                        win7_wait_on_address(
                            a1.as_ptr().cast(),
                            (&raw const cur).cast(),
                            4,
                            5000,
                        );
                    }
                    cur = a1.load(Ordering::Acquire);
                }
            }
        });
        let tb = thread::spawn(move || {
            for round in 1..=200u32 {
                let mut cur = b1.load(Ordering::Acquire);
                while cur < round {
                    unsafe {
                        win7_wait_on_address(
                            b1.as_ptr().cast(),
                            (&raw const cur).cast(),
                            4,
                            5000,
                        );
                    }
                    cur = b1.load(Ordering::Acquire);
                }
            }
        });
        for round in 1..=200u32 {
            a.store(round, Ordering::Release);
            unsafe { win7_wake_by_address_single(a.as_ptr().cast()) };
            b.store(round, Ordering::Release);
            unsafe { win7_wake_by_address_single(b.as_ptr().cast()) };
        }
        ta.join().unwrap();
        tb.join().unwrap();
    }

    #[test]
    fn win7_process_prng_fills_entropy() {
        let mut buf = [0u8; 64];
        assert_eq!(unsafe { win7_process_prng(buf.as_mut_ptr(), buf.len()) }, 1);
        assert!(buf.iter().any(|&b| b != 0));
    }

    #[test]
    fn shimmed_std_sync_and_time_work() {
        let m = std::sync::Mutex::new(0u32);
        *m.lock().unwrap() += 1;
        assert_eq!(*m.lock().unwrap(), 1);
        let now = std::time::SystemTime::now();
        assert!(now.duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() > 1_700_000_000);
    }
}
