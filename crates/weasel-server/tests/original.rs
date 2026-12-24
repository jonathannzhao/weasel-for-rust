// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The same requests to the original WeaselServer.exe and to ours; every answer is compared.
//! `WEASEL_ORIGINAL=<folder of WeaselServer.exe 0.18> cargo test --test original -- --ignored --nocapture`
//!
//! Only under Wine: on a real Windows the pipe of the original belongs to somebody's input method.
mod common;
mod old;
use common::*;
use old::{Old, Pair};
use std::path::{Path, PathBuf};
use weasel_ipc::Request;

const F1: u32 = 0xffbe;
const PAGE_UP: u32 = 0xff55;

fn original() -> PathBuf {
    assert!(is_wine(), "not on a real Windows");
    std::env::var_os("WEASEL_ORIGINAL").expect("WEASEL_ORIGINAL names the folder").into()
}

/// Starts both servers with the files of a site and lets `script` use them.
fn both(program: &Path, site: &Site, app: &str, script: impl FnOnce(&mut Pair)) -> usize {
    let mut old = Old::start(program, &site.place);
    let new = Process::start(&site.place, &[]);
    let mut pair = Pair::new(old.session(app), &site.place.pipe, app);
    script(&mut pair);
    let differences = pair.report();
    drop(pair);
    old.quit();
    drop(new);
    differences
}

/// Everything a user of a small schema can do.
fn everyday(p: &mut Pair) {
    p.text("n");
    p.text("h");
    p.text(" ");
    p.text("a");
    p.press(PAGE_DOWN);
    p.press(DOWN);
    p.press(PAGE_UP);
    p.text("3");
    p.text("x ");
    p.text("n");
    p.press(ESCAPE);
    p.press(ESCAPE);
    p.key('c' as u32, CONTROL);
    p.text("nh");
    p.press(BACKSPACE);
    p.press(BACKSPACE);
    p.press(BACKSPACE);
    p.text(",");
    p.text("nh,");
    p.text("q");
    p.press(ESCAPE);
    // the mouse
    p.text("a");
    p.ask(Request::HighlightCandidateOnCurrentPage(2));
    p.ask(Request::ChangePage { backward: false });
    p.ask(Request::ChangePage { backward: false });
    p.ask(Request::ChangePage { backward: true });
    p.ask(Request::SelectCandidateOnCurrentPage(9));
    p.ask(Request::SelectCandidateOnCurrentPage(1));
    p.ask(Request::SelectCandidateOnCurrentPage(0));
    // the program
    p.text("nh");
    p.ask(Request::CommitComposition);
    p.text("nh");
    p.ask(Request::ClearComposition);
    p.text("n");
    p.ask(Request::FocusOut);
    p.ask(Request::FocusIn { client_caps: 0 });
    p.text("h ");
    // modes
    p.ask(Request::TrayCommand(40013));
    p.text("nh");
    p.ask(Request::TrayCommand(40014));
    p.press(SHIFT_L);
    p.text("n");
    p.press(SHIFT_L);
    p.text("nh");
    p.press(SHIFT_L);
    p.press(SHIFT_L);
    p.key('t' as u32, CONTROL);
    p.text("nh,");
    p.key('t' as u32, CONTROL);
    // the schema menu, to the other schema and back
    p.press(F4);
    p.press(PAGE_DOWN);
    p.text("1");
    p.text("nh");
    p.press(ESCAPE);
    p.press(F4);
    p.press(DOWN);
    p.press(ESCAPE);
    p.press(F4);
    p.press(PAGE_DOWN);
    p.text("1");
    p.text("a2");
}

#[test]
#[ignore = "needs the original server, and Wine"]
fn a_small_schema() {
    let program = original();
    let quiet = WEASEL.replace("show_notifications: true", "show_notifications: false");
    let mut differences = 0;
    for (name, change) in [
        ("plain", ""),
        ("inline", "patch: {style/inline_preedit: true}"),
        ("preview", "patch: {style/preedit_type: preview}"),
        ("preview, inline", "patch: {style/preedit_type: preview, style/inline_preedit: true}"),
        ("preview_all", "patch: {style/preedit_type: preview_all, style/inline_preedit: true}"),
        ("format", r"patch: {style/preedit_type: preview_all, style/label_format: '(%s) ', style/mark_text: '=>'}"),
        ("no labels", "patch: {style/preedit_type: preview_all, style/label_font_point: 0, style/comment_font_point: 0}"),
        ("global_ascii", "patch: {global_ascii: true}"),
    ] {
        let site = Site::with(&format!("old-{}", name.replace([',', ' '], "")), &quiet);
        std::fs::write(site.place.dirs.user.join("weasel.custom.yaml"), change).unwrap();
        site.deploy_anew();
        for app in ["notepad.exe", "cmd.exe", "gvim.exe", "inline.exe"] {
            println!("== {name}, {app}");
            differences += both(&program, &site, app, everyday);
        }
    }
    assert_eq!(differences, 0);
}

