// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Typing, key by key, in a real document of the real text services framework.
mod host;
use host::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;

/// Every test runs with the preedit shown in the candidate window (the default) and inline.
fn both(test: impl Fn(&Host, bool)) {
    for inline in [false, true] {
        let host = Host::with(|s| s.shared.inline_preedit.store(inline, std::sync::atomic::Ordering::Relaxed));
        if !host.cannot_show(inline) {
            test(&host, inline);
        }
    }
}

#[test]
fn letters_compose_and_space_commits() {
    both(|h, inline| {
        h.keys("niha");
        assert!(h.press(VIRTUAL_KEY(b'O' as u16)), "letters belong to the engine");
        assert_eq!(h.text(), if inline { "nihao" } else { "" });
        assert_eq!(h.window.preedit(), "nihao");
        assert_eq!(h.window.candidates()[0], "你好");
        assert!(h.window.shown.get());
        assert!(h.has_compositions(1));
        assert!(h.press(VK_SPACE), "space commits, the application must not see it");
        assert_eq!(h.text(), "你好");
        assert_eq!(h.doc().sel.get(), (2, 2), "the caret goes after the committed text");
        h.assert_idle();
        // now nothing is composed: space is the application's
        assert!(!h.press(VK_SPACE));
        assert_eq!(h.text(), "你好 ");
        h.keys("hao ");
        assert_eq!(h.text(), "你好 好");
        h.assert_idle();
    });
}

use host::engine::candidate;
use std::sync::atomic::Ordering::Relaxed;
use weasel_ipc::{Request, UIStyle};
use weasel_tsf::ui::UiEvent;
use windows::Win32::Foundation::*;
use windows::Win32::System::Variant::*;
use windows::Win32::UI::TextServices::*;
use windows::core::*;

const A: VIRTUAL_KEY = VIRTUAL_KEY(b'A' as u16);
const N: VIRTUAL_KEY = VIRTUAL_KEY(b'N' as u16);

fn set_value(of: &impl Interface, which: &GUID, client: u32, v: i32) {
    unsafe {
        let m: ITfCompartmentMgr = of.cast().unwrap();
        m.GetCompartment(which).unwrap().SetValue(client, &VARIANT::from(v)).unwrap();
    }
}
fn get_value(of: &impl Interface, which: &GUID) -> Option<i32> {
    unsafe {
        let m: ITfCompartmentMgr = of.cast().unwrap();
        let v = m.GetCompartment(which).unwrap().GetValue().unwrap();
        (v.vt() == VT_I4).then(|| v.Anonymous.Anonymous.Anonymous.lVal)
    }
}

#[test]
fn backspace_edits_the_composition_then_belongs_to_the_application() {
    both(|h, inline| {
        h.doc().type_text("ab");
        h.keys("ni");
        assert!(h.press(VK_BACK), "while composing, Backspace is the engine's");
        assert_eq!(h.window.preedit(), "n");
        assert_eq!(h.text(), if inline { "abn" } else { "ab" });
        assert!(h.press(VK_BACK));
        assert_eq!(h.text(), "ab", "the document is as before");
        h.assert_idle();
        assert!(!h.press(VK_BACK), "nothing is composed: the application deletes");
        assert_eq!(h.text(), "a");
        assert!(!h.press(VK_BACK));
        assert_eq!(h.text(), "");
    });
}

#[test]
fn enter_digits_arrows_and_escape() {
    both(|h, _| {
        // not composing: all of them are the application's
        for vk in [VK_RETURN, VK_LEFT, VK_RIGHT, VK_UP, VK_DOWN, VK_ESCAPE, VIRTUAL_KEY(b'2' as u16), VK_DELETE, VK_TAB] {
            assert!(!h.press(vk), "{vk:?} must reach the application");
        }
        assert_eq!(h.text(), "\n2");
        // Enter commits what was typed, letter by letter
        h.keys("ab");
        assert!(h.press(VK_RETURN));
        assert_eq!(h.text(), "\n2ab");
        // digits choose
        h.keys("ni3");
        assert_eq!(h.text(), format!("\n2ab{}", candidate("ni", 0, 2)));
        // arrows move the highlight, space takes it
        h.keys("ni");
        assert!(h.press(VK_DOWN) && h.press(VK_DOWN) && h.press(VK_UP));
        assert_eq!(h.window.context.borrow().cinfo.highlighted, 1);
        h.keys(" ");
        assert!(h.text().ends_with(&candidate("ni", 0, 1)));
        // Escape drops the composition without a trace
        let before = h.text();
        h.keys("ni");
        assert!(h.press(VK_ESCAPE));
        assert_eq!(h.text(), before);
        h.assert_idle();
    });
}

