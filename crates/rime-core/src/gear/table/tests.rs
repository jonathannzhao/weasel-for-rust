// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! What is checked against the official engine is in examples/table_compare.rs; these tests
//! name the rules one by one, with words small enough to see why.
use super::fixture::*;
use super::*;
use crate::key::parse_sequence;
use crate::session::Session;

const ROWS: &str = "日 a 100\n曰 a 10\n明 ab 50\n萌 abc 5\n月 b 80\n朋 bb 20\n金 c 70\n㐀 c 900";
const RULES: &[(i32, &str)] = &[(2, "AaBa"), (3, "AaBaCa")];

fn schema(translator: &str) -> String {
    format!(
        "schema: {{schema_id: t, name: t}}\n\
         engine:\n  processors: [speller, selector, express_editor]\n  segmentors: [abc_segmentor, fallback_segmentor]\n  \
         translators: [table_translator]\n\
         speller: {{alphabet: abcdefghijklmnopqrstuvwxyz, delimiter: \" '\"}}\n\
         translator:\n  dictionary: t\n  {}\n",
        translator.replace('\n', "\n  ")
    )
}
fn fixture(translator: &str) -> Fixture {
    let f = Fixture::empty();
    f.dict("t", ROWS, "日 a a\n月 b b\n金 c c", RULES, &[]);
    f.schema("t", &schema(translator));
    f
}
/// Candidates for one input, without processors and segmentors.
fn look(f: &Fixture, input: &str) -> Vec<String> {
    let e = f.engine("t");
    let t = crate::gear::create_translator(&Ticket::new(&e, "translator", "table_translator")).unwrap();
    assert!(t.query(&e, input, &segment("other", 0, input.len())).is_none());
    list(t.query(&e, input, &segment("abc", 0, input.len())), 100)
}
fn press(s: &Session, keys: &str) -> String {
    for k in parse_sequence(keys).unwrap() {
        s.process_key(k);
    }
    s.take_commit().unwrap_or_default()
}
/// "type text comment" of the whole menu.
fn menu(s: &Session) -> Vec<String> {
    let Some(m) = s.engine.menu() else { return Vec::new() };
    (0..m.prepare(100))
        .filter_map(|i| m.get(i))
        .map(|c| [c.ty.get().as_str(), &c.text(), &c.comment()].join(" ").trim_end().to_string())
        .collect()
}

#[test]
fn completes_codes_and_formats_what_is_shown() {
    let f = fixture("enable_user_dict: false\npreedit_format: [\"xlit/abc/ABC/\"]\ncomment_format: [\"xform/~/-/\", \"xlit/abc/xyz/\"]");
    assert_eq!(look(&f, "a"), ["table 日  A", "table 曰  A", "completion 明 -y A", "completion 萌 -yz A"]);
    // delimiters at the end belong to the preedit, not to the code
    assert_eq!(look(&f, "a'"), ["table 日  A'", "table 曰  A'", "completion 明 -y A'", "completion 萌 -yz A'"]);
    let f = fixture("enable_user_dict: false\nenable_completion: false");
    assert_eq!(look(&f, "a"), ["table 日  a", "table 曰  a"]);
    assert!(look(&f, "zz").is_empty());
}

#[test]
fn finds_all_of_many_codes() {
    let f = Fixture::empty();
    let letters = "abcdefghijklmnopqrstuvwxyz";
    // 676 codes "x??" with one word each, all with different weights
    let codes: Vec<String> = letters.chars().flat_map(|a| letters.chars().map(move |b| format!("x{a}{b}"))).collect();
    let rows: Vec<String> = codes.iter().enumerate().map(|(i, c)| format!("w{c} {c} {}", 1000 + i * 37 % 677)).collect();
    f.dict("t", &rows.join("\n"), "", &[], &[]);
    f.schema("t", &schema("enable_user_dict: false"));
    let e = f.engine("t");
    let t = create(&Ticket::new(&e, "translator", "table_translator")).unwrap();
    let found = list(t.query(&e, "x", &segment("abc", 0, 1)), 1000);
    assert_eq!(found.len(), 676);
    // ten codes are searched first, then ninety more: within a round the common words come first
    let weight = |s: &String| rows.iter().find(|r| s.contains(r.split(' ').next().unwrap())).unwrap().split(' ').nth(2).unwrap().parse::<u32>().unwrap();
    let w: Vec<u32> = found.iter().map(weight).collect();
    // sic: the first word is that of the first code, whatever its weight
    assert!(found[0].contains("wxaa "));
    assert!(w[1..10].is_sorted_by(|a, b| a > b));
    assert!(w[11..100].is_sorted_by(|a, b| a > b));
    assert!(found[..10].iter().all(|f| f.contains(" wxa")));
}

