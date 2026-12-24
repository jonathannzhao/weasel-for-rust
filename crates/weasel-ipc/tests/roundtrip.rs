// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
use std::time::{Duration, Instant};
use weasel_ipc::server::*;
use weasel_ipc::*;

struct Echo {
    sessions: Vec<(ConnId, u32)>,
    next: u32,
    closed: usize,
}
fn sample(n: usize) -> Response {
    let t = |s: &str| Text::new(w(s));
    Response {
        result: 1,
        commit: Some(w("你好")),
        status: Some(Status { schema_id: w("luna_pinyin_simp"), composing: true, ..Default::default() }),
        preedit: Some(Text {
            str: w("ni hao"),
            attributes: vec![TextAttribute {
                range: TextRange { start: 0, end: 6, cursor: 6 },
                ty: TextAttributeType::Highlighted,
            }],
        }),
        aux: None,
        cinfo: Some(CandidateInfo {
            candies: (0..n).map(|_| t("你好")).collect(),
            comments: (0..n).map(|_| t("")).collect(),
            labels: (0..n).map(|i| t(&i.to_string())).collect(),
            ..Default::default()
        }),
        inline_preedit: true,
        style: None,
    }
}
impl Handler for Echo {
    fn on_message(&mut self, conn: ConnId, m: Message) -> Response {
        match m.request {
            Request::StartSession { client_app } => {
                assert_eq!(client_app, "notepad.exe");
                self.next += 1;
                self.sessions.push((conn, self.next));
                Response { result: self.next, style: Some(Box::default()), ..Default::default() }
            }
            Request::Echo => Response { result: m.session, ..Default::default() },
            Request::ProcessKeyEvent(k) if k.keycode == 1 => sample(3000), // larger than any buffer
            Request::ProcessKeyEvent(_) => sample(5),
            _ => Response::default(),
        }
    }
    fn on_disconnect(&mut self, conn: ConnId) {
        self.sessions.retain(|s| s.0 != conn);
        self.closed += 1;
    }
}

#[test]
fn many_clients_large_replies_and_disconnects() {
    let name = format!(r"\\.\pipe\weasel-rs-test-{}", std::process::id());
    let mut server = PipeServer::<Echo>::new(&name).unwrap();
    // Wine lets two servers share a name
    let wine = std::path::Path::new(r"C:\windows\system32\winecfg.exe").exists();
    assert!(wine || PipeServer::<Echo>::new(&name).is_err(), "the name must be exclusive");
    let remote = server.remote();
    let srv = std::thread::spawn(move || {
        let mut h = Echo { sessions: vec![], next: 0, closed: 0 };
        server.run(&mut h);
        (h.sessions.len(), h.closed)
    });
    let clients: Vec<_> = (0..24)
        .map(|_| {
            let name = name.clone();
            std::thread::spawn(move || {
                let mut c = Client::with_pipe_name(&name);
                let t = Instant::now();
                while !c.connect(None) {
                    assert!(t.elapsed() < Duration::from_secs(10));
                    std::thread::sleep(Duration::from_millis(20));
                }
                let hello = c.start_session("Notepad.EXE").unwrap();
                assert_eq!(hello.style.unwrap().label_text_format, w("%s."));
                assert!(c.echo());
                for i in 0..200 {
                    let big = i % 50 == 1;
                    let r = c.process_key_event(KeyEvent { keycode: big as u32, mask: 0 }).unwrap();
                    assert_eq!(r, sample(if big { 3000 } else { 5 }));
                }
            })
        })
        .collect();
    for c in clients {
        c.join().unwrap();
    }
    std::thread::sleep(Duration::from_millis(100));
    let (tx, rx) = std::sync::mpsc::channel();
    remote.post(move |h: &mut Echo| tx.send(h.sessions.len()).unwrap());
    assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), 0);
    remote.stop();
    assert_eq!(srv.join().unwrap(), (0, 24));
}

#[test]
fn hung_server_does_not_hang_the_client() {
    struct Hang;
    impl Handler for Hang {
        fn on_message(&mut self, _: ConnId, m: Message) -> Response {
            if matches!(m.request, Request::ProcessKeyEvent(_)) {
                std::thread::sleep(Duration::from_millis(2500));
            }
            Response { result: 7, ..Default::default() }
        }
        fn on_disconnect(&mut self, _: ConnId) {}
    }
    let name = format!(r"\\.\pipe\weasel-rs-hang-{}", std::process::id());
    let mut server = PipeServer::<Hang>::new(&name).unwrap();
    let remote = server.remote();
    let srv = std::thread::spawn(move || server.run(&mut Hang));
    let mut c = Client::with_pipe_name(&name);
    assert!(c.connect(None));
    c.start_session("a.exe").unwrap();
    let t = Instant::now();
    assert!(c.process_key_event(KeyEvent { keycode: 5, mask: 0 }).is_none());
    assert!(t.elapsed() < Duration::from_millis(1600), "{:?}", t.elapsed());
    assert!(!c.connected());
    assert!(!c.connect(None), "must back off after a failure");
    remote.stop();
    srv.join().unwrap();
}