#[test]
fn a_shift_tap_switches_to_ascii_and_back() {
    let h = Host::new();
    let tap = |h: &Host| {
        h.hold(&[VK_SHIFT]);
        assert!(!h.send(VK_SHIFT, DOWN | 0x2a << 16), "modifiers always reach the application");
        h.hold(&[]);
        assert!(!h.send(VK_SHIFT, UP | 0x2a << 16));
    };
    tap(&h);
    let mode = |h: &Host| get_value(&h.tm, &GUID_COMPARTMENT_KEYBOARD_INPUTMODE_CONVERSION);
    assert_eq!(mode(&h), Some(0), "the taskbar shows ASCII mode");
    h.keys("hello ");
    assert_eq!(h.text(), "hello ", "in ASCII mode every key is the application's");
    h.assert_idle();
    tap(&h);
    assert_eq!(mode(&h), Some(TF_CONVERSIONMODE_NATIVE as i32));
    h.keys("nihao ");
    assert_eq!(h.text(), "hello 你好");
    // a tap in the middle of a word commits the letters
    h.keys("ni");
    tap(&h);
    assert_eq!(h.text(), "hello 你好ni");
    h.assert_idle();
}

#[test]
fn ascii_keys_do_not_disturb_the_application() {
    let h = Host::readable();
    h.keys("a");
    h.press(VK_ESCAPE);
    h.hold(&[VK_SHIFT]);
    h.send(VK_SHIFT, DOWN);
    h.hold(&[]);
    h.send(VK_SHIFT, UP);
    let (locks, starts) = (h.doc().locks.get(), h.doc().starts.get());
    for _ in 0..10 {
        assert!(!h.send(A, DOWN) && !h.send(A, UP));
    }
    assert_eq!(h.doc().locks.get(), locks, "no edit sessions without need");
    assert_eq!(h.doc().starts.get(), starts);
}

#[test]
fn control_combinations_reach_the_application() {
    both(|h, _| {
        h.hold(&[VK_CONTROL]);
        assert!(!h.send(A, DOWN) && !h.send(A, UP));
        h.hold(&[]);
        let keys = h.server.shared.keys();
        assert!(keys.contains(&(b'a' as u32, 1 << 2)), "the engine sees Ctrl+a: {keys:x?}");
        h.assert_idle();
    });
}

#[test]
fn a_commit_and_a_new_word_in_one_answer() {
    both(|h, inline| {
        h.server.shared.auto_commit.store(true, Relaxed);
        h.keys("abcd");
        assert_eq!(h.window.created.get(), 1);
        h.keys("e");
        let first = candidate("abcd", 0, 0);
        assert_eq!(h.text(), if inline { format!("{first}e") } else { first.clone() });
        assert_eq!(h.window.preedit(), "e");
        assert!(h.window.shown.get());
        assert!(h.has_compositions(1));
        assert_eq!(h.window.created.get(), 1, "the candidate window stays, or it would flicker");
        // the new candidates appear at the new word, not at the old one
        let end = first.encode_utf16().count() as i32;
        assert!(!h.complete || h.window.updated_at.get().unwrap().left == -20000 + end * store::CHAR_WIDTH);
        h.keys(" ");
        assert_eq!(h.text(), format!("{first}{}", candidate("e", 0, 0)));
        h.assert_idle();
    });
}

#[test]
fn punctuation_commits_with_and_without_a_word() {
    both(|h, _| {
        assert!(h.press(VK_OEM_COMMA));
        assert_eq!(h.text(), "，");
        h.keys("nihao,");
        assert_eq!(h.text(), "，你好，");
        h.assert_idle();
    });
}

