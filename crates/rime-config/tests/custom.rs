// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! What tests/official_api.rs cannot compare with the official engine, because nothing in its API leads there.

mod common;

use common::fresh_dir;
use rime_config::{Config, compare_version_string, file_checksum, update_config_file};

#[test]
fn version_order() {
    for (x, y, expected) in [
        ("1.0", "1.0", 0),
        ("1.0", "1", 0),
        ("1.10", "1.9", 1),
        ("0.9", "0.10", -1),
        ("", "", 0),
        ("1", "", 1),
        ("2.0", "1.0.custom.123", 1),
        ("1.0.custom.123", "1.0", 1),
        ("1..1", "1.0.1", 0),
    ] {
        assert_eq!(compare_version_string(x, y), expected, "{x} {y}");
        assert_eq!(compare_version_string(y, x), -expected, "{y} {x}");
    }
}

#[test]
fn checksum() {
    let file = fresh_dir("checksum").join("check");
    std::fs::write(&file, "123456789").unwrap();
    assert_eq!(file_checksum(&file), 0xCBF4_3926);
    std::fs::write(&file, "").unwrap();
    assert_eq!(file_checksum(&file), 0);
    assert_eq!(file_checksum(&file.with_file_name("missing")), 0);
}

/// The update strategy in the comment above Customizer::UpdateConfigFile.
#[test]
fn update_config_file_in_place() {
    let dir = fresh_dir("update_config_file");
    let source = dir.join("shared.yaml");
    let dest = dir.join("test.schema.yaml");
    let custom = dir.join("test.custom.yaml");
    let write_source =
        |version: &str| std::fs::write(&source, format!("version: '{version}'\nname: original\n")).unwrap();
    let write_custom = |name: &str| std::fs::write(&custom, format!("patch: {{name: {name}}}\n")).unwrap();
    let update = || update_config_file(&source, &dest, "version");
    let expect = |version: &str, name: &str| {
        let config = Config::load(&dest).unwrap();
        let mut version = version.to_string();
        if version.ends_with(".custom.") {
            version += &file_checksum(&custom).to_string();
        }
        assert_eq!(config.get_string("version").unwrap(), version);
        assert_eq!(config.get_string("name").unwrap(), name);
    };

    write_source("1.0");
    assert!(update(), "nothing there yet");
    expect("1.0", "original");
    assert!(!update(), "up to date");
    write_source("2.0");
    assert!(update());
    expect("2.0", "original");
    write_custom("mine");
    assert!(update(), "a new customization");
    expect("2.0.custom.", "mine");
    assert!(!update(), "up to date");
    write_custom("changed");
    assert!(update());
    expect("2.0.custom.", "changed");
    write_source("3.0");
    assert!(update());
    expect("3.0.custom.", "changed");
    // An older source does not replace the file, but customizing starts from it again.
    write_source("1.0");
    assert!(!update());
    write_custom("last");
    assert!(update());
    expect("1.0.custom.", "last");
    std::fs::remove_file(&custom).unwrap();
    assert!(update());
    expect("1.0", "original");
    std::fs::remove_file(&source).unwrap();
    assert!(!update(), "no source");
}
