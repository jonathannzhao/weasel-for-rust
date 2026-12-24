// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The same typing in Microsoft's RichEdit control, whose text store, layout and composition
//! handling are not ours. The window exists but is never shown, activated or focused.
mod host;
use host::*;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::LoadLibraryW;
use windows::Win32::UI::Controls::RichEdit::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::TextServices::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

const EM_SETEDITSTYLE: u32 = WM_USER + 204;
const EM_SETSEL: u32 = 0xb1;

struct RichEdit<'a> {
    host: &'a Host,
    hwnd: HWND,
    manager: ITfDocumentMgr,
}

impl<'a> RichEdit<'a> {
    fn new(host: &'a Host) -> RichEdit<'a> {
        RichEdit::with(host, ES_MULTILINE)
    }
    fn with(host: &'a Host, style: i32) -> RichEdit<'a> {
        unsafe {
            LoadLibraryW(w!("msftedit.dll")).unwrap();
            let style = WS_POPUP | WINDOW_STYLE(style as u32); // not WS_VISIBLE
            let hwnd =
                CreateWindowExW(WS_EX_NOACTIVATE, w!("RICHEDIT50W"), None, style, -20000, -20000, 600, 300, None, None, None, None)
                    .unwrap();
            SendMessageW(hwnd, EM_SETEDITSTYLE, Some(WPARAM(SES_USECTF as usize)), Some(LPARAM(SES_USECTF as isize)));
            let before = host.tm.GetFocus().ok();
            // Tell the control, and only the control, that it has the focus.
            SendMessageW(hwnd, WM_SETFOCUS, None, None);
            let manager = host.tm.GetFocus().expect("the control must have opened a document");
            assert!(Some(&manager) != before.as_ref(), "a document of its own");
            let sink: ITfThreadMgrEventSink = host.service.cast().unwrap();
            sink.OnSetFocus(&manager, before.as_ref()).unwrap();
            assert!(!IsWindowVisible(hwnd).as_bool());
            RichEdit { host, hwnd, manager }
        }
    }
    fn text(&self) -> String {
        unsafe {
            let n = SendMessageW(self.hwnd, WM_GETTEXTLENGTH, None, None).0 as usize;
            let mut buf = vec![0u16; n + 1];
            let n = SendMessageW(self.hwnd, WM_GETTEXT, Some(WPARAM(buf.len())), Some(LPARAM(buf.as_mut_ptr() as isize))).0;
            String::from_utf16_lossy(&buf[..n as usize]).replace("\r\n", "\n").replace('\r', "\n")
        }
    }
    /// What Windows does with a key: ask the text service, else hand it to the window.
    fn press(&self, vk: VIRTUAL_KEY) -> bool {
        unsafe {
            let context = self.manager.GetTop().unwrap();
            let scan = MapVirtualKeyW(vk.0 as u32, MAPVK_VK_TO_VSC) as isize;
            let (w, down, up) = (WPARAM(vk.0 as usize), LPARAM(1 | scan << 16), LPARAM(UP | scan << 16));
            let k = &self.host.keys;
            let eaten = k.OnTestKeyDown(&context, w, down).unwrap().as_bool() && k.OnKeyDown(&context, w, down).unwrap().as_bool();
            if !eaten {
                SendMessageW(self.hwnd, WM_KEYDOWN, Some(w), Some(down));
                let c = MapVirtualKeyW(vk.0 as u32, MAPVK_VK_TO_CHAR);
                if c != 0 {
                    let c = (c as u8).to_ascii_lowercase() as usize;
                    SendMessageW(self.hwnd, WM_CHAR, Some(WPARAM(c)), Some(down));
                }
            }
            if k.OnTestKeyUp(&context, w, up).unwrap().as_bool() {
                let _ = k.OnKeyUp(&context, w, up).unwrap();
            } else if !eaten {
                SendMessageW(self.hwnd, WM_KEYUP, Some(w), Some(up));
            }
            pump();
            eaten
        }
    }
    fn keys(&self, s: &str) {
        for c in s.chars() {
            self.press(if c == ',' { VK_OEM_COMMA } else { VIRTUAL_KEY(c.to_ascii_uppercase() as u16) });
        }
    }
    fn is_composing(&self) -> bool {
        unsafe {
            let c: ITfContextComposition = self.manager.GetTop().unwrap().cast().unwrap();
            let mut one = [None];
            let mut n = 0;
            let _ = c.EnumCompositions().unwrap().Next(&mut one, &mut n);
            n == 1
        }
    }
}
impl Drop for RichEdit<'_> {
    fn drop(&mut self) {
        unsafe {
            SendMessageW(self.hwnd, WM_KILLFOCUS, None, None);
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

fn both(test: impl Fn(&RichEdit, bool)) {
    for inline in [false, true] {
        let host = Host::with(|s| s.shared.inline_preedit.store(inline, Relaxed));
        let edit = RichEdit::new(&host);
        test(&edit, inline);
        drop(edit);
    }
}

#[test]
#[ignore = "needs RichEdit with text services, see on_windows.cmd"]
fn letters_space_backspace_enter_digits() {
    both(|e, inline| {
        e.keys("nihao");
        assert!(e.is_composing());
        assert_eq!(e.text(), if inline { "nihao" } else { "" });
        assert!(e.host.window.shown.get(), "the candidates are visible");
        assert_eq!(e.host.window.candidates()[0], "你好");
        assert!(e.press(VK_SPACE), "space commits");
        assert_eq!(e.text(), "你好");
        assert!(!e.is_composing() && !e.host.window.shown.get());
        assert!(!e.press(VK_SPACE), "and is a space again afterwards");
        assert_eq!(e.text(), "你好 ");
        assert!(!e.press(VK_BACK));
        assert_eq!(e.text(), "你好", "Backspace deletes in the control");
        assert!(!e.press(VK_BACK));
        assert_eq!(e.text(), "你");
        e.keys("ni");
        assert!(e.press(VK_BACK), "but edits the letters while composing");
        assert_eq!(e.host.window.preedit(), "n");
        assert!(e.press(VK_BACK));
        assert_eq!(e.text(), "你");
        assert!(!e.is_composing());
        e.keys("ab");
        assert!(e.press(VK_RETURN));
        assert_eq!(e.text(), "你ab");
        assert!(!e.press(VK_RETURN));
        e.keys("ni2,");
        assert_eq!(e.text(), format!("你ab\n{}，", engine::candidate("ni", 0, 1)));
        e.keys("ni");
        assert!(e.press(VK_ESCAPE));
        assert_eq!(e.text(), format!("你ab\n{}，", engine::candidate("ni", 0, 1)));
        assert!(!e.is_composing() && !e.host.window.shown.get());
    });
}

#[test]
#[ignore = "needs RichEdit with text services, see on_windows.cmd"]
fn the_server_learns_the_text_before_the_caret() {
    both(|e, _| {
        e.keys("nihao hao ");
        e.press(VK_RETURN);
        e.keys("hao ");
        unsafe { SendMessageW(e.hwnd, EM_SETSEL, Some(WPARAM(1)), Some(LPARAM(2))) };
        e.keys("ni");
        let mut texts = e.host.server.shared.texts();
        texts.retain(|t| !t.1.is_empty());
        println!("RichEdit has told {texts:?}");
        let line = |i: usize| texts[i].1.trim_end_matches(['\r', '\n']);
        assert_eq!([line(0), line(1), line(2)], ["你好", "你好好", "你"]);
        assert_ne!(line(1), texts[1].1, "the end of the line is part of the text");
        e.press(VK_ESCAPE);
    });
}

#[test]
#[ignore = "needs RichEdit with text services, see on_windows.cmd"]
fn a_password_box_tells_nothing() {
    let host = Host::new();
    let e = RichEdit::with(&host, ES_PASSWORD);
    for c in "geheim".encode_utf16() {
        unsafe { SendMessageW(e.hwnd, WM_CHAR, Some(WPARAM(c as usize)), None) };
    }
    assert_eq!(e.text(), "geheim");
    e.keys("hao");
    let asked = host.server.shared.requests().len();
    let told: Vec<usize> = host.server.shared.texts().iter().map(|t| t.1.chars().count()).collect();
    println!("a password box: {asked} requests to the server, lengths of the texts told: {told:?}");
    assert!(told.iter().all(|n| *n == 0), "the server has learned something about the password");
}

/// Not a pass/fail check: prints what reading adds to the first key of a word.
#[test]
#[ignore = "needs RichEdit with text services, see on_windows.cmd"]
fn what_reading_costs() {
    let host = Host::new();
    let e = RichEdit::new(&host);
    e.keys("nihao hao ");
    let context = unsafe { e.manager.GetTop() }.unwrap();
    println!("RichEdit has the static flags {:#x}", unsafe { context.GetStatus() }.unwrap().dwStaticFlags);
    let first_keys = |texts: usize| {
        let mut times = vec![];
        for _ in 0..300 {
            host.server.shared.clear();
            let (k, w, down, up) = (&host.keys, WPARAM(b'H' as usize), LPARAM(DOWN), LPARAM(UP));
            let begin = Instant::now();
            let wanted = unsafe { k.OnTestKeyDown(&context, w, down) }.unwrap().as_bool();
            let t = begin.elapsed();
            assert!(wanted && unsafe { k.OnKeyDown(&context, w, down) }.unwrap().as_bool());
            let _ = unsafe { k.OnTestKeyUp(&context, w, up) };
            if host.server.shared.texts().len() == texts {
                times.push(t);
            }
            e.press(VK_ESCAPE);
        }
        (typical(&mut times), times.len())
    };
    let ((with, with99), n) = first_keys(1);
    // nobody can be quick enough for this, so that the control is left alone after the first word
    host.env.patience.set(Some(Duration::ZERO));
    let ((without, without99), m) = first_keys(0);
    println!(
        "RichEdit, first key of a word: with the text {with:.1} us (p99 {with99:.1}, n {n}), without {without:.1} us \
         (p99 {without99:.1}, n {m}); the text costs {:.1} us",
        with - without
    );
}

#[test]
#[ignore = "needs RichEdit with text services, see on_windows.cmd"]
fn the_candidates_follow_the_caret() {
    both(|e, _| {
        e.keys("n");
        pump_for(50);
        let first = e.host.window.updated_at.get().expect("RichEdit tells a position");
        assert!(first.bottom > first.top, "{first:?}");
        // the position is the start of the word and does not move while it grows
        e.keys("ihao");
        assert_eq!(e.host.window.updated_at.get().unwrap().left, first.left);
        e.keys(" ");
        e.keys("n");
        pump_for(50);
        assert!(e.host.window.updated_at.get().unwrap().left > first.left, "two characters further right");
        e.press(VK_ESCAPE);
    });
}

#[test]
#[ignore = "needs RichEdit with text services, see on_windows.cmd"]
fn a_commit_and_a_new_word_at_once() {
    both(|e, inline| {
        e.host.server.shared.auto_commit.store(true, Relaxed);
        e.keys("abcde");
        let first = engine::candidate("abcd", 0, 0);
        assert_eq!(e.text(), if inline { format!("{first}e") } else { first.clone() });
        assert!(e.is_composing());
        e.keys(" ");
        assert_eq!(e.text(), format!("{first}{}", engine::candidate("e", 0, 0)));
    });
}

#[test]
#[ignore = "needs RichEdit with text services, see on_windows.cmd"]
fn typing_over_a_selection_and_after_an_interruption() {
    both(|e, inline| {
        for c in "old text".encode_utf16() {
            unsafe { SendMessageW(e.hwnd, WM_CHAR, Some(WPARAM(c as usize)), None) };
        }
        unsafe { SendMessageW(e.hwnd, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(3))) };
        e.keys("nihao ");
        assert_eq!(e.text(), "你好 text");
        e.keys("ni");
        // What a click does: the control ends the composition, then moves the caret. (The click
        // itself would make the control take the focus. Moving the caret by message alone is
        // something RichEdit does not even tell the framework about.)
        unsafe {
            let services: ITfContextOwnerCompositionServices = e.manager.GetTop().unwrap().cast().unwrap();
            services.TerminateComposition(None).unwrap();
            SendMessageW(e.hwnd, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(0)));
        }
        pump();
        assert!(!e.is_composing());
        e.keys("hao ");
        assert_eq!(e.text(), if inline { "你好你好ni text" } else { "你好你好 text" });
        assert!(!e.is_composing() && !e.host.window.shown.get());
    });
}

#[test]
#[ignore = "needs RichEdit with text services, see on_windows.cmd"]
fn the_server_dies_while_typing() {
    for inline in [false, true] {
        let mut host = Host::with(|s| s.shared.inline_preedit.store(inline, Relaxed));
        let (hwnd, manager) = {
            let e = RichEdit::new(&host);
            e.keys("ni");
            let parts = (e.hwnd, e.manager.clone());
            std::mem::forget(e); // keep the window while the server is replaced
            parts
        };
        host.server.kill();
        let e = RichEdit { host: &host, hwnd, manager: manager.clone() };
        e.keys("a b");
        assert!(!e.press(VK_BACK));
        assert_eq!(e.text(), "a ", "a plain keyboard");
        assert!(!e.is_composing());
        std::mem::forget(e);
        host.server.start();
        let e = RichEdit { host: &host, hwnd, manager };
        e.keys("nihao ");
        assert_eq!(e.text(), "a 你好");
    }
}
