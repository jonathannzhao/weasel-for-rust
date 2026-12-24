// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Random actions in random order. Afterwards ordinary typing must work as if nothing had
//! happened: no composition left open, no window left behind, no key lost, no panic (not even
//! one that was caught). STORM_SEED repeats a single round, STORM_ROUNDS sets the number.
mod host;
use host::*;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
use weasel_ipc::TextBefore;
use weasel_tsf::ui::UiEvent;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::TextServices::*;
use windows::core::*;

static PANICS: AtomicU32 = AtomicU32::new(0);
static TEXTS: AtomicU32 = AtomicU32::new(0);
static SEED: AtomicU64 = AtomicU64::new(0);

fn number(name: &str) -> Option<u64> {
    std::env::var(name).ok()?.parse().ok()
}

struct Random(u64);
impl Random {
    fn next(&mut self, n: u64) -> u64 {
        // xorshift64*
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 33) % n
    }
}

fn tap_shift(h: &Host) {
    h.hold(&[VK_SHIFT]);
    h.send(VK_SHIFT, DOWN | 0x2a << 16);
    h.hold(&[]);
    h.send(VK_SHIFT, UP | 0x2a << 16);
}
fn set_open(h: &Host, v: i32) {
    unsafe {
        let m: ITfCompartmentMgr = h.tm.cast().unwrap();
        let _ = m.GetCompartment(&GUID_COMPARTMENT_KEYBOARD_OPENCLOSE).unwrap().SetValue(h.app, &VARIANT::from(v));
    }
}
fn is_chinese(h: &Host) -> bool {
    unsafe {
        let m: ITfCompartmentMgr = h.tm.cast().unwrap();
        let v = m.GetCompartment(&GUID_COMPARTMENT_KEYBOARD_INPUTMODE_CONVERSION).unwrap().GetValue().unwrap();
        v.Anonymous.Anonymous.Anonymous.lVal as u32 & TF_CONVERSIONMODE_NATIVE != 0
    }
}

fn act(h: &mut Host, r: &mut Random, running: &mut bool, trace: &mut Vec<String>) {
    let what = r.next(100);
    trace.push(format!("{what}"));
    match what {
        0..=44 => {
            let d = h.doc().clone();
            let before = TextBefore::new(&d.text.borrow()[..d.sel.get().0 as usize]).to_string();
            let told = h.server.shared.texts().len();
            h.press(VIRTUAL_KEY(b'A' as u16 + r.next(26) as u16));
            for (_, text) in h.server.shared.texts().split_off(told) {
                assert_eq!(text, before, "what the server is told must be what the document has");
                TEXTS.fetch_add(1, Relaxed);
            }
        }
        45..=54 => drop(h.press(VK_SPACE)),
        55..=62 => drop(h.press(VK_BACK)),
        63..=64 => drop(h.press(VK_RETURN)),
        65..=66 => drop(h.press(VK_ESCAPE)),
        67..=69 => drop(h.press(VIRTUAL_KEY(b'0' as u16 + r.next(10) as u16))),
        70..=72 => drop(h.press([VK_UP, VK_DOWN, VK_LEFT, VK_RIGHT, VK_OEM_COMMA, VK_TAB][r.next(6) as usize])),
        73 => tap_shift(h),
        74 => {
            h.hold(&[VK_CAPITAL]);
            h.send(VK_CAPITAL, DOWN);
            h.send(VK_CAPITAL, UP);
            h.hold(&[]);
            h.env.pressed.take();
        }
        75..=77 => h.focus(r.next(h.docs.len() as u64) as usize),
        78..=79 => h.habit.set([Habit::Normal, Habit::NoTest, Habit::TestTwice][r.next(3) as usize]),
        80..=81 => unsafe {
            let c: ITfContextOwnerCompositionServices = h.context().cast().unwrap();
            let _ = c.TerminateComposition(None);
        },
        82..=83 => {
            let n = h.doc().text.borrow().len() as u64;
            h.doc().move_caret(r.next(n + 1) as i32);
        }
        84 => {
            let q = &h.doc().quirks;
            let flag = [&q.locks_later, &q.refuses_sync][r.next(2) as usize];
            flag.set(!flag.get());
        }
        85..=86 => h.doc().run_queued(),
        87 => {
            h.doc().quirks.layout_pending.set(true);
        }
        88 => h.doc().finish_layout(),
        89 => {
            let refuses = &h.doc().quirks.refuses_composition;
            refuses.set(!refuses.get());
        }
        90 => {
            if std::mem::replace(running, !*running) {
                h.server.kill();
            } else {
                h.server.start();
            }
        }
        91 => {
            if *running {
                h.server.forget_sessions();
            }
        }
        92 => unsafe {
            let t: ITfThreadFocusSink = h.service.cast().unwrap();
            t.OnKillThreadFocus().unwrap();
            t.OnSetThreadFocus().unwrap();
        },
        93 => unsafe {
            h.keys.OnSetFocus(false).unwrap();
            h.keys.OnSetFocus(true).unwrap();
        },
        94 => set_open(h, r.next(2) as i32),
        95..=96 if h.window.callback.borrow().is_some() => {
            let i = r.next(5) as usize;
            let none = UiEvent::default();
            let e = [
                UiEvent { select: Some(i), ..none },
                UiEvent { hover: Some(i), ..none },
                UiEvent { next_page: Some(i.is_multiple_of(2)), ..none },
                UiEvent { scroll_next: Some(i.is_multiple_of(2)), ..none },
            ][r.next(4) as usize];
            h.window.mouse(e);
        }
        97 => pump_for(35),
        98 => {
            let auto = &h.server.shared.auto_commit;
            auto.store(!auto.load(Relaxed), Relaxed);
        }
        _ => pump(),
    }
}

