// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Compares the loader with the original C++ functions. The expected values were printed by a
//! reference program built from RimeWithWeasel.cpp (functions extracted unchanged) and linked
//! with the official rime.dll.
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use weasel_ipc::{UIStyle, from_w};
use weasel_style::*;

fn dump(s: &UIStyle, out: &mut String) {
    macro_rules! s { ($($f:ident)*) => { $(writeln!(out, "{}={}", stringify!($f), from_w(&s.$f)).unwrap();)* } }
    macro_rules! i { ($($f:ident)*) => { $(writeln!(out, "{}={}", stringify!($f), s.$f as i32).unwrap();)* } }
    s!(font_face label_font_face comment_font_face label_text_format mark_text);
    i!(inline_preedit display_tray_icon ascii_tip_follow_cursor paging_on_scroll enhanced_position click_to_capture
       vertical_text_left_to_right vertical_text_with_wrap vertical_right_to_left vertical_auto_reverse
       hover_type antialias_mode preedit_type layout_type align_type
       font_point label_font_point comment_font_point candidate_abbreviate_length
       min_width max_width min_height max_height border margin_x margin_y spacing
       candidate_spacing hilite_spacing hilite_padding_x hilite_padding_y round_corner
       round_corner_ex shadow_radius shadow_offset_x shadow_offset_y
       text_color candidate_text_color candidate_back_color candidate_shadow_color
       candidate_border_color label_text_color comment_text_color back_color shadow_color
       border_color hilited_text_color hilited_back_color hilited_shadow_color
       hilited_candidate_text_color hilited_candidate_back_color hilited_candidate_shadow_color
       hilited_candidate_border_color hilited_label_text_color hilited_comment_text_color
       hilited_mark_color prevpage_color nextpage_color baseline linespacing);
}

/// The names the tests ask about; the set itself is private.
const OPTIONS: [&str; 6] = ["always", "ascii_mode", "full_shape", "schema", "simplification", ""];

fn dump_notifications(n: &Notifications, out: &mut String) {
    out.push_str("notify=");
    for o in ["", "always", "ascii_mode", "full_shape", "schema", "simplification"] {
        if n.lists(o) {
            write!(out, "{o};").unwrap();
        }
    }
    out.push('\n');
}

/// Runs a case file: cases start with `\x01CASE <scheme or ->`, a line `\x02` separates
/// weasel.yaml from a schema applied on top of it.
fn run_cases(cases: &str) -> String {
    let mut out = String::new();
    for (n, case) in cases.split('\x01').skip(1).enumerate() {
        let (head, body) = case.split_once('\n').unwrap();
        let scheme = head.strip_prefix("CASE ").unwrap();
        let (first, second) = match body.split_once("\x02\n") {
            Some((a, b)) => (a, Some(b)),
            None => (body, None),
        };
        let cfg = Config::from_yaml(first).unwrap();
        let mut style = UIStyle::default();
        load_ui_style(&cfg, &mut style, true, (scheme != "-").then_some(scheme));
        writeln!(out, "\x01{n}").unwrap();
        dump(&style, &mut out);
        let mut notify = Notifications::load(&cfg);
        dump_notifications(&notify, &mut out);
        for (app, options) in load_app_options(&cfg) {
            write!(out, "app {app}:").unwrap();
            for (o, v) in options {
                write!(out, "{o}={};", v as i32).unwrap();
            }
            out.push('\n');
        }
        if let Some(second) = second {
            let cfg = Config::from_yaml(second).unwrap();
            load_ui_style(&cfg, &mut style, false, None);
            out.push_str("\x02\n");
            dump(&style, &mut out);
            notify.load_schema(&cfg);
            dump_notifications(&notify, &mut out);
        }
    }
    out
}

