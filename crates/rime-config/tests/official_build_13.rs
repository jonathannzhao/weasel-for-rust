// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Everything in testdata/shared13, the data files of an older release. The official engine has global state, so
//! this needs a process of its own.

#![cfg(windows)]

#[path = "official/mod.rs"]
mod official;

#[test]
fn shared13() {
    official::compare::compare_shared_data("shared13");
}
