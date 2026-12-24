// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
#![allow(dead_code)]

use rime_config::DataDirs;
use std::path::{Path, PathBuf};

/// A new empty directory for the output of one test.
pub fn fresh_dir(name: &str) -> PathBuf {
    // With a drive letter, which the variable does not have when the tests run under Wine.
    let dir = std::path::absolute(Path::new(env!("CARGO_TARGET_TMPDIR")).join(name)).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// librime's own test files, as source files.
pub fn test_dirs() -> DataDirs {
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data");
    let none = Path::new(env!("CARGO_TARGET_TMPDIR")).join("does-not-exist");
    DataDirs { shared: data, user: none.clone(), prebuilt: none.clone(), staging: none }
}
