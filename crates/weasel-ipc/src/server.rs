// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Server side: one completion port, one thread. The thread that waits for requests is
//! the thread that owns the engine, so a key press needs no lock and no thread hand-over
//! inside the server.
use crate::codec::Writer;
use crate::proto::*;
use crate::types::from_w;
use std::io;
use std::ptr::{null, null_mut};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Security::Authorization::*;
use windows_sys::Win32::Security::*;
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::IO::*;
use windows_sys::Win32::System::Pipes::*;
use windows_sys::Win32::System::Threading::*;

/// Listening instances kept ready, so that several applications can connect at once.
const SPARE_INSTANCES: usize = 4;
const BUFFER: usize = 4 * 1024;
/// So long nothing must have come in before the server turns to what can wait. The text service
/// reports the place of the caret right after the first answer of a word, and the candidates
/// appear after that.
const QUIET_MS: u32 = 5;
/// So many steps of `Handler::after_answer` in a row, about a second, and the job is taken for one
/// that never ends.
const MOST_STEPS: u32 = 300;
const KEY_WAKE: usize = usize::MAX;
const KEY_STOP: usize = usize::MAX - 1;

pub type ConnId = usize;
pub type Task<H> = Box<dyn FnOnce(&mut H) + Send>;

pub trait Handler: Sized {
    fn on_message(&mut self, conn: ConnId, msg: Message) -> Response;
    /// The answer to the last message of this connection has been handed over, or nobody is there any more to take it, and
    /// nothing else has come in for a moment: time for what nobody should have to wait for. What comes in now waits, so
    /// long jobs go in steps. True if there is more to do.
    fn after_answer(&mut self, _conn: ConnId) -> bool {
        false
    }
    /// The client process went away or closed its end.
    fn on_disconnect(&mut self, conn: ConnId);
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    Connecting,
    Reading,
    Writing,
}

struct Conn {
    /// Must stay first: completions hand back a pointer to it.
    ov: OVERLAPPED,
    pipe: HANDLE,
    state: State,
    id: ConnId,
    buf: Vec<u8>,
    have: usize,
    out: Writer,
}

struct Port(HANDLE);
unsafe impl Send for Port {}
unsafe impl Sync for Port {}
impl Drop for Port {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

/// Lets other threads run code on the engine thread.
pub struct Remote<H> {
    port: Arc<Port>,
    tx: Sender<Task<H>>,
}
impl<H> Clone for Remote<H> {
    fn clone(&self) -> Self {
        Remote { port: self.port.clone(), tx: self.tx.clone() }
    }
}
impl<H> Remote<H> {
    pub fn post(&self, task: impl FnOnce(&mut H) + Send + 'static) {
        if self.tx.send(Box::new(task)).is_ok() {
            unsafe { PostQueuedCompletionStatus(self.port.0, 0, KEY_WAKE, null_mut()) };
        }
    }
    pub fn stop(&self) {
        unsafe { PostQueuedCompletionStatus(self.port.0, 0, KEY_STOP, null_mut()) };
    }
}

pub struct PipeServer<H> {
    port: Arc<Port>,
    name: Vec<u16>,
    sd: PSECURITY_DESCRIPTOR,
    conns: Vec<Option<Box<Conn>>>,
    tx: Sender<Task<H>>,
    rx: Receiver<Task<H>>,
    /// First instance is created exclusively, which proves nobody squats on the name.
    first: bool,
    /// Connections with an answer that `Handler::after_answer` has not been told of.
    answered: Vec<ConnId>,
}

// Handles and kernel-owned buffers travel with the server; tasks are `Send` already.
unsafe impl<H> Send for PipeServer<H> {}

/// Full access for the current user, SYSTEM and sandboxed (AppContainer) processes of that
/// user; low integrity label so that protected-mode applications can connect.
fn security_descriptor() -> io::Result<PSECURITY_DESCRIPTOR> {
    unsafe {
        let mut token = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut buf = [0u64; 32];
        let mut n = 0;
        let ok = GetTokenInformation(token, TokenUser, buf.as_mut_ptr() as *mut _, size_of_val(&buf) as u32, &mut n);
        CloseHandle(token);
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        let user = &*(buf.as_ptr() as *const TOKEN_USER);
        let mut sid: *mut u16 = null_mut();
        if ConvertSidToStringSidW(user.User.Sid, &mut sid) == 0 {
            return Err(io::Error::last_os_error());
        }
        let len = (0..).take_while(|&i| *sid.add(i) != 0).count();
        let sid_text = from_w(std::slice::from_raw_parts(sid, len));
        LocalFree(sid as *mut _);
        let mut sd = null_mut();
        // AppContainer ("AC", S-1-15-2-1) was added in Windows 8; fall back to SYSTEM + user + low integrity on Windows 7.
        let sddls = [
            format!("S:(ML;;NW;;;LW)D:(A;;FA;;;SY)(A;;FA;;;{sid_text})(A;;FA;;;AC)"),
            format!("S:(ML;;NW;;;LW)D:(A;;FA;;;SY)(A;;FA;;;{sid_text})"),
        ];
        for text in &sddls {
            let sddl: Vec<u16> = text.encode_utf16().chain([0]).collect();
            if ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(), SDDL_REVISION_1, &mut sd, null_mut())
                != 0
            {
                return Ok(sd);
            }
        }
        Err(io::Error::last_os_error())
    }
}

