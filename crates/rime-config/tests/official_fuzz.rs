// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! A short run of the comparison in `official/generate.rs`; examples/fuzz_official.rs does longer ones.

#![cfg(windows)]

#[path = "official/mod.rs"]
mod official;

#[test]
fn same_result_as_the_official_engine() {
    let modes = [("yaml", 1500), ("patch", 1500)];
    let Some(tallies) = official::generate::run(&modes, 2026) else {
        eprintln!("skipped: the official rime.dll is not there");
        return;
    };
    for ((mode, count), tally) in modes.iter().zip(&tallies) {
        println!("{mode}: {tally:?}");
        assert_eq!(tally.mismatches, 0);
        assert!(tally.identical > count / 4);
    }
}