fn round(seed: u64, steps: usize) {
    SEED.store(seed, Relaxed);
    let mut r = Random(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    let inline = r.next(2) == 0;
    let mut h = Host::readable();
    h.server.shared.inline_preedit.store(inline, Relaxed);
    h.open_document();
    let (mut running, mut trace) = (true, vec![]);
    for _ in 0..steps {
        act(&mut h, &mut r, &mut running, &mut trace);
        if number("STORM_SEED").is_some() {
            let last = trace.last().unwrap();
            println!("action {last}, preedit {:?}, text {:?}, habit {:?}", h.window.preedit(), h.text(), h.habit.get());
        }
    }
    // calm down: a cooperative program, a server, Chinese mode
    let tail = trace[trace.len().saturating_sub(25)..].join(" ");
    if !running {
        h.server.start();
    }
    h.server.shared.auto_commit.store(false, Relaxed);
    h.habit.set(Habit::Normal);
    for i in 0..h.docs.len() {
        h.focus(i);
        let q = &h.doc().quirks;
        q.locks_later.set(false);
        q.refuses_composition.set(false);
        h.doc().run_queued();
        h.doc().finish_layout();
        h.press(VK_ESCAPE);
    }
    if !is_chinese(&h) {
        tap_shift(&h);
    }
    pump_for(35);
    let context = format!("seed {seed}, inline {inline}, last actions {tail}");
    assert!(is_chinese(&h), "{context}");
    for i in 0..h.docs.len() {
        h.focus(i);
        h.press(VK_ESCAPE);
        h.doc().text.borrow_mut().clear();
        h.doc().sel.set((0, 0));
        h.keys("nihao");
        assert_eq!(h.window.preedit(), "nihao", "{context}");
        assert!(h.window.shown.get(), "{context}");
        assert!(h.has_compositions(1), "{context}");
        h.keys(" ");
        assert_eq!(h.text(), "你好", "{context}");
        assert!(!h.press(VK_SPACE) && !h.press(VK_BACK) && !h.press(VK_BACK), "{context}");
        assert_eq!(h.text(), "你", "{context}");
        assert_eq!(h.compositions(), 0, "{context}");
        assert!(!h.window.shown.get(), "{context}");
    }
    assert_eq!(PANICS.load(Relaxed), 0, "a panic was caught along the way; {context}");
}

#[test]
fn ordinary_typing_survives_everything() {
    let usual = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if info.location().is_some_and(|l| !l.file().contains("tests")) {
            PANICS.fetch_add(1, Relaxed);
        }
        eprintln!("in the round with STORM_SEED={}", SEED.load(Relaxed));
        usual(info);
    }));
    if let Some(seed) = number("STORM_SEED") {
        return round(seed, 200);
    }
    let rounds = number("STORM_ROUNDS").unwrap_or(150);
    for seed in 1..=rounds {
        round(seed, 200);
    }
    println!("{rounds} rounds of 200 actions, {} words with the text before them", TEXTS.load(Relaxed));
    assert!(TEXTS.load(Relaxed) as u64 > rounds, "hardly any text was read");
}
