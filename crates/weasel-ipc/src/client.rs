// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Client side: runs inside every application the user types in, so it must never
//! block for long, never panic and never leave a handle behind.
use crate::codec::Writer;
use crate::proto::*;
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::IO::*;
use windows_sys::Win32::System::Pipes::*;
use windows_sys::Win32::System::Threading::*;

/// A reply normally takes microseconds. Past this the server is considered hung.
const REPLY_TIMEOUT_MS: u32 = 1000;
/// Deploying may legitimately take a while.
const MAINTENANCE_TIMEOUT_MS: u32 = 60_000;
/// After a failed attempt, leave the application alone for a moment.
const RETRY_INTERVAL: Duration = Duration::from_millis(500);

pub struct Client {
    pipe: HANDLE,
    event: HANDLE,
    session: u32,
    last_failure: Option<Instant>,
    out: Writer,
    inb: Vec<u8>,
    pipe_name: Vec<u16>,
}
// The handles are only used through &mut self.
unsafe impl Send for Client {}

impl Default for Client {
    fn default() -> Self {
        Self::new()
    }
}

impl Client {
    pub fn new() -> Self {
        Self::with_pipe_name(&crate::pipe_name())
    }
    pub fn with_pipe_name(name: &str) -> Self {
        Client {
            pipe: INVALID_HANDLE_VALUE,
            event: null_mut(),
            session: 0,
            last_failure: None,
            out: Writer::default(),
            inb: vec![0; 16 * 1024],
            pipe_name: name.encode_utf16().chain([0]).collect(),
        }
    }
    pub fn session(&self) -> u32 {
        self.session
    }
    pub fn connected(&self) -> bool {
        self.pipe != INVALID_HANDLE_VALUE
    }

    /// Connects if necessary. `launcher` starts the server process when nobody listens;
    /// it is called at most once per attempt and attempts are rate limited.
    pub fn connect(&mut self, launcher: Option<&dyn Fn() -> bool>) -> bool {
        if self.connected() {
            return true;
        }
        if self.last_failure.is_some_and(|t| t.elapsed() < RETRY_INTERVAL) {
            return false;
        }
        if self.try_connect() {
            return true;
        }
        if let Some(launch) = launcher
            && launch()
        {
            let deadline = Instant::now() + Duration::from_millis(800);
            while Instant::now() < deadline {
                if self.try_connect() {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(15));
            }
        }
        self.last_failure = Some(Instant::now());
        false
    }

    fn try_connect(&mut self) -> bool {
        unsafe {
            for _ in 0..3 {
                let h = CreateFileW(
                    self.pipe_name.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    0,
                    null(),
                    OPEN_EXISTING,
                    // The server may learn who we are but must not act on our behalf.
                    FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                    null_mut(),
                );
                if h != INVALID_HANDLE_VALUE {
                    let mode = PIPE_READMODE_MESSAGE;
                    if SetNamedPipeHandleState(h, &mode, null(), null()) == 0 {
                        CloseHandle(h);
                        return false;
                    }
                    if self.event.is_null() {
                        self.event = CreateEventW(null(), 1, 0, null());
                        if self.event.is_null() {
                            CloseHandle(h);
                            return false;
                        }
                    }
                    self.pipe = h;
                    self.last_failure = None;
                    return true;
                }
                if GetLastError() != ERROR_PIPE_BUSY || WaitNamedPipeW(self.pipe_name.as_ptr(), 100) == 0 {
                    return false;
                }
            }
        }
        false
    }

    pub fn disconnect(&mut self) {
        if self.connected() {
            unsafe { CloseHandle(self.pipe) };
            self.pipe = INVALID_HANDLE_VALUE;
        }
        self.session = 0;
    }

    /// Waits for `ov`, cancelling it on timeout. Returns the byte count and the error code.
    unsafe fn finish(&self, ok: i32, ov: &mut OVERLAPPED, timeout: u32) -> (u32, u32) {
        unsafe {
            let mut n = 0u32;
            if ok == 0 {
                let e = GetLastError();
                if e != ERROR_IO_PENDING && e != ERROR_MORE_DATA {
                    return (0, e);
                }
                if e == ERROR_IO_PENDING && WaitForSingleObject(self.event, timeout) != WAIT_OBJECT_0 {
                    CancelIoEx(self.pipe, ov);
                    // the kernel still owns `ov` and the buffers until this returns
                    GetOverlappedResult(self.pipe, ov, &mut n, 1);
                    return (0, WAIT_TIMEOUT);
                }
            }
            if GetOverlappedResult(self.pipe, ov, &mut n, 1) == 0 { (n, GetLastError()) } else { (n, 0) }
        }
    }

