// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! A server on a private pipe with a toy engine behind it. It follows the engine's habits
//! that matter to the text service: which keys it consumes and what comes with the answer.
#![allow(dead_code)]
use std::collections::HashMap;
use std::sync::atomic::*;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use weasel_ipc::server::*;
use weasel_ipc::*;

pub const RELEASE: u32 = 1 << 14;
const PAGE: usize = 5;

/// Knobs and records shared with the test.
#[derive(Default)]
pub struct Shared {
    pub inline_preedit: AtomicBool,
    pub paging_on_scroll: AtomicBool,
    /// Table-style input: a fifth letter commits the first four at once.
    pub auto_commit: AtomicBool,
    /// Milliseconds every key takes.
    pub delay: AtomicU64,
    /// Answers without any content to mouse selections, like the original server.
    pub silent_select: AtomicBool,
    /// Answers a call for the menu as if there were none.
    pub no_menu: AtomicBool,
    pub log: Mutex<Vec<(u32, Request)>>,
    pub sessions: AtomicUsize,
}
impl Shared {
    pub fn keys(&self) -> Vec<(u32, u32)> {
        let log = self.log.lock().unwrap();
        log.iter()
            .filter_map(|(_, r)| match r {
                Request::ProcessKeyEvent(k) | Request::ProcessKeyEventAfter { key: k, .. } => Some((k.keycode, k.mask)),
                _ => None,
            })
            .collect()
    }
    /// The keys that came with the text before the caret, and that text.
    pub fn texts(&self) -> Vec<(char, String)> {
        let log = self.log.lock().unwrap();
        log.iter()
            .filter_map(|(_, r)| match r {
                Request::ProcessKeyEventAfter { key, before } => Some((char::from_u32(key.keycode)?, before.to_string())),
                _ => None,
            })
            .collect()
    }
    pub fn requests(&self) -> Vec<Request> {
        self.log.lock().unwrap().iter().map(|(_, r)| r.clone()).collect()
    }
    pub fn clear(&self) {
        self.log.lock().unwrap().clear();
    }
}

#[derive(Default)]
struct Session {
    input: String,
    highlighted: usize,
    page: i32,
    ascii: bool,
    shift_alone: bool,
    style_sent: bool,
}

/// The i-th candidate for what was typed.
pub fn candidate(input: &str, page: i32, i: usize) -> String {
    match (input, page, i) {
        ("nihao", 0, 0) => "你好".into(),
        ("hao", 0, 0) => "好".into(),
        _ => format!("〔{input}{}〕", page as usize * PAGE + i),
    }
}

struct Engine {
    shared: Arc<Shared>,
    sessions: HashMap<u32, (ConnId, Session)>,
    next: u32,
}
impl Engine {
    fn answer(&mut self, id: u32, handled: bool, commit: Option<String>) -> Response {
        let shared = self.shared.clone();
        let Some((_, s)) = self.sessions.get_mut(&id) else { return Response::default() };
        let composing = !s.input.is_empty();
        let text = |t: String| Text::new(w(&t));
        let inline_preedit = shared.inline_preedit.load(Ordering::Relaxed);
        let style = (!std::mem::replace(&mut s.style_sent, true)).then(|| {
            Box::new(UIStyle {
                inline_preedit,
                paging_on_scroll: shared.paging_on_scroll.load(Ordering::Relaxed),
                font_point: 14,
                ..Default::default()
            })
        });
        Response {
            result: handled as u32,
            commit: commit.map(|c| w(&c)),
            status: Some(Status {
                schema_id: w("toy"),
                ascii_mode: s.ascii,
                composing,
                ..Default::default()
            }),
            preedit: composing.then(|| {
                let n = s.input.len() as i32;
                Text {
                    str: w(&s.input),
                    attributes: vec![TextAttribute {
                        range: TextRange { start: 0, end: n, cursor: n },
                        ty: TextAttributeType::Highlighted,
                    }],
                }
            }),
            aux: None,
            cinfo: composing.then(|| CandidateInfo {
                current_page: s.page,
                highlighted: s.highlighted as i32,
                candies: (0..PAGE).map(|i| text(candidate(&s.input, s.page, i))).collect(),
                comments: (0..PAGE).map(|_| text(String::new())).collect(),
                labels: (1..=PAGE).map(|i| text(i.to_string())).collect(),
                ..Default::default()
            }),
            inline_preedit,
            style,
        }
    }

