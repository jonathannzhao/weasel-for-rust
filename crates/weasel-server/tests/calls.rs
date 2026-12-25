// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! What the settings window and the button in the taskbar ask the server.
mod common;
use common::*;
use weasel_ipc::{KeyEvent, Request, TextBefore};

fn value(answer: &str, name: &str) -> u64 {
    answer.lines().find_map(|l| l.strip_prefix(name)?.strip_prefix('\t')?.parse().ok()).unwrap_or_else(|| panic!("{name} in {answer:?}"))
}

#[test]
fn keys_are_counted() {
    let site = Site::new("stats");
    let server = site.start();
    let mut t = server.program("notepad.exe");
    let mut settings = connect(&site.place.pipe);
    let before = settings.call("stats").expect("an answer");
    assert_eq!((value(&before, "keys"), value(&before, "network")), (0, 0));
    t.keys("nh ");
    t.press(BACKSPACE); // that one belongs to the program
    let after = settings.call("stats").unwrap();
    assert_eq!(value(&after, "keys"), 3);
    assert!(value(&after, "microseconds") > 0);
}

#[test]
fn characters_of_today_are_counted() {
    let site = Site::new("days");
    let server = site.start();
    let mut t = server.program("notepad.exe");
    let mut settings = connect(&site.place.pipe);
    assert_eq!(value(&settings.call("stats").unwrap(), "today"), 0);
    t.keys("nh ,n ");
    let answer = settings.call("stats").unwrap();
    assert_eq!((value(&answer, "today"), value(&answer, "all")), (3, 3), "你好 and 你, and no comma");
    assert!(answer.contains("week\t0 0 0 0 0 0 3\n"), "{answer}");
    // nothing about a secret, not even how long it is
    let key = |c: char| KeyEvent { keycode: c as u32, mask: 0 };
    for c in "nh ".chars() {
        t.send(Request::ProcessKeyEventAfter { key: key(c), before: TextBefore::secret() });
    }
    assert_eq!(value(&settings.call("stats").unwrap(), "today"), 3);
    drop(server);
    let kept = std::fs::read_to_string(site.place.dirs.user.join("typing_days.tsv")).unwrap();
    assert!(kept.lines().count() == 1 && kept.ends_with("\t3\n"), "{kept}");
}

#[test]
fn a_new_look_needs_no_deployment() {
    let site = Site::new("look");
    let server = site.start();
    let mut t = server.program("notepad.exe");
    assert!(t.press('n' as u32).style.is_none());
    t.press(ESCAPE);
    std::fs::write(site.place.dirs.user.join("weasel.custom.yaml"), "patch:\n  \"style/font_point\": 27\n").unwrap();
    site.deploy_anew();
    let mut settings = connect(&site.place.pipe);
    assert_eq!(settings.call("look").as_deref(), Some(""));
    let r = t.press('n' as u32);
    assert_eq!(r.style.as_ref().expect("the new look comes with the next key").font_point, 27);
    assert_eq!(candidates(&r), ["你", "你好", "拟好"], "the session goes on");
}

#[test]
fn the_menu_shows_what_is_on() {
    let site = Site::new("menustate");
    let server = site.start();
    let mut t = server.program("notepad.exe");
    let mut show = |at: &str| {
        let r = t.send(Request::Call(format!("menu\t{at}\t7")));
        assert_eq!(r.result, 1);
        server.with(|_| ());
        server.seen().into_iter().rev().find_map(|s| if let Seen::Menu(m) = s { Some(m) } else { None }).expect("a menu")
    };
    let state = show("5");
    assert_eq!((state.at, state.ascii_mode, state.full_shape), ((5, 7), false, false));
    server.with(|s| s.set_option(0, "full_shape", true));
    assert!(show("5").full_shape);
}

/// A question that nobody understands gets no answer, and does no harm.
#[test]
fn nonsense() {
    let site = Site::new("nonsense");
    let server = site.start();
    let mut t = server.program("notepad.exe");
    let mut settings = connect(&site.place.pipe);
    for text in ["", "\t", "stat", "stats\t1", "think", "think\t前面", "think\t前面\tSHI", "think\t\t../..", "menu\tx\ty", "look\t\t\t"] {
        assert_eq!(settings.call(text), None, "{text:?}");
    }
    let long = "a".repeat(60_000);
    assert_eq!(settings.call(&format!("think\t{long}\t{long}")), None);
    assert_eq!(candidates(&t.keys("n")), ["你", "你好", "拟好"]);
}