#[test]
fn truncated_messages_are_rejected() {
    let mut out = codec::Writer::default();
    sample(5).encode(&mut out);
    for n in 0..out.buf.len() {
        assert!(Response::decode(&out.buf[..n]).is_none());
    }
    Message { session: 1, request: Request::SetOption { name: "ascii_mode".into(), value: true } }.encode(&mut out);
    for n in 0..out.buf.len() {
        assert!(Message::decode(&out.buf[..n]).is_none());
    }
}

/// Not a pass/fail check: prints the round trip time (`cargo test --release -- --nocapture`).
#[test]
fn round_trip_time() {
    let name = format!(r"\\.\pipe\weasel-rs-time-{}", std::process::id());
    let mut server = PipeServer::<Echo>::new(&name).unwrap();
    let remote = server.remote();
    let srv = std::thread::spawn(move || server.run(&mut Echo { sessions: vec![], next: 0, closed: 0 }));
    let mut c = Client::with_pipe_name(&name);
    assert!(c.connect(None));
    c.start_session("notepad.exe").unwrap();
    let mut v: Vec<u128> = (0..5000)
        .map(|_| {
            let t = Instant::now();
            c.process_key_event(KeyEvent { keycode: 5, mask: 0 }).unwrap();
            t.elapsed().as_nanos()
        })
        .collect();
    v.sort_unstable();
    println!("round trip: p50 {:.1} us, p99 {:.1} us", v[2500] as f64 / 1e3, v[4950] as f64 / 1e3);
    remote.stop();
    srv.join().unwrap();
}

fn decode(m: &Message) -> Option<Message> {
    let mut out = codec::Writer::default();
    m.encode(&mut out);
    for n in 0..out.buf.len() {
        assert!(Message::decode(&out.buf[..n]).is_none(), "cut off after {n} bytes");
    }
    Message::decode(&out.buf)
}
const N: KeyEvent = KeyEvent { keycode: 'n' as u32, mask: 0 };

#[test]
fn the_text_before_the_caret_travels_with_the_key() {
    let longest = w(&"长".repeat(TextBefore::MAX));
    for text in [w(""), w("今天天气"), w("a\r𠀀b\u{fffc}"), longest.clone()] {
        let before = TextBefore::new(&text);
        assert_eq!(w(&before), text);
        let sent = Message { session: 7, request: Request::ProcessKeyEventAfter { key: N, before } };
        assert_eq!(decode(&sent), Some(sent));
    }
    // the end of the text counts, and half a character is none
    let long = w(&format!("前{}", "𠀀".repeat(40)));
    assert_eq!(*TextBefore::new(&long), "𠀀".repeat(32));
    assert_eq!(*TextBefore::new(&long[..long.len() - 1]), "𠀀".repeat(31) + "\u{fffd}");
    assert_eq!(*TextBefore::new(&w(&format!("𠀀{}", "a".repeat(63)))), "a".repeat(63));
}

#[test]
fn a_hostile_text_before_the_caret_is_refused() {
    let mut out = codec::Writer::default();
    let mut message = |units: &[u16], claimed: u32| {
        out.clear();
        [7, 'n' as u32, 0].into_iter().enumerate().for_each(|(i, v)| {
            out.u32(v);
            if i == 0 {
                out.u8(17);
            }
        });
        out.u32(claimed);
        units.iter().for_each(|u| out.buf.extend_from_slice(&u.to_le_bytes()));
        Message::decode(&out.buf)
    };
    let most = TextBefore::MAX;
    assert!(message(&vec![0x4e00; most], most as u32).is_some());
    assert!(message(&vec![0x4e00; most + 1], most as u32 + 1).is_none(), "too long");
    assert!(message(&vec![0x4e00; 100_000], 100_000).is_none());
    for claimed in [1, 2, u32::MAX / 2, u32::MAX] {
        assert!(message(&[], claimed).is_none(), "{claimed} units that are not there");
    }
    // halves of pairs in any order
    for units in [[0xdc00, 0xd800], [0xd800, 0xd800], [0xdc00, 0xdc00], [0xffff, 0]] {
        assert!(message(&units, 2).is_some());
    }
}

