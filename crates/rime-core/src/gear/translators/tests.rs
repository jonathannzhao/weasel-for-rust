// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
use crate::candidate::*;
use crate::engine::*;
use crate::gear::table::fixture::*;
use crate::key::parse_sequence;
use crate::menu_builder::MenuBuilder;
use crate::session::Session;
use crate::sym;
use crate::translation::*;
use std::rc::Rc;

fn translator(e: &Engine, prescription: &str) -> Rc<dyn Translator> {
    crate::gear::create_translator(&Ticket::new(e, "translator", prescription)).unwrap()
}
fn words(texts: &[&str], end: usize) -> BoxTranslation {
    let mut f = FifoTranslation::default();
    for t in texts {
        f.append(Rc::new(Candidate::simple(sym!("x"), 0, end, *t)));
    }
    Box::new(f)
}

#[test]
fn echo_only_when_there_is_nothing_else() {
    let e = bare_engine();
    let echo = translator(&e, "echo_translator");
    assert!(echo.query(&e, "", &segment("abc", 0, 0)).is_none());
    let menu = |others: Vec<BoxTranslation>| {
        let mut m = MenuBuilder::new();
        m.add_translation(echo.query(&e, "ab", &segment("abc", 0, 2)).unwrap());
        others.into_iter().for_each(|t| m.add_translation(t));
        let menu = m.finish();
        (0..menu.prepare(9)).map(|i| menu.get(i).unwrap().text().to_string()).collect::<Vec<_>>()
    };
    assert_eq!(menu(vec![]), ["ab"]);
    assert_eq!(menu(vec![words(&["1", "2"], 2)]), ["1", "2"]);
    assert_eq!(menu(vec![words(&[], 2)]), ["ab"]);
    // it gives way even to shorter candidates
    assert_eq!(menu(vec![words(&["1"], 1)]), ["1"]);
}

#[test]
fn history_repeats_commits() {
    let f = Fixture::empty();
    f.schema("t", "schema: {schema_id: t}\nhistory: {input: z, size: 2, initial_quality: 7}\nmore: {input: y, size: 0, tag: other}\n");
    let e = f.engine("t");
    let t = translator(&e, "history_translator");
    let z = segment("abc", 0, 1);
    assert!(t.query(&e, "z", &z).is_none());
    for (ty, text) in [("table", "一"), ("punct", "，"), ("thru", " "), ("raw", "x")] {
        e.commit_history.borrow_mut().push(crate::sym::Sym::new(ty), text);
    }
    assert!(t.query(&e, "zz", &segment("abc", 0, 2)).is_none());
    assert!(t.query(&e, "z", &segment("other", 0, 1)).is_none());
    assert_eq!(list(t.query(&e, "z", &z), 9), ["raw x  ", "punct ，  "]);
    assert_eq!(t.query(&e, "z", &z).unwrap().peek().unwrap().quality(), 7.0);
    let all = translator(&e, "history_translator@more");
    assert_eq!(list(all.query(&e, "y", &segment("other", 0, 1)), 9).len(), 3);
}

/// A phonetic dictionary to search in, and a table that gives the comments.
fn reverse_lookup(settings: &str) -> Fixture {
    let f = Fixture::empty();
    f.dict("py", "西 xi 50\n安 an 40\n先 xian 100\n西安 xi_an 10\n案 an 60\n仙 xian 5\n西安人 xi_an_ren 9", "", &[], &["derive/^x/s/"]);
    f.dict("codes", "西 mcw\n安 jv\n案 jvd\n先 hgu\n西安 mj\n案 zzz", "", &[], &[]);
    f.schema(
        "t",
        &format!(
            "schema: {{schema_id: t}}\nspeller: {{delimiter: \" '\"}}\ntranslator: {{dictionary: codes}}\n\
             reverse_lookup:\n  dictionary: py\n  prefix: \"`\"\n  suffix: \";\"\n  tips: \"[py]\"\n  {settings}\n"
        ),
    );
    f
}
fn reverse(f: &Fixture, input: &str) -> Vec<String> {
    let e = f.engine("t");
    let t = translator(&e, "reverse_lookup_translator");
    assert!(t.query(&e, input, &segment("abc", 0, input.len())).is_none());
    list(t.query(&e, input, &segment("reverse_lookup", 0, input.len())), 99)
}
#[test]
fn reverse_lookup_finds_words_of_several_syllables() {
    let f = reverse_lookup("preedit_format: [\"xform/^`(.*)$/<$1>/\"]\n  comment_format: [\"xform/ /, /\"]");
    // everything that is spelled by the whole input, by weight, whatever the number of syllables
    assert_eq!(reverse(&f, "`xian"), ["reverse_lookup 先 hgu <xian>", "reverse_lookup 西安 mj <xian>", "reverse_lookup 仙  <xian>"]);
    // librime/test/reverse_lookup_delimiter_test.cc
    assert_eq!(reverse(&f, "`xi'an"), ["reverse_lookup 西安 mj <xi'an>"]);
    assert_eq!(reverse(&f, "an;"), ["reverse_lookup 案 jvd, zzz an;", "reverse_lookup 安 jv an;"]);
    // only what follows the last complete syllable is completed, so this is xi + a(n), not xia(n)
    assert_eq!(reverse(&f, "`xia"), ["reverse_lookup 西安 mj <xia>"]);
    // other spellings count, too
    assert_eq!(reverse(&f, "si"), ["reverse_lookup 西 mcw si"]);
    for nothing in ["`", "`;", ";", "q", "xiq"] {
        assert!(reverse(&f, nothing).is_empty(), "{nothing}");
    }
}
#[test]
fn reverse_lookup_can_complete_codes() {
    let f = reverse_lookup("enable_completion: true\n  target: nowhere");
    let found = reverse(&f, "x");
    // without a table for the codes the rest of the spelling is shown
    assert_eq!(found, ["reverse_lookup 西 ~i x", "reverse_lookup 先 ~ian x", "reverse_lookup 仙 ~ian x"]);
}
#[test]
fn reverse_lookup_shows_a_prompt_after_the_prefix() {
    let f = reverse_lookup("");
    let e = f.engine("t");
    let t = translator(&e, "reverse_lookup_translator");
    for (input, prompt) in [("`an", "[py]"), ("an", ""), ("`", "[py]")] {
        let s = segment("reverse_lookup", 0, input.len());
        {
            let mut c = e.composition.borrow_mut();
            c.clear();
            c.push(s.clone());
        }
        t.query(&e, input, &s);
        assert_eq!(e.composition.borrow()[0].prompt, prompt);
    }
}

