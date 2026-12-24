// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Font list editing compared with the functions of FontSettingDialog.cpp. The expected
//! values were printed by a program containing those functions unchanged.
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use weasel_deployer::font_face::*;

fn ours(cases: &str) -> String {
    let mut out = String::new();
    for line in cases.lines() {
        let mut parts = line.splitn(3, '\t');
        let (attr, word, face) = (parts.next().unwrap(), parts.next().unwrap(), parts.next().unwrap());
        let attr = if attr == "weight" { Attribute::Weight } else { Attribute::Style };
        write!(out, "{} {}\t", weight_of(face).0, style_of(face).0).unwrap();
        write!(out, "{}\t{}\t", with_attribute(face, attr, word), tidy(face)).unwrap();
        for r in ranges(face) {
            write!(out, "{}|{:x}|{:x};", r.name, r.first, r.last).unwrap();
        }
        out.push('\n');
    }
    out
}

struct Rng(u64);
impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as usize % n
    }
    fn pick<'a>(&mut self, v: &[&'a str]) -> &'a str {
        v[self.below(v.len())]
    }
}

/// Font lists as people write them, tidied up like everything the dialog works on, except
/// that a third of them keeps odd separators.
fn random_cases(seed: u64, n: usize) -> String {
    let mut r = Rng(seed | 1);
    let mut out = String::new();
    for _ in 0..n {
        let mut face = String::new();
        for i in 0..1 + r.below(4) {
            if i > 0 {
                face.push_str(r.pick(&[",", ",", ",", ",,"]));
            }
            face.push_str(r.pick(&[
                "Microsoft YaHei", "微软雅黑", "Segoe UI Emoji", "Arial", "Noto Sans CJK SC", "SF-Pro", "bold", "", "x_1", "宋体-ExtB",
            ]));
            for _ in 0..r.below(4) {
                face.push(':');
                face.push_str(r.pick(&[
                    "30", "39", "1f600", "10ffff", "", "0", "bold", "Bold", "italic", "OBLIQUE", "normal", "semi_light",
                    "ultra_black", "regular", "extra_bold", "medium", "boldface", "FFFFFFFFF", "0x20",
                ]));
            }
        }
        let (attr, word) = if r.below(2) == 0 {
            ("weight", r.pick(&["regular", "bold", "thin", "ultra_light", "heavy"]))
        } else {
            ("style", r.pick(&["normal", "italic", "oblique"]))
        };
        writeln!(out, "{attr}\t{word}\t{face}").unwrap();
    }
    out
}

fn assert_same(cases: &str, theirs: &str) {
    let ours = ours(cases);
    for ((case, a), b) in cases.lines().zip(ours.lines()).zip(theirs.lines()) {
        assert_eq!(a, b.trim_end_matches('\r'), "{case}");
    }
    assert_eq!(ours.lines().count(), theirs.lines().count());
}
fn golden(name: &str) -> PathBuf {
    Path::new("tests/golden").join(name) // tests are started in the folder of their crate
}

#[test]
fn recorded_font_lists() {
    let cases = std::fs::read_to_string(golden("font_cases.txt")).unwrap();
    assert_same(&cases, &std::fs::read_to_string(golden("font_expected.txt")).unwrap());
}

#[test]
#[ignore = "needs the reference program built from the C++ sources"]
fn fuzz_font_lists() {
    let exe = std::env::var_os("WEASEL_FONT_REF").expect("WEASEL_FONT_REF");
    let ask = |cases: &str| {
        let file = std::env::temp_dir().join(format!("weasel-font-{}.txt", std::process::id()));
        std::fs::write(&file, cases).unwrap();
        let out = std::process::Command::new(&exe).arg(&file).output().unwrap();
        std::fs::remove_file(&file).ok();
        String::from_utf8(out.stdout).unwrap().replace('\r', "")
    };
    if std::env::var_os("WEASEL_FONT_RECORD").is_some() {
        let cases = random_cases(1223, 300);
        std::fs::write(golden("font_cases.txt"), &cases).unwrap();
        std::fs::write(golden("font_expected.txt"), ask(&cases)).unwrap();
    }
    for seed in 1..=20 {
        let cases = random_cases(seed * 104729, 2000);
        assert_same(&cases, &ask(&cases));
    }
}

#[test]
fn appending_fonts() {
    // OnAddFont, by hand
    for (face, range, expected) in [
        ("", None, "SimSun"),
        ("A", None, "A, SimSun"),
        ("A", Some(("30", "39")), "A, SimSun:30:39"),
        ("A", Some(("000", "39")), "A, SimSun::39"),
        ("A", Some(("0", "000")), "A, SimSun::0"),
        ("A", Some(("30", "")), "A, SimSun:30"),
        ("A", Some(("0", "")), "A, SimSun"),
    ] {
        assert_eq!(append_font(face, "SimSun", range), expected);
    }
}

#[test]
fn hostile_strings_do_not_panic() {
    for s in ["", ":", "::::", ",", ",,,:", "é:é", "字:粗:bold字", ":bold", "a:\u{3000}bold", " ", "\t:italic", "😀:1f600:😀"] {
        for attr in [Attribute::Style, Attribute::Weight] {
            attribute(s, attr);
            with_attribute(s, attr, "bold");
        }
        tidy(s);
        ranges(s);
        append_font(s, s, Some((s, s)));
    }
}