#[test]
fn odd_ways_of_passing_keys() {
    for habit in [Habit::Normal, Habit::NoTest, Habit::TestTwice, Habit::Always] {
        both(|h, _| {
            h.habit.set(habit);
            h.keys("nihao hao ");
            assert_eq!(h.text(), "你好好", "{habit:?}");
            assert!(!h.press(VK_SPACE), "{habit:?}");
            assert!(!h.press(VK_BACK), "{habit:?}");
            h.keys("ni");
            assert!(h.press(VK_BACK) && h.press(VK_BACK), "{habit:?}");
            assert_eq!(h.text(), "你好好", "{habit:?}");
            h.assert_idle();
        });
    }
}

#[test]
fn a_consumed_key_is_sent_exactly_once() {
    let h = Host::new();
    h.habit.set(Habit::TestTwice);
    h.server.shared.clear();
    h.keys("n");
    // down once, up asked for twice because nobody consumed it
    let keys = h.server.shared.keys();
    assert_eq!(keys.iter().filter(|k| **k == (b'n' as u32, 0)).count(), 1, "{keys:x?}");
}

#[test]
fn typing_replaces_the_selection() {
    both(|h, _| {
        h.doc().type_text("old text");
        h.doc().sel.set((0, 3));
        h.keys("nihao ");
        assert_eq!(h.text(), "你好 text");
        h.assert_idle();
    });
}

#[test]
fn typing_goes_on_after_switching_documents() {
    for inline in [false, true] {
        let mut h = Host::with(|s| s.shared.inline_preedit.store(inline, Relaxed));
        if h.cannot_show(inline) {
            continue;
        }
        let second = h.open_document();
        h.keys("ni");
        h.focus(second);
        assert!(!h.window.shown.get(), "candidates belong to the first document");
        h.focus(0);
        assert!(h.window.shown.get(), "and come back with it");
        // go over and type on while the first document still has a composition
        h.focus(second);
        h.keys("hao");
        assert_eq!(h.docs[0].doc.text(), "", "nothing is left behind");
        assert!(h.docs[0].doc.open.borrow().is_empty());
        assert_eq!(h.text(), if inline { "nihao" } else { "" }, "the word moved along");
        h.keys(" ");
        assert_eq!(h.text(), "你好");
        h.assert_idle();
        // a clean switch
        h.focus(0);
        h.keys("hao ");
        assert_eq!(h.text(), "好");
        h.focus(second);
        assert!(h.press(N));
        h.keys("ihao ");
        assert_eq!(h.text(), "你好你好");
        h.assert_idle();
    }
}

#[test]
#[ignore = "needs compositions, see on_windows.cmd"]
fn the_application_ends_our_composition() {
    both(|h, inline| {
        h.keys("ni");
        let services: ITfContextOwnerCompositionServices = h.context().cast().unwrap();
        unsafe { services.TerminateComposition(None).unwrap() };
        assert_eq!(h.compositions(), 0);
        // like the original: the engine goes on, in a new composition
        h.keys("hao");
        assert_eq!(h.window.preedit(), "nihao");
        assert!(h.has_compositions(1));
        h.keys(" ");
        assert_eq!(h.text(), if inline { "ni你好" } else { "你好" });
        h.assert_idle();
    });
}

#[test]
#[ignore = "needs compositions, see on_windows.cmd"]
fn clicking_elsewhere_ends_the_composition() {
    both(|h, _| {
        h.doc().type_text("0123456789");
        h.keys("ni");
        h.doc().move_caret(3);
        pump();
        assert_eq!(h.compositions(), 0);
        assert_eq!(h.text(), "0123456789", "the unfinished letters are gone");
        assert!(!h.window.shown.get());
        h.keys("hao ");
        assert_eq!(h.text(), "012你好3456789");
        h.assert_idle();
    });
}

#[test]
fn losing_the_focus_ends_the_composition() {
    both(|h, _| {
        let thread: ITfThreadFocusSink = h.service.cast().unwrap();
        for lose in [0, 1] {
            h.keys("ni");
            unsafe {
                if lose == 0 { thread.OnKillThreadFocus().unwrap() } else { h.keys.OnSetFocus(false).unwrap() }
            }
            assert_eq!(h.text(), "");
            h.assert_idle();
            assert!(h.server.shared.requests().contains(&Request::ClearComposition));
            unsafe {
                if lose == 0 { thread.OnSetThreadFocus().unwrap() } else { h.keys.OnSetFocus(true).unwrap() }
            }
            assert!(!h.press(VK_SPACE), "the engine was cleared as well");
            h.press(VK_BACK);
        }
        h.keys("nihao ");
        assert_eq!(h.text(), "你好");
    });
}

