// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Each component at work in a small schema that exists only in memory. Letters are tagged as
//! punctuation, so that the punctuation symbols serve as a dictionary. The same behaviour is checked
//! against the official engine, key by key, by examples/keys_compare.
use crate::candidate::*;
use crate::composition::Menu;
use crate::env::Env;
use crate::key::*;
use crate::schema::Schema;
use crate::session::Session;
use crate::sym::Sym;
use crate::translation::FifoTranslation;
use rime_config::{Config, DataDirs};
use rime_dict::DictEntry;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

const SCHEMA: &str = r#"
engine:
  segmentors: [ascii_segmentor, matcher, abc_segmentor, punct_segmentor, fallback_segmentor]
  translators: [punct_translator]
abc_segmentor: {extra_tags: [punct]}
menu: {page_size: 3}
ascii_composer: {switch_key: {}}
switches:
  - {name: ascii_mode, reset: 0}
  - {options: [one, two, three], reset: 0}
punctuator:
  full_shape:
    ',': {commit: ，}
    '/': [／, ÷]
  half_shape:
    ',': {commit: ，}
    '.': {commit: 。}
    '"': {pair: [“, ”]}
    '/': [、, '/', ／, ÷]
    '-': '-'
  symbols:
    a: [啊, 阿]
    ni: [你, 尼, 泥, 拟, 逆, 腻]
    hao: [好, 号]
    guo: 国
"#;
const EXPRESS: &str = "[ascii_composer, recognizer, key_binder, speller, punctuator, selector, navigator, express_editor]";
const FLUID: &str = "[ascii_composer, recognizer, key_binder, speller, punctuator, selector, navigator, fluid_editor]";

/// Somebody typing.
pub(in crate::gear) struct Keyboard {
    pub session: Session,
    pub log: Rc<RefCell<Vec<String>>>,
}
impl Keyboard {
    /// `settings` are paths and their values in YAML.
    pub fn new(processors: &str, settings: &[(&str, &str)]) -> Keyboard {
        let parse = |text: &str| Config::from_yaml(text).unwrap().root();
        let mut config = Config::from_yaml(SCHEMA).unwrap();
        config.set_item("engine/processors", parse(processors));
        for (path, value) in settings {
            assert!(config.set_item(path, parse(value)), "{path}");
        }
        Self::with(config)
    }
    pub fn with(config: Config) -> Keyboard {
        let log: Rc<RefCell<Vec<String>>> = Default::default();
        let messages = log.clone();
        // nothing is there, and nothing can be written there
        let nowhere = std::env::temp_dir().join("rime-core-tests").join("does-not-exist");
        let dirs =
            DataDirs { shared: nowhere.clone(), user: nowhere.clone(), prebuilt: nowhere.clone(), staging: nowhere };
        let env = Env::new(dirs, move |m| messages.borrow_mut().push(m.to_string()));
        let session = Session::new(&env, Rc::new(|_, _| {}));
        log.borrow_mut().clear();
        session.engine.apply_schema(Rc::new(Schema::new("test", Some(config))));
        Keyboard { session, log }
    }
    /// Types and returns what goes into the document, including the keys that nobody wanted.
    pub fn types(&self, keys: &str) -> String {
        let mut document = String::new();
        for key in parse_sequence(keys).unwrap() {
            let handled = self.session.process_key(key);
            document += &self.session.take_commit().unwrap_or_default();
            if let Some(c) = u8::try_from(key.keycode).ok().filter(|_| !handled && key.modifier & !SHIFT == 0) {
                document.push(c as char);
            }
        }
        document
    }
    pub fn input(&self) -> String {
        self.session.engine.input().to_string()
    }
    pub fn caret(&self) -> usize {
        self.session.engine.caret_pos()
    }
    pub fn preedit(&self) -> String {
        self.session.engine.preedit().text
    }
    /// The current page, with brackets around the highlighted candidate.
    pub fn page(&self) -> String {
        let Some(m) = self.session.context().menu else { return String::new() };
        let text = |(i, c): (usize, &CandRef)| if i == m.highlighted { format!("[{}]", c.text()) } else { c.text().to_string() };
        m.candidates.iter().enumerate().map(text).collect::<Vec<String>>().join(" ")
    }
    pub fn is_on(&self, option: &str) -> bool {
        self.session.engine.get_option(Sym::new(option))
    }
    fn set(&self, option: &str, value: bool) {
        self.session.engine.set_option(option, value);
    }
}