    fn key(&mut self, id: u32, key: KeyEvent) -> Response {
        std::thread::sleep(std::time::Duration::from_millis(self.shared.delay.load(Ordering::Relaxed)));
        let auto_commit = self.shared.auto_commit.load(Ordering::Relaxed);
        let Some((_, s)) = self.sessions.get_mut(&id) else { return Response::default() };
        let is_shift = matches!(key.keycode, 0xffe1 | 0xffe2);
        if key.mask & RELEASE != 0 {
            let mut commit = None;
            if is_shift && std::mem::take(&mut s.shift_alone) {
                s.ascii = !s.ascii;
                if !s.input.is_empty() {
                    commit = Some(std::mem::take(&mut s.input)); // "commit_code"
                }
            }
            return self.answer(id, false, commit);
        }
        s.shift_alone = is_shift;
        if key.keycode == 0xffe5 {
            // Caps Lock bound to the mode switch: consumed, and it commits what is there
            s.ascii = !s.ascii;
            let commit = (!s.input.is_empty()).then(|| std::mem::take(&mut s.input));
            return self.answer(id, true, commit);
        }
        if key.keycode == 0 || s.ascii || is_shift || key.mask & 0b1100 != 0 {
            return self.answer(id, false, None);
        }
        let composing = !s.input.is_empty();
        let mut commit = None;
        let handled = match key.keycode {
            c @ 0x61..=0x7a => {
                if auto_commit && s.input.len() == 4 {
                    commit = Some(candidate(&std::mem::take(&mut s.input), 0, 0));
                }
                s.input.push(c as u8 as char);
                (s.page, s.highlighted) = (0, 0);
                true
            }
            0x2c => {
                let first = composing.then(|| candidate(&std::mem::take(&mut s.input), s.page, s.highlighted));
                commit = Some(first.unwrap_or_default() + "，");
                true
            }
            0x20 if composing => {
                commit = Some(candidate(&std::mem::take(&mut s.input), s.page, s.highlighted));
                true
            }
            d @ 0x31..=0x35 if composing => {
                commit = Some(candidate(&std::mem::take(&mut s.input), s.page, d as usize - 0x31));
                true
            }
            0xff08 if composing => {
                s.input.pop();
                true
            }
            0xff1b if composing => {
                s.input.clear();
                true
            }
            0xff0d if composing => {
                commit = Some(std::mem::take(&mut s.input));
                true
            }
            0xff52 if composing => {
                s.highlighted = s.highlighted.saturating_sub(1);
                true
            }
            0xff54 if composing => {
                if s.highlighted + 1 < PAGE {
                    s.highlighted += 1;
                } else {
                    (s.page, s.highlighted) = (s.page + 1, 0);
                }
                true
            }
            0xff51 | 0xff53 | 0xff55 | 0xff56 if composing => true,
            _ => false,
        };
        self.answer(id, handled, commit)
    }
}
impl Handler for Engine {
    fn on_message(&mut self, conn: ConnId, m: Message) -> Response {
        self.shared.log.lock().unwrap().push((m.session, m.request.clone()));
        let id = m.session;
        match m.request {
            Request::StartSession { .. } => {
                self.next += 1;
                let id = self.next;
                self.sessions.insert(id, (conn, Session::default()));
                self.shared.sessions.store(self.sessions.len(), Ordering::Relaxed);
                Response { result: id, ..self.answer(id, false, None) }
            }
            Request::EndSession => {
                self.sessions.remove(&id);
                self.shared.sessions.store(self.sessions.len(), Ordering::Relaxed);
                Response::default()
            }
            Request::Echo => {
                Response { result: if self.sessions.contains_key(&id) { id } else { 0 }, ..Default::default() }
            }
            Request::ProcessKeyEvent(k) | Request::ProcessKeyEventAfter { key: k, .. } => self.key(id, k),
            Request::ClearComposition => {
                if let Some((_, s)) = self.sessions.get_mut(&id) {
                    s.input.clear();
                }
                Response::default()
            }
            Request::TrayCommand(c @ (40013 | 40014)) => {
                if let Some((_, s)) = self.sessions.get_mut(&id) {
                    s.ascii = c == 40013;
                }
                Response::default()
            }
            Request::Call(_) => Response { result: !self.shared.no_menu.load(Ordering::Relaxed) as u32, ..Default::default() },
            Request::HighlightCandidateOnCurrentPage(i) => {
                if let Some((_, s)) = self.sessions.get_mut(&id) {
                    s.highlighted = i as usize;
                }
                self.answer(id, true, None)
            }
            Request::ChangePage { backward } => {
                if let Some((_, s)) = self.sessions.get_mut(&id) {
                    s.page = (s.page + if backward { -1 } else { 1 }).max(0);
                    s.highlighted = 0;
                }
                self.answer(id, true, None)
            }
            Request::SelectCandidateOnCurrentPage(i) => {
                let commit = self.sessions.get_mut(&id).map(|(_, s)| {
                    candidate(&std::mem::take(&mut s.input), s.page, i as usize)
                });
                if self.shared.silent_select.load(Ordering::Relaxed) {
                    return Response::default();
                }
                self.answer(id, true, commit)
            }
            _ => Response::default(),
        }
    }
    fn on_disconnect(&mut self, conn: ConnId) {
        self.sessions.retain(|_, s| s.0 != conn);
        self.shared.sessions.store(self.sessions.len(), Ordering::Relaxed);
    }
}