#[test]
fn the_server_dies_in_the_middle_of_a_word() {
    for inline in [false, true] {
        let mut h = Host::with(|s| s.shared.inline_preedit.store(inline, Relaxed));
        h.keys("ni");
        h.server.kill();
        assert!(!h.press(A), "no server: the key is the application's");
        assert_eq!(h.text(), "a", "exactly what a plain keyboard would type");
        h.assert_idle();
        assert!(!h.press(VK_SPACE) && !h.press(VK_BACK));
        assert_eq!(h.text(), "a");
        // it comes back: the very next key works again
        h.server.start();
        h.keys("nihao ");
        assert_eq!(h.text(), "a你好");
        h.assert_idle();
    }
}

#[test]
fn a_restarted_server_goes_unnoticed_between_words() {
    let mut h = Host::new();
    for _ in 0..3 {
        h.server.kill();
        h.server.start();
        h.keys("hao ");
    }
    assert_eq!(h.text(), "好好好");
}

#[test]
fn a_server_that_deployed_has_forgotten_us() {
    both(|h, _| {
        h.keys("ni");
        h.server.forget_sessions();
        h.keys("hao");
        assert_eq!(h.window.preedit(), "hao", "a new session starts with this key");
        h.keys(" ");
        assert_eq!(h.text(), "好");
        h.assert_idle();
    });
}

#[test]
fn without_a_server_every_key_passes() {
    let mut h = Host::without_server();
    let begin = std::time::Instant::now();
    for vk in [A, VK_SPACE, N, VK_BACK, VK_RETURN, VIRTUAL_KEY(b'1' as u16)] {
        assert!(!h.press(vk));
    }
    assert_eq!(h.text(), "a \n1");
    assert!(begin.elapsed().as_millis() < 100, "and without delay: {:?}", begin.elapsed());
    h.assert_idle();
    // activation and twelve key events: every sixth failure asks for a server
    assert_eq!(h.env.launches.get(), 2);
    h.server.start();
    h.keys("hao ");
    assert_eq!(h.text(), "a \n1好");
}

#[test]
fn a_hanging_server_freezes_the_application_once_at_most() {
    let h = Host::new();
    h.keys("n");
    h.server.shared.delay.store(1500, Relaxed);
    let begin = std::time::Instant::now();
    assert!(!h.press(A), "no answer: the key is the application's");
    let first = begin.elapsed();
    assert!(first.as_millis() < 1300, "{first:?}");
    let begin = std::time::Instant::now();
    for _ in 0..20 {
        assert!(!h.press(A));
    }
    assert!(begin.elapsed().as_millis() < 100, "{:?}", begin.elapsed());
    assert_eq!(h.text(), "a".repeat(21));
    h.assert_idle();
    h.server.shared.delay.store(0, Relaxed);
}

#[test]
#[ignore = "needs postponed edit sessions, see on_windows.cmd"]
fn edit_sessions_granted_later_lose_nothing() {
    both(|h, _| {
        let q = &h.doc().quirks;
        q.locks_later.set(true);
        // the program handles several keys before it lets us at the text
        for c in "nihao ".chars() {
            assert!(h.press(VIRTUAL_KEY(c.to_ascii_uppercase() as u16)));
        }
        assert_eq!(h.text(), "");
        h.doc().run_queued();
        assert_eq!(h.text(), "你好");
        // two commits before the first session runs
        h.keys("hao hao ");
        h.doc().run_queued();
        assert_eq!(h.text(), "你好好好");
        q.locks_later.set(false);
        h.doc().run_queued();
        h.keys("nihao ");
        assert_eq!(h.text(), "你好好好你好");
        h.assert_idle();
    });
}

