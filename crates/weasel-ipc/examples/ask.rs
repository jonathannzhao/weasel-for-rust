// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! What the input method that is installed and running makes of some letters.
//!   ask <letters> ["text before the caret:letters" ...]
//! A session of its own, key by key; at the end Escape, so nothing gets into a document and nothing is learned.
use std::time::{Duration, Instant};
use weasel_ipc::types::{Text, w};
use weasel_ipc::*;

const ESCAPE: u32 = 0xff1b;

fn main() {
    let mut client = Client::new();
    if !client.connect(None) || client.start_session("ask.exe").is_none() {
        println!("the server does not answer");
        std::process::exit(1);
    }
    let text = |t: &Text| from_w(&t.str);
    let mut longest = 0f64;
    for a in std::env::args().skip(1) {
        let (before, letters) = a.rsplit_once(':').unwrap_or(("", &a));
        let mut answer = String::new();
        for (i, b) in letters.bytes().enumerate() {
            let key = KeyEvent { keycode: b as u32, mask: 0 };
            let t = Instant::now();
            let r = client.process_key_event_after(key, (i == 0).then(|| TextBefore::new(&w(before))));
            longest = longest.max(t.elapsed().as_secs_f64() * 1e3);
            let Some(r) = r else { break };
            let shown = r.cinfo.unwrap_or_default();
            let words = shown.candies.iter().enumerate().map(|(i, c)| match shown.comments.get(i).filter(|c| !c.is_empty()) {
                Some(more) => format!("{}({})", text(c), text(more).trim()),
                None => text(c),
            });
            answer = format!("[{}] {}", r.preedit.map_or(String::new(), |p| text(&p)), words.collect::<Vec<_>>().join(" "));
            // as somebody types
            std::thread::sleep(Duration::from_millis(60));
        }
        println!("{before}|{letters} {answer}");
        client.process_key_event(KeyEvent { keycode: ESCAPE, mask: 0 });
    }
    println!("longest key {longest:.2} ms, there and back");
    client.end_session();
}
