// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Files written by the official engine survive being read and written here to the last byte.

use rime_config::Config;
use std::path::Path;

#[test]
fn rewriting_changes_nothing() {
    let user = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/user19");
    if !user.join("build").exists() {
        eprintln!("skipped: testdata/user19 has not been deployed by the official engine");
        return;
    }
    let names = [
        "user.yaml",
        "installation.yaml",
        "default.custom.yaml",
        "weasel.custom.yaml",
        "build/default.yaml",
        "build/weasel.yaml",
        "build/stroke.schema.yaml",
        "build/luna_pinyin.schema.yaml",
        "build/luna_pinyin_simp.schema.yaml",
        "build/luna_pinyin_fluency.schema.yaml",
    ];
    for name in names {
        let Ok(original) = std::fs::read_to_string(user.join(name)) else {
            eprintln!("skipped: {name}");
            continue;
        };
        let config = Config::load(&user.join(name)).unwrap();
        assert!(config.to_yaml() == original.replace("\r\n", "\n"), "{name}");
    }
}
