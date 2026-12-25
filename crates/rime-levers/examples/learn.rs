// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! How long it takes to learn from the texts of a user folder that has been deployed before:
//!   learn <shared dir> <user dir> [rounds]
//! What has been learned is forgotten before each round. For comparing two states of the sources, so it uses only what all of
//! them have.
use rime_levers::{Deployer, Traits};
use std::path::PathBuf;
use std::time::Instant;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [shared, user, rest @ ..] = &args[..] else {
        eprintln!("usage: learn <shared dir> <user dir> [rounds]");
        std::process::exit(2);
    };
    let path = |s: &String| std::path::absolute(s).unwrap_or_else(|_| PathBuf::from(s));
    let rounds: usize = rest.first().and_then(|r| r.parse().ok()).unwrap_or(7);
    let traits = Traits { shared_data_dir: path(shared), user_data_dir: path(user), prebuilt_data_dir: Some(path(shared)), ..Default::default() };
    let mut d = Deployer::new(traits).with_logger(|m| eprintln!("  {m}"));
    let mut times = Vec::new();
    for _ in 0..rounds {
        let _ = std::fs::remove_file(d.dirs.user.join("my_texts.dict.yaml"));
        for f in std::fs::read_dir(&d.dirs.staging).into_iter().flatten().flatten() {
            if f.file_name().to_string_lossy().starts_with("my_texts") {
                let _ = std::fs::remove_file(f.path());
            }
        }
        let start = Instant::now();
        assert!(d.run_task("learn_texts"), "nothing was learned");
        times.push(start.elapsed().as_secs_f64() * 1e3);
    }
    times.sort_by(f64::total_cmp);
    println!("learning: best {:.0} ms, median {:.0} ms of {rounds}", times[0], times[times.len() / 2]);
}