pub struct FakeServer {
    pipe: String,
    pub shared: Arc<Shared>,
    remote: Option<Remote<Box<dyn AnyEngine>>>,
    thread: Option<JoinHandle<()>>,
    first_id: u32,
    /// Takes the place of the toy engine when the server starts.
    pub other_engine: Option<Box<dyn AnyEngine>>,
}

/// Lets the server type stay private to this file.
pub trait AnyEngine: Send {
    fn message(&mut self, conn: ConnId, m: Message) -> Response;
    fn gone(&mut self, conn: ConnId);
    fn forget(&mut self);
}
impl AnyEngine for Engine {
    fn message(&mut self, conn: ConnId, m: Message) -> Response {
        self.on_message(conn, m)
    }
    fn gone(&mut self, conn: ConnId) {
        self.on_disconnect(conn)
    }
    fn forget(&mut self) {
        self.sessions.clear();
    }
}
impl Handler for Box<dyn AnyEngine> {
    fn on_message(&mut self, conn: ConnId, m: Message) -> Response {
        (**self).message(conn, m)
    }
    fn on_disconnect(&mut self, conn: ConnId) {
        (**self).gone(conn)
    }
}

impl FakeServer {
    /// Not running yet.
    pub fn new(pipe: &str) -> FakeServer {
        FakeServer { pipe: pipe.into(), shared: Arc::default(), remote: None, thread: None, first_id: 100, other_engine: None }
    }
    pub fn start(&mut self) {
        assert!(self.thread.is_none());
        // the previous pipe may take a moment to disappear
        let begin = std::time::Instant::now();
        let mut server = loop {
            match PipeServer::<Box<dyn AnyEngine>>::new(&self.pipe) {
                Ok(s) => break s,
                Err(e) => assert!(begin.elapsed().as_secs() < 5, "{e}"),
            }
        };
        self.first_id += 100;
        let toy = Engine { shared: self.shared.clone(), sessions: HashMap::new(), next: self.first_id };
        let mut handler: Box<dyn AnyEngine> = self.other_engine.take().unwrap_or(Box::new(toy));
        self.remote = Some(server.remote());
        self.thread = Some(std::thread::spawn(move || {
            server.run(&mut handler);
        }));
    }
    /// The process is gone: every connection breaks.
    pub fn kill(&mut self) {
        if let (Some(remote), Some(thread)) = (self.remote.take(), self.thread.take()) {
            remote.stop();
            thread.join().unwrap();
        }
    }
    /// The server deployed: same process, but all sessions are invalid.
    pub fn forget_sessions(&self) {
        let (tx, rx) = std::sync::mpsc::channel();
        self.remote.as_ref().unwrap().post(move |e| {
            e.forget();
            tx.send(()).unwrap();
        });
        rx.recv().unwrap();
    }
}
impl Drop for FakeServer {
    fn drop(&mut self) {
        self.kill();
    }
}
