// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! The real schemas with random customizations, compiled by the official engine and by this crate.

#![cfg(windows)]

#[path = "official/mod.rs"]
mod official;

#[test]
fn same_result_as_the_official_engine() {
    let Some(tally) = official::generate::run_customized(2026, 300) else {
        eprintln!("skipped: the official rime.dll is not there");
        return;
    };
    println!("{tally:?}");
    assert_eq!(tally.mismatches, 0);
    assert!(tally.identical > 150);
}