#[test]
fn an_application_without_compositions_still_gets_the_text() {
    both(|h, _| {
        h.doc().quirks.refuses_composition.set(true);
        h.keys("nihao");
        assert!(h.window.shown.get(), "candidates appear nevertheless");
        h.keys(" ");
        assert_eq!(h.text(), "你好");
        assert_eq!(h.doc().sel.get(), (2, 2));
        h.assert_idle();
    });
}

#[test]
#[ignore = "needs layout, see on_windows.cmd"]
fn candidates_wait_for_the_layout() {
    both(|h, _| {
        h.doc().quirks.layout_pending.set(true);
        h.send(N, DOWN);
        assert!(!h.window.shown.get(), "not yet: they would flash up at a wrong place");
        h.doc().finish_layout();
        assert!(h.window.shown.get());
        assert_eq!(h.window.updated_at.get().unwrap().left, -20000);
        assert_eq!(h.window.preedit(), "n");
        h.send(N, UP);
        h.press(VK_ESCAPE);
        h.assert_idle();
    });
}

#[test]
fn candidates_appear_even_without_any_layout() {
    both(|h, _| {
        h.doc().quirks.no_layout_ever.set(true);
        h.keys("ni");
        pump_for(80);
        assert!(h.window.shown.get(), "typing blind is no option");
        assert_eq!(h.window.preedit(), "ni");
        h.keys("hao ");
        assert_eq!(h.text(), "你好");
        pump_for(80);
        h.assert_idle();
    });
}

#[test]
fn a_flat_first_rectangle_is_not_a_position() {
    let h = Host::new();
    h.doc().quirks.flat_rect.set(true);
    h.keys("n");
    pump_for(60);
    assert!(h.window.shown.get());
    h.keys("ihao ");
    assert_eq!(h.text(), "你好");
}

#[test]
#[ignore = "needs layout, see on_windows.cmd"]
fn the_server_learns_the_position_once_per_change() {
    let h = Host::new();
    h.server.shared.clear();
    h.keys("nihao");
    let positions: Vec<_> =
        h.server.shared.requests().into_iter().filter(|r| matches!(r, Request::UpdateInputPosition(_))).collect();
    let expected = weasel_ipc::Rect { left: -20000, top: -20000, right: -20000, bottom: -20000 + store::LINE_HEIGHT };
    assert_eq!(positions, [Request::UpdateInputPosition(expected)]);
}

#[test]
fn password_boxes_are_left_alone() {
    let h = Host::new();
    for which in [&GUID_COMPARTMENT_KEYBOARD_DISABLED, &GUID_COMPARTMENT_EMPTYCONTEXT] {
        set_value(&h.context(), which, h.app, 1);
        h.server.shared.clear();
        h.doc().text.borrow_mut().clear();
        h.doc().sel.set((0, 0));
        h.keys("ab ");
        assert_eq!(h.text(), "ab ");
        assert_eq!(h.server.shared.requests(), [], "not a word to the server");
        set_value(&h.context(), which, h.app, 0);
    }
    h.keys("hao ");
    assert_eq!(h.text(), "ab 好");
}

#[test]
fn ctrl_space_toggles_the_mode() {
    let h = Host::new();
    h.keys("ni");
    let open = &GUID_COMPARTMENT_KEYBOARD_OPENCLOSE;
    assert_eq!(get_value(&h.tm, open), Some(1), "activation opens the keyboard");
    set_value(&h.tm, open, h.app, 0);
    assert_eq!(h.text(), "", "what was being composed is dropped");
    h.assert_idle();
    assert_eq!(get_value(&h.tm, &GUID_COMPARTMENT_KEYBOARD_INPUTMODE_CONVERSION), Some(0));
    h.keys("ab ");
    assert_eq!(h.text(), "ab ");
    let now = get_value(&h.tm, open).unwrap();
    set_value(&h.tm, open, h.app, 1 - now);
    h.keys("nihao ");
    assert_eq!(h.text(), "ab 你好", "every change of the switch toggles");
}

#[test]
fn the_switch_can_turn_us_off_instead() {
    let h = Host::new();
    h.env.closable.set(true);
    let thread: ITfThreadFocusSink = h.service.cast().unwrap();
    unsafe { thread.OnSetThreadFocus().unwrap() };
    h.keys("ni");
    set_value(&h.tm, &GUID_COMPARTMENT_KEYBOARD_OPENCLOSE, h.app, 0);
    h.assert_idle();
    h.server.shared.clear();
    h.keys("ab ");
    assert_eq!(h.text(), "ab ");
    assert_eq!(h.server.shared.keys(), [], "closed means closed");
    set_value(&h.tm, &GUID_COMPARTMENT_KEYBOARD_OPENCLOSE, h.app, 1);
    h.keys("nihao ");
    assert_eq!(h.text(), "ab 你好");
}