// ---- editors ----

#[test]
fn express_editor() {
    let k = Keyboard::new(EXPRESS, &[]);
    assert_eq!(k.types("ni"), "");
    assert_eq!(k.page(), "[你] 尼 泥");
    assert_eq!(k.types("{space}"), "你");
    assert_eq!(k.input(), "");
    assert_eq!(k.types("ni{Return}"), "ni", "what was typed");
    assert_eq!(k.types("a{Shift+Return}"), "啊", "Shift counts as Control where nothing is bound to it");
    assert_eq!(k.types("ni;"), "你;", "a key that nobody knows commits and goes to the application");
    assert_eq!(k.types("ni{BackSpace}"), "");
    assert_eq!(k.input(), "n");
    assert_eq!(k.types("i{Escape}"), "");
    assert_eq!(k.input(), "");
    assert_eq!(k.types("nihao{Home}{Delete}{End}"), "");
    assert_eq!(k.input(), "ihao");
}

#[test]
fn fluid_editor() {
    let k = Keyboard::new(FLUID, &[]);
    assert_eq!(k.types("ni{space}hao{space}"), "");
    assert_eq!(k.preedit(), "你好");
    assert_eq!(k.types("{Return}"), "你好");
    assert_eq!(k.types("ni{space}{BackSpace}"), "");
    assert_eq!(k.page(), "[你] 尼 泥", "the selection is taken back before any letter");
    assert_eq!(k.types("{BackSpace}"), "");
    assert_eq!(k.input(), "n");
    assert_eq!(k.types("i{Control+Return}"), "ni");
    assert_eq!(k.types("ni;"), "");
    assert_eq!(k.input(), "ni;", "unknown keys become part of the input");
}

#[test]
fn editor_settings() {
    let bindings = "{space: toggle_selection, Return: commit_comment, Tab: noop, Escape: nonsense, Hot+x: back}";
    let k = Keyboard::new(FLUID, &[("editor/bindings", bindings), ("editor/char_handler", "noop")]);
    assert_eq!(*k.log.borrow(), ["[editor] invalid action: nonsense", "[editor] invalid key: Hot+x"]);
    assert_eq!(k.types("ni{space}"), "");
    assert_eq!(k.preedit(), "你");
    assert_eq!(k.page(), "");
    assert_eq!(k.types("{space}"), "");
    assert_eq!(k.page(), "[你] 尼 泥");
    assert_eq!(k.types(";"), ";", "not handled");
    assert_eq!(k.input(), "ni");
    assert_eq!(k.types("{Escape}/{Return}"), "〔全角〕");
}

// ---- selector ----

#[test]
fn selector_with_a_vertical_list() {
    let k = Keyboard::new(EXPRESS, &[]);
    assert_eq!(k.types("ni2"), "尼");
    assert_eq!(k.types("ni{KP_3}"), "泥");
    assert_eq!(k.types("ni9"), "", "there is no such candidate on the page, but the key is taken");
    k.types("{Page_Down}");
    assert_eq!(k.page(), "[拟] 逆 腻");
    k.types("{Down}{Page_Down}");
    assert_eq!(k.page(), "拟 [逆] 腻", "that was the last page");
    k.types("{Page_Up}{Down}{Down}{Up}{Up}");
    assert_eq!(k.page(), "你 [尼] 泥");
    k.types("{Home}");
    assert_eq!(k.page(), "[你] 尼 泥");
    k.types("{Up}");
    assert_eq!(k.page(), "[你] 尼 泥");
    assert_eq!(k.types("{Page_Down}2"), "逆");
}

