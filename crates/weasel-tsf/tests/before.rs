// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The text before the caret: what the server is told of it, and what a program is asked for.
mod host;
use host::*;
use std::time::{Duration, Instant};
use weasel_tsf::env::{Environment, System};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::TextServices::*;

const H: VIRTUAL_KEY = VIRTUAL_KEY(b'H' as u16);

/// The keys that have come with a text since the last call, and those texts.
fn told(h: &Host) -> Vec<(char, String)> {
    let texts = h.server.shared.texts();
    h.server.shared.clear();
    texts
}
fn with(key: char, text: &str) -> Vec<(char, String)> {
    vec![(key, text.into())]
}

#[test]
fn the_first_key_of_a_word_brings_the_text() {
    let h = Host::readable();
    h.keys("nihao ");
    assert_eq!(h.text(), "你好");
    assert_eq!(told(&h), with('n', ""), "a new document: it is known that nothing is there");
    h.keys("hao");
    assert_eq!(told(&h), with('h', "你好"), "once, not with every key");
    h.keys(" ");
    assert_eq!(told(&h), []);
    h.keys(",");
    assert_eq!(told(&h), with(',', "你好好"), "a comma can begin something as well");
    assert_eq!(h.text(), "你好好，");
    // what begins no word costs the program nothing
    let reads = h.doc().reads.get();
    for vk in [VK_SPACE, VK_RETURN, VK_LEFT, VK_RIGHT, VK_BACK, VK_ESCAPE, VK_F5, VK_SHIFT] {
        h.press(vk);
    }
    h.hold(&[VK_CONTROL]);
    h.press(H);
    h.hold(&[]);
    h.send(H, UP);
    assert_eq!(told(&h), []);
    assert_eq!(h.doc().reads.get(), reads);
}

#[test]
fn the_text_is_the_one_before_the_caret() {
    let h = Host::readable();
    h.doc().type_text("今天天气很好");
    h.doc().move_caret(2);
    h.keys("hao ");
    assert_eq!(told(&h), with('h', "今天"));
    assert_eq!(h.text(), "今天好天气很好");
    h.doc().move_caret(0);
    h.keys("hao ");
    assert_eq!(told(&h), with('h', ""));
    // what the program inserts itself counts like anything else
    h.doc().type_text("\n1. ");
    h.keys("hao ");
    assert_eq!(told(&h), with('h', "好\n1. "));
}

#[test]
fn a_selection_is_going_to_be_replaced() {
    let h = Host::readable();
    h.doc().type_text("今天天气很好");
    h.doc().sel.set((2, 4));
    h.keys("hao ");
    assert_eq!(told(&h), with('h', "今天"));
    assert_eq!(h.text(), "今天好很好");
}

#[test]
fn a_password_is_not_read() {
    let h = Host::readable();
    h.doc().type_text("geheim");
    let pins = [IS_NUMERIC_PIN, IS_ALPHANUMERIC_PIN, IS_ALPHANUMERIC_PIN_SET];
    for secret in [IS_PASSWORD, IS_NUMERIC_PASSWORD, IS_PRIVATE, store::UNREADABLE].into_iter().chain(pins) {
        *h.doc().quirks.scopes.borrow_mut() = vec![IS_DEFAULT, secret];
        h.keys("hao");
        h.press(VK_ESCAPE);
        assert_eq!(told(&h), with('h', "\u{fffc}"), "{secret:?}: nothing but that it is a secret");
        assert_eq!(h.doc().reads.get(), 0, "it must not even be looked at");
    }
    // the same document shows something else now
    *h.doc().quirks.scopes.borrow_mut() = vec![IS_SEARCH];
    h.keys("hao ");
    assert_eq!(told(&h), with('h', "geheim"));
    // A disabled keyboard is how most programs mark a password. Nobody asks for anything then.
    let reads = h.doc().reads.get();
    let disabled = |v: i32| unsafe {
        let m: ITfCompartmentMgr = windows::core::Interface::cast(&h.context()).unwrap();
        let value = windows::Win32::System::Variant::VARIANT::from(v);
        m.GetCompartment(&GUID_COMPARTMENT_KEYBOARD_DISABLED).unwrap().SetValue(h.app, &value).unwrap();
    };
    disabled(1);
    h.keys("hao ");
    assert_eq!(h.server.shared.requests(), []);
    assert_eq!(h.doc().reads.get(), reads);
    disabled(0);
}

