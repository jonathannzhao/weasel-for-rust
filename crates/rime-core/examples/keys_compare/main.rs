// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Types the same random keys into the official engine and into this one, and compares everything a
//! front end can see after every key. The schemas have no dictionary, so this covers the processors,
//! the segmentors, punctuation and the engine itself.
//!
//!   cargo run --example keys_compare -- <oracle.exe> <rime.dll> <work dir> [cases per schema] [seed]
//!
//! The programs are for Windows; them elsewhere:
//!   bash -c 'cargo build --release -p oracle -p rime-core --example keys_compare;
//!     cd target/x86_64-pc-windows-msvc/release; wine examples/keys_compare.exe oracle.exe <rime.dll> <work dir>'
use rime_core::env::Env;
use rime_core::key::KeyEvent;
use rime_core::session::Session;
use std::fmt::Write as _;
use std::path::Path;
use std::process::Command;
use std::rc::Rc;

/// Schema id, which keys to type, and what is different from keys_base.yaml.
const SCHEMAS: &[(&str, &[&str], &str)] = &[
    ("keys_express", WORDS, ""),
    (
        "keys_fluid",
        WORDS,
        "  engine/processors/@last: fluid_editor
  punctuator/use_space: true
  punctuator/digit_separator_action: commit
  recognizer/use_space: true
  ascii_composer/good_old_caps_lock: false
  ascii_composer/switch_key: {Caps_Lock: commit_code, Shift_L: clear, Shift_R: inline_ascii, Control_L: set_ascii_mode, Control_R: unset_ascii_mode}",
    ),
    (
        "keys_inline",
        WORDS,
        "  ascii_composer:
    good_old_caps_lock: false
    inline_uppercase: true
    inline_keypad: true
    switch_key: {Caps_Lock: inline_ascii, Shift_L: inline_ascii, Shift_R: commit_code, Control_L: commit_text, A: clear, Hyper+x: clear}
    bindings: {Control+Return: commit_raw_input, Control+space: commit_raw_input_with_space, Tab: noop}
  recognizer/patterns/uppercase: '^[A-Z]{2,}$'",
    ),
    (
        "keys_auto_length",
        WORDS,
        "  speller/auto_select: true
  speller/max_code_length: 3
  speller/auto_clear: auto",
    ),
    (
        "keys_auto_fluid",
        WORDS,
        "  speller/auto_select: true
  speller/use_space: true
  speller/auto_clear: max_length
  engine/processors/@last: fluid_editor
  editor/char_handler: noop",
    ),
    ("keys_auto_express", WORDS, "  speller/auto_select: true"),
    (
        "keys_auto_pattern",
        WORDS,
        "  speller/auto_select: true
  speller/auto_select_pattern: '[a-z]{2,3}|xi.an'
  speller/auto_clear: manual
  speller/initials: aeghnoxz
  speller/finals: aeion",
    ),
    (
        "keys_max_length",
        WORDS,
        "  speller/max_code_length: 2
  speller/auto_clear: max_length
  editor/bindings: {space: commit_script_text, Tab: toggle_selection, Return: commit_comment, Control+BackSpace: back, BackSpace: back_syllable, Up: nonsense}
  editor/char_handler: add_to_input",
    ),
    (
        "keys_select",
        WORDS,
        "  engine/processors: [ascii_composer, recognizer, key_binder, selector, speller, punctuator, navigator, fluency_editor]
  menu: {page_size: 4, page_down_cycle: true, alternative_select_keys: '1qzv', alternative_select_labels: [一, 二, 三, 四, 五]}
  switches/@next: {name: _linear, reset: 1}
  selector/bindings: {Tab: next_candidate, Shift+Tab: previous_candidate, Up: noop}
  selector/linear/bindings: {Tab: next_page, Shift+Tab: previous_page}
  selector/vertical/linear/bindings: {Tab: home}",
    ),
    (
        "keys_move",
        WORDS,
        "  engine/processors/@last: fluid_editor
  navigator/bindings: {Left: left_by_syllable, Right: right_by_syllable_no_loop, Shift+Left: left_by_char_no_loop, Tab: right_by_char_no_loop, Down: left_by_syllable_no_loop, Up: rewind}
  navigator/vertical/bindings: {Right: forward, Left: rewind}
  navigator/syllable_jump_position: before_delimiter
  punctuator/digit_separators: ''",
    ),
    (
        "keys_when",
        WORDS,
        "  switches: []
  engine/processors:
    - ascii_composer
    - recognizer
    - {name: key_binder, when: _auto_commit}
    - speller
    - {name: punctuator, when: {none_of: [two, {option: three, value: true}]}}
    - {name: selector, when: '!_linear'}
    - navigator
    - express_editor
  engine/segmentors/@2: {name: abc_segmentor, when: {any_of: ['!one', two]}}",
    ),
    (
        "keys_menu",
        MENU,
        "",
    ),
    (
        "keys_chord",
        CHORDS,
        "  engine/processors: [ascii_composer, key_binder, chord_composer, speller, punctuator, selector, navigator, express_editor]
  chord_composer:
    alphabet: 'hniaoxz;/ {Return}'
    algebra: ['xform/^ni$/nI/', 'xform/^h/H/', 'xlit/HI/hi/']
    output_format: ['xform/^([a-z]+)$/$1/', 'xform/^i$/ni{space}/', 'xform/^;$/{Left}/', 'xform/^z $/3.14{Return}/', 'xform/^[{]Return[}]$/ /']
    prompt_format: ['xform/^(.*)$/<$1>/', 'xform/<x>/<小>/']
    bindings: {Return: commit_raw_input, Tab: nothing, Escape: noop}",
    ),
    (
        "keys_chord_quick",
        CHORDS,
        "  engine/processors: [ascii_composer, key_binder, chord_composer, speller, punctuator, selector, navigator, fluid_editor]
  chord_composer: {alphabet: 'aehinoxz', use_shift: true, use_control: true, finish_chord_on_first_key_release: true}",
    ),
    (
        "keys_stream",
        CHORDS,
        "  engine/processors: [ascii_composer, key_binder, chord_composer, speller, punctuator, selector, navigator, express_editor]
  streaming_chord:
    initial_keys: nhxz
    final_keys: iaoeA
    chord_timeout_ms: 1000000
    chord_duration_ms: 1000000
    key_map: {n: n, i: i, h: h, a: a, o: o, space: A, semicolon: x, e: ''}
    canonicalize: ['xform/^in$/ni/', 'xform/^([a-z]+)A$/$1s1/', 'xform/^x$/e/']
    actions: {s1: space, 1: Left}",
    ),
    (
        "keys_stream_plain",
        CHORDS,
        "  engine/processors/@3: streaming_chord_processor
  engine/processors/@last: fluid_editor
  streaming_chord: {initial_keys: nhxz, final_keys: iaoe, key_map: {slash: '/', space: a}, dual_role_keys: [space, x, nothing]}",
    ),
];

