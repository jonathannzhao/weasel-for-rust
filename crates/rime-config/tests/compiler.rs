// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Port of librime's test/config_compiler_test.cc.

mod common;

use common::test_dirs;
use rime_config::{Config, compile_config};

/// Like the original, without the plugins of the deployer.
fn compile(id: &str) -> Config {
    let report = compile_config(&test_dirs(), id, false);
    assert!(report.loaded);
    report.config
}

#[test]
fn include_local_reference() {
    let config = compile("config_compiler_test");
    for i in 0..4 {
        let prefix = format!("include_local_reference/@{i}/");
        assert!(config.is_null(&format!("{prefix}__include")));
        for (race, player) in [("terrans", "slayers_boxer"), ("protoss", "grrrr"), ("zerg", "yellow")] {
            assert_eq!(config.get_string(&format!("{prefix}{race}/player")).as_deref(), Some(player));
        }
    }
}

#[test]
fn include_external_reference() {
    let config = compile("config_compiler_test");
    let prefix = "include_external_reference/";
    assert!(config.is_null(&format!("{prefix}terrans/__include")));
    assert_eq!(config.get_int(&format!("{prefix}terrans/tank/cost/mineral")), Some(150));
    assert_eq!(config.get_int(&format!("{prefix}terrans/tank/cost/gas")), Some(100));
    assert!(config.is_null(&format!("{prefix}protoss")));
    assert!(config.is_null(&format!("{prefix}zerg")));
}

#[test]
fn include_external_file() {
    let config = compile("config_compiler_test");
    let prefix = "include_external_file/";
    assert!(config.is_null(&format!("{prefix}__include")));
    for race in ["terrans", "protoss", "zerg"] {
        assert!(config.get_map(&format!("{prefix}{race}")).is_some());
    }
    assert_eq!(config.get_int(&format!("{prefix}terrans/supply/produced")), Some(28));
    assert!(config.get_list(&format!("{prefix}protoss/air_force")).is_some());
    assert_eq!(config.get_string(&format!("{prefix}zerg/queen")).as_deref(), Some("Kerrigan"));
}

#[test]
fn patch_reference() {
    let config = compile("config_compiler_test");
    assert!(config.is_null("patch_reference/__patch"));
    assert_eq!(config.list_size("patch_reference/battlefields"), 4);
    assert_eq!(config.get_string("patch_reference/battlefields/@3").as_deref(), Some("match point"));
}

#[test]
fn patch_literal() {
    let config = compile("config_compiler_test");
    assert!(config.is_null("patch_literal/__patch"));
    assert_eq!(config.list_size("patch_literal/zerg/ground_units"), 6);
    assert_eq!(config.get_string("patch_literal/zerg/ground_units/@5").as_deref(), Some("lurker"));
    // patched on a copy of the included node
    assert_eq!(config.list_size("/starcraft/zerg/ground_units"), 5);
}

#[test]
fn patch_list() {
    let config = compile("config_compiler_test");
    assert!(config.is_null("patch_list/protoss/__patch"));
    assert_eq!(config.list_size("patch_list/protoss/ground_units"), 8);
    assert_eq!(config.get_string("patch_list/protoss/ground_units/@6").as_deref(), Some("dark templar"));
    assert_eq!(config.get_string("patch_list/protoss/ground_units/@7").as_deref(), Some("dark archon"));
    // patched on a copy of the included node
    assert_eq!(config.list_size("/starcraft/protoss/ground_units"), 6);
}

#[test]
fn dependency_chaining() {
    let config = compile("config_dependency_test");
    for key in ["alpha", "beta", "delta"] {
        assert!(config.is_null(&format!("dependency_chaining/{key}/__include")));
        assert_eq!(config.get_string(&format!("dependency_chaining/{key}")).as_deref(), Some("success"));
    }
}

/// https://github.com/rime/librime/issues/141
#[test]
fn dependency_priorities() {
    let config = compile("config_dependency_test");
    for (race, player) in [("terrans", "nada"), ("protoss", "bisu")] {
        let prefix = format!("dependency_priorities/{race}");
        assert!(config.is_null(&format!("{prefix}/__include")));
        assert!(config.is_null(&format!("{prefix}/__patch")));
        assert_eq!(config.get_string(&format!("{prefix}/player")).as_deref(), Some(player));
    }
}

