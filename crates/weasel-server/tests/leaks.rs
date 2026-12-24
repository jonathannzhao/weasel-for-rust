// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! A server runs for weeks: whatever a session or a key leaves behind adds up.
mod common;
use common::*;
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicIsize, Ordering};
use weasel_ipc::server::Handler;
use weasel_ipc::*;
use weasel_server::maintenance::Levers;
use weasel_server::server::{Desk, Server, Tip, TrayState};

struct Counting;
static LIVE: AtomicIsize = AtomicIsize::new(0);
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        LIVE.fetch_add(layout.size() as isize, Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size() as isize, Ordering::Relaxed);
        unsafe { System.dealloc(p, layout) }
    }
}
#[global_allocator]
static COUNTING: Counting = Counting;

struct Silence;
impl Desk for Silence {
    fn show_tip(&mut self, _: Tip) {}
    fn hide_tip(&mut self) {}
    fn move_tip(&mut self, _: Rect) {}
    fn set_tray(&mut self, _: TrayState) {}
    fn command(&mut self, _: u32) {}
}

#[test]
fn nothing_is_left_behind() {
    let site = Site::new("leaks");
    let mut server = Server::new(site.place.clone(), site.log.clone(), Box::new(Silence), Box::new(Levers));
    server.initialize();
    let ask = |server: &mut Server, conn: usize, session: u32, request| server.on_message(conn, Message { session, request });
    let press = |server: &mut Server, conn: usize, session: u32, k: u32, mask: u32| {
        ask(server, conn, session, Request::ProcessKeyEvent(KeyEvent { keycode: k, mask }));
        ask(server, conn, session, Request::ProcessKeyEvent(KeyEvent { keycode: k, mask: mask | RELEASE }));
    };
    let everything = |server: &mut Server, conn: usize, session: u32| {
        "nh aa2x nh,".bytes().for_each(|k| press(server, conn, session, k as u32, 0));
        // the menu with its own engine, another schema and back, both modes
        for (k, mask) in [(F4, 0), (DOWN, 0), (ESCAPE, 0), ('g' as u32, CONTROL), ('n' as u32, 0), (ESCAPE, 0)] {
            press(server, conn, session, k, mask);
        }
        [SHIFT_L, SHIFT_L].iter().for_each(|k| press(server, conn, session, *k, 0));
        press(server, conn, session, 't' as u32, CONTROL);
    };

    const SESSIONS: usize = 200;
    let mut live = Vec::new();
    for _ in 0..4 {
        for conn in 0..SESSIONS {
            let app = Request::StartSession { client_app: "notepad.exe".into() };
            let id = ask(&mut server, conn, 0, app).result;
            assert_ne!(id, 0);
            everything(&mut server, conn, id);
            match conn % 2 {
                0 => _ = ask(&mut server, conn, id, Request::EndSession),
                _ => server.on_disconnect(conn), // in the middle of whatever
            }
        }
        live.push(LIVE.load(Ordering::Relaxed));
    }
    println!("bytes in use after every {SESSIONS} sessions: {live:?}");
    // the first round fills caches
    assert!(live[3] - live[1] < 4096, "{live:?}");

    let app = Request::StartSession { client_app: "notepad.exe".into() };
    let id = ask(&mut server, 1, 0, app).result;
    live.clear();
    for _ in 0..4 {
        (0..500).for_each(|_| everything(&mut server, 1, id));
        live.push(LIVE.load(Ordering::Relaxed));
    }
    println!("and after every {} keys: {live:?}", 500 * 20);
    assert!(live[3] - live[1] < 4096, "{live:?}");
}
