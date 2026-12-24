// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The text before the caret: when the engine gets it, how long it keeps it, and that getting
//! ready for the next key makes nobody wait.
mod common;
use common::*;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;
use weasel_ipc::server::{ConnId, Handler, PipeServer};
use weasel_ipc::*;
use weasel_server::maintenance::Levers;
use weasel_server::server::{Desk, Server, Tip, TrayState};

struct Silence;
impl Desk for Silence {
    fn show_tip(&mut self, _: Tip) {}
    fn hide_tip(&mut self) {}
    fn move_tip(&mut self, _: Rect) {}
    fn set_tray(&mut self, _: TrayState) {}
    fn command(&mut self, _: u32) {}
}
fn server_at(site: &Site) -> Server {
    let mut server = Server::new(site.place.clone(), site.log.clone(), Box::new(Silence), Box::new(Levers));
    server.initialize();
    server
}
fn after(key: char, text: &str) -> Request {
    Request::ProcessKeyEventAfter { key: KeyEvent { keycode: key as u32, mask: 0 }, before: TextBefore::new(&w(text)) }
}
fn press(keycode: u32) -> Request {
    Request::ProcessKeyEvent(KeyEvent { keycode, mask: 0 })
}
fn release(keycode: u32) -> Request {
    Request::ProcessKeyEvent(KeyEvent { keycode, mask: RELEASE })
}

/// Requests of programs without a pipe in between. The number of the connection is the program.
struct Programs(Server, [u32; 2]);
impl Programs {
    fn new(site: &Site) -> Programs {
        let mut server = server_at(site);
        let ids = [0, 1].map(|conn| {
            let request = Request::StartSession { client_app: "notepad.exe".into() };
            server.on_message(conn, Message { session: 0, request }).result
        });
        assert!(ids[0] != 0 && ids[1] != 0 && ids[0] != ids[1]);
        Programs(server, ids)
    }
    fn ask(&mut self, who: usize, request: Request) -> Response {
        self.0.on_message(who, Message { session: self.1[who], request })
    }
    /// What the engine takes for the text before the caret.
    fn text(&self, who: usize) -> String {
        self.0.inspect(self.1[who]).unwrap().0
    }
    fn is_prepared(&self, who: usize) -> bool {
        !self.0.inspect(self.1[who]).unwrap().1
    }
}

#[test]
fn nothing_is_learned_in_a_secret_place() {
    let site = Site::new("secret");
    let patch = "patch: {translator/enable_user_dict: true}\n";
    std::fs::write(site.place.dirs.user.join("tiny.custom.yaml"), patch).unwrap();
    site.deploy_anew();
    let mut p = Programs::new(&site);
    let secret = Request::ProcessKeyEventAfter { key: KeyEvent { keycode: 'n' as u32, mask: 0 }, before: TextBefore::secret() };
    let mut choose_second = |first: Request| {
        p.ask(0, first);
        let offered = candidates(&p.ask(0, press('h' as u32)));
        assert!(!p.text(0).contains('\u{fffc}'), "this is no text");
        assert_eq!(commit(&p.ask(0, press('2' as u32))).as_deref(), Some(offered[1].as_str()));
        offered
    };
    let order = ["你好", "拟好"];
    for _ in 0..3 {
        assert_eq!(choose_second(secret.clone()), order);
    }
    assert_eq!(choose_second(after('n', "")), order, "what was chosen there has not been learned");
    assert_eq!(choose_second(after('n', "")), ["拟好", "你好"], "elsewhere it is");
}

#[test]
fn the_text_comes_before_the_key() {
    let site = Site::new("before");
    let mut p = Programs::new(&site);
    // This key commits at once. What it commits comes after the text, so the text was there first.
    let r = p.ask(0, after(',', "今天天气"));
    assert_eq!((r.result, commit(&r).as_deref()), (1, Some("，")));
    assert_eq!(p.text(0), "今天天气，");
    assert_eq!(p.text(1), "", "nobody else learns of it");
    // a word: the text stays the same until it is committed, then it grows
    p.ask(0, release(',' as u32));
    assert_eq!(p.text(0), "今天天气，", "letting go of the key changes nothing");
    p.ask(0, after('n', "你说"));
    p.ask(0, release('n' as u32));
    p.ask(0, press('h' as u32));
    assert_eq!(p.text(0), "你说");
    let r = p.ask(0, press(' ' as u32));
    assert_eq!(commit(&r).as_deref(), Some("你好"));
    assert_eq!(p.text(0), "你说你好");
    p.ask(0, press(SHIFT_L));
    assert_eq!(p.text(0), "你说你好");
}