#[test]
fn learns_what_is_selected() {
    let mut f = fixture("comment_format: [\"xform/^~/-/\"]");
    let s = f.session("t");
    assert_eq!(press(&s, "a2"), "曰");
    press(&s, "a");
    assert_eq!(menu(&s), ["user_table 曰", "table 日", "completion 明 -b", "completion 萌 -bc"]);
    // of longer codes: exact matches of the table go before the user's own words
    assert_eq!(press(&s, "b "), "明");
    press(&s, "a");
    assert_eq!(menu(&s), ["user_table 曰", "table 日", "completion 明 -b", "completion 萌 -bc"]);
    press(&s, "{Escape}");
    drop(s);
    // it is still known after a restart, and a deleted word is gone
    f.restart();
    let s = f.session("t");
    press(&s, "a");
    assert_eq!(menu(&s)[0], "user_table 曰");
    s.engine.delete_candidate(0);
    assert_eq!(menu(&s)[..2], ["table 日", "table 曰"]);
}

#[test]
fn backspace_right_after_a_commit_takes_the_lesson_back() {
    let f = fixture("");
    let s = f.session("t");
    assert_eq!(press(&s, "a2{BackSpace}"), "曰");
    press(&s, "a");
    assert_eq!(menu(&s)[0], "table 日");
}

#[test]
fn encodes_what_is_typed_in_a_row() {
    let f = fixture("enable_encoder: true\nmax_phrase_length: 3\nenable_sentence: false");
    let s = f.session("t");
    assert_eq!(press(&s, "b a b "), "月日月");
    // 日月 by the rule for two characters: after the words of the table, marked as made up
    press(&s, "ab");
    assert_eq!(menu(&s), ["table 明", "user_table 日月  \u{262f}", "completion 萌 ~c"]);
    assert_eq!(press(&s, "2"), "日月");
    press(&s, "ab");
    assert_eq!(menu(&s)[..2], ["user_table 日月", "table 明"]);
    press(&s, "{Escape}bab");
    assert_eq!(menu(&s), ["user_table 月日月  \u{262f}"]);
}
#[test]
fn encodes_only_words_and_up_to_a_length() {
    let f = fixture("enable_encoder: true\nmax_phrase_length: 2\nenable_sentence: false");
    let s = f.session("t");
    press(&s, "b a b ");
    press(&s, "bab");
    assert!(menu(&s).is_empty());
    press(&s, "{Escape}a");
    let f = fixture("enable_encoder: true\nencode_commit_history: false\nenable_sentence: false");
    let s = f.session("t");
    press(&s, "b a ba");
    assert_eq!(menu(&s), Vec::<String>::new());
}

#[test]
fn makes_sentences() {
    let f = fixture("enable_user_dict: false\npreedit_format: [\"xlit/abc/ABC/\"]");
    // 明 + 金 rather than 日 + 月 + 金: a word costs more than these weigh
    assert_eq!(look(&f, "abcab"), ["sentence 萌明  \u{262f}  ABC AB", "table 萌  ABC", "table 明  AB", "table 日  A", "table 曰  A"]);
    // a space is inserted only where there is no delimiter already
    assert_eq!(look(&f, "ab'cab")[..3], ["sentence 明㐀明  \u{262f}  AB'C AB", "table 明  AB'", "table 日  A"]);
    // no sentence, no words either
    assert!(look(&f, "abx").is_empty());
    let f = fixture("enable_user_dict: false\nenable_sentence: false");
    assert!(look(&f, "abcab").is_empty());
}
#[test]
fn sentences_know_their_words() {
    let f = fixture("enable_user_dict: false");
    let e = f.engine("t");
    let t = create(&Ticket::new(&e, "translator", "table_translator")).unwrap();
    let mut t = t.query(&e, "abcab", &segment("abc", 3, 8)).unwrap();
    let c = t.peek().unwrap();
    assert_eq!((c.start.get(), c.end.get(), c.spans().vertices()), (3, 8, &[3usize, 6, 8][..]));
    assert_eq!(c.as_phrase().unwrap().sentence.as_ref().unwrap().components.len(), 2);
    t.next();
    let c = t.peek().unwrap();
    assert_eq!((c.start.get(), c.end.get(), c.spans().vertices().len(), c.preedit().as_str()), (3, 6, 0, "abc"));
}
#[test]
fn sentences_can_go_before_completions() {
    let f = Fixture::empty();
    f.dict("t", "日 a 100\n月 b 80\n萌 abc 5", "", &[], &[]);
    f.schema("t", &schema("enable_user_dict: false\nsentence_over_completion: true"));
    assert_eq!(look(&f, "ab"), ["sentence 日月  \u{262f}  a b", "completion 萌 ~c ab"]);
    f.schema("t2", &schema("enable_user_dict: false"));
    let e = f.engine("t2");
    let t = create(&Ticket::new(&e, "translator", "table_translator")).unwrap();
    assert_eq!(list(t.query(&e, "ab", &segment("abc", 0, 2)), 9), ["completion 萌 ~c ab"]);
}