fn assert_same(ours: &str, theirs: &str, cases: &str) {
    let theirs = theirs.replace('\r', "");
    let texts: Vec<&str> = cases.split('\x01').skip(1).collect();
    let (a, b): (Vec<&str>, Vec<&str>) = (ours.split('\x01').collect(), theirs.split('\x01').collect());
    assert_eq!(a.len(), b.len(), "number of cases");
    for (i, (a, b)) in a.iter().zip(&b).enumerate() {
        if a == b {
            continue;
        }
        let diff: Vec<String> = a
            .lines()
            .zip(b.lines())
            .filter(|(x, y)| x != y)
            .map(|(x, y)| format!("  ours {x:?}  original {y:?}"))
            .collect();
        panic!("case {}:\n{}\n{}", i - 1, texts[i - 1], diff.join("\n"));
    }
}

fn golden(name: &str) -> PathBuf {
    Path::new("tests/golden").join(name) // tests are started in the folder of their crate
}
fn shipped_weasel_yaml() -> Option<String> {
    let here = std::env::current_dir().ok()?;
    let file = here.ancestors().map(|d| d.join("testdata/shared19/weasel.yaml")).find(|p| p.is_file())?;
    std::fs::read_to_string(file).ok()
}
fn scheme_cases(yaml: &str) -> String {
    let cfg = Config::from_yaml(yaml).unwrap();
    let schemes = cfg.get_map("preset_color_schemes").unwrap();
    let mut cases = String::new();
    for (name, _) in schemes.iter() {
        write!(cases, "\x01CASE {name}\n{yaml}\n").unwrap();
    }
    cases
}

#[test]
fn every_scheme_of_the_shipped_file() {
    let Some(yaml) = shipped_weasel_yaml() else {
        eprintln!("skipped: no testdata/shared19/weasel.yaml, see tools/fetch.sh");
        return;
    };
    let cases = scheme_cases(&yaml);
    assert!(cases.matches('\x01').count() > 30);
    let expected = std::fs::read_to_string(golden("shipped_schemes.txt")).unwrap();
    assert_same(&run_cases(&cases), &expected, &cases);
}

#[test]
fn recorded_random_cases() {
    let cases = std::fs::read_to_string(golden("random_cases.txt")).unwrap();
    let expected = std::fs::read_to_string(golden("random_expected.txt")).unwrap();
    assert_same(&run_cases(&cases), &expected, &cases);
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() >> 11) as usize % n
    }
    fn pick<'a, T: ?Sized>(&mut self, v: &[&'a T]) -> &'a T {
        v[self.below(v.len())]
    }
    fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }
}

const BOOLS: &[&str] = &["true", "false", "true", "false", "True", "FALSE", "yes", "1", "\"\""];
const INTS: &[&str] = &[
    "0", "1", "3", "5", "12", "14", "20", "160", "-1", "-4", "-12", "007", "+5", "12px", "0x10", "0xffffffff", "abc",
    "\"\"", "\" 5\"", "1.9", "99999999999", "2147483647",
];
const COLORS: &[&str] = &[
    "0x123456", "0xABCDEF", "0x80102030", "0x00112233", "0x7f000000", "\"#123\"", "\"#8fff\"", "\"#fedcba\"",
    "\"#80fedcba\"", "255", "16777215", "16777216", "4294967295", "4294967296", "0", "0x0", "red", "\"\"", "0x12345",
    "0X010203", "0x01FFFFFF", "0xfeffffff",
];
const FONTS: &[&str] = &[
    "Microsoft YaHei",
    "\"Segoe UI Emoji:30:39, Microsoft YaHei : bold , SimSun\"",
    "\"  Leading and trailing  \"",
    "\"a ,b, c :d: e\"",
    "\"\"",
    "\"   \"",
    "\"\\t Tab\\t:\\tbold \"",
    "\"line \\n break\"",
    "\"全角　空格　，不是逗号, 宋体　\"",
    "\" , : , \"",
    "\"x::1f600\"",
];
const STRINGS: &[&str] = &["\"%s.\"", "\"\"", "\"%s \"", "\"[%s]\"", "\"★\"", "plain", "\"  \""];
const BOOL_KEYS: &[&str] = &[
    "inline_preedit", "vertical_auto_reverse", "display_tray_icon", "ascii_tip_follow_cursor", "horizontal",
    "paging_on_scroll", "click_to_capture", "fullscreen", "vertical_text", "vertical_text_left_to_right",
    "vertical_text_with_wrap", "vertical_right_to_left", "enhanced_position",
];
const ENUM_KEYS: &[(&str, &[&str])] = &[
    ("preedit_type", &["composition", "preview", "preview_all", "Preview", "\"\""]),
    ("antialias_mode", &["force_dword", "cleartype", "grayscale", "aliased", "default", "x"]),
    ("hover_type", &["none", "semi_hilite", "hilite", "semi_light"]),
    ("text_orientation", &["horizontal", "vertical", "\"\""]),
];
const LAYOUT_INTS: &[&str] = &[
    "baseline", "linespacing", "min_width", "max_width", "min_height", "max_height", "border", "border_width",
    "margin_x", "margin_y", "spacing", "candidate_spacing", "hilite_spacing", "hilite_padding", "hilite_padding_x",
    "hilite_padding_y", "shadow_radius", "shadow_offset_x", "shadow_offset_y", "hilited_corner_radius",
    "corner_radius", "round_corner",
];