#[test]
fn optional_reference() {
    let config = compile("config_optional_reference_test");
    assert!(config.is_null("/__include"));
    assert!(config.is_null("/__patch"));
    assert_eq!(config.get_bool("/untouched"), Some(true));
}

#[test]
fn append_with_include() {
    let config = compile("config_merge_test");
    let prefix = "append_with_include/";
    assert!(config.is_null(&format!("{prefix}list/__include")));
    assert!(config.is_null(&format!("{prefix}list/__append")));
    assert_eq!(config.list_size(&format!("{prefix}list")), 6 + 2);
    assert_eq!(config.get_string(&format!("{prefix}list/@6")).as_deref(), Some("dark templar"));
    assert_eq!(config.get_string(&format!("{prefix}list/@7")).as_deref(), Some("dark archon"));
    // appended to a copy, the original list is untouched
    assert_eq!(config.list_size("/starcraft/protoss/ground_units"), 6);
}

#[test]
fn append_with_patch() {
    let config = compile("config_merge_test");
    let prefix = "append_with_patch/";
    assert!(config.is_null(&format!("{prefix}__include")));
    assert!(config.is_null(&format!("{prefix}__patch")));
    assert_eq!(config.get_string(&format!("{prefix}terrans/player")).as_deref(), Some("slayers_boxer, nada"));
    assert_eq!(config.list_size(&format!("{prefix}terrans/air_units")), 2);
    assert_eq!(config.get_string(&format!("{prefix}terrans/air_units/@0")).as_deref(), Some("wraith"));
    assert_eq!(config.get_string(&format!("{prefix}terrans/air_units/@1")).as_deref(), Some("battlecruiser"));
    assert_eq!(config.list_size(&format!("{prefix}protoss/ground_units")), 6 + 2);
    // appended to a copy, the originals are untouched
    assert_eq!(config.get_string("/starcraft/terrans/player").as_deref(), Some("slayers_boxer"));
    assert!(config.is_null("/starcraft/terrans/air_units"));
    assert_eq!(config.list_size("/starcraft/protoss/ground_units"), 6);
}

#[test]
fn merge_tree() {
    let config = compile("config_merge_test");
    let prefix = "merge_tree/";
    assert!(config.is_null(&format!("{prefix}__include")));
    assert_eq!(config.get_string(&format!("{prefix}terrans/player")).as_deref(), Some("slayers_boxer"));
    assert!(config.is_null(&format!("{prefix}terrans/air_units")));
    assert_eq!(config.list_size(&format!("{prefix}terrans/ground_units")), 5 + 2);
    assert_eq!(config.get_string(&format!("{prefix}terrans/ground_units/@5")).as_deref(), Some("medic"));
    assert_eq!(config.get_string(&format!("{prefix}terrans/ground_units/@6")).as_deref(), Some("goliath"));

    assert_eq!(config.get_string(&format!("{prefix}protoss/player")).as_deref(), Some("grrrr"));
    assert!(config.is_null(&format!("{prefix}protoss/ground_units/__append")));
    assert_eq!(config.list_size(&format!("{prefix}protoss/ground_units")), 6 + 2);
    assert_eq!(config.get_string(&format!("{prefix}protoss/ground_units/@6")).as_deref(), Some("dark templar"));
    assert_eq!(config.get_string(&format!("{prefix}protoss/ground_units/@7")).as_deref(), Some("dark archon"));

    assert_eq!(config.get_string(&format!("{prefix}zerg/player")).as_deref(), Some("yellow"));
    assert!(config.get_list(&format!("{prefix}zerg/ground_units")).is_some_and(|l| l.is_empty()));

    // merged into a copy, the originals are untouched
    assert!(config.is_null("/starcraft/terrans/ground_units"));
    assert_eq!(config.list_size("/starcraft/protoss/ground_units"), 6);
    assert_eq!(config.list_size("/starcraft/zerg/ground_units"), 5);
}

#[test]
fn create_list_with_inplace_patch() {
    let config = compile("config_merge_test");
    assert_eq!(config.list_size("create_list_with_inplace_patch/all_ground_units"), 16);
}

#[test]
fn best_effort_resolution_of_circles() {
    let config = compile("config_circular_dependency_test");
    assert!(config.is_null("test/__patch"));
    assert!(config.is_null("test/work/__include"));
    assert_eq!(config.get_string("test/home").as_deref(), Some("naive"));
    assert_eq!(config.get_string("test/work").as_deref(), Some("excited"));
}
