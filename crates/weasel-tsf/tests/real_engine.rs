// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The official engine (librime 1.19.0, oracle/) behind the pipe: does it understand the keys
//! this text service sends, and does the document end up right? Uses only the public schema
//! data and an empty user folder of its own.
mod host;
#[path = "../../../tools/oracle/src/api.rs"]
mod api;
use api::{Engine, cstr, init};
use host::engine::AnyEngine;
use host::*;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use weasel_ipc::server::ConnId;
use weasel_ipc::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::TextServices::*;

struct Rime {
    engine: Engine,
    sessions: HashMap<u32, usize>,
    next: u32,
    inline: Arc<AtomicBool>,
    log: Arc<Mutex<Vec<(KeyEvent, bool)>>>,
}
unsafe impl Send for Rime {} // moves to the server's thread before it is used

/// Byte offset in UTF-8 to offset in UTF-16.
fn units(s: &str, bytes: i32) -> i32 {
    s.get(..bytes.max(0) as usize).unwrap_or(s).encode_utf16().count() as i32
}

impl Rime {
    /// Port of `_Respond`, as far as the text service looks at the answer.
    fn answer(&self, id: u32, handled: bool) -> Response {
        let (api, Some(&sid)) = (self.engine.api, self.sessions.get(&id)) else { return Response::default() };
        let mut r = Response { result: handled as u32, inline_preedit: self.inline.load(Relaxed), ..Default::default() };
        let mut c: api::Commit = init();
        if (api.get_commit)(sid, &mut c) != 0 {
            r.commit = Some(w(&cstr(c.text)));
            (api.free_commit)(&mut c);
        }
        let mut s: api::Status = init();
        if (api.get_status)(sid, &mut s) != 0 {
            r.status = Some(Status {
                schema_id: w(&cstr(s.schema_id)),
                ascii_mode: s.is_ascii_mode != 0,
                composing: s.is_composing != 0,
                disabled: s.is_disabled != 0,
                full_shape: s.is_full_shape != 0,
                ..Default::default()
            });
            (api.free_status)(&mut s);
        }
        let mut x: api::Context = init();
        if (api.get_context)(sid, &mut x) != 0 {
            if r.status.as_ref().is_some_and(|s| s.composing) {
                let text = cstr(x.composition.preedit);
                let p = &x.composition;
                let range = TextRange {
                    start: units(&text, p.sel_start),
                    end: units(&text, p.sel_end),
                    cursor: units(&text, p.cursor_pos),
                };
                r.preedit = Some(Text {
                    str: w(&text),
                    attributes: vec![TextAttribute { range, ty: TextAttributeType::Highlighted }],
                });
            }
            let m = &x.menu;
            if m.num_candidates > 0 {
                let all: Vec<String> =
                    (0..m.num_candidates as usize).map(|i| cstr(unsafe { (*m.candidates.add(i)).text })).collect();
                r.cinfo = Some(CandidateInfo {
                    current_page: m.page_no,
                    is_last_page: m.is_last_page != 0,
                    highlighted: m.highlighted_candidate_index,
                    candies: all.iter().map(|t| Text::new(w(t))).collect(),
                    comments: vec![Text::default(); all.len()],
                    labels: (1..=all.len()).map(|i| Text::new(w(&(i % 10).to_string()))).collect(),
                    ..Default::default()
                });
            }
            (api.free_context)(&mut x);
        }
        r
    }
}
impl AnyEngine for Rime {
    fn message(&mut self, _: ConnId, m: Message) -> Response {
        let api = self.engine.api;
        let sid = self.sessions.get(&m.session).copied();
        match (m.request, sid) {
            (Request::StartSession { .. }, _) => {
                self.next += 1;
                self.sessions.insert(self.next, (api.create_session)());
                Response { result: self.next, ..self.answer(self.next, false) }
            }
            (Request::Echo, Some(_)) => Response { result: m.session, ..Default::default() },
            (Request::ProcessKeyEvent(k) | Request::ProcessKeyEventAfter { key: k, .. }, Some(sid)) => {
                let handled = (api.process_key)(sid, k.keycode as i32, expand_modifiers(k.mask) as i32) != 0;
                self.log.lock().unwrap().push((k, handled));
                self.answer(m.session, handled)
            }
            (Request::ClearComposition, Some(sid)) => {
                (api.clear_composition)(sid);
                Response::default()
            }
            (Request::EndSession, Some(sid)) => {
                (api.destroy_session)(sid);
                self.sessions.remove(&m.session);
                Response::default()
            }
            _ => Response::default(),
        }
    }
    fn gone(&mut self, _: ConnId) {}
    fn forget(&mut self) {
        self.sessions.clear();
    }
}