#[test]
fn caps_lock_bound_to_the_mode_switch_turns_its_light_off_again() {
    for habit in [Habit::Normal, Habit::NoTest, Habit::TestTwice, Habit::Always] {
        let h = Host::new();
        h.habit.set(habit);
        h.keys("ni");
        let caps = |up: bool| h.send(VK_CAPITAL, if up { UP } else { DOWN } | 0x3a << 16);
        // Windows switches the light on before the key arrives
        h.hold(&[VK_CAPITAL]);
        assert!(caps(false), "consumed by the engine");
        assert_eq!(h.text(), "ni", "and it committed the letters");
        assert!(caps(true), "its release is swallowed too");
        assert_eq!(h.env.pressed.take(), [(VK_CAPITAL.0, false), (VK_CAPITAL.0, true)], "one more press by ourselves");
        // these two come back to us and must not switch the mode again
        h.server.shared.clear();
        h.hold(&[]);
        assert!(!caps(false));
        assert_eq!(h.server.shared.keys(), [], "{habit:?}: our own press stays between us and Windows");
        assert!(!caps(true));
        h.keys("ab");
        assert_eq!(h.text(), "niab", "{habit:?}: still in ASCII mode");
        assert_eq!(h.env.pressed.take(), []);
        // the user's next press counts again
        assert!(caps(false), "{habit:?}");
        caps(true);
        h.keys("hao ");
        assert_eq!(h.text(), "niab好");
    }
}

#[test]
fn lost_injected_keys_do_not_lock_the_keyboard() {
    let h = Host::new();
    h.keys("ni");
    h.hold(&[VK_CAPITAL]);
    h.send(VK_CAPITAL, DOWN);
    h.send(VK_CAPITAL, UP);
    assert_eq!(h.env.pressed.take().len(), 2);
    h.hold(&[]);
    // The injected keys never arrive, because some key remapper has swallowed them. All other
    // keys go to the engine as usual,
    h.server.shared.clear();
    h.keys("a");
    assert_eq!(h.server.shared.keys(), [(b'a' as u32, 0), (b'a' as u32, 1 << 14)]);
    // and a little later so does Caps Lock.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    h.server.shared.clear();
    h.send(VK_CAPITAL, DOWN);
    assert!(!h.server.shared.keys().is_empty());
}

#[test]
fn a_window_above_the_caret_swaps_up_and_down() {
    let h = Host::new();
    h.keys("ni");
    h.window.upside_down.set(true);
    h.server.shared.clear();
    h.press(VK_UP);
    assert_eq!(h.server.shared.keys()[0].0, 0xff54, "up means the next candidate there");
    h.press(VK_DOWN);
    assert_eq!(h.window.context.borrow().cinfo.highlighted, 0);
}

#[test]
fn the_mouse_chooses_hovers_and_turns_pages() {
    both(|h, _| {
        let ev = UiEvent::default();
        h.keys("ni");
        h.window.mouse(UiEvent { hover: Some(2), ..ev });
        assert_eq!(h.window.context.borrow().cinfo.highlighted, 2);
        h.window.mouse(UiEvent { next_page: Some(true), ..ev });
        assert_eq!(h.window.candidates()[0], candidate("ni", 1, 0));
        h.window.mouse(UiEvent { next_page: Some(false), ..ev });
        h.window.mouse(UiEvent { scroll_next: Some(true), ..ev });
        assert_eq!(h.window.context.borrow().cinfo.highlighted, 1);
        h.window.mouse(UiEvent { select: Some(3), ..ev });
        assert_eq!(h.text(), candidate("ni", 0, 3));
        assert_eq!(h.env.pressed.take(), [], "no key has to be injected if the server answers");
        h.assert_idle();
    });
}

