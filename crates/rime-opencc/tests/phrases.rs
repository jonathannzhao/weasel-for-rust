// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Longest match, group policies and word alternatives on the librime 1.19 data set and on
//! small inline configs.
use rime_opencc::Opencc;
use std::path::{Path, PathBuf};

fn data(name: &str) -> Opencc {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/shared19/opencc");
    Opencc::load(&dir.join(name)).unwrap()
}

fn temp(name: &str, json: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("c.json"), json).unwrap();
    dir
}

fn text(o: &Opencc, s: &str) -> String {
    o.convert_text(s).unwrap_or_else(|| s.to_owned())
}

#[test]
fn phrase_overrides_characters() {
    let s2t = data("s2t.json");
    assert_eq!(text(&s2t, "发"), "發");
    assert_eq!(text(&s2t, "头发"), "頭髮");
    assert_eq!(text(&s2t, "我的头发很干燥"), "我的頭髮很乾燥");
    assert_eq!(text(&data("s2twp.json"), "鼠标"), "滑鼠");
    let t2s = data("t2s.json");
    assert_eq!(text(&t2s, "乾燥"), "干燥");
    assert_eq!(text(&t2s, "乾坤"), "乾坤");
}

#[test]
fn unchanged_is_none() {
    let t2s = data("t2s.json");
    for s in ["", "abc", "中国", "，。"] {
        assert_eq!(t2s.convert_text(s), None);
        assert_eq!(t2s.convert_word(s), None);
    }
}

#[test]
fn word_alternatives() {
    let s2t = data("s2t.json");
    let forms = s2t.convert_word("里").unwrap();
    assert!(forms.len() > 1 && forms.contains(&"裏".to_owned()), "{forms:?}");
    // Not an entry anywhere, so ConvertWord declines although ConvertText converts it.
    assert_eq!(s2t.convert_word("我发我发我"), None);
    assert!(s2t.convert_text("我发我发我").is_some());
}

#[test]
fn description_sequence_is_not_converted_inside() {
    let s2t = data("s2t.json");
    assert_eq!(s2t.convert_text("⿰发发"), None);
    assert_eq!(text(&s2t, "⿰发发发"), "⿰发发發");
    // An incomplete sequence does not protect anything.
    assert_eq!(text(&s2t, "⿰发"), "⿰發");
}

#[test]
fn group_policies_and_text_dicts() {
    let json = |policy: &str| {
        format!(
            r#"{{ // comments and trailing commas are legal
              "name": "t", "conversion_chain": [ {{"dict": {{"type": "group", "match_policy": "{policy}", "dicts": [
                {{"type": "inline", "entries": {{"ab": "1"}}}},
                {{"type": "text", "file": "d.txt"}},
              ]}}}} ] }}"#
        )
    };
    for (policy, expected) in [("short_circuit", "1c"), ("union", "2")] {
        let dir = temp(policy, &json(policy));
        std::fs::write(dir.join("d.txt"), "# c\r\nabc\t2\r\nx\ty z\r\n").unwrap();
        let o = Opencc::load(&dir.join("c.json")).unwrap();
        assert_eq!(text(&o, "abc"), expected, "{policy}");
        assert_eq!(o.convert_word("x"), Some(vec!["y".to_owned(), "z".to_owned()]));
        assert_eq!(o.random_convert_text("x", &mut |n| n - 1).as_deref(), Some("z"));
        assert_eq!(o.random_convert_text("q", &mut |_| 0), None);
    }
}

#[test]
fn bad_input_is_an_error_not_a_panic() {
    assert!(Opencc::load(Path::new("does-not-exist.json")).is_err());
    for (name, json) in [("syntax", "{"), ("nochain", "{}"), ("deep", &"[".repeat(100_000))] {
        assert!(Opencc::load(&temp(name, json).join("c.json")).is_err(), "{name}");
    }
    let dir = temp("damaged", r#"{"conversion_chain":[{"dict":{"type":"ocd2","file":"d.ocd2"}}]}"#);
    let good = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/shared19/opencc/TSPhrases.ocd2");
    let good = std::fs::read(good).unwrap();
    for cut in [0, 10, 19, 40, good.len() / 2, good.len() - 1] {
        std::fs::write(dir.join("d.ocd2"), &good[..cut]).unwrap();
        assert!(Opencc::load(&dir.join("c.json")).is_err(), "cut at {cut}");
    }
}

#[test]
fn shareable() {
    fn check<T: Send + Sync>() {}
    check::<Opencc>();
}

#[test]
fn repeated_calls_give_the_same_answer() {
    // Covers the cached paths, including results too long to keep and two configs at once.
    let (s2t, t2s) = (data("s2t.json"), data("t2s.json"));
    let long = "头发".repeat(4);
    for _ in 0..3 {
        assert_eq!(text(&s2t, "头发"), "頭髮");
        assert_eq!(text(&t2s, "头发"), "头发");
        assert_eq!(text(&t2s, "頭髮"), "头发");
        assert_eq!(text(&s2t, &long), "頭髮".repeat(4));
        assert!(s2t.convert_word("里").unwrap().len() > 1);
        assert_eq!(t2s.convert_word("里"), None);
    }
}

#[test]
fn alternatives_stop_at_the_end_of_their_entry() {
    let dir = temp("values", r#"{"conversion_chain":[{"dict":{"type":"text","file":"d.txt"}}]}"#);
    std::fs::write(dir.join("d.txt"), "a\t1 2\nb\t3\nc\t4\n").unwrap();
    let o = Opencc::load(&dir.join("c.json")).unwrap();
    assert_eq!(o.convert_word("a"), Some(vec!["1".to_owned(), "2".to_owned()]));
    assert_eq!(o.convert_word("b"), Some(vec!["3".to_owned()]));
    assert_eq!(o.random_convert_text("a", &mut |n| n - 1).as_deref(), Some("2"));
}