/// Most of what a hand can do on a keyboard. Repeated entries come more often.
const WORDS: &[&str] = &[
    "ni", "hao", "nihao", "nihao", "xi'an", "xian", "zh", "zhong", "guo", "a", "ai", "an", "e", "en", "h", "ha", "n", "o",
    "i", "q", "v", "zz", "uw", "'", "'", "`", "`ni", "`ni'", "`xian'", "/", "/fh", "/1", "/10", "/e", "www", "http:",
    ".", ".", ",", ",", ":", "-", "=", "[", "#", "\"", "\"", "!", "(", ")", "*", "&", "^", "~", "@", ";", "$", "A", "N",
    "Ni", "nI", "1", "2", "3", "4", "9", "0", "3.14", "12:30", "1,000", "7", "{space}", "{space}", "{space}", "{space}",
    "{space}", "{Shift+space}", "{Return}", "{Return}", "{Shift+Return}", "{Control+Return}", "{Control+Shift+Return}",
    "{BackSpace}", "{BackSpace}", "{BackSpace}", "{BackSpace}", "{Control+BackSpace}", "{Shift+BackSpace}", "{Escape}",
    "{Delete}", "{Control+Delete}", "{Shift+Delete}", "{Left}", "{Left}", "{Left}", "{Right}", "{Right}", "{Up}", "{Down}",
    "{Down}", "{Home}", "{End}", "{Page_Up}", "{Page_Down}", "{Page_Down}", "{Control+Left}", "{Control+Right}",
    "{Shift+Left}", "{Shift+Right}", "{Control+Up}", "{Control+Down}", "{Alt+Left}", "{Tab}", "{Shift+Tab}", "{ISO_Left_Tab}",
    "{KP_1}", "{KP_2}", "{KP_0}", "{KP_Decimal}", "{KP_Enter}", "{Shift_L}{Shift+Release+Shift_L}",
    "{Shift_L}{Release+Shift_L}", "{Shift_R}{Release+Shift_R}", "{Control_L}{Release+Control_L}",
    "{Control_R}{Release+Control_R}", "{Shift_L}", "{Release+Shift_L}", "{Release+Control_L}", "{Release+a}",
    "{Release+space}", "{Caps_Lock}", "{Lock+Caps_Lock}", "{Lock+a}", "{Lock+N}", "{Lock+space}", "{Control+space}",
    "{Control+a}", "{Control+b}", "{Control+d}", "{Control+e}", "{Control+f}", "{Control+g}", "{Control+h}", "{Control+j}",
    "{Control+k}", "{Control+l}", "{Control+n}", "{Control+p}", "{Control+u}", "{Control+z}", "{Alt+a}", "{Control+Shift+a}",
    "{Control+1}", "{Control+1}", "{Control+2}", "{Control+3}", "{Control+4}", "{Control+5}", "{Control+6}", "{Control+7}",
    "{Control+8}", "{Control+9}", "{Control+0}",
];
/// The schema menu and what can be done in it.
const MENU: &[&str] = &[
    "{F4}", "{F4}", "{F4}", "{Control+grave}", "{Release+F4}", "{Down}", "{Down}", "{Up}", "{Page_Down}", "{Page_Up}", "{space}",
    "{space}", "{Return}", "{Escape}", "{Home}", "{End}", "{Right}", "{Left}", "{Tab}", "1", "2", "3", "4", "0", "{KP_2}", "a", "ni",
    "hao", "nihao", ".", ",", "/", "-", "=", "{BackSpace}", "{Control+n}", "{Control+p}", "{Control+1}", "{Control+2}", "{Control+3}",
    "{Control+4}", "{Control+8}", "{Control+9}", "{Control+Shift+1}", "{Control+o}", "{Control+q}", "{Control+q}", "{Control+x}",
    "{Shift_L}{Release+Shift_L}", "{Release+a}", "{Release+space}", "{Alt+a}",
];
/// Keys that go down and up on their own, for chords.
const CHORDS: &[&str] = &[
    "n", "i", "h", "a", "o", "x", "z", ";", "/", "{space}", "{Return}", "e", "{Release+n}", "{Release+i}", "{Release+h}",
    "{Release+a}", "{Release+o}", "{Release+x}", "{Release+z}", "{Release+;}", "{Release+/}", "{Release+space}",
    "{Release+Return}", "{Release+e}", "ni{Release+n}{Release+i}", "hao{Release+o}{Release+a}{Release+h}",
    "nihao{Release+n}{Release+h}{Release+i}{Release+a}{Release+o}", "i{Release+i}", "z{space}{Release+z}{Release+space}",
    "x{Release+x}", "{space}{Release+space}", ";{Release+;}", "{Return}{Release+Return}", "N", "I", "{Release+N}",
    "{Shift+n}", "{Shift+Release+N}", "{Control+n}", "{Release+Control+n}", "{Control+i}", "{Alt+n}", "1", "2", ".", ",",
    "3.14", "q", "{Release+q}", "{BackSpace}", "{Escape}", "{Left}", "{Down}", "{Tab}", "{Control+1}", "{Control+2}",
    "{Lock+a}", "{Shift_L}{Release+Shift_L}", "{Shift_R}{Release+Shift_R}",
];