#[test]
fn a_secret_place_is_no_text() {
    let secret = TextBefore::secret();
    assert!(secret.is_secret() && TextBefore::new(&w(&secret)).is_secret(), "as it arrives");
    assert!(!TextBefore::new(&[]).is_secret() && !TextBefore::new(&w("今天")).is_secret());
}

/// Logs print requests with `Debug`.
#[test]
fn the_text_before_the_caret_is_not_quoted() {
    let before = TextBefore::new(&w("秘密 secret"));
    let m = Message { session: 1, request: Request::ProcessKeyEventAfter { key: N, before } };
    for said in [format!("{m:?}"), format!("{m:#?}")] {
        assert!(said.contains("TextBefore"), "{said}");
        assert!(!said.contains('秘') && !said.contains("secret"), "it can be read in the log");
    }
}

/// Learning and getting ready take time that no key shall have to wait for.
#[test]
fn what_can_wait_comes_after_the_answer() {
    use std::sync::mpsc::{Receiver, Sender, channel};
    struct Busy {
        /// The client has its answer.
        has_it: Receiver<()>,
        done: Sender<()>,
        seen: Vec<&'static str>,
    }
    impl Handler for Busy {
        fn on_message(&mut self, _: ConnId, m: Message) -> Response {
            self.seen.push(match m.request {
                Request::ProcessKeyEventAfter { .. } => "key after text",
                Request::ProcessKeyEvent(_) => "key",
                Request::StartSession { .. } => "welcome",
                _ => "position",
            });
            Response { result: 7, ..Default::default() }
        }
        fn after_answer(&mut self, _: ConnId) -> bool {
            // The client only reports after it has the answer. If this ran too early, nobody would.
            let answered = self.has_it.recv_timeout(Duration::from_secs(5)).is_ok();
            self.seen.push(if answered { "after" } else { "too early" });
            let _ = self.done.send(());
            false
        }
        fn on_disconnect(&mut self, _: ConnId) {}
    }
    let name = format!(r"\\.\pipe\weasel-rs-after-{}", std::process::id());
    let (tell, has_it) = channel();
    let (done, is_done) = channel();
    let mut server = PipeServer::<Busy>::new(&name).unwrap();
    let remote = server.remote();
    let srv = std::thread::spawn(move || {
        let mut h = Busy { has_it, done, seen: vec![] };
        server.run(&mut h);
        h.seen
    });
    let wait = || is_done.recv_timeout(Duration::from_secs(10)).unwrap();
    let mut c = Client::with_pipe_name(&name);
    assert!(c.connect(None));
    c.start_session("a.exe").unwrap();
    tell.send(()).unwrap();
    wait();
    assert!(c.process_key_event_after(N, Some(TextBefore::new(&w("你好")))).is_some());
    tell.send(()).unwrap();
    wait();
    // What the client sends right after its answer comes first. On a busy machine it is too late now
    // and then.
    (0..200).for_each(|_| tell.send(()).unwrap());
    for _ in 0..30 {
        assert!(c.process_key_event(N).is_some());
        assert!(c.send(Request::UpdateInputPosition(Rect::default())).is_some());
        std::thread::sleep(Duration::from_millis(20));
    }
    remote.stop();
    let seen = srv.join().unwrap();
    assert_eq!(seen[..4], ["welcome", "after", "key after text", "after"]);
    assert!(!seen.contains(&"too early"), "{seen:?}");
    let in_time = seen.windows(3).filter(|w| *w == ["key", "position", "after"]).count();
    assert!(in_time > 15, "only {in_time} of 30 came before what can wait");
}

/// A client that comes and goes must not take a place for clients with it, or nobody could come any more after a while.
#[test]
fn clients_that_only_look_in_are_no_loss() {
    let name = format!(r"\\.\pipe\weasel-rs-looking-in-{}", std::process::id());
    let mut server = PipeServer::<Echo>::new(&name).unwrap();
    let remote = server.remote();
    let srv = std::thread::spawn(move || server.run(&mut Echo { sessions: vec![], next: 0, closed: 0 }));
    for i in 0..500 {
        let begin = Instant::now();
        while let Err(e) = std::fs::OpenOptions::new().read(true).write(true).open(&name) {
            assert!(begin.elapsed() < Duration::from_secs(10), "after {i}: {e}");
        }
    }
    let begin = Instant::now();
    let mut c = Client::with_pipe_name(&name);
    while !c.connect(None) {
        assert!(begin.elapsed() < Duration::from_secs(10));
        c = Client::with_pipe_name(&name);
    }
    c.start_session("notepad.exe").unwrap();
    assert!(c.process_key_event(KeyEvent { keycode: 5, mask: 0 }).is_some());
    remote.stop();
    srv.join().unwrap();
}