#[test]
fn a_silent_server_is_asked_through_the_select_key() {
    let h = Host::with(|s| s.shared.silent_select.store(true, Relaxed));
    h.keys("ni");
    h.window.mouse(UiEvent { select: Some(1), ..Default::default() });
    assert_eq!(h.env.pressed.take(), [(VK_SELECT.0, false), (VK_SELECT.0, true)]);
}

#[test]
fn scrolling_can_turn_pages() {
    let h = Host::with(|s| s.shared.paging_on_scroll.store(true, Relaxed));
    h.keys("ni");
    h.window.mouse(UiEvent { scroll_next: Some(true), ..Default::default() });
    assert_eq!(h.window.candidates()[0], candidate("ni", 1, 0));
}

#[test]
fn a_panic_costs_one_key_and_nothing_else() {
    // keep the log readable, but only for the panic made here
    let usual = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if info.payload().downcast_ref::<&str>() != Some(&"on purpose") {
            usual(info);
        }
    }));
    let h = Host::new();
    h.keys("ni");
    h.hold(&[VK_CAPITAL]);
    h.send(VK_CAPITAL, DOWN);
    h.env.panic_on_press.set(true);
    assert!(!h.send(VK_CAPITAL, UP), "after a panic the key is the application's");
    h.hold(&[]);
    std::thread::sleep(std::time::Duration::from_millis(1100));
    h.press(VK_CAPITAL); // back to Chinese
    h.keys("hao ");
    assert!(h.text().ends_with('好'), "{:?}", h.text());
}

#[test]
fn calls_from_another_thread_are_refused() {
    let h = Host::new();
    struct Carry(ITfKeyEventSink, ITfContext);
    unsafe impl Send for Carry {}
    let carry = Carry(h.keys.clone(), h.context());
    std::thread::spawn(move || {
        let carry = carry;
        let eaten = unsafe { carry.0.OnTestKeyDown(&carry.1, WPARAM(0x41), LPARAM(1)).unwrap() };
        assert!(!eaten.as_bool());
        assert!(unsafe { carry.0.OnSetFocus(true) }.is_err());
    })
    .join()
    .unwrap();
    h.keys("hao ");
    assert_eq!(h.text(), "好");
}

#[test]
#[ignore = "needs the language bar, see on_windows.cmd"]
fn the_mode_button() {
    let h = Host::new();
    unsafe {
        let m: ITfLangBarItemMgr = h.tm.cast().unwrap();
        let item: ITfLangBarItemButton = m.GetItem(&GUID_LBI_INPUTMODE).unwrap().cast().unwrap();
        let mut info = TF_LANGBARITEMINFO::default();
        item.GetInfo(&mut info).unwrap();
        assert_eq!(info.clsidService, weasel_tsf::ids::CLSID_TEXT_SERVICE);
        assert_eq!(item.GetStatus().unwrap(), 0);
        let icon = item.GetIcon().unwrap();
        windows::Win32::UI::WindowsAndMessaging::DestroyIcon(icon).unwrap();
        assert!(!item.GetTooltipString().unwrap().is_empty());
        // a left click switches to ASCII, on the server too
        item.OnClick(TF_LBI_CLK_LEFT, POINT::default(), &RECT::default()).unwrap();
        assert!(h.server.shared.requests().contains(&Request::TrayCommand(40013)));
        h.keys("ab ");
        assert_eq!(h.text(), "ab ");
        item.OnClick(TF_LBI_CLK_LEFT, POINT::default(), &RECT::default()).unwrap();
        h.keys("hao ");
        assert_eq!(h.text(), "ab 好");
        // a right click makes the server show the menu, and there is no other one
        let menus = || {
            std::thread::sleep(std::time::Duration::from_millis(400));
            h.server.shared.requests().iter().filter(|r| **r == Request::Call("menu".into())).count()
        };
        item.OnClick(TF_LBI_CLK_RIGHT, POINT::default(), &RECT::default()).unwrap();
        assert_eq!((menus(), h.env.launches.get()), (1, 0));
        // it did not work: the server is started if need be and asked again, but not again and again
        h.server.shared.no_menu.store(true, Relaxed);
        item.OnClick(TF_LBI_CLK_RIGHT, POINT::default(), &RECT::default()).unwrap();
        assert_eq!((menus(), h.env.launches.get()), (3, 1));
        assert!(item.InitMenu(None).is_err() && item.OnMenuSelect(40008).is_err());
    }
}

