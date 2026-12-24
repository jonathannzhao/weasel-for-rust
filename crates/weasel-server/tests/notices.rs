// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Tips next to the caret and the tray icon: what the window thread is told, and when.
mod common;
use common::*;
use std::time::Duration;
use weasel_ipc::*;
use weasel_server::server::Tip;

/// Ctrl+T toggles full shape, which has the labels 半角 and 全角.
fn toggle_shape(t: &mut Typist) {
    t.key('t' as u32, CONTROL);
}
fn only_tip(seen: Vec<Seen>) -> Tip {
    let mut tips = seen.into_iter().filter_map(|s| if let Seen::Tip(t) = s { Some(*t) } else { None });
    let tip = tips.next().expect("a tip");
    assert!(tips.next().is_none(), "one tip only");
    tip
}
fn site_with(name: &str, from: &str, to: &str) -> Site {
    assert!(WEASEL.contains(from));
    Site::with(name, &WEASEL.replace(from, to))
}

#[test]
fn a_changed_option_is_announced_with_its_label() {
    // short, so that one tip is over before the next
    let site = site_with("announce", "time: 1200", "time: 60");
    let server = site.start();
    let mut t = server.program("notepad.exe");
    let seen = server.seen();
    assert!(!seen.iter().any(|s| matches!(s, Seen::Tip(_))), "a new session is quiet: {seen:?}");
    t.send(Request::UpdateInputPosition(Rect { left: 100, top: 200, right: 700, bottom: 220 }));
    assert!(server.seen().is_empty(), "nobody needs the caret yet");

    toggle_shape(&mut t);
    let tip = only_tip(server.seen());
    assert_eq!(from_w(&tip.context.aux.str), "全角");
    assert_eq!((tip.status.full_shape, tip.status.ty), (true, IconType::FullShape));
    assert_eq!(tip.position, Some(Rect { left: 100, top: 200, right: 106, bottom: 220 }));
    assert_eq!(tip.milliseconds, 60);
    assert_eq!(tip.style.font_point, 14);

    std::thread::sleep(Duration::from_millis(90));
    t.keys("a");
    assert!(server.seen().is_empty(), "typing concerns nobody else");
    t.press(ESCAPE);

    // an option of a group has the label of its place in the group
    let set = |t: &mut Typist, name: &str, value: bool| t.send(Request::SetOption { name: name.into(), value });
    set(&mut t, "simp", true);
    assert_eq!(server.tips(), ["简体"]);
    std::thread::sleep(Duration::from_millis(90));

    // that something is a secret is not announced
    let key = KeyEvent { keycode: 'a' as u32, mask: 0 };
    t.send(Request::ProcessKeyEventAfter { key, before: TextBefore::secret() });
    assert!(server.seen().is_empty());
    t.press(ESCAPE);
    t.send(Request::ProcessKeyEventAfter { key, before: TextBefore::default() });
    assert!(server.seen().is_empty());
    t.press(ESCAPE);

    // ASCII mode shows an icon without text
    t.key(SHIFT_L, 0);
    t.key(SHIFT_L, RELEASE);
    let tip = only_tip(server.seen());
    assert!(tip.context.is_empty() && tip.status.ascii_mode && tip.status.ty == IconType::Schema);
}

#[test]
fn a_tip_on_show_is_not_replaced_except_by_the_mode() {
    let site = site_with("busy", "time: 1200", "time: 60000");
    let server = site.start();
    let mut t = server.program("notepad.exe");
    server.seen();
    toggle_shape(&mut t);
    assert_eq!(server.tips(), ["全角"]);
    toggle_shape(&mut t);
    assert!(server.tips().is_empty(), "the first one stays");
    t.send(Request::UpdateInputPosition(Rect { left: 1, top: 2, right: 3, bottom: 4 }));
    assert_eq!(server.seen(), [Seen::Move(Rect { left: 1, top: 2, right: 7, bottom: 4 })], "it follows the caret");
    t.send(Request::SetOption { name: "ascii_mode".into(), value: true });
    assert_eq!(server.tips(), [""], "but the mode is always shown");
    t.send(Request::FocusOut);
    assert!(server.seen().contains(&Seen::Hide));
}