fn load() -> Option<Engine> {
    let root = project();
    let dll = root.join("oracle/librime-1.19.0-x64/dist/lib/rime.dll");
    if !cfg!(target_pointer_width = "64") || !dll.exists() {
        println!("SKIPPED: needs a 64-bit test program and {}", dll.display());
        return None;
    }
    let user = scratch().join("rime-user");
    std::fs::create_dir_all(&user).unwrap();
    std::fs::write(user.join("default.custom.yaml"), "patch:\n  schema_list:\n    - schema: luna_pinyin_simp\n").unwrap();
    let abs = |p: PathBuf| std::path::absolute(p).unwrap();
    let engine = Engine::load(&abs(dll), &abs(root.join("testdata/shared19")), &abs(user.clone()), &abs(user));
    (engine.api.initialize)(std::ptr::null_mut());
    if (engine.api.start_maintenance)(0) != 0 {
        (engine.api.join_maintenance_thread)();
    }
    Some(engine)
}

#[test]
fn typing_with_the_official_engine() {
    let Some(engine) = load() else { return };
    println!("librime {}", engine.version());
    let inline = Arc::new(AtomicBool::new(false));
    let log = Arc::new(Mutex::new(vec![]));
    let rime = Rime { engine, sessions: HashMap::new(), next: 0, inline: inline.clone(), log: log.clone() };
    let h = Host::with(|s| s.other_engine = Some(Box::new(rime)));
    let mode = |h: &Host| unsafe {
        let m: ITfCompartmentMgr = windows::core::Interface::cast(&h.tm).unwrap();
        let v = m.GetCompartment(&GUID_COMPARTMENT_KEYBOARD_INPUTMODE_CONVERSION).unwrap().GetValue().unwrap();
        v.Anonymous.Anonymous.Anonymous.lVal as u32 & TF_CONVERSIONMODE_NATIVE != 0
    };
    let tap = |h: &Host, scan: isize| {
        h.hold(&[VK_SHIFT]);
        assert!(!h.send(VK_SHIFT, DOWN | scan << 16));
        h.hold(&[]);
        assert!(!h.send(VK_SHIFT, UP | scan << 16));
    };
    for show_inline in [false, true] {
        if h.cannot_show(show_inline) {
            continue;
        }
        inline.store(show_inline, Relaxed);
        h.doc().text.borrow_mut().clear();
        h.doc().sel.set((0, 0));

        // a word, chosen with space
        h.keys("nihao");
        assert_eq!(h.window.candidates()[0], "你好");
        assert_eq!(h.text(), if show_inline { h.window.preedit() } else { String::new() });
        assert!(h.press(VK_SPACE));
        assert_eq!(h.text(), "你好");
        h.assert_idle();
        // nothing composed: space and Backspace are the application's
        assert!(!h.press(VK_SPACE));
        assert_eq!(h.text(), "你好 ");
        assert!(!h.press(VK_BACK) && !h.press(VK_BACK));
        assert_eq!(h.text(), "你");

        // Backspace while composing
        h.keys("ha");
        assert!(h.press(VK_BACK));
        assert_eq!(h.window.preedit(), "h");
        assert!(h.press(VK_BACK));
        assert_eq!(h.text(), "你");
        h.assert_idle();
        assert!(!h.press(VK_BACK));
        assert_eq!(h.text(), "");

        // Enter gives the letters, Escape gives nothing
        h.keys("hao");
        assert!(h.press(VK_RETURN));
        assert_eq!(h.text(), "hao");
        h.keys("hao");
        assert!(h.press(VK_ESCAPE));
        assert_eq!(h.text(), "hao");
        h.assert_idle();
        for vk in [VK_RETURN, VK_ESCAPE, VK_UP, VK_DOWN, VK_PRIOR, VK_NEXT, VK_TAB, VK_DELETE, VK_F5] {
            assert!(!h.send(vk, DOWN), "{vk:?} is the application's");
            assert!(!h.send(vk, UP), "{vk:?}");
        }
        // F4 is the engine's own: the menu of schemas
        assert!(h.press(VK_F4) && h.window.shown.get());
        assert!(h.press(VK_ESCAPE));
        h.assert_idle();

        // digits, arrows, pages
        h.doc().text.borrow_mut().clear();
        h.doc().sel.set((0, 0));
        h.keys("hao");
        let page = h.window.candidates();
        h.press(VIRTUAL_KEY(b'2' as u16));
        assert_eq!(h.text(), page[1]);
        h.keys("hao");
        let page = h.window.candidates();
        assert!(h.press(VK_DOWN) && h.press(VK_DOWN) && h.press(VK_UP));
        assert_eq!(h.window.context.borrow().cinfo.highlighted, 1);
        assert!(h.press(VK_NEXT));
        assert_ne!(h.window.candidates(), page, "the next page");
        assert!(h.press(VK_PRIOR));
        assert_eq!(h.window.candidates(), page);
        h.press(VK_ESCAPE);
        h.assert_idle();

        // punctuation without a word
        h.doc().text.borrow_mut().clear();
        h.doc().sel.set((0, 0));
        assert!(h.press(VK_OEM_COMMA));
        assert_eq!(h.text(), "，");
        h.assert_idle();

        // Shift alone switches to ASCII and back, with either key
        for scan in [0x2a, 0x36] {
            assert!(mode(&h));
            tap(&h, scan);
            assert!(!mode(&h), "scan code {scan:x}");
            h.doc().text.borrow_mut().clear();
            h.doc().sel.set((0, 0));
            h.keys("ni hao");
            assert_eq!(h.text(), "ni hao");
            tap(&h, scan);
            assert!(mode(&h));
        }
        // Shift with a letter is no tap
        h.hold(&[VK_SHIFT]);
        h.send(VK_SHIFT, DOWN | 0x2a << 16);
        h.send(VIRTUAL_KEY(b'A' as u16), DOWN);
        h.send(VIRTUAL_KEY(b'A' as u16), UP);
        h.hold(&[]);
        h.send(VK_SHIFT, UP | 0x2a << 16);
        assert!(mode(&h), "still Chinese");
        h.press(VK_ESCAPE);

        // Ctrl and Alt combinations pass
        for modifier in [VK_CONTROL, VK_MENU] {
            h.hold(&[modifier]);
            for c in *b"ACVZ" {
                assert!(!h.send(VIRTUAL_KEY(c as u16), DOWN), "{modifier:?}+{}", c as char);
                assert!(!h.send(VIRTUAL_KEY(c as u16), UP));
            }
            h.hold(&[]);
        }
        h.keys("nihao ");
        assert!(h.text().ends_with("你好"));
        h.assert_idle();
    }
    // every way of passing keys gives the same text
    for habit in [Habit::Normal, Habit::NoTest, Habit::TestTwice, Habit::Always] {
        h.habit.set(habit);
        h.doc().text.borrow_mut().clear();
        h.doc().sel.set((0, 0));
        h.keys("nihao");
        assert!(h.press(VK_SPACE), "{habit:?}");
        assert!(!h.press(VK_SPACE), "{habit:?}");
        tap(&h, 0x2a);
        h.keys("ab");
        tap(&h, 0x2a);
        h.keys("nihao ");
        assert_eq!(h.text(), "你好 ab你好", "{habit:?}");
        h.assert_idle();
    }
    println!("{} key events went through the official engine", log.lock().unwrap().len());
}