#[test]
fn a_program_that_cannot_tell_is_left_alone_for_a_while() {
    let mut h = Host::readable();
    h.doc().quirks.refuses_sync.set(true);
    h.doc().type_text("今天");
    // The framework may have reasons of its own to read, but they are the same both times.
    let four_words = || {
        let asked = h.doc().asked.get();
        h.keys("hao hao hao hao ");
        h.doc().asked.get() - asked
    };
    let (first, then) = (four_words(), four_words());
    assert_eq!(told(&h), []);
    assert_eq!(h.text(), "今天".to_string() + &"好".repeat(8), "typing does not depend on it");
    assert_eq!(first, then + 1, "asked once, not for every word");
    // it says nothing about other documents
    let other = h.open_document();
    h.focus(other);
    h.keys("hao hao ");
    assert_eq!(told(&h), [with('h', ""), with('h', "好")].concat());
    // it is asked once more when the focus comes back
    h.focus(0);
    h.keys("hao ");
    h.doc().quirks.refuses_sync.set(false);
    h.keys("hao ");
    assert_eq!(told(&h), [], "not yet");
    std::thread::sleep(Duration::from_millis(4100));
    h.keys("hao hao ");
    let long = "今天".to_string() + &"好".repeat(10);
    assert_eq!(told(&h), [with('h', &long), with('h', &(long.clone() + "好"))].concat());
}

#[test]
fn a_secret_is_not_forgotten_because_the_program_is_slow() {
    let mut h = Host::readable();
    let secret = with('h', "\u{fffc}");
    let word = |h: &Host| {
        h.keys("hao");
        h.press(VK_ESCAPE);
        told(h)
    };
    h.env.patience.set(Some(System.patience()));
    *h.doc().quirks.scopes.borrow_mut() = vec![IS_PRIVATE];
    h.doc().quirks.slow_to_say.set(Duration::from_millis(6));
    assert_eq!(word(&h), secret);
    assert_eq!(word(&h), secret, "it is not asked now, and still a secret");
    // somewhere else and back
    let other = h.open_document();
    h.focus(other);
    h.env.patience.set(None);
    assert_eq!(word(&h), with('h', ""));
    h.env.patience.set(Some(System.patience()));
    h.focus(0);
    assert_eq!(word(&h), secret);
    // now it does not answer at all
    h.doc().quirks.refuses_sync.set(true);
    h.focus(other);
    h.focus(0);
    assert_eq!(word(&h), secret);
}

#[test]
fn a_window_that_becomes_a_private_one_is_noticed_at_once() {
    // a browser: one document, whichever window has the focus, and always a little too slow
    let mut h = Host::readable();
    h.env.patience.set(Some(System.patience()));
    h.doc().quirks.slow_to_say.set(Duration::from_millis(6));
    let nothing = h.open_document();
    for (scope, expected) in [(IS_DEFAULT, ""), (IS_PRIVATE, "\u{fffc}"), (IS_DEFAULT, ""), (IS_PRIVATE, "\u{fffc}")] {
        h.focus(nothing);
        h.focus(0);
        *h.doc().quirks.scopes.borrow_mut() = vec![scope];
        h.keys("hao");
        h.press(VK_ESCAPE);
        assert_eq!(told(&h), with('h', expected), "{scope:?}");
    }
}

#[test]
fn a_slow_program_is_asked_less_often() {
    let h = Host::readable();
    h.env.patience.set(Some(System.patience()));
    h.doc().quirks.slow.set(Duration::from_millis(6));
    h.keys("hao ");
    assert_eq!(told(&h), with('h', ""), "what has been paid for is used");
    let reads = h.doc().reads.get();
    h.keys("hao hao ");
    assert_eq!((told(&h), h.doc().reads.get()), (vec![], reads));
    std::thread::sleep(Duration::from_millis(2100));
    h.doc().quirks.slow.set(Duration::ZERO);
    h.env.patience.set(None);
    h.keys("hao hao ");
    assert_eq!(told(&h), [with('h', "好好好"), with('h', "好好好好")].concat());
}