/// A program may end right after a word. What that word has taught is not lost.
#[test]
fn what_can_wait_is_done_for_a_client_that_goes_at_once() {
    #[derive(Default)]
    struct Owing {
        to: Vec<ConnId>,
        done: usize,
        never: usize,
    }
    impl Handler for Owing {
        fn on_message(&mut self, conn: ConnId, _: Message) -> Response {
            self.to.push(conn);
            Response { result: 7, ..Default::default() }
        }
        fn after_answer(&mut self, conn: ConnId) -> bool {
            self.to.retain(|c| *c != conn);
            self.done += 1;
            false
        }
        fn on_disconnect(&mut self, conn: ConnId) {
            self.never += self.to.contains(&conn) as usize;
        }
    }
    let name = format!(r"\\.\pipe\weasel-rs-owing-{}", std::process::id());
    let mut server = PipeServer::<Owing>::new(&name).unwrap();
    let remote = server.remote();
    let srv = std::thread::spawn(move || {
        let mut h = Owing::default();
        server.run(&mut h);
        h
    });
    for _ in 0..30 {
        let mut c = Client::with_pipe_name(&name);
        let begin = Instant::now();
        while !c.connect(None) {
            assert!(begin.elapsed() < Duration::from_secs(10));
            c = Client::with_pipe_name(&name);
        }
        c.start_session("a.exe").unwrap();
        assert!(c.process_key_event(N).is_some());
    }
    // not even waiting for the answer
    for _ in 0..30 {
        let begin = Instant::now();
        let mut pipe = loop {
            match std::fs::OpenOptions::new().read(true).write(true).open(&name) {
                Ok(p) => break p,
                Err(e) => assert!(begin.elapsed() < Duration::from_secs(10), "{e}"),
            }
        };
        let mut out = codec::Writer::default();
        Message { session: 0, request: Request::ProcessKeyEvent(N) }.encode(&mut out);
        std::io::Write::write_all(&mut pipe, &out.buf).unwrap();
    }
    // the last one stays, and the server stops before it has had a quiet moment
    let begin = Instant::now();
    let mut c = Client::with_pipe_name(&name);
    while !c.connect(None) {
        assert!(begin.elapsed() < Duration::from_secs(10));
        c = Client::with_pipe_name(&name);
    }
    c.start_session("a.exe").unwrap();
    remote.stop();
    let h = srv.join().unwrap();
    assert_eq!((h.never, h.to.len()), (0, 0));
    assert!(h.done > 60, "{} times", h.done);
}

#[test]
fn a_key_comes_between_the_steps_of_a_long_job() {
    struct Long {
        left: u32,
        seen: Vec<&'static str>,
    }
    impl Handler for Long {
        fn on_message(&mut self, _: ConnId, _: Message) -> Response {
            self.seen.push("key");
            Response { result: 7, ..Default::default() }
        }
        fn after_answer(&mut self, _: ConnId) -> bool {
            if self.left < 1000 {
                std::thread::sleep(Duration::from_millis(5));
            }
            self.seen.push("step");
            self.left -= 1;
            self.left > 0
        }
        fn on_disconnect(&mut self, _: ConnId) {}
    }
    let work = |left: u32| {
        let name = format!(r"\\.\pipe\weasel-rs-steps-{left}-{}", std::process::id());
        let mut server = PipeServer::<Long>::new(&name).unwrap();
        let remote = server.remote();
        let srv = std::thread::spawn(move || {
            let mut h = Long { left, seen: vec![] };
            server.run(&mut h);
            h.seen
        });
        let mut c = Client::with_pipe_name(&name);
        assert!(c.connect(None));
        c.start_session("a.exe").unwrap();
        std::thread::sleep(Duration::from_millis(100));
        assert!(c.process_key_event(N).is_some());
        std::thread::sleep(Duration::from_millis(1500));
        remote.stop();
        srv.join().unwrap()
    };
    // half a second of work; the key does not wait for the end of it, and the work is finished after it
    let seen = work(100);
    let key = seen.iter().rposition(|s| *s == "key").unwrap();
    assert!(key > 1 && key < 90, "the key came after {key} steps");
    assert_eq!(seen.len(), 102);
    // a job without an end does not keep the processor busy for ever
    let seen = work(u32::MAX);
    assert!(seen.len() <= 2 + 2 * 300, "{} steps", seen.len());
}