#[test]
fn selector_with_a_row_of_candidates() {
    let k = Keyboard::new(
        "[selector, speller, navigator, express_editor]",
        &[
            ("menu/page_down_cycle", "true"),
            ("menu/alternative_select_keys", "1qz"),
            ("selector/linear/bindings", "{Tab: next_candidate, Up: noop}"),
        ],
    );
    k.set("_linear", true);
    k.types("ni{Right}{Tab}");
    assert_eq!(k.page(), "你 尼 [泥]");
    k.types("{Left}");
    assert_eq!(k.page(), "你 [尼] 泥");
    k.types("{Up}");
    assert_eq!(k.page(), "你 [尼] 泥");
    k.types("{Down}");
    assert_eq!(k.page(), "拟 [逆] 腻");
    k.types("{Down}");
    assert_eq!(k.page(), "[你] 尼 泥", "round and round");
    k.types("{Left}");
    assert_eq!((k.caret(), k.page().as_str()), (1, ""), "left of the first candidate is the text");
    k.types("{Right}");
    assert_eq!(k.caret(), 2, "and the caret goes back before candidates move again");
    assert_eq!(k.types("z"), "泥");
    assert_eq!(k.types("ni2"), "你2", "digits do not select if other keys do");
}

// ---- navigator ----

/// Marks syllables at fixed places.
struct Syllables(Vec<usize>);
impl PhraseSyllabifier for Syllables {
    fn syllabify(&self, _: usize, _: usize, _: &Phrase) -> Spans {
        Spans::from_vertices(self.0.clone())
    }
    fn preedit(&self, _: usize, _: usize, _: &Phrase) -> Str {
        "".into()
    }
    fn comment(&self, _: usize, _: usize, _: &Phrase) -> Str {
        "".into()
    }
}
/// Gives the last segment a candidate that knows its syllables, as pinyin has.
fn put_phrase(k: &Keyboard, syllables: &[usize]) {
    let entry = DictEntry { text: "你好吗".into(), ..Default::default() };
    let mut phrase = Phrase::new(None, entry);
    phrase.syllabifier = Some(Rc::new(Syllables(syllables.to_vec())));
    let end = k.session.engine.input_len();
    let c = Candidate::with_body(Sym::new("phrase"), 0, end, 0.0, Body::Phrase(phrase));
    let menu = Menu::new(Default::default(), Box::new(FifoTranslation { candies: vec![Rc::new(c)], cursor: 0 }));
    k.session.engine.composition.borrow_mut().last_mut().unwrap().menu = Some(menu);
}
/// Caret positions after each of the keys.
fn walk(k: &Keyboard, keys: &[&str]) -> Vec<usize> {
    keys.iter()
        .map(|key| {
            k.types(&format!("{{{key}}}"));
            k.caret()
        })
        .collect()
}

#[test]
fn navigator() {
    let k = Keyboard::new("[speller, navigator, express_editor]", &[]);
    k.types("nihaoma");
    put_phrase(&k, &[0, 2, 5, 7]);
    assert_eq!(walk(&k, &["Left", "Left", "Left", "Left"]), [5, 2, 0, 5], "by syllables, and around");
    assert_eq!(walk(&k, &["Right", "Right", "KP_Left", "Left", "Left"]), [7, 2, 1, 0, 5], "by letters within one");
    assert_eq!(walk(&k, &["Home", "KP_Left", "KP_Right", "End"]), [0, 7, 0, 7]);
    assert_eq!(walk(&k, &["Control+Left", "Shift+Left", "Shift+Right"]), [5, 2, 5]);
    // another input has other syllables
    k.types("x");
    put_phrase(&k, &[0, 1, 6, 8]);
    assert_eq!(walk(&k, &["End", "Left"]), [8, 6]);
}

#[test]
fn navigator_and_delimiters() {
    let settings = |position| [("speller/delimiter", "\"'\""), ("navigator/syllable_jump_position", position)];
    let k = Keyboard::new("[speller, navigator, express_editor]", &settings("after_delimiter"));
    k.types("xi'an");
    put_phrase(&k, &[0, 3, 5]);
    assert_eq!(walk(&k, &["Left", "Left", "Right", "Right"]), [3, 0, 3, 5]);
    let k = Keyboard::new("[speller, navigator, express_editor]", &settings("before_delimiter"));
    k.types("xi'an");
    put_phrase(&k, &[0, 3, 5]);
    assert_eq!(walk(&k, &["Left", "Control+Left", "Control+Right", "Control+Right"]), [2, 0, 2, 5]);
}

#[test]
fn backspace_by_syllable() {
    let k = Keyboard::new("[speller, navigator, express_editor]", &[]);
    k.types("nihaoma");
    put_phrase(&k, &[0, 2, 5, 7]);
    k.types("{Control+BackSpace}");
    assert_eq!(k.input(), "nihao");
    k.types("{Control+BackSpace}");
    assert_eq!(k.input(), "niha", "without a phrase it is one letter");
}