fn random_config(r: &mut Rng, out: &mut String) {
    // dense and sparse files both occur
    let sparse = 1 + r.below(6);
    out.push_str("style:\n  x: y\n");
    let put = |r: &mut Rng, k: &str, v: &str, out: &mut String| {
        if r.one_in(sparse) {
            writeln!(out, "{k}: {v}").unwrap();
        }
    };
    for k in ["font_face", "label_font_face", "comment_font_face"] {
        let v = r.pick(FONTS);
        put(r, &format!("  {k}"), v, out);
    }
    for k in ["font_point", "label_font_point", "comment_font_point", "candidate_abbreviate_length"] {
        let v = r.pick(INTS);
        put(r, &format!("  {k}"), v, out);
    }
    for k in ["label_format", "mark_text"] {
        let v = r.pick(STRINGS);
        put(r, &format!("  {k}"), v, out);
    }
    for k in BOOL_KEYS {
        let v = r.pick(BOOLS);
        put(r, &format!("  {k}"), v, out);
    }
    for (k, values) in ENUM_KEYS {
        let v = r.pick(values);
        put(r, &format!("  {k}"), v, out);
    }
    for k in ["color_scheme", "color_scheme_dark"] {
        let v = r.pick(&["a", "b", "missing"]);
        put(r, &format!("  {k}"), v, out);
    }
    out.push_str("  layout:\n    x: y\n");
    for k in LAYOUT_INTS {
        let v = r.pick(INTS);
        put(r, &format!("    {k}"), v, out);
    }
    let v = r.pick(&["top", "center", "bottom", "middle"]);
    put(r, "    align_type", v, out);
    let v = r.pick(&[
        "vertical",
        "horizontal",
        "vertical_text",
        "vertical+fullscreen",
        "horizontal+fullscreen",
        "vertical_text+fullscreen",
        "stacked",
    ]);
    put(r, "    type", v, out);
    out.push_str("preset_color_schemes:\n");
    for name in ["a", "b"] {
        writeln!(out, "  {name}:\n    name: {name}").unwrap();
        let v = r.pick(&["argb", "rgba", "abgr", "ARGB"]);
        put(r, "    color_format", v, out);
        for k in COLOR_KEYS {
            let v = r.pick(COLORS);
            put(r, &format!("    {k}"), v, out);
        }
    }
    match r.below(5) {
        0 => {}
        1 | 2 => writeln!(out, "show_notifications: {}", r.pick(BOOLS)).unwrap(),
        _ => {
            out.push_str("show_notifications:\n");
            for _ in 0..1 + r.below(3) {
                writeln!(out, "  - {}", r.pick(&["always", "schema", "ascii_mode", "full_shape", "\"\""])).unwrap();
            }
        }
    }
    if !r.one_in(3) {
        out.push_str("app_options:\n");
        for app in ["CMD.exe", "cmd.exe", "gVim.exe", "Éditeur.exe"] {
            if r.one_in(2) {
                writeln!(out, "  {app}:\n    x: y").unwrap();
                for o in ["ascii_mode", "vim_mode", "inline_preedit", "Ascii_Mode"] {
                    let v = r.pick(BOOLS);
                    put(r, &format!("    {o}"), v, out);
                }
            }
        }
    }
}