/// Same notation as in tools/oracle: like librime's, but {Release+;} works without knowing the name of ';'.
fn parse(sequence: &str) -> Vec<KeyEvent> {
    let mut keys = Vec::new();
    let mut rest = sequence;
    while let Some(c) = rest.chars().next() {
        if c != '{' {
            keys.push(KeyEvent::new(c as u32, 0));
            rest = &rest[c.len_utf8()..];
            continue;
        }
        let (name, after) = rest[1..].split_once('}').expect("unterminated {");
        let mut key = KeyEvent::default();
        for part in name.split_inclusive('+') {
            match part.strip_suffix('+') {
                Some(modifier) => key.modifier |= rime_core::key::modifier_by_name(modifier),
                None => key.keycode = KeyEvent::parse(part).unwrap_or_else(|| panic!("unknown key {part}")).keycode,
            }
        }
        keys.push(key);
        rest = after;
    }
    keys
}

/// The same keys, each let go before the next one goes down. That is what a front end sends.
fn with_releases(sequence: &str) -> String {
    let mut out = String::new();
    let mut rest = sequence;
    while let Some(c) = rest.chars().next() {
        let end = if c == '{' { rest.find('}').expect("unterminated {") + 1 } else { c.len_utf8() };
        let (key, after) = rest.split_at(end);
        out.push_str(key);
        if !key.contains("Release+") {
            let name = key.trim_start_matches('{').trim_end_matches('}');
            let (modifiers, name) = name.rsplit_once('+').map_or(("", name), |(m, n)| (&name[..m.len() + 1], n));
            write!(out, "{{{modifiers}Release+{name}}}").unwrap();
        }
        rest = after;
    }
    out
}

