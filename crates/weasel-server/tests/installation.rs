// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The program with a full installation, on request:
//! `WEASELRS_SITE=<folder with data and user> cargo test --release --test installation -- --ignored --nocapture`
//! The folder is changed by it, so give it a copy. It prints times and counts only: the words in
//! such a folder are somebody's own.
mod common;
use common::*;
use std::path::Path;
use std::time::{Duration, Instant};
use weasel_server::place::Place;

fn milliseconds(since: Instant) -> f64 {
    since.elapsed().as_secs_f64() * 1e3
}

#[test]
#[ignore = "needs a full installation"]
fn a_full_installation_types() {
    let root = std::env::var_os("WEASELRS_SITE").expect("WEASELRS_SITE names the folder");
    let place = Place::sandbox(Path::new(&root));
    for start in ["first", "second", "third"] {
        let begin = Instant::now();
        let mut server = Process::start(&place, &[]);
        drop(connect_within(&place.pipe, Duration::from_secs(180)));
        print!("{start} start: the pipe is open after {:.0} ms", milliseconds(begin));
        let begin = Instant::now();
        let (mut t, welcome) = Typist::connect(&place.pipe, "notepad.exe");
        println!(", a session after {:.1} ms more", milliseconds(begin));
        assert!(welcome.result != 0 && welcome.style.is_some());
        assert!(!status(&welcome).ascii_mode && !schema(&welcome).is_empty());

        // twice: the second time everything has been in use before
        for round in ["first", "second"] {
            let (mut slowest, mut sum, mut commits) = (0.0f64, 0.0, 0);
            let text = "nihao zhongguo womenyiqilaixuexi jintiantianqihenhao ";
            for c in text.chars() {
                let begin = Instant::now();
                let r = t.key(c as u32, 0);
                let time = milliseconds(begin);
                slowest = slowest.max(time);
                sum += time;
                commits += r.commit.is_some() as u32;
                assert_eq!(r.result, 1, "every key is for us");
                assert_eq!(status(&r).composing, c != ' ');
                assert_eq!(r.cinfo.is_some_and(|i| !i.candies.is_empty()), c != ' ');
            }
            assert_eq!(commits, 4);
            let average = sum / text.len() as f64;
            println!("  {round} round: {average:.3} ms per key with the pipe, at most {slowest:.3} ms");
        }

        let begin = Instant::now();
        assert!(Process::start(&place, &["/quit"]).wait().success());
        assert!(server.wait().success());
        println!("  it is gone {:.0} ms after /quit", milliseconds(begin));
    }
}