// ---- speller ----

#[test]
fn speller_knows_its_letters() {
    let k = Keyboard::new(
        "[speller, express_editor]",
        &[("speller/alphabet", "bpoiN;"), ("speller/initials", "bpN"), ("speller/finals", "o;"), ("speller/delimiter", "' '")],
    );
    assert_eq!(k.types("oa"), "oa", "nothing begins with a final, and 'a' is not a letter");
    assert_eq!(k.types("bioN;b"), "");
    assert_eq!(k.input(), "bioN;b");
    assert_eq!(k.types("{Escape}bo;"), "bo;", "after a final comes an initial");
    assert_eq!(k.types("b {Shift+space}"), "b ", "the first one confirms, the second is not ours");
}

#[test]
fn speller_selects_automatically() {
    let k = Keyboard::new(EXPRESS, &[("speller/max_code_length", "2")]);
    assert_eq!(k.types("nih"), "你", "beyond the maximum length");
    assert_eq!(k.input(), "h");
    let k = Keyboard::new(EXPRESS, &[("speller/auto_select", "true")]);
    assert_eq!(k.types("guo"), "国", "there is only one");
    assert_eq!(k.types("nih"), "你", "the last key left no candidates");
    assert_eq!(k.input(), "h");
    let k = Keyboard::new(FLUID, &[("speller/auto_select", "true")]);
    assert_eq!(k.types("niguo"), "");
    assert_eq!(k.preedit(), "你国");
    let pattern = |p| [("speller/auto_select", "true"), ("speller/auto_select_pattern", p)];
    assert_eq!(Keyboard::new(EXPRESS, &pattern("'[a-z]{3}'")).types("nihguo"), "");
    assert_eq!(Keyboard::new(EXPRESS, &pattern("'[a-z]{3}'")).types("guo"), "国");
    assert_eq!(Keyboard::new(EXPRESS, &pattern("'[a-z]{2}'")).types("guo"), "");
    let k = Keyboard::new(EXPRESS, &pattern("'('"));
    assert!(k.log.borrow()[0].starts_with("invalid auto_select_pattern /(/"));
}

#[test]
fn speller_clears_automatically() {
    let left = |method, keys| {
        let k = Keyboard::new(EXPRESS, &[("speller/auto_clear", method), ("speller/max_code_length", "2")]);
        assert_eq!(k.types(keys), "");
        k.input()
    };
    assert_eq!(left("auto", "x"), "");
    assert_eq!(left("auto", "a"), "a");
    assert_eq!(left("manual", "x"), "x");
    assert_eq!(left("manual", "xz"), "z");
    assert_eq!(left("max_length", "xz"), "xz");
    assert_eq!(left("max_length", "xzy"), "y");
    assert_eq!(left("something", "xzy"), "xzy");
}

// ---- recognizer ----

const PATTERNS: &str = "{url: '^(www[.]|https?:).*$|^[a-z]+[.].+$', uppercase: \"[A-Z][-_+.'0-9A-Za-z ]*$\", bad: '('}";

#[test]
fn recognizer() {
    let k = Keyboard::new(EXPRESS, &[("recognizer/patterns", PATTERNS)]);
    assert!(k.log.borrow().iter().any(|m| m.starts_with("error parsing pattern /(/")));
    assert_eq!(k.types("www.x-1:{Return}"), "www.x-1:");
    assert_eq!(k.types("ni."), "你。", "not yet an address");
    assert_eq!(k.types("niN.1{Return}"), "niN.1", "the pattern may match behind other letters");
    assert_eq!(k.types("N{space}"), "N");
    let k = Keyboard::new(EXPRESS, &[("recognizer/patterns", PATTERNS), ("recognizer/use_space", "true")]);
    assert_eq!(k.types("N 1{Return}"), "N 1");
    let k = Keyboard::new("[recognizer@my, express_editor]", &[("my/patterns", "{x: '^#[0-9]*$'}")]);
    assert_eq!(k.types("#12{Return}a"), "#12a");
}

// ---- key binder ----

