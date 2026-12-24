// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Compares this crate with the official rime.dll on generated files:
//! fuzz_official <yaml|patch|customized> <seed> <count>

#[cfg(windows)]
#[path = "../tests/official/mod.rs"]
mod official;

#[cfg(windows)]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mode = args.first().map_or("yaml", String::as_str);
    let seed = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(1);
    let count = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(1000);
    let tally = if mode == "customized" {
        official::generate::run_customized(seed, count)
    } else {
        official::generate::run(&[(mode, count)], seed).and_then(|mut tallies| tallies.pop())
    };
    match tally {
        Some(tally) => println!("{mode} seed {seed}: {count} files, {tally:?}"),
        None => println!("the official rime.dll is not there"),
    }
}

#[cfg(not(windows))]
fn main() {
    println!("the official rime.dll only runs on Windows");
}