#[test]
fn hides_rare_characters() {
    let f = fixture("enable_user_dict: false\nenable_charset_filter: true");
    assert_eq!(look(&f, "c"), ["table 金  c"]);
    assert_eq!(look(&f, "cb")[0], "sentence 金月  \u{262f}  c b");
    let e = f.engine("t");
    e.set_option("extended_charset", true);
    let t = create(&Ticket::new(&e, "translator", "table_translator")).unwrap();
    assert_eq!(list(t.query(&e, "c", &segment("abc", 0, 1)), 9), ["table 㐀  c", "table 金  c"]);
}

#[test]
fn leaves_out_words_and_the_user_dictionary_on_demand() {
    let f = fixture("dictionary_exclude: [日, 明]\ndisable_user_dict_for_patterns: [\"^b.*$\"]");
    assert_eq!(look(&f, "a"), ["table 曰  a", "completion 萌 ~bc a"]);
    let s = f.session("t");
    assert_eq!(press(&s, "b a "), "月曰");
    press(&s, "b");
    assert_eq!(menu(&s)[0], "table 月");
    press(&s, "{Escape}a");
    assert_eq!(menu(&s)[0], "user_table 曰");
}

#[test]
fn a_missing_dictionary_is_reported() {
    let f = Fixture::empty();
    f.schema("t", &schema("enable_user_dict: false\nenable_encoder: true"));
    assert!(look(&f, "a").is_empty());
    assert!(f.logs.borrow().iter().any(|l| l.contains("loading table for dictionary 't'")));
}

/// What was found for the last input is used for the next one; nobody must notice.
#[test]
fn sentences_do_not_depend_on_what_was_typed_before() {
    let f = fixture("enable_encoder: true\nmax_homographs: 2\nenable_charset_filter: true\ncontextual_suggestions: true");
    let e = f.engine("t");
    let ticket = Ticket::new(&e, "translator", "table_translator");
    let kept = Rc::new(TableTranslator::new(&ticket));
    let mut seed = 7u64;
    let mut below = |n: usize| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 33) as usize % n
    };
    let mut input = String::new();
    let (mut sentences, mut learned) = (0, 0);
    for round in 0..4000 {
        match below(20) {
            0 => input.clear(),
            1..=4 => _ = input.pop(),
            5 => input.push(['\'', ' '][below(2)]),
            6 => input.push_str(["ab", "b'", "cab", "x"][below(4)]),
            7 => {
                // learned, forgotten, or made by the encoder
                let code = ["a", "ab", "b", "bb", "c", "abc", "\u{7f}enc\u{1f}ca"][below(7)];
                let word = DictEntry { text: ["日", "明", "新"][below(3)].into(), custom_code: code.into(), ..Default::default() };
                learned += kept.memory.user_dict.as_ref().unwrap().update_entry(&word, below(4) as i32 - 1) as usize;
            }
            8 => e.set_option("extended_charset", below(2) == 0),
            _ => input.push(['a', 'b', 'c'][below(3)]),
        }
        if input.is_empty() {
            continue;
        }
        let s = segment("abc", 0, input.len());
        let found = list(kept.find(&e, &input, &s), 60);
        sentences += found.first().is_some_and(|f| f.starts_with("sentence")) as usize;
        let anew = Rc::new(TableTranslator::new(&ticket));
        assert_eq!(found, list(anew.find(&e, &input, &s), 60), "round {round}: {input:?}");
    }
    assert!(sentences > 1000 && learned > 50, "{sentences} {learned}");
}

/// Programs may set any input, and codes may have any letters.
#[test]
fn letters_of_several_bytes_make_sentences_too() {
    let f = Fixture::empty();
    f.dict("t", "日 é 100\n月 bü 80\n金 c 70", "", &[], &[]);
    f.schema("t", &schema("enable_user_dict: false"));
    assert_eq!(look(&f, "ébü"), ["sentence 日月  \u{262f}  é bü", "table 日  é"]);
    let e = f.engine("t");
    let t = Rc::new(TableTranslator::new(&Ticket::new(&e, "translator", "table_translator")));
    // letter by letter, and with something that is no code
    for (input, words) in [("é", 1), ("éb", 0), ("ébü", 2), ("ébüc", 2), ("ébücō", 0), ("éc", 2)] {
        assert_eq!(list(t.find(&e, input, &segment("abc", 0, input.len())), 9).len(), words, "{input}");
    }
}