struct Random(u64);
impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.0 >> 33) as usize % n
    }
}

fn escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\t' => o.push_str("\\t"),
            '|' => o.push_str("\\p"),
            c => o.push(c),
        }
    }
    o
}

/// The same line that tools/oracle prints for the official engine.
fn dump(s: &Session, handled: bool, out: &mut String) -> std::fmt::Result {
    write!(out, "{}", handled as u8)?;
    if let Some(text) = s.take_commit() {
        write!(out, "\tC={}", escape(&text))?;
    }
    let st = s.status();
    let flags = [
        false,
        st.is_composing,
        st.is_ascii_mode,
        st.is_full_shape,
        st.is_simplified,
        st.is_traditional,
        st.is_ascii_punct,
    ];
    write!(out, "\tS={}:{}", escape(&st.schema_id), flags.map(|f| if f { '1' } else { '0' }).iter().collect::<String>())?;
    let e = s.active();
    write!(out, "\tI={}@{}", escape(&e.input()), e.caret_pos())?;
    let c = s.context();
    let p = c.preedit.unwrap_or_default();
    write!(out, "\tP={}|{},{},{},{}", escape(&p.text), p.text.len(), p.caret_pos, p.sel_start, p.sel_end)?;
    write!(out, "\tV={}", escape(&c.commit_text_preview))?;
    match &c.menu {
        None => out.push_str("\tM=0,0,0,0,0|"),
        Some(m) => {
            let n = m.candidates.len();
            write!(out, "\tM={},{},{},{},{n}|", m.page_size, m.page_no, m.is_last_page as u8, m.highlighted)?;
            write!(out, "{}", escape(m.select_keys()))?;
            for c in &m.candidates {
                write!(out, "|{}", escape(&c.text()))?;
                let comment = c.comment();
                if !comment.is_empty() {
                    write!(out, "\\c{}", escape(&comment))?;
                }
            }
            if !m.select_labels().is_empty() {
                out.push_str("\tL=");
                m.select_labels().iter().for_each(|l| {
                    out.push_str(&escape(l));
                    out.push('|');
                });
            }
        }
    }
    Ok(())
}

