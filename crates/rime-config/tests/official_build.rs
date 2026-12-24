// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Everything in testdata/shared19, compiled by the official engine and by this crate.

#![cfg(windows)]

#[path = "official/mod.rs"]
mod official;

use official::{compare::compare_shared_data, fresh_dir, project_dir, without_timestamps};
use rime_config::{DataDirs, build_config};
use std::path::Path;

#[test]
fn shared19() {
    compare_shared_data("shared19");
}

/// What the official engine made of a user folder, if there is one that it has deployed.
#[test]
fn committed_builds() {
    let testdata = project_dir().join("testdata");
    let user = testdata.join("user19");
    if !user.join("build").exists() {
        eprintln!("skipped: testdata/user19 has not been deployed by the official engine");
        return;
    }
    let staging = fresh_dir("committed-builds");
    let dirs = DataDirs {
        shared: testdata.join("shared19"),
        user: user.clone(),
        prebuilt: staging.join("none"),
        staging: staging.clone(),
    };
    for id in ["default", "luna_pinyin_simp.schema", "stroke.schema"] {
        build_config(&dirs, id).unwrap();
        let read = |dir: &Path| std::fs::read_to_string(dir.join(format!("{id}.yaml"))).unwrap();
        assert!(without_timestamps(&read(&user.join("build"))) == without_timestamps(&read(&staging)), "{id}");
    }
}