#[test]
fn key_binder_conditions() {
    let bindings = "
- {when: always, accept: Control+j, set_option: any_time}
- {when: composing, accept: Control+j, set_option: while_composing}
- {when: has_menu, accept: Control+j, set_option: overridden}
- {when: has_menu, accept: Control+j, set_option: with_menu}
- {when: paging, accept: Control+j, set_option: while_paging}
- {when: predicting, accept: Control+j, set_option: while_predicting}
- {when: never, accept: Control+j, set_option: never}
- {when: has_menu, accept: equal, send: Page_Down}
- {when: always, accept: Hot+x, send: Home}
- {when: always, accept: Control+x, send: Hot+x}
- {when: always, accept: Control+x}
";
    let k = Keyboard::new(EXPRESS, &[("key_binder/bindings", bindings)]);
    assert_eq!(k.log.borrow().len(), 3);
    k.types("{Control+j}");
    assert!(k.is_on("any_time") && !k.is_on("while_composing"));
    k.types("n{Control+j}");
    assert!(k.is_on("while_composing") && !k.is_on("with_menu"));
    k.types("i{Control+j}");
    assert!(k.is_on("with_menu") && !k.is_on("while_paging") && !k.is_on("overridden"));
    k.types("=");
    assert_eq!(k.page(), "[拟] 逆 腻");
    k.types("{Control+j}");
    assert!(k.is_on("while_paging") && !k.is_on("while_predicting") && !k.is_on("never"));
    assert_eq!(k.page(), "[你] 尼 泥", "a new option means a new translation");
    k.session.engine.composition.borrow_mut().last_mut().unwrap().tags.insert(Sym::new("prediction"));
    k.types("{Control+j}");
    assert!(k.is_on("while_predicting"));
}

#[test]
fn key_binder_options() {
    let bindings = "
- {when: always, accept: Control+1, toggle: two}
- {when: always, accept: Control+2, toggle: '@1'}
- {when: always, accept: Control+3, set_option: three}
- {when: always, accept: Control+4, unset_option: three}
- {when: always, accept: Control+5, unset_option: two}
- {when: always, accept: Control+6, toggle: '@0'}
- {when: always, accept: Control+7, toggle: '@nothing'}
- {when: always, accept: Control+8, toggle: anything}
";
    let k = Keyboard::new(EXPRESS, &[("key_binder/bindings", bindings)]);
    let radio = |keys: &str| {
        k.types(keys);
        ["one", "two", "three"].map(|o| k.is_on(o))
    };
    assert_eq!(radio(""), [true, false, false]);
    assert_eq!(radio("{Control+1}"), [false, true, false], "to the next, whichever option is named");
    assert_eq!(radio("{Control+1}"), [false, false, true]);
    assert_eq!(radio("{Control+2}"), [true, false, false]);
    assert_eq!(radio("{Control+3}"), [false, false, true]);
    assert_eq!(radio("{Control+5}"), [false, false, true], "that one is not on");
    assert_eq!(radio("{Control+4}"), [true, false, false], "back to the default");
    k.set("one", false);
    assert_eq!(radio("{Control+1}"), [false, true, false], "with none selected it is the one named");
    k.types("{Control+6}{Control+8}");
    assert!(k.is_on("ascii_mode") && k.is_on("anything"));
    k.types("{Control+7}");
    assert!(k.is_on("@nothing") && k.log.borrow().last().unwrap().contains("non-numeric"));
}

#[test]
fn key_binder_sends_keys() {
    let bindings = "
- {when: always, accept: Control+j, send_sequence: 'ni{space}hao'}
- {when: has_menu, accept: period, send: Page_Down}
";
    let k = Keyboard::new(EXPRESS, &[("key_binder/bindings", bindings)]);
    assert_eq!(k.types("{Control+j}"), "你");
    assert_eq!(k.input(), "hao");
    k.types("{Escape}ni.");
    assert_eq!((k.input().as_str(), k.page().as_str()), ("ni", "[拟] 逆 腻"));
    k.types("x");
    assert_eq!(k.input(), "ni.x", "it was a period after all");
    k.types("{Escape}");
    assert_eq!(k.input(), "ni.", "Escape takes back the last segment only");
    k.session.clear_composition();
    k.types("ni..x");
    assert_eq!(k.input(), "nix", "nobody types two of them");
    k.session.clear_composition();
    k.types("ni.{Up}x");
    assert_eq!(k.input(), "nix");
}

// ---- ascii composer ----