#[test]
fn old_text_is_not_kept() {
    let site = Site::new("forget");
    let mut p = Programs::new(&site);
    let secret = "旧的前文";
    // a composition that begins without a text: the program does not tell any more
    p.ask(0, after('n', secret));
    p.ask(0, press(ESCAPE));
    assert_eq!(p.text(0), secret);
    p.ask(0, press('n' as u32));
    assert_eq!(p.text(0), "");
    p.ask(0, press(ESCAPE));
    // the caret has moved with a key that is not ours
    p.ask(0, after('n', secret));
    p.ask(0, press(ESCAPE));
    p.ask(0, press(DOWN));
    assert_eq!(p.text(0), "");
    // the focus goes
    p.ask(0, after('n', secret));
    p.ask(0, Request::FocusOut);
    assert_eq!(p.text(0), "");
    p.ask(0, Request::ClearComposition);
    // another program is typed into, whether or not the first one says goodbye, and in any order
    p.ask(0, after('n', secret));
    p.ask(1, Request::FocusIn { client_caps: 0 });
    assert_eq!(p.text(0), "");
    p.ask(1, after('n', "新的前文"));
    p.ask(0, Request::FocusOut);
    assert_eq!(p.text(1), "新的前文", "the farewell of the first one comes late");
    p.ask(0, press('n' as u32));
    assert_eq!((p.text(0).as_str(), p.text(1).as_str()), ("", ""));
    assert!(!site.log_text().contains("前文"), "it can be read in the log");
}

#[test]
fn getting_ready_is_left_for_later() {
    let site = Site::new("later");
    let mut p = Programs::new(&site);
    for who in [0, 1] {
        assert!(!p.is_prepared(who), "the first key of a program shall not be slower than others");
        p.0.after_answer(who);
        assert!(p.is_prepared(who));
    }
    for request in [after('n', "今天"), release('n' as u32), press(' ' as u32), Request::CommitComposition] {
        p.ask(0, request);
        assert!(!p.is_prepared(0) && p.is_prepared(1));
        p.0.after_answer(1);
        assert!(!p.is_prepared(0), "not this one's turn");
        p.0.after_answer(0);
        assert!(p.is_prepared(0));
    }
    // ASCII mode needs no words, except that the key that ends it may be followed by one
    for r in [press(SHIFT_L), release(SHIFT_L)] {
        p.ask(0, r);
    }
    assert!(!p.is_prepared(0));
    p.0.after_answer(0);
    for r in [press('n' as u32), release('n' as u32)] {
        assert_eq!(p.ask(0, r).result, 0);
        assert!(p.is_prepared(0));
    }
    for r in [press(SHIFT_L), release(SHIFT_L)] {
        p.ask(0, r);
    }
    assert!(!p.is_prepared(0));
}

/// The real server at the real pipe, with somebody watching what it does when.
struct Watched {
    server: Server,
    id: u32,
    has_answer: Receiver<()>,
    done: Sender<()>,
    seen: Vec<String>,
}
impl Watched {
    fn note(&mut self, what: &str) {
        let (text, unprepared) = self.server.inspect(self.id).unwrap_or_default();
        self.seen.push(format!("{what}: {text} {}", if unprepared { "not ready" } else { "ready" }));
    }
}
impl Handler for Watched {
    fn on_message(&mut self, conn: ConnId, m: Message) -> Response {
        let answer = self.server.on_message(conn, m);
        if self.id == 0 {
            self.id = answer.result;
        }
        self.note("key");
        answer
    }
    fn after_answer(&mut self, conn: ConnId) -> bool {
        // The program reports only after it has got the answer, so it cannot be waiting for this.
        let answered = self.has_answer.recv_timeout(Duration::from_secs(5)).is_ok();
        self.note(if answered { "answered" } else { "too early" });
        let more = self.server.after_answer(conn);
        self.note("done");
        let _ = self.done.send(());
        more
    }
    fn on_disconnect(&mut self, _: ConnId) {}
}

#[test]
fn text_then_key_then_answer_then_getting_ready() {
    let site = Site::new("order");
    let (tell, has_answer) = channel();
    let (done, is_done) = channel();
    let wait = || is_done.recv_timeout(Duration::from_secs(10)).unwrap();
    let (tx, rx) = channel();
    let (place, log) = (site.place.clone(), site.log.clone());
    let thread = std::thread::spawn(move || {
        let mut server = Server::new(place.clone(), log, Box::new(Silence), Box::new(Levers));
        server.initialize();
        let mut watched = Watched { server, id: 0, has_answer, done, seen: vec![] };
        let mut pipe = PipeServer::new(&place.pipe).unwrap();
        tx.send(pipe.remote()).unwrap();
        pipe.run(&mut watched);
        watched.seen
    });
    let remote = rx.recv().unwrap();
    let mut t = Typist::connect(&site.place.pipe, "notepad.exe").0;
    tell.send(()).unwrap();
    wait();
    let comma = KeyEvent { keycode: ',' as u32, mask: 0 };
    let r = t.0.process_key_event_after(comma, Some(TextBefore::new(&w("今天天气")))).unwrap();
    assert_eq!(commit(&r).as_deref(), Some("，"));
    tell.send(()).unwrap();
    wait();
    remote.stop();
    let seen = thread.join().unwrap();
    assert_eq!(seen[..3], ["key:  not ready", "answered:  not ready", "done:  ready"], "the welcome");
    assert_eq!(seen[3..], ["key: 今天天气， not ready", "answered: 今天天气， not ready", "done: 今天天气， ready"]);
}
