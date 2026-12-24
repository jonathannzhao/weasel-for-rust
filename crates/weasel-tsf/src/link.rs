// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The connection to the server: sessions, reconnecting, and the answers that have not
//! reached the document yet.
use crate::service::Service;
use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};
use weasel_ipc::{Client, Context, KeyEvent, Request, Response, WString};
use windows::Win32::UI::TextServices::ITfContext;

/// A server that needs this long to answer or to refuse is hung or overloaded. Leave the
/// application alone for a while instead of freezing it at every key.
const SLOW: Duration = Duration::from_millis(250);
const QUIET: Duration = Duration::from_secs(2);
/// Like the original: that many key events without a server start one.
const FAILURES_BEFORE_LAUNCH: u32 = 6;

pub struct Link {
    client: RefCell<Client>,
    pipe: String,
    app: String,
    failures: Cell<u32>,
    quiet_until: Cell<Option<Instant>>,
    waiting: RefCell<Answer>,
}

/// What the server said and no edit session has carried out yet. Several answers can pile up
/// while the application postpones our edit sessions, so commits are joined, never replaced.
#[derive(Default)]
pub struct Answer {
    pub commit: WString,
    pub context: Context,
    pub inline_preedit: bool,
    /// False if nothing arrived since the last edit session.
    pub fresh: bool,
}

impl Link {
    pub fn new(pipe: String, app: String) -> Link {
        Link {
            client: RefCell::new(Client::with_pipe_name(&pipe)),
            pipe,
            app,
            failures: Cell::new(0),
            quiet_until: Cell::new(None),
            waiting: RefCell::default(),
        }
    }
    pub fn take_answer(&self) -> Answer {
        self.waiting.take()
    }
    pub fn has_commit(&self) -> bool {
        !self.waiting.borrow().commit.is_empty()
    }
    /// Is there anything an edit session would have to do?
    pub fn has_answer(&self) -> bool {
        let w = self.waiting.borrow();
        w.fresh || !w.commit.is_empty()
    }
    pub fn end_session(&self) {
        let mut c = self.client.borrow_mut();
        c.end_session();
        c.disconnect();
        self.waiting.take();
    }
    fn note_duration(&self, since: Instant) -> bool {
        let slow = since.elapsed() >= SLOW;
        if slow {
            self.quiet_until.set(Some(Instant::now() + QUIET));
        }
        slow
    }
}

impl Service {
    /// Counterpart of `_EnsureServerConnected`, without its extra round trip per key: a dead
    /// connection shows when it is used.
    pub fn ensure_session(&self) -> bool {
        {
            let c = self.link.client.borrow();
            if c.connected() && c.session() != 0 {
                return true;
            }
        }
        if self.reconnect() {
            self.link.failures.set(0);
            return true;
        }
        let failures = self.link.failures.get() + 1;
        if failures >= FAILURES_BEFORE_LAUNCH {
            self.link.failures.set(0);
            if !self.is_secure_mode() {
                self.env.launch_server();
            }
        } else {
            self.link.failures.set(failures);
        }
        false
    }

    fn reconnect(&self) -> bool {
        // Whatever was being composed lived in the session that is gone.
        self.forget_engine_state();
        if self.link.quiet_until.get().is_some_and(|t| Instant::now() < t) {
            return false;
        }
        self.link.quiet_until.set(None);
        let begin = Instant::now();
        // A new client, because an old one refuses to try again for a moment after an error.
        // Trying is cheap: without a server it fails in microseconds.
        let mut client = Client::with_pipe_name(&self.link.pipe);
        let welcome = if client.connect(None) { client.start_session(&self.link.app) } else { None };
        let ok = client.session() != 0;
        *self.link.client.borrow_mut() = client;
        self.link.note_duration(begin);
        if let Some(r) = welcome {
            self.receive_state(r);
            self.update_language_bar();
        }
        ok
    }

    fn forget_engine_state(&self) {
        self.status.borrow_mut().composing = false;
        self.link.waiting.take();
    }

    /// Sends a key, with the text before the caret if a word may begin. `None`: there is no server,
    /// the key belongs to the application.
    pub fn ask_key(&self, key: KeyEvent, context: Option<&ITfContext>) -> Option<bool> {
        for retry in [true, false] {
            if !self.ensure_session() {
                return None;
            }
            // read again for a second try: the server has forgotten that a word was begun
            let before = context.and_then(|c| self.text_before(c, key));
            let begin = Instant::now();
            let answer = self.link.client.borrow_mut().process_key_event_after(key, before);
            match answer {
                // Every answer to a living session carries the status. One without it means
                // the server forgot us, as it does after deploying.
                Some(r) if r.status.is_some() || self.link.client.borrow_mut().echo() => {
                    let eaten = r.result != 0;
                    self.receive(r);
                    return Some(eaten);
                }
                _ => {
                    self.link.client.borrow_mut().disconnect();
                    self.forget_engine_state();
                    if self.link.note_duration(begin) || !retry {
                        return None;
                    }
                }
            }
        }
        None
    }

    /// Any other request. Without a session nothing is sent, as in the original.
    pub fn ask(&self, request: Request) -> Option<Response> {
        let mut c = self.link.client.borrow_mut();
        if !c.connected() || c.session() == 0 {
            return None;
        }
        let begin = Instant::now();
        let answer = c.send(request);
        if answer.is_none() {
            self.link.note_duration(begin);
        }
        answer
    }

    /// Takes everything an answer says; the next edit session carries it out.
    pub fn receive(&self, mut r: Response) {
        let commit = r.commit.take();
        let had_status = r.status.is_some();
        let context = Context {
            preedit: r.preedit.take().unwrap_or_default(),
            aux: r.aux.take().unwrap_or_default(),
            cinfo: r.cinfo.take().unwrap_or_default(),
        };
        let inline_preedit = r.inline_preedit;
        self.receive_state(r);
        let mut w = self.link.waiting.borrow_mut();
        if let Some(c) = commit {
            w.commit.extend_from_slice(&c);
        }
        if had_status {
            w.context = context;
            w.inline_preedit = inline_preedit;
            w.fresh = true;
        }
    }

    /// Takes only status and style.
    pub fn receive_state(&self, r: Response) {
        if let Some(s) = r.status {
            *self.status.borrow_mut() = s;
        }
        if let Some(s) = r.style {
            *self.style.borrow_mut() = *s;
        }
    }
}