const SWITCH_KEYS: &str = "{Shift_L: inline_ascii, Shift_R: commit_text, Control_L: commit_code, Control_R: noop, Alt_L: \
                           set_ascii_mode, Alt_R: unset_ascii_mode, Caps_Lock: clear, Eisu_toggle: clear}";
const TAP_SHIFT_L: &str = "{Shift_L}{Shift+Release+Shift_L}";
const TAP_SHIFT_R: &str = "{Shift_R}{Shift+Release+Shift_R}";
const TAP_CONTROL_L: &str = "{Control_L}{Control+Release+Control_L}";

#[test]
fn switching_to_latin() {
    let k = Keyboard::new(EXPRESS, &[("ascii_composer/switch_key", SWITCH_KEYS)]);
    assert_eq!(k.types(&format!("ni{TAP_SHIFT_R}")), "你");
    assert!(k.is_on("ascii_mode"));
    assert_eq!(k.types("ni, "), "ni, ");
    assert_eq!(k.types(&format!("{TAP_SHIFT_R}ni{TAP_CONTROL_L}")), "ni");
    assert!(k.is_on("ascii_mode"));
    k.types("{Alt_L}{Release+Alt_L}");
    assert!(k.is_on("ascii_mode"));
    k.types("{Alt_R}{Release+Alt_R}");
    assert!(!k.is_on("ascii_mode"));
    k.types("{Shift_L}{Shift+A}{Shift+Release+A}{Shift+Release+Shift_L}");
    assert!(!k.is_on("ascii_mode"), "Shift was used for a capital");
    k.types("{Control_R}{Release+Control_R}{Shift_L}{Release+Control_L}{Release+Shift_L}");
    assert!(!k.is_on("ascii_mode"), "one has no meaning, the other was not alone");
    k.types("{Shift_L}");
    std::thread::sleep(Duration::from_millis(520));
    k.types("{Release+Shift_L}");
    assert!(!k.is_on("ascii_mode"), "that was too slow for a tap");
}

#[test]
fn latin_for_a_word() {
    let k = Keyboard::new(EXPRESS, &[("ascii_composer/switch_key", SWITCH_KEYS)]);
    k.types(&format!("ni{TAP_SHIFT_L}"));
    assert_eq!((k.input().as_str(), k.page().as_str(), k.is_on("ascii_mode")), ("ni", "", true));
    k.types(TAP_SHIFT_L);
    assert_eq!((k.page().as_str(), k.is_on("ascii_mode")), ("[你] 尼 泥", false), "nothing has happened");
    assert_eq!(k.types(&format!("{TAP_SHIFT_L}x")), "");
    assert_eq!(k.input(), "nix");
    assert_eq!(k.types(TAP_SHIFT_L), "nix");
    assert!(!k.is_on("ascii_mode"));
    assert_eq!(k.types(&format!("ni{TAP_SHIFT_L}ce{{space}}")), "nice ");
    assert!(!k.is_on("ascii_mode"));
    assert_eq!(k.types(&format!("ni{TAP_SHIFT_L}ce{{Return}}")), "nice");
    assert_eq!(k.types(&format!("n{TAP_SHIFT_L}{{BackSpace}}")), "");
    assert!(!k.is_on("ascii_mode"), "it ends with the input");
}

#[test]
fn latin_without_switching() {
    let settings = [
        ("ascii_composer/switch_key", SWITCH_KEYS),
        ("ascii_composer/inline_uppercase", "true"),
        ("ascii_composer/inline_keypad", "true"),
        ("ascii_composer/bindings", "{Control+Return: commit_raw_input, Control+space: commit_raw_input_with_space}"),
    ];
    let k = Keyboard::new(EXPRESS, &settings);
    assert_eq!(k.types("niN"), "");
    assert_eq!((k.input().as_str(), k.is_on("ascii_mode")), ("niN", true));
    assert_eq!(k.types("a{space}"), "niNa ");
    assert_eq!(k.types("ni{KP_1}{KP_Decimal}{KP_Enter}"), "ni1.");
    assert_eq!(k.types("ni{Control+space}"), "ni ");
    assert_eq!(k.types("{Control+Return}"), "", "nothing to commit: the key is for the application");
    assert!(!k.is_on("ascii_mode"));
}

