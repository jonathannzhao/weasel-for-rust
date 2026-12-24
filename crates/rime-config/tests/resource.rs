// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Port of librime's test/resource_resolver_test.cc, plus the conversions between file names and ids.

mod common;

use common::fresh_dir;
use rime_config::{CONFIG, DataDirs, ResourceType, resolve, resolve_with_fallback};
use std::path::Path;

const MINERALS: ResourceType = ResourceType { name: "minerals", prefix: "not_", suffix: ".minerals" };

#[test]
fn resolve_path() {
    let actual = resolve(Path::new("/starcraft"), &MINERALS, "enough");
    assert!(actual.is_absolute());
    assert_eq!(actual, std::path::absolute("/starcraft/not_enough.minerals").unwrap());
}

#[test]
fn fallback_root_path() {
    let dir = fresh_dir("fallback_root_path");
    let (root, fallback) = (dir.join("root"), dir.join("fallback"));
    for d in [&root, &fallback] {
        std::fs::create_dir(d).unwrap();
    }
    std::fs::write(fallback.join("not_present.minerals"), "").unwrap();
    std::fs::write(fallback.join("not_both.minerals"), "").unwrap();
    std::fs::write(root.join("not_both.minerals"), "").unwrap();
    let resolve = |id| resolve_with_fallback(&root, &fallback, &MINERALS, id);
    assert_eq!(resolve("present"), fallback.join("not_present.minerals"));
    assert_eq!(resolve("both"), root.join("not_both.minerals"));
    assert_eq!(resolve("any"), root.join("not_any.minerals"));
}

#[test]
fn data_dirs() {
    let dir = fresh_dir("data_dirs");
    let [shared, user, prebuilt, staging] = ["shared", "user", "prebuilt", "staging"].map(|d| dir.join(d));
    let dirs = DataDirs { shared, user, prebuilt, staging };
    for d in [&dirs.shared, &dirs.user, &dirs.prebuilt, &dirs.staging] {
        std::fs::create_dir(d).unwrap();
    }
    for file in [
        dirs.shared.join("a.yaml"),
        dirs.shared.join("b.yaml"),
        dirs.user.join("b.yaml"),
        dirs.prebuilt.join("a.yaml"),
    ] {
        std::fs::write(file, "").unwrap();
    }
    assert_eq!(dirs.resolve_source(&CONFIG, "a"), dirs.shared.join("a.yaml"));
    assert_eq!(dirs.resolve_source(&CONFIG, "b"), dirs.user.join("b.yaml"));
    assert_eq!(dirs.resolve_deployed(&CONFIG, "a"), dirs.prebuilt.join("a.yaml"));
    assert_eq!(dirs.resolve_deployed(&CONFIG, "b"), dirs.staging.join("b.yaml"));
    assert_eq!(dirs.resolve_user(&CONFIG, "a"), dirs.user.join("a.yaml"));
    assert_eq!(dirs.resolve_staging(&CONFIG, "a"), dirs.staging.join("a.yaml"));
}

#[test]
fn file_names_and_ids() {
    assert_eq!(CONFIG.to_resource_id("default.yaml"), "default");
    assert_eq!(CONFIG.to_resource_id("default"), "default");
    assert_eq!(CONFIG.to_resource_id("luna_pinyin.schema.yaml"), "luna_pinyin.schema");
    assert_eq!(CONFIG.to_file_path("default"), "default.yaml");
    assert_eq!(CONFIG.to_file_path("default.yaml"), "default.yaml");
    assert_eq!(MINERALS.to_file_path("enough"), "not_enough.minerals");
    assert_eq!(MINERALS.to_file_path("sub/enough"), "sub/enough.minerals");
    assert_eq!(MINERALS.to_resource_id("enough"), "enough");
    if cfg!(windows) {
        assert_eq!(CONFIG.to_resource_id("sub\\default.yaml"), "sub/default");
    }
}