#[test]
fn an_empty_document_for_the_composition_only_tells_nothing() {
    let mut h = Host::readable();
    let empty = h.open_document_with(|d| d.quirks.transitory.set(true));
    h.focus(empty);
    h.keys("hao");
    h.press(VK_ESCAPE);
    assert_eq!(told(&h), [], "an empty text would say: a new paragraph begins");
    // others call themselves so and have a text nevertheless
    let other = h.open_document_with(|d| d.quirks.transitory.set(true));
    h.focus(other);
    h.doc().type_text("今天");
    h.keys("hao ");
    assert_eq!(told(&h), with('h', "今天"));
}

#[test]
fn long_texts_pictures_and_halves_of_characters() {
    let h = Host::readable();
    let d = h.doc().clone();
    d.type_text(&"今天天气很好，".repeat(30));
    h.keys("hao");
    let expected: String = "今天天气很好，".repeat(30).chars().rev().take(64).collect::<Vec<_>>().into_iter().rev().collect();
    assert_eq!(told(&h), with('h', &expected));
    h.press(VK_ESCAPE);
    // 65 units: the limit falls between the halves of the first character
    d.type_text(&("\u{fffc}".to_string() + &"𠀀".repeat(32) + "天"));
    h.keys("hao");
    assert_eq!(told(&h), with('h', &("𠀀".repeat(31) + "天")));
    h.press(VK_ESCAPE);
    d.type_text("图\u{fffc}今天");
    h.keys("hao");
    assert_eq!(told(&h), with('h', "今天"));
    h.press(VK_ESCAPE);
    d.type_text("\u{fffc}");
    h.keys("hao");
    assert_eq!(told(&h), with('h', ""));
}

#[test]
fn a_document_that_is_behind_is_not_read() {
    let h = Host::readable();
    h.keys("hao ");
    told(&h);
    h.doc().quirks.writes_later.set(true);
    h.keys("hao hao");
    assert_eq!(h.text(), "好", "the second word is still on its way into the document");
    assert_eq!(told(&h), with('h', "好"), "so the document cannot tell what comes before the third one");
}

#[test]
fn a_server_that_has_forgotten_us_gets_the_text_again() {
    let h = Host::readable();
    h.keys("nihao ");
    h.server.forget_sessions();
    told(&h);
    h.keys("hao ");
    assert_eq!(told(&h), [with('h', "你好"), with('h', "你好")].concat());
    assert_eq!(h.text(), "你好好");
}

/// Not a pass/fail check: prints what reading adds to the first key of a word.
#[test]
fn what_reading_costs() {
    let h = Host::readable();
    h.doc().type_text(&"今天天气很好，".repeat(300));
    let first_keys = |texts: usize| {
        let mut v = vec![];
        let end = Instant::now() + Duration::from_secs(20);
        while v.len() < 1000 && Instant::now() < end {
            h.server.shared.clear();
            let begin = Instant::now();
            h.send(H, DOWN);
            let t = begin.elapsed();
            if h.server.shared.texts().len() == texts {
                v.push(t);
            } else {
                // something else has kept this machine busy, and the document is left alone
                std::thread::sleep(Duration::from_millis(100));
            }
            h.send(H, UP);
            h.press(VK_ESCAPE);
        }
        assert!(v.len() > 100, "this machine is too busy");
        typical(&mut v)
    };
    let read = first_keys(1);
    // after a failure the document is left alone
    h.doc().quirks.refuses_sync.set(true);
    let not_read = first_keys(0);
    println!(
        "first key of a word: with the text {:.1} us (p99 {:.1}), without {:.1} us (p99 {:.1}); the text costs {:.1} us",
        read.0, read.1, not_read.0, not_read.1, read.0 - not_read.0
    );
}
