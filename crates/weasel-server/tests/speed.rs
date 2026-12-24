// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! What a key costs. Not a pass/fail check on a busy machine, so it only runs on request:
//! `cargo test --release --test speed -- --ignored --nocapture`
mod common;
use common::*;
use rime_core::env::Env;
use rime_core::key::KeyEvent as EngineKey;
use rime_core::session::Session;
use std::rc::Rc;
use std::time::Instant;
use weasel_ipc::server::Handler;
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

const KEYS: &str = "nh an nh aa2nh ";
const ROUNDS: usize = 3000;

/// Median over the rounds, averaged over the keys, in nanoseconds.
fn per_key(mut key: impl FnMut(u32)) -> f64 {
    let mut rounds: Vec<u128> = (0..ROUNDS)
        .map(|_| {
            let t = Instant::now();
            KEYS.bytes().for_each(|b| key(b as u32));
            t.elapsed().as_nanos()
        })
        .collect();
    rounds.sort_unstable();
    rounds[ROUNDS / 2] as f64 / KEYS.len() as f64
}

#[test]
#[ignore = "a measurement"]
fn time_per_key() {
    let site = Site::new("speed");
    let env = Env::new(site.place.dirs.clone(), |m| println!("{m}"));
    let session = Session::new(&env, Rc::new(|_, _| {}));
    let engine = per_key(|k| {
        std::hint::black_box(session.process_key(EngineKey::new(k, 0)));
        session.take_commit_with(|t| _ = std::hint::black_box(t));
    });
    // what the engine needs to list what it has found; librime's API does the same work
    let context = per_key(|k| {
        session.process_key(EngineKey::new(k, 0));
        session.take_commit_with(|t| _ = std::hint::black_box(t));
        std::hint::black_box(session.context());
    });

    let mut server = Server::new(site.place.clone(), site.log.clone(), Box::new(Silence), Box::new(Levers));
    server.initialize();
    let welcome = server
        .on_message(1, Message { session: 0, request: Request::StartSession { client_app: "notepad.exe".into() } });
    let id = welcome.result;
    let ask = |server: &mut Server, k: u32| {
        server.on_message(1, Message { session: id, request: Request::ProcessKeyEvent(KeyEvent { keycode: k, mask: 0 }) })
    };
    let answer = per_key(|k| _ = std::hint::black_box(ask(&mut server, k)));
    let mut w = codec::Writer::default();
    let encoded = per_key(|k| ask(&mut server, k).encode(&mut w));
    println!("engine alone                {engine:8.0} ns per key");
    println!("engine and its page         {context:8.0} ns");
    println!("server without the pipe     {answer:8.0} ns, {:.0} more than the engine and its page", answer - context);
    println!("with encoding               {encoded:8.0} ns");
    drop(server);

    let running = site.start();
    let mut t = running.program("notepad.exe");
    let trip = per_key(|k| _ = std::hint::black_box(t.key(k, 0)));
    println!("seen by a program           {trip:8.0} ns, pipe included");
    let t0 = Instant::now();
    let n = 200;
    (0..n).for_each(|_| drop(running.program("another.exe")));
    println!("a new session               {:8.0} ns, connecting included", t0.elapsed().as_nanos() as f64 / n as f64);
}
