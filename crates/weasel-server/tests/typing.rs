// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! What the text service gets to see: the real engine behind the real pipe.
mod common;
use common::*;
use std::io::{Read, Write};
use std::time::Duration;
use weasel_ipc::*;

#[test]
fn letters_compose_and_space_commits() {
    let site = Site::new("letters");
    let server = site.start();
    let (mut t, welcome) = server.program_and_welcome("Notepad.exe");
    assert_ne!(welcome.result, 0);
    let style = welcome.style.as_ref().expect("the look comes with the welcome");
    assert_eq!((from_w(&style.font_face), style.font_point), ("Microsoft YaHei".to_string(), 14));
    assert_eq!(style.back_color as u32, 0xffffffff);
    assert_eq!(schema(&welcome), "tiny");
    assert!(!status(&welcome).composing && !status(&welcome).ascii_mode && !status(&welcome).disabled);

    let r = t.press('n' as u32);
    assert_eq!(r.result, 1);
    assert!(r.style.is_none(), "only once");
    assert_eq!(preedit(&r).as_deref(), Some("n\u{2038}"), "the caret is drawn into the text, not by the program");
    assert_eq!(candidates(&r), ["你", "你好", "拟好"]);
    assert_eq!(comments(&r), ["", "~h", "~h"]);

    let r = t.press('h' as u32);
    assert_eq!(candidates(&r), ["你好", "拟好"]);
    assert_eq!(labels(&r), ["1", "2"]);
    let info = r.cinfo.as_ref().unwrap();
    assert_eq!((info.highlighted, info.current_page, info.is_last_page), (0, 0, true));
    assert!(status(&r).composing && r.commit.is_none() && !r.inline_preedit);
    let text = r.preedit.as_ref().unwrap();
    assert_eq!(from_w(&text.str), "nh\u{2038}");
    assert_eq!(text.attributes.len(), 1);
    assert_eq!(text.attributes[0].ty, TextAttributeType::Highlighted);
    assert_eq!(text.attributes[0].range, TextRange { start: 0, end: 2, cursor: 2 });

    let r = t.press(' ' as u32);
    assert_eq!((r.result, commit(&r).as_deref()), (1, Some("你好")));
    assert!(!status(&r).composing && r.preedit.is_none() && r.cinfo.is_none());
    assert!(t.state().commit.is_none(), "text is handed over once");
}

#[test]
fn unhandled_keys_belong_to_the_program() {
    let site = Site::new("unhandled");
    let server = site.start();
    let mut t = server.program("notepad.exe");
    for key in [BACKSPACE, ' ' as u32, RETURN, ESCAPE, DOWN, '1' as u32] {
        let r = t.press(key);
        assert_eq!(r.result, 0, "{key:x} with nothing composed");
        assert!(r.commit.is_none() && r.preedit.is_none());
        assert!(r.status.is_some(), "a living session always says how it is");
    }
    t.keys("nh");
    let r = t.press(BACKSPACE);
    assert_eq!((r.result, preedit(&r).as_deref()), (1, Some("n\u{2038}")));
    let r = t.press(BACKSPACE);
    assert_eq!((r.result, preedit(&r)), (1, None));
    assert_eq!(t.press(BACKSPACE).result, 0, "the next one deletes in the document");
    t.keys("nh");
    let r = t.press(ESCAPE);
    assert!(r.result == 1 && r.commit.is_none() && !status(&r).composing);
    assert_eq!(commit(&t.keys(",")).as_deref(), Some("，"));
}

#[test]
fn choosing_and_paging() {
    let site = Site::new("paging");
    let server = site.start();
    let mut t = server.program("notepad.exe");
    let r = t.keys("a");
    assert_eq!(candidates(&r), ["啊", "阿", "呵", "吖", "锕"]);
    assert!(!r.cinfo.unwrap().is_last_page);
    let r = t.press(PAGE_DOWN);
    assert_eq!(candidates(&r), ["嗄", "腌"]);
    let info = r.cinfo.unwrap();
    assert_eq!((info.current_page, info.is_last_page, info.highlighted), (1, true, 0));
    // the same with the mouse
    let r = t.send(Request::ChangePage { backward: true });
    assert_eq!(candidates(&r).len(), 5);
    let r = t.send(Request::HighlightCandidateOnCurrentPage(3));
    assert_eq!(r.cinfo.unwrap().highlighted, 3);
    let r = t.send(Request::SelectCandidateOnCurrentPage(2));
    assert_eq!(commit(&r).as_deref(), Some("呵"), "a click is answered with its result");
    assert!(!status(&r).composing);
    assert_eq!(t.send(Request::SelectCandidateOnCurrentPage(2)).commit, None, "nothing to choose from");
    t.keys("a");
    assert_eq!(commit(&t.keys("2")).as_deref(), Some("阿"));
    // outside of the basic plane: two units
    let r = t.keys("x");
    assert_eq!(r.cinfo.unwrap().candies[0].str.len(), 2);
    assert_eq!(commit(&t.keys(" ")).as_deref(), Some("𠀀"));
}

#[test]
fn composition_is_committed_or_dropped_on_request() {
    let site = Site::new("commit");
    let server = site.start();
    let mut t = server.program("notepad.exe");
    t.keys("nh");
    let r = t.send(Request::CommitComposition);
    assert!(r.commit.is_none(), "as in the original the text comes with the next answer");
    assert!(!status(&r).composing);
    assert_eq!(commit(&t.state()).as_deref(), Some("你好"));
    t.keys("nh");
    let r = t.send(Request::ClearComposition);
    assert!(!status(&r).composing);
    let r = t.state();
    assert!(r.commit.is_none() && r.preedit.is_none());
}