/// The comparison itself: whatever is different is found.
#[test]
#[ignore = "needs the original server, and Wine"]
fn differences_are_noticed() {
    let program = original();
    let site = Site::with("old-control", &WEASEL.replace("show_notifications: true", "show_notifications: false"));
    let mut old = Old::start(&program, &site.place);
    let session = old.session("notepad.exe");
    // ours gets other settings
    let user = &site.place.dirs.user;
    std::fs::write(user.join("weasel.custom.yaml"), "patch: {style/preedit_type: preview, style/font_point: 15}").unwrap();
    std::fs::write(user.join("tiny.custom.yaml"), "patch: {menu/alternative_select_labels: [a, b, c, d, e]}").unwrap();
    site.deploy_anew();
    let _new = Process::start(&site.place, &[]);
    let mut pair = Pair::new(session, &site.place.pipe, "notepad.exe");
    everyday(&mut pair);
    assert!(pair.report() > 50);
    let found = pair.different_fields();
    let fonts = ["style.comment_font_point", "style.font_point", "style.label_font_point"];
    assert_eq!(found[..3], ["labels", "preedit", "preedit.attributes"]);
    assert_eq!(found[3..6], fonts);
    assert_eq!(found[6..], ["style.preedit_type"]);
}

/// Labels with characters that the original writes as escape sequences.
#[test]
#[ignore = "needs the original server, and Wine"]
fn strange_labels() {
    let program = original();
    let site = Site::with("old-labels", &WEASEL.replace("show_notifications: true", "show_notifications: false"));
    let patch = r#"patch: {menu/alternative_select_labels: ['\', "a\tb", "三\n", '%s', ''], translator/comment_format: ['xform/~/\\/']}"#;
    std::fs::write(site.place.dirs.user.join("tiny.custom.yaml"), patch).unwrap();
    let mut differences = 0;
    for kind in ["composition", "preview", "preview_all"] {
        let patch = format!("patch: {{style/preedit_type: {kind}}}");
        std::fs::write(site.place.dirs.user.join("weasel.custom.yaml"), patch).unwrap();
        site.deploy_anew();
        println!("== {kind}");
        differences += both(&program, &site, "notepad.exe", everyday);
    }
    assert_eq!(differences, 0);
}

/// Every color scheme of the bundled weasel.yaml (or of WEASELRS_YAML), and every kind of layout.
#[test]
#[ignore = "needs the original server, and Wine"]
fn looks() {
    let program = original();
    let path = std::env::var_os("WEASELRS_YAML").map_or_else(|| program.join("data/weasel.yaml"), PathBuf::from);
    let weasel = std::fs::read_to_string(path).unwrap();
    let schemes: Vec<&str> = weasel
        .lines()
        .skip_while(|l| !l.starts_with("preset_color_schemes:"))
        .skip(1)
        .take_while(|l| l.is_empty() || l.starts_with([' ', '#']))
        .filter_map(|l| l.strip_prefix("  ")?.split_once(':'))
        .filter(|(name, _)| !name.starts_with([' ', '#']))
        .map(|(name, _)| name.trim_matches('"'))
        .collect();
    assert!(schemes.len() > 10, "{schemes:?}");
    let layouts = [
        "horizontal: true",
        "horizontal: false, vertical_text: true",
        "fullscreen: true",
        "fullscreen: true, horizontal: true",
        "vertical_text: true, vertical_text_left_to_right: true, vertical_text_with_wrap: true",
        "layout/type: horizontal",
        "layout/type: vertical_text",
        "layout/type: vertical+fullscreen",
        "layout/type: horizontal+fullscreen",
        "layout/align_type: top",
        "layout/align_type: bottom",
        "layout/margin_x: -3, layout/margin_y: -4",
        "layout/hilite_padding: 30, layout/round_corner: 99",
        "layout/hilite_padding_x: 7, layout/hilite_padding_y: 1, layout/shadow_radius: 9",
        "layout/border_width: 9, layout/min_width: 5, layout/max_width: 700, layout/max_height: 1",
        "font_point: -1, label_font_point: 3",
        "font_face: 'A, B:20:30', comment_font_face: ''",
        "label_format: '%s)', mark_text: x, hover_type: semi_hilite",
        "hover_type: hilite, antialias_mode: cleartype",
        "antialias_mode: grayscale, inline_preedit: true",
        "antialias_mode: aliased, preedit_type: preview",
        "candidate_abbreviate_length: 7, click_to_capture: true, paging_on_scroll: true",
        "display_tray_icon: true, ascii_tip_follow_cursor: true, enhanced_position: true",
        "color_scheme: no_such_scheme",
        "layout/linespacing: 120, layout/baseline: 80",
    ];
    let looks: Vec<String> = schemes.iter().map(|s| format!("color_scheme: '{s}'")).chain(layouts.map(Into::into)).collect();
    let mut differences = 0;
    // a hotkey for each schema: Control+F1 to F12
    for (part, looks) in looks.chunks(12).enumerate() {
        let site = Site::with(&format!("old-looks{part}"), &weasel);
        let ids: Vec<String> = (0..looks.len()).map(|i| format!("look{i}")).collect();
        let bindings: Vec<String> = ids
            .iter()
            .enumerate()
            .map(|(i, id)| format!("{{when: always, accept: Control+F{}, select: {id}}}", i + 1))
            .collect();
        let shared = &site.place.dirs.shared;
        let tiny = std::fs::read_to_string(shared.join("tiny.schema.yaml")).unwrap();
        let (head, _) = tiny.split_once("key_binder:").unwrap();
        for (id, look) in ids.iter().zip(looks) {
            // "layout/type: x" as a nested map
            let style: Vec<String> = look
                .split(", ")
                .map(|s| format!("  style/{s}"))
                .collect();
            let text = format!(
                "{}\nkey_binder: {{bindings: [{}]}}\n__patch:\n{}\n",
                head.replace("schema_id: tiny, name: tiny", "").replacen("tiny", id, 1),
                bindings.join(", "),
                style.join("\n")
            );
            std::fs::write(shared.join(format!("{id}.schema.yaml")), text).unwrap();
        }
        let list: Vec<String> = ids.iter().map(|i| format!("{{schema: {i}}}")).collect();
        let default = std::fs::read_to_string(shared.join("default.yaml")).unwrap();
        let default = default.replace("[{schema: tiny}, {schema: other}]", &format!("[{}]", list.join(", ")));
        std::fs::write(shared.join("default.yaml"), default).unwrap();
        std::fs::write(site.place.dirs.user.join("weasel.custom.yaml"), "patch: {show_notifications: false}").unwrap();
        site.deploy_anew();
        differences += both(&program, &site, "notepad.exe", |p| {
            for (i, look) in looks.iter().enumerate().chain(looks.iter().enumerate().take(3)) {
                p.note(look);
                p.key(F1 + i as u32, CONTROL);
                p.key(F1 + i as u32, CONTROL | RELEASE);
                p.text("n");
                p.press(ESCAPE);
            }
        });
    }
    println!("{} looks compared", looks.len());
    assert_eq!(differences, 0);
}