// ---- the menu of schemas ----
fn schemas(switcher: &str) -> Fixture {
    let f = Fixture::empty();
    f.default_yaml(&format!(
        "schema_list: [{{schema: a}}, {{schema: b}}, {{schema: c}}]\nmenu: {{page_size: 9}}\n\
         switcher:\n  caption: menu\n  hotkeys: [F4]\n  save_options: [x, y]\n  {switcher}\n"
    ));
    for id in ["a", "b", "c"] {
        f.schema(
            id,
            &format!(
                "schema: {{schema_id: {id}, name: Name {id}}}\nengine: {{processors: [], segmentors: [], translators: []}}\nswitches:\n\
                 \x20 - {{name: ascii, states: [Off, On], abbrev: [o, i]}}\n\
                 \x20 - {{options: [x, y], states: [Xxx, Yyy]}}\n\
                 \x20 - {{name: silent}}\n\
                 \x20 - {{name: nameless, states: [\"\", Shown]}}\n"
            ),
        );
    }
    f
}
fn press(s: &Session, keys: &str) {
    for k in parse_sequence(keys).unwrap() {
        s.process_key(k);
    }
}
fn menu(s: &Session) -> Vec<String> {
    let Some(m) = s.active().menu() else { return Vec::new() };
    (0..m.prepare(99))
        .filter_map(|i| m.get(i))
        .map(|c| [c.ty.get().as_str(), &c.text(), &c.comment()].join("|"))
        .collect()
}
#[test]
fn the_menu_lists_schemas_and_switches() {
    let f = schemas("fold_options: false");
    let s = f.session("b");
    press(&s, "{F4}");
    let switches = ["switch|Off|\u{2192} On", "switch|Xxx| \u{2713}", "switch|Yyy|"];
    let mut want = vec!["schema|Name b|"];
    want.extend(switches);
    want.extend(["schema|Name a|", "schema|Name c|"]);
    assert_eq!(menu(&s), want);
    // opening the menu has turned on the first option of the group
    assert!(s.engine.get_option(sym!("x")) && !s.engine.get_option(sym!("y")));
    assert!(s.status().is_composing && s.context().preedit.unwrap().text.ends_with("menu"));

    press(&s, "4"); // Yyy
    assert!(!s.engine.get_option(sym!("x")) && s.engine.get_option(sym!("y")));
    assert!(menu(&s).is_empty() && !s.status().is_composing);
    assert_eq!(f.env.user_config().borrow().get_bool("var/option/y"), Some(true));
    assert_eq!(f.env.user_config().borrow().get_bool("var/option/x"), Some(false));
    press(&s, "{F4}2"); // On
    assert!(s.engine.get_option(sym!("ascii")));
    assert_eq!(f.env.user_config().borrow().get_bool("var/option/ascii"), None);
    press(&s, "{F4}");
    assert_eq!(menu(&s)[1..4], ["switch|On|\u{2192} Off", "switch|Xxx|", "switch|Yyy| \u{2713}"]);

    // the next schema; afterwards the last one used is the first of the others
    press(&s, "6");
    assert_eq!(s.schema().id, "c");
    press(&s, "{F4}");
    let m = menu(&s);
    assert_eq!((m[0].as_str(), m[m.len() - 2].as_str(), m[m.len() - 1].as_str()), ("schema|Name c|", "schema|Name b|", "schema|Name a|"));
    // choosing the present schema only closes the menu
    press(&s, "1");
    assert_eq!((s.schema().id.as_str(), menu(&s).len()), ("c", 0));
}
#[test]
fn options_can_be_folded() {
    let f = schemas("fold_options: true\n  option_list_prefix: \"(\"\n  option_list_suffix: \")\"\n  option_list_separator: \"/\"\n  abbreviate_options: true");
    let s = f.session("a");
    press(&s, "{F4}");
    let folded = ["unfold|Name a|", "unfold|(o/X)|", "schema|Name b|", "schema|Name c|"];
    assert_eq!(menu(&s), folded);
    press(&s, "{space}");
    assert_eq!(menu(&s)[..3], ["schema|Name a|", "switch|Off|\u{2192} On", "switch|Xxx| \u{2713}"]);
    press(&s, "{Escape}{F4}");
    assert_eq!(menu(&s), folded);
}
#[test]
fn schemas_keep_their_order_if_told_so() {
    let f = schemas("fix_schema_list_order: true");
    let s = f.session("c");
    s.select_schema("b");
    s.select_schema("a");
    press(&s, "{F4}");
    let m = menu(&s);
    assert_eq!(m.iter().filter(|m| m.starts_with("schema")).collect::<Vec<_>>(), ["schema|Name a|", "schema|Name b|", "schema|Name c|"]);
}