#[test]
fn options_for_certain_programs() {
    let site = Site::new("apps");
    let server = site.start();
    let (mut cmd, welcome) = server.program_and_welcome("cmd.exe");
    assert!(status(&welcome).ascii_mode);
    assert_eq!(cmd.keys("nh").result, 0, "plain letters go to the program");

    let mut vim = server.program("gvim.exe");
    assert_eq!(vim.keys("nh").result, 1);
    assert!(!status(&vim.press(ESCAPE)).ascii_mode, "the first Escape only ends the composition");
    let r = vim.press(ESCAPE);
    assert!(r.result == 0 && status(&r).ascii_mode, "the second one goes to the editor and back to ASCII");
    let mut vim = server.program("GVIM.EXE");
    let r = vim.key('c' as u32, CONTROL);
    assert!(r.result == 0 && status(&r).ascii_mode, "Ctrl+C does the same");
    let mut other = server.program("notepad.exe");
    assert!(!status(&other.press(ESCAPE)).ascii_mode);

    let (mut inline, welcome) = server.program_and_welcome("inline.exe");
    assert!(welcome.inline_preedit && welcome.style.unwrap().inline_preedit);
    let r = inline.keys("nh");
    assert!(r.inline_preedit);
    assert_eq!(preedit(&r).as_deref(), Some("nh"), "the program draws the caret");
}

#[test]
fn programs_do_not_disturb_each_other() {
    let site = Site::new("isolation");
    let server = site.start();
    let mut a = server.program("a.exe");
    let mut b = server.program("b.exe");
    a.keys("nh");
    b.keys("a");
    assert_eq!(preedit(&a.state()).as_deref(), Some("nh\u{2038}"));
    assert!(a.0.echo() && b.0.echo());
    // a third connection claims to be the first program
    let mut thief = std::fs::OpenOptions::new().read(true).write(true).open(&site.place.pipe).unwrap();
    let mut w = codec::Writer::default();
    let space = KeyEvent { keycode: ' ' as u32, mask: 0 };
    for request in
        [Request::ProcessKeyEvent(space), Request::ClearComposition, Request::CommitComposition, Request::EndSession]
    {
        Message { session: a.0.session(), request }.encode(&mut w);
        thief.write_all(&w.buf).unwrap();
        let mut answer = [0; 4096];
        let n = thief.read(&mut answer).unwrap();
        assert_eq!(Response::decode(&answer[..n]), Some(Response::default()));
    }
    assert_eq!(preedit(&a.state()).as_deref(), Some("nh\u{2038}"));
    drop(b);
    assert_eq!(commit(&a.keys(" ")).as_deref(), Some("你好"));
}

#[test]
fn the_schema_menu_switches_schema_and_look() {
    let site = Site::with("menu", &WEASEL.replace("time: 1200", "time: 40"));
    let server = site.start();
    let mut t = server.program("notepad.exe");
    let r = t.press(F4);
    assert_eq!((r.result, schema(&r).as_str()), (1, ".default"));
    assert!(status(&r).composing);
    assert!(preedit(&r).unwrap().contains("〔方案〕"), "{:?}", preedit(&r));
    assert_eq!(candidates(&r)[0], "小表", "the present schema comes first, then its options");
    let names = candidates(&t.press(PAGE_DOWN));
    let at = names.iter().position(|n| n == "另一個").unwrap_or_else(|| panic!("{names:?}"));
    // Nobody has decided between the two scripts yet, so the menu has taken the first one.
    assert_eq!(server.tips(), ["简体"]);
    std::thread::sleep(Duration::from_millis(60)); // a tip on show would not be replaced
    let digit = '1' as u32 + at as u32;
    let r = t.key(digit, 0);
    assert_eq!(schema(&r), "other");
    // one answer later, as in the original: here with the release of the key
    let style = t.key(digit, RELEASE).style.expect("the look of the other schema");
    assert_eq!((style.layout_type, style.back_color as u32), (LayoutType::Horizontal, 0xff202020));
    assert_eq!(style.font_point, 14, "the rest comes from weasel.yaml");
    assert!(t.state().style.is_none());

    assert_eq!(server.tips(), ["另一個"], "the switch is announced");
}

#[test]
fn options_from_outside() {
    let site = Site::new("options");
    let server = site.start();
    let mut t = server.program("notepad.exe");
    let r = t.send(Request::TrayCommand(40013));
    assert!(status(&r).ascii_mode, "the language bar button");
    assert!(status(&t.state()).ascii_mode);
    t.send(Request::TrayCommand(40014));
    assert!(!status(&t.state()).ascii_mode);
    let r = t.send(Request::SetOption { name: "full_shape".into(), value: true });
    assert!(status(&r).full_shape);
    // the command line has no session of its own: it means whoever typed last
    let mut tool = connect(&site.place.pipe);
    assert!(tool.send(Request::TrayCommand(40013)).is_some());
    assert!(status(&t.state()).ascii_mode);
    server.seen();
    t.send(Request::TrayCommand(40002));
    assert_eq!(server.seen(), [Seen::Command(40002)], "deploying is not the engine's business");
}