fn random_cases(seed: u64, n: usize) -> String {
    let mut r = Rng(seed | 1);
    let mut out = String::new();
    for _ in 0..n {
        writeln!(out, "\x01CASE {}", r.pick(&["-", "-", "a", "b", "missing"])).unwrap();
        random_config(&mut r, &mut out);
        if r.one_in(2) {
            out.push_str("\x02\n");
            random_config(&mut r, &mut out);
        }
    }
    out
}

/// WEASEL_STYLE_REF=<reference program> cargo test -p weasel-style -- --ignored
/// Set WEASEL_STYLE_RECORD=1 to rewrite the recorded files as well.
#[test]
#[ignore = "needs the reference program built from the C++ sources"]
fn fuzz_against_original() {
    let exe = PathBuf::from(std::env::var_os("WEASEL_STYLE_REF").expect("WEASEL_STYLE_REF"));
    let dir = std::env::temp_dir();
    let ask = |cases: &str| {
        let file = dir.join(format!("weasel-style-{}.txt", std::process::id()));
        std::fs::write(&file, cases).unwrap();
        let out = std::process::Command::new(&exe).arg(&file).output().unwrap();
        std::fs::remove_file(&file).ok();
        assert!(out.status.success());
        String::from_utf8_lossy(&out.stdout).replace('\r', "")
    };
    if std::env::var_os("WEASEL_STYLE_RECORD").is_some() {
        let cases = scheme_cases(&shipped_weasel_yaml().unwrap());
        std::fs::write(golden("shipped_schemes.txt"), ask(&cases)).unwrap();
        let cases = random_cases(20261223, 120);
        std::fs::write(golden("random_cases.txt"), &cases).unwrap();
        std::fs::write(golden("random_expected.txt"), ask(&cases)).unwrap();
    }
    let rounds = std::env::var("WEASEL_STYLE_ROUNDS").ok().and_then(|v| v.parse().ok()).unwrap_or(20);
    for seed in 1..=rounds {
        let cases = random_cases(seed * 7919, 500);
        assert_same(&run_cases(&cases), &ask(&cases), &cases);
    }
    println!("{} random files gave the same result as the original", rounds * 500);
}

#[test]
fn notification_rules() {
    let n = |yaml: &str| Notifications::load(&Config::from_yaml(yaml).unwrap());
    let shown = |n: &Notifications| OPTIONS.iter().filter(|o| n.shows(o)).count();
    assert_eq!(shown(&n("show_notifications: true")), OPTIONS.len());
    assert_eq!(shown(&n("show_notifications: false")), 0);
    assert_eq!(shown(&n("a: b")), OPTIONS.len(), "not configured means always");
    let mut listed = n("show_notifications:\n  - ascii_mode\n  - schema");
    assert!(listed.shows("ascii_mode") && listed.lists("schema") && !listed.shows("full_shape"));
    // a schema without a word about it follows weasel.yaml, one with a setting replaces it
    listed.load_schema(&Config::from_yaml("a: b").unwrap());
    assert!(listed.shows("ascii_mode") && !listed.shows("full_shape"));
    listed.load_schema(&Config::from_yaml("show_notifications:\n  - full_shape").unwrap());
    assert!(!listed.shows("ascii_mode") && listed.shows("full_shape"));
    listed.load_schema(&Config::from_yaml("show_notifications: false").unwrap());
    assert!(!listed.shows("ascii_mode") && !listed.shows("full_shape"));
    listed.load_schema(&Config::from_yaml("a: b").unwrap());
    assert!(listed.shows("ascii_mode") && !listed.shows("full_shape"));
}