    fn transact(&mut self, request: Request, timeout: u32) -> Option<Response> {
        if !self.connected() {
            return None;
        }
        Message { session: self.session, request }.encode(&mut self.out);
        unsafe {
            let mut ov: OVERLAPPED = std::mem::zeroed();
            ov.hEvent = self.event;
            ResetEvent(self.event);
            let ok = TransactNamedPipe(
                self.pipe,
                self.out.buf.as_ptr() as *const _,
                self.out.buf.len() as u32,
                self.inb.as_mut_ptr() as *mut _,
                self.inb.len() as u32,
                null_mut(),
                &mut ov,
            );
            let (mut len, mut err) = self.finish(ok, &mut ov, timeout);
            while err == ERROR_MORE_DATA {
                let have = len as usize;
                if self.inb.len() >= 4 << 20 {
                    break;
                }
                self.inb.resize(self.inb.len() * 2, 0);
                let mut ov: OVERLAPPED = std::mem::zeroed();
                ov.hEvent = self.event;
                ResetEvent(self.event);
                let ok = ReadFile(
                    self.pipe,
                    self.inb.as_mut_ptr().add(have) as *mut _,
                    (self.inb.len() - have) as u32,
                    null_mut(),
                    &mut ov,
                );
                let (n, e) = self.finish(ok, &mut ov, timeout);
                len += n;
                err = e;
            }
            if err != 0 {
                self.disconnect();
                self.last_failure = Some(Instant::now());
                return None;
            }
            let r = Response::decode(&self.inb[..len as usize]);
            if r.is_none() {
                self.disconnect();
            }
            r
        }
    }

    pub fn echo(&mut self) -> bool {
        self.session != 0 && self.transact(Request::Echo, REPLY_TIMEOUT_MS).is_some_and(|r| r.result == self.session)
    }
    /// On success `session()` is non-zero. The reply carries the initial status and style.
    pub fn start_session(&mut self, client_app: &str) -> Option<Response> {
        let r = self.transact(Request::StartSession { client_app: client_app.to_lowercase() }, REPLY_TIMEOUT_MS)?;
        self.session = r.result;
        Some(r)
    }
    pub fn end_session(&mut self) {
        if self.session != 0 {
            self.transact(Request::EndSession, REPLY_TIMEOUT_MS);
            self.session = 0;
        }
    }
    /// `None` means the server is gone: treat the key as not handled.
    pub fn process_key_event(&mut self, key: KeyEvent) -> Option<Response> {
        self.process_key_event_after(key, None)
    }
    /// The same with the text before the caret, if that is known. It matters only for the key that
    /// begins a composition.
    pub fn process_key_event_after(&mut self, key: KeyEvent, before: Option<TextBefore>) -> Option<Response> {
        if self.session == 0 {
            return None;
        }
        let request = match before {
            Some(before) => Request::ProcessKeyEventAfter { key, before },
            None => Request::ProcessKeyEvent(key),
        };
        self.transact(request, REPLY_TIMEOUT_MS)
    }
    /// Asks for something that is not about a key: see `Request::Call`.
    pub fn call(&mut self, text: &str) -> Option<String> {
        self.send(Request::Call(text.to_string()))?.commit.map(|t| crate::types::from_w(&t))
    }
    /// Any other request that belongs to the current session.
    pub fn send(&mut self, request: Request) -> Option<Response> {
        let timeout = match request {
            Request::StartMaintenance | Request::EndMaintenance => MAINTENANCE_TIMEOUT_MS,
            _ => REPLY_TIMEOUT_MS,
        };
        self.transact(request, timeout)
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.disconnect();
        if !self.event.is_null() {
            unsafe { CloseHandle(self.event) };
        }
    }
}
