// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Files that are not plain UTF-8. The expected results are those of the official engine.

mod common;

use common::fresh_dir;
use rime_config::{Config, ConfigError};

#[test]
fn encodings() {
    let file = fresh_dir("encodings").join("test.yaml");
    let load = |bytes: &[u8]| {
        std::fs::write(&file, bytes).unwrap();
        Config::load(&file)
    };
    let text = "\u{FEFF}名: [鼠鬚管, 😀]\nb: c\n";
    let expected = "b: c\n\"名\":\n  - \"鼠鬚管\"\n  - \"😀\"";
    let utf16: Vec<u16> = text.encode_utf16().collect();
    let utf32: Vec<u32> = text.chars().map(u32::from).collect();
    let encoded: [Vec<u8>; 6] = [
        text.into(),
        text.replace('\n', "\r\n").into(),
        utf16.iter().flat_map(|c| c.to_le_bytes()).collect(),
        utf16.iter().flat_map(|c| c.to_be_bytes()).collect(),
        utf32.iter().flat_map(|c| c.to_le_bytes()).collect(),
        utf32.iter().flat_map(|c| c.to_be_bytes()).collect(),
    ];
    for bytes in &encoded {
        assert_eq!(load(bytes).unwrap().to_yaml(), expected);
    }
    // Without a byte order mark the zeros next to the first character give it away.
    let without_mark: Vec<u8> = "a: 中".encode_utf16().flat_map(u16::to_le_bytes).collect();
    assert_eq!(load(&without_mark).unwrap().get_string("a").unwrap(), "中");

    // GB 18030, the encoding of old Chinese text files.
    assert_eq!(
        load(b"a: \xD6\xD0\xCE\xC4\nb: 1\n").unwrap().to_yaml(),
        "a: \"\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}\"\nb: 1"
    );
    // Complete sequences that are no characters are replaced as a whole.
    let not_allowed = b"- \xED\xA0\x80\n- \xF4\x90\x80\x80\n- \xF8\x80\n- \xEF\xBF\xBE\n- \xE4\xB8\n";
    let expected =
        ["\u{FFFD}", "\u{FFFD}", "\u{FFFD}", "\u{FFFD}", "\u{FFFD}"].map(|s| format!("- \"{s}\"")).join("\n");
    assert_eq!(load(not_allowed).unwrap().to_yaml(), expected);
}

/// What a power failure leaves behind.
#[test]
fn zeros() {
    let file = fresh_dir("zeros").join("test.yaml");
    for n in [1, 2, 4, 5, 8, 100, 4096, 5000] {
        std::fs::write(&file, vec![0; n]).unwrap();
        assert!(matches!(Config::load(&file), Err(ConfigError::Yaml { .. })), "{n}");
        let mut text = b"a: 1\nb: 2\n".to_vec();
        text.extend(vec![0; n]);
        std::fs::write(&file, text).unwrap();
        assert!(matches!(Config::load(&file), Err(ConfigError::Yaml { .. })), "{n} after some text");
    }
}

#[test]
fn control_characters() {
    let to_yaml = |text: &str| Config::from_yaml(text).map(|c| c.to_yaml()).ok();
    assert_eq!(to_yaml("a: b\u{1}c\n").unwrap(), "a: \"b\\x01c\"");
    assert_eq!(to_yaml("a: b\u{4}c\nd: 1\n").unwrap(), "a: \"b\\x04c\"\nd: 1");
    assert_eq!(to_yaml("a: \"b\u{4}c\"\n").unwrap(), "a: \"b\\x04c\"");
    assert_eq!(to_yaml("a: |\n  b\u{4}c\nd: 1\n"), None);
    assert_eq!(to_yaml("a: \"x\\_y\\Nz\"").unwrap(), "a: \"x\u{FFFD}y\u{FFFD}z\"");
    assert_eq!(to_yaml("a: \"\\L\\P\\e\"").unwrap(), "a: \"\u{2028}\u{2029}\\x1b\"");
    // NUL works like a backslash between double quotes.
    assert_eq!(to_yaml("x: 1\ny: a\0tb\n").unwrap(), "x: 1\ny: \"a\\tb\"");
    assert_eq!(to_yaml("x: 1\ny: a\0cb\n"), None);
    assert_eq!(to_yaml("x: 1\n# \0 c\ny: '\0'\n").unwrap(), "x: 1\ny: \"\\x00\"");
}
