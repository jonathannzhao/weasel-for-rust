// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Filters as schemas use them; the rules of each are tested beside its code.
use crate::engine::*;
use crate::gear::table::fixture::*;
use crate::translation::*;
use std::rc::Rc;

const SCHEMA: &str = "schema: {schema_id: t}\ntranslator: {dictionary: t, enable_user_dict: false}\n\
    codes: {dictionary: py, comment_format: [\"xform/^(.*)$/<$1>/\"], tags: [abc]}\n\
    append: {dictionary: py, append_comment: true}\noverwrite: {dictionary: py, overwrite_comment: true}\n\
    none: {comment_format: []}\nreverse_lookup: {dictionary: py}\n";

fn fixture() -> Fixture {
    let f = Fixture::empty();
    f.dict("t", "一 a 90\n三三 a 85\n丁 a 80\n㐀 a 50\n二 ab 70", "", &[], &[]);
    f.dict("py", "一 yi\n二 er\n一 yao", "", &[], &[]);
    f.schema("t", SCHEMA);
    f
}
fn filter(e: &Engine, prescription: &str) -> Option<Rc<dyn Filter>> {
    crate::gear::create_filter(&Ticket::new(e, "filter", prescription))
}
/// The words for "a" after some filters.
fn filtered(e: &Engine, prescriptions: &[&str]) -> Vec<String> {
    let t = crate::gear::create_translator(&Ticket::new(e, "translator", "table_translator")).unwrap();
    let mut t: BoxTranslation = t.query(e, "a", &segment("abc", 0, 1)).unwrap();
    for p in prescriptions {
        t = filter(e, p).unwrap().apply(e, t, &Default::default());
    }
    list(Some(t), 99).iter().map(|c| c.rsplit_once(' ').unwrap().0.to_string()).collect()
}

#[test]
fn codes_of_another_dictionary() {
    let f = fixture();
    let e = f.engine("t");
    let plain = ["table 一 ", "table 三三 ", "table 丁 ", "table 㐀 ", "completion 二 ~b"];
    assert_eq!(filtered(&e, &[]), plain);
    // a comment that is there already stays; words without a code get none
    assert_eq!(filtered(&e, &["reverse_lookup_filter@codes"]), ["table 一 <yao yi>", "table 三三 ", "table 丁 ", "table 㐀 ", "completion 二 ~b"]);
    assert_eq!(filtered(&e, &["reverse_lookup_filter@append"])[4], "completion 二 ~b er");
    assert_eq!(filtered(&e, &["reverse_lookup_filter@overwrite"])[4], "completion 二 er");
    assert_eq!(filtered(&e, &["reverse_lookup_filter@codes", "reverse_lookup_filter@append"])[0], "table 一 <yao yi> yao yi");
    // without a dictionary it does nothing; without a name it is configured under reverse_lookup
    assert_eq!(filtered(&e, &["reverse_lookup_filter@none"]), plain);
    assert_eq!(filtered(&e, &["reverse_lookup_filter"])[0], "table 一 yao yi");
    let by_tag = filter(&e, "reverse_lookup_filter@codes").unwrap();
    assert!(by_tag.applies_to_segment(&segment("abc", 0, 1)) && !by_tag.applies_to_segment(&segment("x", 0, 1)));
    assert!(filter(&e, "uniquifier").unwrap().applies_to_segment(&segment("x", 0, 1)));
}
#[test]
fn rare_characters() {
    let f = fixture();
    let e = f.engine("t");
    for name in ["charset_filter", "cjk_minifier"] {
        assert_eq!(filtered(&e, &[name]).len(), 4);
        e.set_option("extended_charset", true);
        assert_eq!(filtered(&e, &[name]).len(), 5);
        e.set_option("extended_charset", false);
    }
    assert_eq!(filtered(&e, &["charset_filter@gbk"]).len(), 5);
    assert!(f.logs.borrow().iter().any(|l| l.contains("charset parameter is unsupported")));
    assert_eq!(filtered(&e, &["single_char_filter"]), ["table 一 ", "table 丁 ", "table 㐀 ", "table 三三 ", "completion 二 ~b"]);
}
#[test]
fn an_inactive_simplifier_hands_everything_on() {
    let f = fixture();
    let e = f.engine("t");
    assert_eq!(filtered(&e, &["simplifier"]).len(), 5);
    assert!(f.logs.borrow().is_empty(), "nothing is loaded before it is needed");
    e.set_option("simplification", true);
    assert_eq!(filtered(&e, &["simplifier"]).len(), 5);
    assert!(f.logs.borrow().iter().any(|l| l.contains("opencc config not found: t2s.json")));
    f.schema("old", "schema: {schema_id: old}\nsimplifier: {opencc_config: zht2zhs.ini}\n");
    assert!(filter(&f.engine("old"), "simplifier").is_none());
    assert!(filter(&e, "no_such_filter").is_none());
}