#[test]
fn only_what_the_user_wants_to_know() {
    let list = "show_notifications: [full_shape, schema]";
    let site = site_with("list", "show_notifications: true", list);
    let server = site.start();
    let mut t = server.program("notepad.exe");
    server.seen();
    t.send(Request::SetOption { name: "ascii_mode".into(), value: true });
    assert!(server.tips().is_empty());
    t.send(Request::SetOption { name: "full_shape".into(), value: true });
    assert_eq!(server.tips(), ["全角"]);

    let site = site_with("off", "show_notifications: true", "show_notifications: false");
    let server = site.start();
    let mut t = server.program("notepad.exe");
    toggle_shape(&mut t);
    t.send(Request::SetOption { name: "ascii_mode".into(), value: true });
    assert!(server.tips().is_empty());

    let site = site_with("zero", "time: 1200", "time: 0");
    let server = site.start();
    let mut t = server.program("notepad.exe");
    toggle_shape(&mut t);
    assert!(server.tips().is_empty(), "no time, no tips");
}

#[test]
fn the_tray_icon_follows_the_mode() {
    let site = Site::new("tray");
    let server = site.start();
    let mut t = server.program("notepad.exe");
    let trays = || -> Vec<(bool, bool, bool)> {
        let seen = server.seen().into_iter();
        seen.filter_map(|s| match s {
            Seen::Tray(t) => Some((t.display, t.disabled, t.ascii_mode)),
            _ => None,
        })
        .collect()
    };
    assert_eq!(trays(), [(true, false, false)]);
    t.keys("nh ");
    assert!(trays().is_empty(), "no news");
    t.key(SHIFT_L, 0);
    t.key(SHIFT_L, RELEASE);
    assert_eq!(trays(), [(true, false, true)]);
    // another program has a mode of its own
    let mut other = server.program("other.exe");
    assert_eq!(trays(), [(true, false, false)]);
    t.send(Request::FocusIn { client_caps: 0 });
    assert_eq!(trays(), [(true, false, true)]);
    other.send(Request::UpdateInputPosition(Rect::default()));
    assert_eq!(trays(), [(true, false, false)], "whoever reports a caret is active");
}

#[test]
fn one_mode_for_all_programs_if_configured() {
    let site = site_with("global", "global_ascii: false", "global_ascii: true");
    let server = site.start();
    let mut a = server.program("a.exe");
    let mut b = server.program("b.exe");
    a.key(SHIFT_L, 0);
    assert!(status(&a.key(SHIFT_L, RELEASE)).ascii_mode);
    assert!(status(&b.state()).ascii_mode);
    let mut c = server.program("c.exe");
    assert!(status(&c.state()).ascii_mode, "a new program starts in the common mode");
    b.key(SHIFT_L, 0);
    b.key(SHIFT_L, RELEASE);
    assert!(!status(&a.state()).ascii_mode && !status(&c.state()).ascii_mode);
    // without a session it means everybody
    connect(&site.place.pipe).send(Request::TrayCommand(40013));
    assert!(status(&a.state()).ascii_mode && status(&b.state()).ascii_mode && status(&c.state()).ascii_mode);

    let site = Site::new("not-global");
    let server = site.start();
    let mut a = server.program("a.exe");
    let mut b = server.program("b.exe");
    a.key(SHIFT_L, 0);
    a.key(SHIFT_L, RELEASE);
    assert!(status(&a.state()).ascii_mode && !status(&b.state()).ascii_mode);
}

#[test]
fn dark_mode_changes_the_look_of_everybody() {
    let dark = "color_scheme: light\n  color_scheme_dark: night";
    let site = site_with("dark", "color_scheme: light", dark);
    let server = site.start();
    let (mut t, welcome) = server.program_and_welcome("notepad.exe");
    assert_eq!(welcome.style.unwrap().back_color as u32, 0xffffffff);
    server.with(|s| s.update_color_theme(true));
    let style = t.state().style.expect("the dark look");
    assert_eq!((style.back_color as u32, style.text_color as u32), (0xff202020, 0xfff0f0f0));
    assert!(t.state().style.is_none());
    let (_u, welcome) = server.program_and_welcome("other.exe");
    assert_eq!(welcome.style.unwrap().back_color as u32, 0xff202020);
    // nobody has the focus: tips keep their colors all the same
    t.send(Request::FocusOut);
    server.with(|s| s.update_color_theme(false));
    server.seen();
    t.send(Request::SetOption { name: "ascii_mode".into(), value: true });
    let tip = only_tip(server.seen());
    assert_eq!(tip.style.back_color as u32, 0xffffffff);
}