#[test]
fn the_look_travels_from_the_server_to_the_window() {
    let h = Host::with(|s| s.shared.inline_preedit.store(true, Relaxed));
    h.keys("n");
    let style: UIStyle = h.window.style.borrow().clone();
    assert_eq!(style.font_point, 14);
    assert_eq!(style.client_caps & 1, 1);
}

#[test]
fn display_attributes_are_offered() {
    let h = Host::new();
    unsafe {
        let p: ITfDisplayAttributeProvider = h.service.cast().unwrap();
        let info = p.GetDisplayAttributeInfo(&weasel_tsf::ids::GUID_DISPLAY_ATTRIBUTE).unwrap();
        let mut a = TF_DISPLAYATTRIBUTE::default();
        info.GetAttributeInfo(&mut a).unwrap();
        assert_eq!((a.lsStyle, a.bAttr), (TF_LS_DOT, TF_ATTR_INPUT));
        assert!(p.GetDisplayAttributeInfo(&GUID::zeroed()).is_err());
        let e = p.EnumDisplayAttributeInfo().unwrap();
        let mut all = [None, None];
        let mut n = 0;
        let _ = e.Next(&mut all, &mut n);
        assert_eq!((n, all[0].is_some(), all[1].is_some()), (1, true, false));
    }
}

#[test]
#[ignore = "needs compositions, see on_windows.cmd"]
fn the_preedit_is_marked_in_the_document() {
    let h = Host::with(|s| s.shared.inline_preedit.store(true, Relaxed));
    h.keys("ni");
    let marked = std::rc::Rc::new(std::cell::Cell::new(None));
    let (m, c) = (marked.clone(), h.context());
    store::edit(&h.context(), h.app, move |ec| unsafe {
        let range = c.GetStart(ec).unwrap();
        let mut moved = 0;
        range.ShiftEnd(ec, 1, &mut moved, std::ptr::null()).unwrap();
        let v = c.GetProperty(&GUID_PROP_ATTRIBUTE).unwrap().GetValue(ec, &range).unwrap();
        m.set((v.vt() == VT_I4).then(|| v.Anonymous.Anonymous.Anonymous.lVal as u32));
    });
    unsafe {
        use windows::Win32::System::Com::*;
        let m: ITfCategoryMgr = CoCreateInstance(&CLSID_TF_CategoryMgr, None, CLSCTX_INPROC_SERVER).unwrap();
        assert_eq!(m.GetGUID(marked.get().expect("an attribute")).unwrap(), weasel_tsf::ids::GUID_DISPLAY_ATTRIBUTE);
    }
}

#[test]
fn a_key_announced_but_never_delivered_blocks_nothing() {
    // The program asks about the key, is told it is wanted, and never calls OnKeyDown. The
    // release has to clear that up, whether it is announced first or not.
    for announce_release in [true, false] {
        let h = Host::new();
        let c = h.context();
        for vk in *b"NIHAO" {
            let (w, down, up) = (WPARAM(vk as usize), LPARAM(DOWN), LPARAM(UP));
            unsafe {
                assert!(h.keys.OnTestKeyDown(&c, w, down).unwrap().as_bool());
                let _ = if announce_release { h.keys.OnTestKeyUp(&c, w, up) } else { h.keys.OnKeyUp(&c, w, up) };
            }
        }
        assert_eq!(h.window.preedit(), "nihao", "every letter must have reached the engine");
        h.keys(" ");
        assert_eq!(h.text(), "你好");
    }
}

#[test]
fn a_key_that_was_pending_when_the_focus_went_does_not_cost_the_next_one() {
    let h = Host::new();
    unsafe {
        assert!(h.keys.OnTestKeyDown(&h.context(), WPARAM(N.0 as usize), LPARAM(DOWN)).unwrap().as_bool());
        // the program loses the keyboard here; the key itself and its release go elsewhere
        h.keys.OnSetFocus(false).unwrap();
        h.keys.OnSetFocus(true).unwrap();
    }
    h.keys("hao ");
    assert_eq!(h.text(), "好", "the first key after coming back counts");
    h.assert_idle();
}