impl<H: Handler> PipeServer<H> {
    pub fn new(pipe_name: &str) -> io::Result<Self> {
        let sd = security_descriptor()?;
        let port = unsafe { CreateIoCompletionPort(INVALID_HANDLE_VALUE, null_mut(), 0, 1) };
        if port.is_null() {
            return Err(io::Error::last_os_error());
        }
        let (tx, rx) = channel();
        let mut s = PipeServer {
            port: Arc::new(Port(port)),
            name: pipe_name.encode_utf16().chain([0]).collect(),
            sd,
            conns: Vec::new(),
            tx,
            rx,
            first: true,
            answered: Vec::new(),
        };
        for _ in 0..SPARE_INSTANCES {
            s.listen()?;
        }
        Ok(s)
    }

    pub fn remote(&self) -> Remote<H> {
        Remote { port: self.port.clone(), tx: self.tx.clone() }
    }

    fn listen(&mut self) -> io::Result<()> {
        unsafe {
            let sa = SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: self.sd,
                bInheritHandle: 0,
            };
            let first = if self.first { FILE_FLAG_FIRST_PIPE_INSTANCE } else { 0 };
            let pipe = CreateNamedPipeW(
                self.name.as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | first,
                PIPE_TYPE_MESSAGE | PIPE_READMODE_MESSAGE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                PIPE_UNLIMITED_INSTANCES,
                BUFFER as u32,
                BUFFER as u32,
                0,
                &sa,
            );
            if pipe == INVALID_HANDLE_VALUE {
                return Err(io::Error::last_os_error());
            }
            self.first = false;
            let id = match self.conns.iter().position(|c| c.is_none()) {
                Some(i) => i,
                None => {
                    self.conns.push(None);
                    self.conns.len() - 1
                }
            };
            if CreateIoCompletionPort(pipe, self.port.0, id, 0).is_null() {
                let e = io::Error::last_os_error();
                CloseHandle(pipe);
                return Err(e);
            }
            let mut c = Box::new(Conn {
                ov: std::mem::zeroed(),
                pipe,
                state: State::Connecting,
                id,
                buf: vec![0; BUFFER],
                have: 0,
                out: Writer::default(),
            });
            if ConnectNamedPipe(pipe, &mut c.ov) == 0 {
                match GetLastError() {
                    ERROR_IO_PENDING => {}
                    // a client slipped in between create and connect, or came and went again: no completion is queued
                    ERROR_PIPE_CONNECTED | ERROR_NO_DATA => {
                        PostQueuedCompletionStatus(self.port.0, 0, id, &c.ov);
                    }
                    e => {
                        CloseHandle(pipe);
                        return Err(io::Error::from_raw_os_error(e as i32));
                    }
                }
            }
            self.conns[id] = Some(c);
            Ok(())
        }
    }
    /// As many instances wait for clients as at the beginning. If one cannot be made, for want of handles, the others still
    /// serve, and whoever comes or goes next is a reason to try again.
    fn keep_waiting(&mut self) {
        let waiting = self.conns.iter().flatten().filter(|c| c.state == State::Connecting).count();
        for _ in waiting..SPARE_INSTANCES {
            if self.listen().is_err() {
                break;
            }
        }
    }

    /// Queues the next read. Returns false when the connection is finished.
    unsafe fn read(c: &mut Conn) -> bool {
        unsafe {
            c.state = State::Reading;
            c.ov = std::mem::zeroed();
            let room = (c.buf.len() - c.have) as u32;
            let ok = ReadFile(c.pipe, c.buf.as_mut_ptr().add(c.have), room, null_mut(), &mut c.ov);
            // ERROR_MORE_DATA also delivers a completion packet
            ok != 0 || matches!(GetLastError(), ERROR_IO_PENDING | ERROR_MORE_DATA)
        }
    }

    unsafe fn write(c: &mut Conn) -> bool {
        unsafe {
            c.state = State::Writing;
            c.ov = std::mem::zeroed();
            let ok = WriteFile(c.pipe, c.out.buf.as_ptr(), c.out.buf.len() as u32, null_mut(), &mut c.ov);
            ok != 0 || GetLastError() == ERROR_IO_PENDING
        }
    }

    fn close(&mut self, id: ConnId, handler: &mut H) {
        if let Some(c) = self.conns[id].take() {
            if let Some(i) = self.answered.iter().position(|a| *a == id) {
                self.answered.remove(i);
                handler.after_answer(id);
            }
            // No operation is pending here: `close` only runs from that connection's own
            // completion, or after a request failed to start.
            unsafe { CloseHandle(c.pipe) };
            if c.state != State::Connecting {
                handler.on_disconnect(id);
            }
        }
    }

    /// Serves until `Remote::stop`.
    pub fn run(&mut self, handler: &mut H) {
        let mut steps = 0; // of `after_answer` since something has come in
        loop {
            let (mut n, mut key, mut ov) = (0u32, 0usize, null_mut::<OVERLAPPED>());
            let patience = match (self.answered.is_empty(), steps) {
                (true, _) => INFINITE,
                (_, 0) => QUIET_MS,
                _ => 0, // in the middle of a job: only look whether something has come in
            };
            let ok = unsafe { GetQueuedCompletionStatus(self.port.0, &mut n, &mut key, &mut ov, patience) };
            let err = if ok == 0 { unsafe { GetLastError() } } else { 0 };
            if ov.is_null() && err == WAIT_TIMEOUT && !self.answered.is_empty() {
                // one at a time, so that a key waits for one of them at most
                let id = self.answered.remove(0);
                steps += 1;
                if handler.after_answer(id) && steps < MOST_STEPS {
                    self.answered.insert(0, id);
                } else {
                    steps = 0;
                }
                continue;
            }
            steps = 0;
            if ov.is_null() {
                match key {
                    KEY_WAKE => {
                        while let Ok(task) = self.rx.try_recv() {
                            task(handler);
                        }
                    }
                    KEY_STOP => return self.answered.drain(..).for_each(|id| _ = handler.after_answer(id)),
                    _ => {}
                }
                continue;
            }
            let Some(mut c) = self.conns.get_mut(key).and_then(Option::take) else { continue };
            debug_assert_eq!(c.id, key);
            let was_connecting = c.state == State::Connecting;
            // a client may be gone before its answer: what the message has left to do is done all the same
            let mut answered = c.state == State::Writing;
            let alive = match c.state {
                State::Connecting => err == 0 && unsafe { Self::read(&mut c) },
                State::Reading => {
                    c.have += n as usize;
                    if err == ERROR_MORE_DATA {
                        if c.have >= 1 << 20 {
                            false
                        } else {
                            let len = c.buf.len() * 2;
                            c.buf.resize(len, 0);
                            unsafe { Self::read(&mut c) }
                        }
                    } else if err != 0 || n == 0 {
                        false
                    } else {
                        let msg = Message::decode(&c.buf[..c.have]);
                        c.have = 0;
                        match msg {
                            Some(msg) => {
                                handler.on_message(key, msg).encode(&mut c.out);
                                let on_its_way = unsafe { Self::write(&mut c) };
                                answered = !on_its_way;
                                on_its_way
                            }
                            None => false,
                        }
                    }
                }
                State::Writing => err == 0 && unsafe { Self::read(&mut c) },
            };
            self.conns[key] = Some(c);
            if answered && !self.answered.contains(&key) {
                self.answered.push(key);
            }
            if !alive {
                self.close(key, handler);
            }
            if was_connecting || !alive {
                self.keep_waiting();
            }
        }
    }

}

impl<H> Drop for PipeServer<H> {
    fn drop(&mut self) {
        unsafe {
            for c in self.conns.iter().flatten() {
                CancelIoEx(c.pipe, null());
            }
            // Drain so the kernel no longer references any OVERLAPPED before it is freed.
            let mut pending = self.conns.iter().flatten().count();
            while pending > 0 {
                let (mut n, mut key, mut ov) = (0u32, 0usize, null_mut::<OVERLAPPED>());
                GetQueuedCompletionStatus(self.port.0, &mut n, &mut key, &mut ov, 200);
                if ov.is_null() && key != KEY_WAKE && key != KEY_STOP {
                    break; // timed out
                }
                if !ov.is_null() {
                    pending -= 1;
                }
            }
            for c in self.conns.drain(..).flatten() {
                CloseHandle(c.pipe);
                if pending > 0 {
                    std::mem::forget(c); // better leak than let the kernel write to freed memory
                }
            }
            LocalFree(self.sd);
        }
    }
}