#[test]
fn caps_lock() {
    let k = Keyboard::new(EXPRESS, &[("ascii_composer/switch_key", SWITCH_KEYS)]);
    assert_eq!(k.types("ni{Caps_Lock}"), "");
    assert_eq!((k.input().as_str(), k.is_on("ascii_mode")), ("", true));
    assert_eq!(k.types("{Lock+a}{Lock+B}"), "Ab", "Caps Lock is a mode here, not for capitals");
    k.types("{Lock+Caps_Lock}");
    assert!(!k.is_on("ascii_mode"));
    let old = [("ascii_composer/switch_key", SWITCH_KEYS), ("ascii_composer/good_old_caps_lock", "true")];
    let k = Keyboard::new(EXPRESS, &old);
    k.types("{Caps_Lock}");
    assert!(k.is_on("ascii_mode"));
    k.types(&format!("{{Lock+Caps_Lock}}{TAP_SHIFT_L}{{Caps_Lock}}"));
    assert!(k.is_on("ascii_mode"), "in Latin mode by another key, Caps Lock does what it always did");
    let k = Keyboard::with(Config::from_yaml("engine: {processors: [ascii_composer]}").unwrap());
    assert_eq!(*k.log.borrow(), ["Missing ascii bindings."]);
}

#[test]
fn nothing_is_left_of_a_session() {
    let k = Keyboard::new(EXPRESS, &[("recognizer/patterns", PATTERNS), ("ascii_composer/switch_key", SWITCH_KEYS)]);
    k.types("ni2nihao");
    let engine = k.session.engine.weak();
    drop(k);
    assert!(engine.upgrade().is_none(), "components must not keep the engine alive");
}

// ---- chords ----

#[test]
fn chord_composer() {
    let settings = [
        ("chord_composer/alphabet", "'hniao '"),
        ("chord_composer/algebra", "[xform/^nia$/ni/]"),
        ("chord_composer/output_format", "[xform/^ho$/hao/]"),
        ("chord_composer/prompt_format", "['xform/^(.*)$/<$1>/']"),
        ("chord_composer/bindings", "{Return: commit_raw_input}"),
    ];
    let k = Keyboard::new("[chord_composer, speller, punctuator, selector, navigator, express_editor]", &settings);
    assert!(k.is_on("_chord_typing"));
    k.types("in");
    assert_eq!((k.preedit().as_str(), k.input().as_str()), ("<ni>", ""));
    assert_eq!(k.types("{Release+i}{Release+n}"), "");
    assert_eq!((k.input().as_str(), k.page().as_str()), ("ni", "[你] 尼 泥"));
    assert_eq!(k.types("{space}"), "");
    assert_eq!(k.types("{Release+space}"), "你");
    k.types("ani{Release+a}{Release+n}{Release+i}oh{Release+o}{Release+h}");
    assert_eq!(k.input(), "nihao");
    assert_eq!(k.types("{Return}"), "anioh", "what was really typed");
    assert_eq!(k.types("{space}{Release+space}"), " ");
    k.types("n{Control+i}{Release+n}");
    assert_eq!((k.preedit().as_str(), k.input().as_str()), ("", ""), "a key combination ends the chord");
    assert_eq!(k.types("3.14{Return}"), "3.14", "text that was committed is not part of the sequence");
}

#[test]
fn chords_that_end_with_the_first_release() {
    let settings = [
        ("chord_composer/alphabet", "hniao"),
        ("chord_composer/use_shift", "true"),
        ("chord_composer/finish_chord_on_first_key_release", "true"),
    ];
    let k = Keyboard::new("[chord_composer, speller, express_editor]", &settings);
    k.types("n{Shift+I}{Release+n}");
    assert_eq!(k.input(), "ni");
    k.types("{Release+i}");
    assert_eq!(k.input(), "ni");
}

/// The cases of librime/test/streaming_chord_test.cc.
mod streaming_chords {
    use super::*;

    fn keyboard() -> Keyboard {
        let config = "
engine: {processors: [streaming_chord_processor]}
streaming_chord:
  initial_keys: S
  final_keys: YAU
  chord_duration_ms: 60
  chord_timeout_ms: 120
  delimiter: \"'\"
  key_map: {s: S, semicolon: Y, space: A, u: U}
";
        Keyboard::with(Config::from_yaml(config).unwrap())
    }
    fn press(k: &Keyboard, key: &str) -> bool {
        k.session.process_key(KeyEvent::parse(key).unwrap())
    }
    fn prompt(k: &Keyboard) -> String {
        k.session.engine.composition.borrow().last().map_or(String::new(), |s| s.prompt.to_string())
    }
    fn history(k: &Keyboard) -> Vec<String> {
        k.session.engine.commit_history.borrow().0.iter().map(|r| r.text.to_string()).collect()
    }
    fn wait(ms: u64) {
        std::thread::sleep(Duration::from_millis(ms));
    }

