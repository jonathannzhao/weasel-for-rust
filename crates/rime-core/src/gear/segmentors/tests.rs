// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! The cases of librime/test/segmentor_test.cc and more.
use super::*;
use crate::gear::processors::tests::Keyboard;
use rime_config::Config;

/// "0,2{abc}|2,3{raw}"
fn show(c: &Composition) -> String {
    let segment = |s: &Segment| {
        let mut tags: Vec<&str> = s.tags.iter().map(Sym::as_str).collect();
        tags.sort();
        format!("{},{}{{{}}}", s.start, s.end, tags.join(","))
    };
    c.iter().map(segment).collect::<Vec<_>>().join("|")
}
fn composition(k: &Keyboard) -> String {
    show(&k.session.engine.composition.borrow())
}
/// One segmentor alone, on input that has not been looked at.
fn segment(k: &Keyboard, name: &str, input: &str) -> (Composition, bool) {
    let segmentor = create(&Ticket::new(&k.session.engine, "segmentor", name)).unwrap();
    let mut c = Composition::default();
    c.reset(input);
    let goes_on = segmentor.proceed(&k.session.engine, &mut c);
    (c, goes_on)
}

#[test]
fn abc_segmentor() {
    let k = Keyboard::with(Config::default());
    let (c, goes_on) = segment(&k, "abc_segmentor", "3.1415926");
    assert!(goes_on && !c.has_finished_segmentation() && c.is_empty());
    let (c, goes_on) = segment(&k, "abc_segmentor", "zyxwvutsrqponmlkjihgfedcba");
    assert!(goes_on && c.has_finished_segmentation());
    assert_eq!(show(&c), "0,26{abc}");
    let (c, goes_on) = segment(&k, "abc_segmentor", "abcdefg.1415926");
    assert!(goes_on && !c.has_finished_segmentation());
    assert_eq!(show(&c), "0,7{abc}");
}

const SPELLING: &str = "
speller: {alphabet: abcx;, initials: abc, finals: ';', delimiter: \" '\"}
abc_segmentor: {extra_tags: [more, abc, [no], another]}
";

#[test]
fn abc_segmentor_settings() {
    let k = Keyboard::with(Config::from_yaml(SPELLING).unwrap());
    let end = |input| show(&segment(&k, "abc_segmentor", input).0);
    assert_eq!(end("abc"), "0,3{abc,another,more}");
    assert_eq!(end("ax;b"), "0,4{abc,another,more}");
    assert_eq!(end("a;xb"), "0,2{abc,another,more}", "after a final there has to be an initial");
    assert_eq!(end("a'b c"), "0,5{abc,another,more}");
    assert_eq!(end("a'xb"), "0,2{abc,another,more}", "or after a delimiter");
    assert_eq!(end("'a"), "", "input does not begin with one");
    assert_eq!(end("xa"), "");
}

#[test]
fn abc_segmentor_goes_on_where_it_was() {
    let k = Keyboard::with(Config::from_yaml(SPELLING).unwrap());
    let new = || AbcSegmentor::new(&Ticket::new(&k.session.engine, "segmentor", "abc_segmentor"));
    let used = new();
    let mut seed = 7u64;
    let mut random = |n: usize| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 33) as usize % n
    };
    let mut input: Vec<u8> = Vec::new();
    let mut start = 0;
    for _ in 0..50000 {
        match random(12) {
            0 => input.clear(),
            1 | 2 => input.truncate(random(input.len() + 1)),
            3 => start = random(input.len() + 1),
            4 if !input.is_empty() => {
                let at = random(input.len());
                input[at] = b"abcx;'?"[random(7)];
            }
            _ => input.push(b"aabbccx;'? "[random(11)]),
        }
        start = start.min(input.len());
        let text = String::from_utf8_lossy(&input);
        assert_eq!(used.end_of_segment(&input, start), new().end_of_segment(&input, start), "{text:?} from {start}");
    }
}

#[test]
fn affix_segmentor() {
    let settings = [
        (
            "engine/segmentors",
            "[ascii_segmentor, matcher, abc_segmentor, affix_segmentor@lookup, punct_segmentor, fallback_segmentor]",
        ),
        ("recognizer/patterns", "{lookup: \"`[a-z]*'?$\"}"),
        ("lookup", "{tag: lookup, prefix: '`', suffix: \"'\", tips: 查, closing_tips: 完, extra_tags: [punct, other]}"),
    ];
    let k = Keyboard::new("[recognizer, speller, selector, express_editor]", &settings);
    k.types("`");
    assert_eq!((composition(&k).as_str(), k.preedit().as_str()), ("0,1{lookup_prefix}", "`查"));
    k.types("ni");
    assert_eq!(composition(&k), "0,1{lookup_prefix,phony}|1,3{lookup,other,punct}");
    assert_eq!((k.preedit().as_str(), k.page().as_str()), ("ni", "[你] 尼 泥"));
    k.types("'");
    assert_eq!(composition(&k), "0,1{lookup_prefix,phony}|1,3{lookup,other,punct}|3,4{lookup_suffix,phony}");
    assert_eq!(k.preedit(), "你'完");
    assert_eq!(k.types("{space}"), "你", "the affixes stand for nothing");
    k.types("`'");
    assert_eq!(composition(&k), "0,1{lookup_prefix,phony}|1,2{lookup_suffix,phony}");

    // what remains after a selection for a part of the code is still to be looked up
    let engine = &k.session.engine;
    let segmentor = create(&Ticket::new(engine, "segmentor", "affix_segmentor@lookup")).unwrap();
    let mut c = Composition::default();
    c.reset("`nihao");
    for (start, end, tags) in [(0, 3, &["lookup", "partial"][..]), (3, 6, &["abc"])] {
        let mut s = Segment::new(start, end);
        tags.iter().for_each(|t| s.tags.insert(Sym::new(t)));
        c.push(s);
    }
    assert!(segmentor.proceed(engine, &mut c));
    assert_eq!(show(&c), "0,3{lookup,partial}|3,6{lookup}");
}

#[test]
fn raw_input() {
    let k = Keyboard::new("[speller, fluid_editor]", &[]);
    k.types("#%a");
    assert_eq!(composition(&k), "0,2{raw}|2,3{abc,punct}");
    k.session.engine.set_option("ascii_mode", true);
    assert_eq!(composition(&k), "0,3{raw}");
    k.session.engine.set_option("ascii_mode", false);
    k.session.engine.set_input("aü#");
    assert_eq!(composition(&k), "0,1{abc,punct}|1,4{raw}", "characters stay whole");
}

#[test]
fn matcher_goes_back_to_where_the_pattern_begins() {
    let settings = [("recognizer/patterns", "{mail: '^[a-z]+@$', x: '^#$'}")];
    let k = Keyboard::new("[recognizer, speller, fluid_editor]", &settings);
    k.types("ni#");
    assert_eq!(composition(&k), "0,2{abc,punct}|2,3{raw}");
    k.types("{BackSpace}@");
    assert_eq!(composition(&k), "0,3{mail}");
    // a schema can have more than one, each with its own patterns
    let (c, goes_on) = segment(&k, "matcher@nothing", "ni@");
    assert!(goes_on && c.is_empty());
    let (c, goes_on) = segment(&k, "matcher", "ni@");
    assert!(goes_on);
    assert_eq!(show(&c), "0,3{mail}");
}