fn run(program: &str, args: &[&str]) {
    let out = Command::new(program).args(args).output().expect("cannot run the official engine");
    assert!(out.status.success(), "{program} {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [oracle, dll, work, rest @ ..] = &args[..] else { panic!("usage: <oracle.exe> <rime.dll> <work dir> [cases] [seed]") };
    let number = |i: usize, default: usize| rest.get(i).map_or(default, |n| n.parse().expect("a number"));
    let (cases, seed) = (number(0, 300), number(1, 1));
    let work = std::path::absolute(work).unwrap();
    let (shared, theirs, ours) = (work.join("shared"), work.join("official"), work.join("ours"));
    for dir in [&shared, &theirs, &ours] {
        let _ = std::fs::remove_dir_all(dir);
        std::fs::create_dir_all(dir).unwrap();
    }
    let write = |name: &str, text: &str| std::fs::write(shared.join(name), text).unwrap();
    let list: String = SCHEMAS.iter().map(|s| format!("\n  - schema: {}", s.0)).collect();
    write("default.yaml", &include_str!("default.yaml").replace("schema_list: []", &format!("schema_list:{list}")));
    write("keys_base.yaml", include_str!("keys_base.yaml"));
    for (id, _, patch) in SCHEMAS {
        let patch = if patch.is_empty() { String::new() } else { format!("__patch:\n{patch}\n") };
        write(&format!("{id}.schema.yaml"), &format!("schema: {{schema_id: {id}, name: {id}}}\n__include: keys_base:/\n{patch}"));
    }
    let path = |p: &Path| p.to_string_lossy().into_owned();
    let engine = [("--dll", dll.clone()), ("--shared", path(&shared)), ("--user", path(&theirs))];
    let common: Vec<&str> = engine.iter().flat_map(|(k, v)| [*k, v.as_str()]).collect();
    run(oracle, &[&["deploy"], &common[..]].concat());

    let dirs = rime_config::DataDirs { shared: shared.clone(), user: ours, prebuilt: shared, staging: theirs.join("build") };
    let seen = std::cell::RefCell::new(std::collections::HashSet::new());
    let env = Env::new(dirs, move |m| {
        // every complaint once
        if seen.borrow_mut().insert(m.to_string()) {
            println!("  log: {m}");
        }
    });
    let mut random = Random(seed as u64);
    let (mut total, mut different) = (0, 0);
    for (id, tokens, _) in SCHEMAS {
        let mut script = String::new();
        for i in 0..cases {
            let n = 3 + random.below(if i % 10 == 0 { 40 } else { 14 });
            let mut keys: String = (0..n).map(|_| tokens[random.below(tokens.len())]).collect();
            if i % 4 == 1 {
                keys = with_releases(&keys);
            }
            writeln!(script, "{id}\t{keys}").unwrap();
        }
        let (keys, record) = (work.join(format!("{id}.tsv")), work.join(format!("{id}.txt")));
        std::fs::write(&keys, &script).unwrap();
        let (keys, record) = (path(&keys), path(&record));
        run(oracle, &[&["record"], &common[..], &["--schema", id, "--keys", &keys, "--out", &record]].concat());

        let expected = std::fs::read_to_string(&record).unwrap();
        let mut expected = expected.lines();
        let session = Session::new(&env, Rc::new(|_, _| {}));
        session.select_schema(id);
        let (mut compared, mut wrong) = (0, 0);
        for line in script.lines() {
            assert_eq!(expected.next(), Some(format!("## {line}").as_str()));
            let sequence = line.split_once('\t').unwrap().1;
            let mut typed: Vec<KeyEvent> = Vec::new();
            let mut same_so_far = true;
            for key in parse(sequence) {
                typed.push(key);
                let handled = session.process_key(key);
                let mut line = format!("{:x}/{:x}\t", key.keycode, key.modifier);
                dump(&session, handled, &mut line).unwrap();
                let official = expected.next().unwrap_or("");
                compared += 1;
                if official != line {
                    wrong += 1;
                    // what follows a difference is of little interest
                    if std::mem::replace(&mut same_so_far, false) && wrong <= 5 {
                        println!("  after {}\n    official {official}\n    ours     {line}", rime_core::key::sequence_repr(&typed));
                    }
                }
            }
            session.clear_composition();
        }
        println!("{id}: {compared} keys compared, {wrong} different");
        total += compared;
        different += wrong;
    }
    println!("total: {} schemas, {total} keys compared, {different} different", SCHEMAS.len());
    std::process::exit((different > 0) as i32);
}