    #[test]
    fn solo_tap_with_release() {
        let k = keyboard();
        assert!(press(&k, "semicolon"));
        assert_eq!((k.input().as_str(), prompt(&k).as_str()), ("", "[;]"));
        assert!(press(&k, "Release+semicolon"));
        assert_eq!(k.input(), "");
        assert!(k.session.engine.composition.borrow().is_empty());
        assert_eq!(history(&k), [";"]);
    }
    #[test]
    fn solo_tap_without_release() {
        let k = keyboard();
        assert!(press(&k, "semicolon"));
        assert_eq!(prompt(&k), "[;]");
        wait(70);
        assert!(press(&k, "s"));
        assert_eq!(history(&k), [";"]);
        assert_eq!(k.input(), "S");
    }
    #[test]
    fn chord_in_either_order() {
        let k = keyboard();
        assert!(press(&k, "s"));
        assert_eq!(k.input(), "S");
        assert!(press(&k, "semicolon"));
        assert_eq!(k.input(), "SY");
        let k = keyboard();
        assert!(press(&k, "semicolon"));
        assert_eq!((k.input().as_str(), prompt(&k).as_str()), ("", "[;]"));
        assert!(press(&k, "s"));
        assert_eq!(k.input(), "YS");
    }
    #[test]
    fn unmapped_keys_pass() {
        let k = keyboard();
        assert!(!press(&k, "Tab"));
        assert!(k.session.engine.composition.borrow().is_empty());
    }
    #[test]
    fn double_tap_swallows_the_second() {
        let k = keyboard();
        assert!(press(&k, "space"));
        assert_eq!(prompt(&k), "\u{2423}");
        wait(150);
        assert!(press(&k, "space"));
        assert_eq!(history(&k), [" "]);
        assert_eq!(prompt(&k), "");
        wait(150);
        assert!(press(&k, "s"));
        assert_eq!(k.input(), "S");
        assert_eq!(history(&k), [" "]);
    }
    #[test]
    fn delimiter_after_a_pause() {
        let k = keyboard();
        assert!(press(&k, "s"));
        wait(150);
        assert!(press(&k, "space"));
        assert_eq!((k.input().as_str(), prompt(&k).as_str()), ("S", "\u{2423}"));
        assert!(press(&k, "u"));
        assert_eq!(k.input(), "S'AU");
    }
    #[test]
    fn backspace_cancels_a_pending_key() {
        let k = keyboard();
        assert!(press(&k, "s"));
        wait(150);
        assert!(press(&k, "space"));
        assert_eq!(prompt(&k), "\u{2423}");
        assert!(press(&k, "BackSpace"));
        assert!(history(&k).is_empty());
        assert_eq!((k.input().as_str(), prompt(&k).as_str()), ("S", ""));
    }
    #[test]
    fn standard_spelling_and_actions() {
        let mut config = Config::from_yaml(SCHEMA).unwrap();
        let settings = [
            ("engine/processors", "[chord_composer, speller, punctuator, selector, navigator, express_editor]"),
            ("streaming_chord/initial_keys", "nh"),
            ("streaming_chord/final_keys", "iao"),
            ("streaming_chord/chord_duration_ms", "10000"),
            ("streaming_chord/canonicalize", "[xform/^in$/ni/, xform/^ho$/hao2/]"),
            ("streaming_chord/actions", "{2: '2'}"),
        ];
        for (path, value) in settings {
            assert!(config.set_item(path, Config::from_yaml(value).unwrap().root()));
        }
        let k = Keyboard::with(config);
        k.types("in");
        assert_eq!(k.input(), "in");
        k.types("{Release+i}{Release+n}");
        assert_eq!((k.input().as_str(), k.page().as_str()), ("ni", "[你] 尼 泥"));
        assert_eq!(k.types("{space}ho{Release+h}{Release+o}"), "你号", "the ending selects the second");
    }
}