/// A full installation in the folder WEASELRS_SITE. Names only what differs, not the content:
/// the words in it are somebody's own.
#[test]
#[ignore = "needs the original server, Wine and a full installation"]
fn a_full_installation() {
    let program = original();
    let root = std::env::var_os("WEASELRS_SITE").expect("WEASELRS_SITE names the folder");
    let site = Site::existing(Path::new(&root));
    site.deploy_anew();
    let differences = both(&program, &site, "notepad.exe", |p| {
        p.private = true;
        for _ in 0..2 {
            p.text("nihao zhongguo womenyiqilaixuexi jintiantianqihenhao ");
            p.text("shi");
            for _ in 0..4 {
                p.press(PAGE_DOWN);
            }
            p.press(PAGE_UP);
            p.text("2,");
            p.press(SHIFT_L);
            p.text("abc");
            p.press(SHIFT_L);
            p.press(F4);
            p.press(PAGE_DOWN);
            p.press(ESCAPE);
        }
    });
    assert_eq!(differences, 0);
}

/// Some of the original's state is shared by all programs, so they have to be used in turns.
#[test]
#[ignore = "needs the original server, and Wine"]
fn several_programs() {
    let program = original();
    let quiet = WEASEL.replace("show_notifications: true", "show_notifications: false");
    let mut differences = 0;
    for global in ["global_ascii: false", "global_ascii: true"] {
        println!("== {global}");
        let site = Site::with(&format!("old-{}", &global[14..]), &quiet.replace("global_ascii: false", global));
        let mut old = Old::start(&program, &site.place);
        let _new = Process::start(&site.place, &[]);
        let mut open = |app: &str| Pair::new(old.session(app), &site.place.pipe, app);
        let (mut a, mut b) = (open("a.exe"), open("cmd.exe"));
        a.text("nh");
        b.text("n");
        a.text(" ");
        a.press(SHIFT_L);
        b.text("nh");
        b.press(SHIFT_L);
        a.text("nh ");
        b.text("nh ");
        // another schema in one of them, with another look
        a.key('g' as u32, CONTROL);
        a.text("n");
        b.text("n");
        a.text("h");
        b.text("h ");
        a.text(" ");
        let mut c = open("inline.exe");
        c.text("nh");
        a.ask(Request::TrayCommand(40013));
        b.ask(Request::FocusOut);
        c.text(" n");
        b.ask(Request::FocusIn { client_caps: 0 });
        b.text("a2");
        c.ask(Request::ClearComposition);
        a.key('t' as u32, CONTROL);
        c.text("a2");
        a.ask(Request::TrayCommand(40014));
        b.text("nh ");
        c.text("nh ");
        a.text("nh ");
        differences += a.report() + b.report() + c.report();
        drop((a, b, c));
        old.quit();
    }
    assert_eq!(differences, 0);
}
