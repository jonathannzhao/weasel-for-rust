// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Random editing sessions, compared with what the original's `UIStyleSettings` and the
//! official rime.dll make of them: every value shown on the way and the files written.
//!
//! The recorded sessions run always. With `WEASEL_SETTINGS_REF` naming the reference program
//! (built from the original sources), `cargo test -- --ignored` compares fresh ones, and
//! `WEASEL_SETTINGS_RECORD=1` writes the recording.
mod common;
use common::testdata;
use rime_config::{DataDirs, DistributionInfo};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use weasel_deployer::levers::SwitcherSettings;
use weasel_deployer::style_settings::*;
use weasel_ipc::from_w;
use weasel_style::{STYLE_KEYS, StyleValueType};

const RECORDED: &str = "tests/golden/settings_sessions.txt";
const RECORDED_SESSIONS: u64 = 24;

/// Small and always the same.
struct Random(u64);
impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() >> 8) as usize % n
    }
    fn pick<'a, T: ?Sized>(&mut self, from: &[&'a T]) -> &'a T {
        from[self.below(from.len())]
    }
    fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }
}

struct Session {
    /// Files in the user's folder beforehand.
    files: Vec<(&'static str, String)>,
    commands: Vec<String>,
    /// Whether the program is started again afterwards.
    again: bool,
}

const SCHEMES: [&str; 8] = ["aqua", "ink", "luna", "azure", "google", "dota_2", "no_such_scheme", "mine"];

fn session(seed: u64) -> Session {
    let mut r = Random(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    let mut files = Vec::new();
    let customizations = [
        "\"style/horizontal\": true", "\"style/font_face\": \"KaiTi:30:39, SimSun:bold\"", "\"style/font_point\": 0",
        "\"style/label_font_point\": 9", "\"style/color_scheme\": ink", "\"style/color_scheme_dark\": azure",
        "\"style/layout/type\": vertical_text", "\"style/fullscreen\": true", "\"style/inline_preedit\": yes",
        "\"style/layout/margin_x\": -7", "\"style/mark_text\": \"|\"", "\"style/hover_type\": hilite",
        "\"preset_color_schemes/ink/back_color\": 0x123456", "\"preset_color_schemes/ink/text_color\": 255",
        "\"preset_color_schemes/mine\": {name: 我的, back_color: \"#445566\", color_format: rgba, border_color: 0x11223344}",
        "\"preset_color_schemes/nameless\": {back_color: 0}", "style: {font_point: 33}",
    ];
    match r.below(6) {
        0 => {}
        1 => files.push(("weasel.custom.yaml", String::new())),
        2 => files.push(("weasel.custom.yaml", "patch: [this, is: {broken\n".to_string())),
        kind => {
            let mut text = String::new();
            if kind == 3 {
                text += "customization:\n  generator: \"Weasel::UIStyleSettings\"\n  distribution_version: 0.0.1\n";
            }
            text += "patch:\n";
            for c in customizations {
                if r.chance(25) {
                    let _ = writeln!(text, "  {c}");
                }
            }
            if text.ends_with("patch:\n") {
                text += "  \"style/x\": 1\n";
            }
            files.push(("weasel.custom.yaml", text));
        }
    }
    if r.chance(50) {
        let lists = [
            "patch:\n  schema_list: [{schema: stroke}, {schema: unknown}, {schema: luna_pinyin}, {schema: stroke}]\n",
            "patch:\n  \"schema_list/@next\": {schema: detenele}\n  \"switcher/hotkeys\": [F4, \"\", Control+s]\n",
            "patch:\n  \"switcher/hotkeys\": F5\n  \"schema_list\": luna_pinyin\n",
            "customization: {generator: x}\npatch: {}\n",
        ];
        files.push(("default.custom.yaml", r.pick(&lists).to_string()));
        if r.chance(50) {
            files.push(("mine.schema.yaml", "schema: {schema_id: mine, name: 我的, version: 1.5, author: [a, \"\", b]}\n".into()));
            files.push(("twice.schema.yaml", "schema: {schema_id: stroke, name: 又一個}\n".into()));
            files.push(("anonymous.schema.yaml", "schema: {schema_id: anonymous}\n".into()));
        }
    }

    let mut commands = Vec::new();
    if r.chance(60) {
        commands.push("deploy".to_string());
    }
    commands.push("style".into());
    commands.push("values".into());
    let texts = ["", "%s.", "0", "12", "-3", " 7", "7 ", "+5", "99999999999", "3.5", "abc", "true", "false", "空 格", "#x: [y"];
    let colors = ["0x102030", "0x40102030", "#445566", "#abc", "255", "4294967295", "0xfff", "", ""];
    let faces = ["SimSun", "Segoe UI Emoji:30:39, KaiTi", "", "Microsoft YaHei", "思源黑体:bold"];
    for _ in 0..r.below(14) {
        let scheme = r.pick(&SCHEMES);
        let info = &STYLE_KEYS[r.below(STYLE_KEYS.len())];
        let command = match r.below(8) {
            0 => format!("look\t{scheme}"),
            1 => format!("scheme\t{scheme}"),
            2 | 3 => {
                let key = weasel_style::COLOR_KEYS[r.below(weasel_style::COLOR_KEYS.len())];
                commands.push(format!("look\t{scheme}"));
                format!("color\t{scheme}\t{key}\t{}", r.pick(&colors))
            }
            4 => {
                let face = |r: &mut Random| r.pick(&faces);
                let (a, b, c) = (face(&mut r), face(&mut r), face(&mut r));
                format!("fonts\t{a}\t{b}\t{c}\t{}\t{}\t{}", r.below(30), 10 + r.below(8), r.below(30))
            }
            5 => format!("unset\t{}", info.key),
            _ => {
                let value = match info.ty {
                    StyleValueType::Theme => scheme,
                    StyleValueType::Enum(choices) => choices[r.below(choices.len())].value,
                    StyleValueType::Boolean => r.pick(&["true", "false", "true", "false", "1", ""]),
                    _ => r.pick(&texts),
                };
                format!("set\t{}\t{value}", info.key)
            }
        };
        commands.push(command);
    }
    commands.push("values".into());
    commands.push("look\tink".into());
    commands.push("apply".into());
    if r.chance(70) {
        commands.push("switcher".into());
        if r.chance(80) {
            let ids = ["luna_pinyin", "stroke", "mine", "cangjie5", "bopomofo", "unknown"];
            let mut picked: Vec<&str> = ids.into_iter().filter(|_| r.chance(40)).collect();
            if picked.is_empty() {
                picked.push("stroke"); // the dialog refuses to select nothing
            }
            commands.push(format!("select\t{}", picked.join("\t")));
        }
        commands.push("save_switcher".into());
    }
    Session { files, commands, again: r.chance(50) }
}

fn escape(s: &str) -> String {
    s.replace('\n', "\\n").replace('\t', "\\t")
}

/// The same command language as the reference program.
fn ours(shared: &Path, user: &Path, commands: &[String]) -> String {
    let dirs = DataDirs { shared: shared.into(), prebuilt: shared.into(), user: user.into(), staging: user.join("build") };
    let info = DistributionInfo { name: "小狼毫".into(), code_name: "Weasel".into(), version: "0.1.0".into() };
    let mut out = String::new();
    let mut style = None;
    let mut switcher = None;
    let mut originals: BTreeMap<String, Vec<ColorSetting>> = BTreeMap::new();
    let mut original_scheme = String::new();
    for line in commands {
        let mut p: Vec<&str> = line.split('\t').collect();
        match p[0] {
            "deploy" => {
                let ok = rime_config::deploy_config_file(&dirs, "weasel.yaml", "config_version");
                let _ = writeln!(out, "deploy {}", ok as i32);
            }
            "style" => {
                let mut s = StyleSettings::new(&dirs, &info);
                let _ = writeln!(out, "load {} first {}", s.load() as i32, s.is_first_run() as i32);
                original_scheme = s.active_color_scheme();
                for c in s.preset_color_schemes() {
                    let _ = writeln!(out, "scheme {}|{}|{}", c.id, c.name, c.author);
                }
                let Fonts { face: [label, text, comment], point: [l, t, c] } = s.fonts();
                let _ = writeln!(out, "fonts {label}|{text}|{comment}|{l}|{t}|{c}");
                style = Some(s);
            }
            "switcher" => {
                let mut s = SwitcherSettings::new(&dirs, &info);
                let _ = writeln!(out, "load {} first {}", s.load() as i32, s.is_first_run() as i32);
                for a in &s.available {
                    let (author, description) = (escape(&a.author), escape(&a.description));
                    let _ = writeln!(out, "available {}|{}|{}|{author}|{description}", a.schema_id, a.name, a.version);
                }
                for id in &s.selection {
                    let _ = writeln!(out, "selected {id}");
                }
                let _ = writeln!(out, "hotkeys {}", s.hotkeys);
                switcher = Some(s);
            }
            "select" | "save_switcher" => {
                let s = switcher.as_mut().unwrap();
                if p.remove(0) == "select" {
                    let ids = p.iter().map(|s| s.to_string()).collect();
                    let _ = writeln!(out, "select {}", s.select(ids) as i32);
                } else {
                    let _ = writeln!(out, "save {} first {}", s.save() as i32, s.is_first_run() as i32);
                }
            }
            op => {
                let s = style.as_mut().unwrap();
                let info = || STYLE_KEYS.iter().find(|k| k.key == p[1]).unwrap();
                match op {
                    "look" => {
                        let colors = s.color_settings(p[1]);
                        for c in &colors {
                            let _ = writeln!(out, "color {}|{}|{}", c.key, c.value, c.defined as i32);
                        }
                        originals.entry(p[1].into()).or_insert(colors);
                    }
                    "scheme" => s.select_color_scheme(p[1]),
                    "color" => s.set_color(p[1], p[2], p[3]),
                    "set" => {
                        let _ = writeln!(out, "set {}", s.set_style_value(info(), p[2]) as i32);
                    }
                    "unset" => s.unset_style_value(p[1]),
                    "fonts" => s.set_fonts(Fonts {
                        face: [p[1].into(), p[2].into(), p[3].into()],
                        point: [p[4].parse().unwrap(), p[5].parse().unwrap(), p[6].parse().unwrap()],
                    }),
                    "values" => {
                        for info in STYLE_KEYS {
                            let _ = writeln!(out, "value {}|{}", info.key, s.style_value(info));
                        }
                        let v = s.preview_style();
                        let (font, layout) = (from_w(&v.font_face), v.layout_type as i32);
                        let _ = writeln!(
                            out,
                            "preview {:08x} {:08x} {:08x} {} {layout} {font}",
                            v.back_color, v.text_color, v.hilited_candidate_back_color, v.font_point
                        );
                    }
                    "apply" => {
                        let ok = s.apply(&originals, &original_scheme);
                        let _ = writeln!(out, "apply {} save {} first {}", ok as i32, s.save() as i32, s.is_first_run() as i32);
                    }
                    _ => panic!("{line}"),
                }
            }
        }
    }
    out
}

/// What was printed, then the files written, without the lines that name time and versions.
fn with_files(output: &str, user: &Path) -> String {
    let mut all = output.to_string();
    for file in ["weasel.custom.yaml", "default.custom.yaml"] {
        let text = std::fs::read_to_string(user.join(file)).unwrap_or_else(|_| "(none)".into());
        let _ = writeln!(all, "== {file}");
        for line in text.lines().filter(|l| !l.contains("modified_time:") && !l.contains("rime_version:")) {
            let _ = writeln!(all, "{line}");
        }
    }
    all
}

/// Runs a session, and if it says so another one that finds what the first has written. Time
/// stamps count in seconds, so the files are made to look later than what was built from them.
fn run(user: &Path, s: &Session, run: impl Fn(&[String]) -> String) -> String {
    let mut out = run(&s.commands);
    if s.again {
        for file in ["weasel.custom.yaml", "default.custom.yaml"] {
            if let Ok(f) = std::fs::File::options().append(true).open(user.join(file)) {
                f.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(10)).unwrap();
            }
        }
        out += &run(&["deploy", "style", "values", "switcher"].map(String::from));
    }
    with_files(&out, user)
}

struct Folder(PathBuf);
impl Folder {
    fn new(name: &str, s: &Session) -> Folder {
        let dir = std::env::temp_dir().join(format!("weasel-settings-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        s.files.iter().for_each(|(file, text)| std::fs::write(dir.join(file), text).unwrap());
        Folder(dir)
    }
}
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn run_ours(seed: u64) -> String {
    let s = session(seed);
    let user = Folder::new(&format!("ours-{seed}"), &s);
    run(&user.0, &s, |commands| ours(&testdata().join("shared19"), &user.0, commands))
}
fn run_original(program: &str, seed: u64) -> String {
    let s = session(seed);
    let user = Folder::new(&format!("original-{seed}"), &s);
    run(&user.0, &s, |commands| {
        let mut child = Command::new(program)
        .arg(testdata().join("shared19"))
        .arg(&user.0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all((commands.join("\n") + "\n").as_bytes()).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "seed {seed}: {:?}", out.status);
        String::from_utf8_lossy(&out.stdout).replace('\r', "")
    })
}

fn assert_same(seed: u64, ours: &str, original: &str) {
    if ours == original {
        return;
    }
    let (a, b): (Vec<&str>, Vec<&str>) = (ours.lines().collect(), original.lines().collect());
    let at = (0..a.len().max(b.len())).find(|&i| a.get(i) != b.get(i)).unwrap_or(0);
    let s = session(seed);
    panic!(
        "seed {seed}, line {at}:\n  ours     {:?}\n  original {:?}\ncontext {:?}\nfiles {:#?}\ncommands {:#?}",
        a.get(at), b.get(at), &b[at.saturating_sub(3).min(b.len())..at.min(b.len())], s.files, s.commands
    );
}

#[test]
fn recorded_sessions() {
    let recorded = std::fs::read_to_string(RECORDED).unwrap();
    let recorded = recorded.replace('\r', "");
    let parts: Vec<&str> = recorded.split("\u{c}\n").collect();
    assert_eq!(parts.len() as u64, RECORDED_SESSIONS);
    for (seed, original) in (1..).zip(parts) {
        assert_same(seed, &run_ours(seed), original);
    }
}

#[test]
#[ignore = "needs the reference program"]
fn fresh_sessions() {
    let program = std::env::var("WEASEL_SETTINGS_REF").expect("WEASEL_SETTINGS_REF");
    let rounds: u64 = std::env::var("WEASEL_SETTINGS_ROUNDS").ok().and_then(|r| r.parse().ok()).unwrap_or(200);
    if std::env::var_os("WEASEL_SETTINGS_RECORD").is_some() {
        let all: Vec<String> = (1..=RECORDED_SESSIONS).map(|seed| run_original(&program, seed)).collect();
        std::fs::write(RECORDED, all.join("\u{c}\n")).unwrap();
    }
    for seed in 1000..1000 + rounds {
        assert_same(seed, &run_ours(seed), &run_original(&program, seed));
    }
    println!("{rounds} random sessions gave the same values and files as the original");
}
