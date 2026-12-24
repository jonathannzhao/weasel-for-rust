// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Measures what a key costs in the real window: `update_input_position` + `update` + `show`,
//! layout, drawing and handing the picture to Windows included. The window is real and visible
//! to Windows, but shifted far outside of the desktop, so nobody sees it.
//!
//! Run with `--release`. Arguments: number of keys (default 1000), pause in ms (default 4).

mod support;

use std::time::{Duration, Instant};
use support::*;
use weasel_ipc::types::*;
use weasel_ui::Ui;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, TranslateMessage,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::w as wide;

const CARET: RECT = RECT { left: 300, top: 300, right: 301, bottom: 320 };

fn pump() {
    let mut msg = MSG::default();
    unsafe {
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

fn us(d: Duration) -> f64 {
    d.as_secs_f64() * 1e6
}

fn report(name: &str, mut times: Vec<Duration>) {
    times.sort_unstable();
    let at = |p: f64| us(times[((times.len() - 1) as f64 * p) as usize]);
    println!(
        "{name:38} p10 {:7.1}  p50 {:7.1}  p90 {:7.1}  p99 {:7.1}  max {:7.1} us  ({} samples)",
        at(0.1), at(0.5), at(0.9), at(0.99), at(1.0), times.len()
    );
}

/// How fast the machine is right now, for comparing runs.
fn yardstick(pause: u64) {
    let (from, mut to) = (vec![1u32; 1 << 18], vec![0u32; 1 << 18]);
    let times = (0..200)
        .map(|_| {
            std::thread::sleep(Duration::from_millis(pause));
            let t = Instant::now();
            to.copy_from_slice(&from);
            std::hint::black_box(&to);
            t.elapsed()
        })
        .collect();
    report("(yardstick: copying 1 MB)", times);
}

struct Typist(u64);
impl Typist {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        self.0 >> 33
    }
    /// A word that has never been seen before.
    fn new_word(&mut self) -> String {
        (0..1 + self.next() % 3)
            .filter_map(|_| char::from_u32(0x4e00 + (self.next() % 6000) as u32))
            .collect()
    }
    /// One of 3000 words, the n-th of them n times rarer than the first.
    fn common_word(&mut self) -> String {
        let u = self.next() as f64 / (1u64 << 31) as f64;
        let rank = 3000f64.powf(u) as u64;
        Typist(rank.wrapping_mul(0x9e37_79b9_7f4a_7c15)).new_word()
    }
    fn page(&mut self, k: usize, common: bool) -> Context {
        let words: Vec<String> =
            (0..5).map(|_| if common { self.common_word() } else { self.new_word() }).collect();
        let list: Vec<(&str, &str)> = words.iter().map(|s| (s.as_str(), "")).collect();
        let mut ctx = page(&list, 0);
        let typed = &"nihaoshijiezhongguoren"[..1 + k % 22];
        ctx.preedit = hilited(&format!("{typed}\u{2038}"), 0, typed.len());
        ctx
    }
}

fn run(name: &str, style: UIStyle, keys: usize, pause: u64) {
    println!("--- {name}");
    let mut typist = Typist(20261223);
    let status = composing();
    let t0 = Instant::now();
    let mut ui = Ui::new(false);
    *ui.style_mut() = style;
    assert!(ui.create(HWND::default(), false), "no window");
    ui.set_test_shift(30_000, 0);
    let created = t0.elapsed();
    let show = |ui: &mut Ui, ctx: &Context| {
        let t = Instant::now();
        ui.update_input_position(CARET);
        ui.update(ctx, &status);
        ui.show();
        let t = t.elapsed();
        pump();
        t
    };
    let ctx = typist.page(0, false);
    show(&mut ui, &ctx);
    let first = t0.elapsed();
    println!(
        "{:38} {:.2} ms, of which creating the window {:.2} ms",
        "first frame",
        us(first) / 1000.0,
        us(created) / 1000.0
    );
    assert!(ui.is_shown());

    let mut frames = 1;
    for common in [false, true] {
        let mut times = Vec::new();
        for k in 1..=keys {
            let ctx = typist.page(k, common);
            std::thread::sleep(Duration::from_millis(pause));
            times.push(show(&mut ui, &ctx));
        }
        frames += keys as u64;
        let kind = if common { "by frequency" } else { "never seen before" };
        report(&format!("new page, words {kind}"), times);
    }

    let mut ctx = typist.page(5, false);
    show(&mut ui, &ctx);
    let mut times = Vec::new();
    for k in 1..=keys / 4 {
        std::thread::sleep(Duration::from_millis(pause));
        ctx.cinfo.highlighted = (k % 5) as i32;
        let t = Instant::now();
        ui.update(&ctx, &status);
        times.push(t.elapsed());
        pump();
    }
    frames += 1 + (keys / 4) as u64;
    report("moving the highlight", times);
    // The numbers would look splendid if nothing were drawn at all.
    assert_eq!(ui.test_facts().0, frames, "pictures that arrived in the window");

    let t = Instant::now();
    for _ in 0..10_000 {
        ui.update(&ctx, &status);
    }
    println!("{:38} {:.3} us", "nothing has changed", us(t.elapsed()) / 10_000.0);

    // The text service gives the window back after every composition.
    let mut times = Vec::new();
    for k in 0..50 {
        ui.hide();
        ui.destroy(false);
        pump();
        let ctx = typist.page(k, false);
        std::thread::sleep(Duration::from_millis(pause));
        let t = Instant::now();
        assert!(ui.create(HWND::default(), false));
        let made = t.elapsed();
        times.push(made + show(&mut ui, &ctx));
    }
    report("first page of a composition", times);

    let mut times = Vec::new();
    for _ in 0..20 {
        ui.destroy(true);
        let ctx = typist.page(9, false);
        let t = Instant::now();
        assert!(ui.create(HWND::default(), false));
        let made = t.elapsed();
        ui.set_test_shift(30_000, 0);
        times.push(made + show(&mut ui, &ctx));
    }
    report("after a full release", times);
}

fn main() {
    let mut args = std::env::args().skip(1).filter_map(|a| a.parse::<u64>().ok());
    let keys = args.next().unwrap_or(1000) as usize;
    let pause = args.next().unwrap_or(4);
    let yaml = Yaml::load(&project_file("testdata/shared19/weasel.yaml"));
    // Programs with a text field have a window long before the first key. What the very first
    // window of a process costs is not ours.
    let host = unsafe {
        CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            wide!("STATIC"),
            wide!("host"),
            WS_POPUP,
            30_000,
            0,
            10,
            10,
            None,
            None,
            None,
            None,
        )
    };
    assert!(host.is_ok(), "no window at all");
    pump();
    yardstick(pause);
    let plain = with_layout(style(&yaml, "aqua"), LayoutType::Vertical);
    println!("the first window of this process:");
    run("vertical, style of the sample file", plain.clone(), keys, pause);
    run("horizontal", with_layout(plain.clone(), LayoutType::Horizontal), keys, pause);
    let mut fancy = plain;
    fancy.shadow_radius = 8;
    fancy.shadow_color = 0x6000_0000;
    fancy.border = 1;
    fancy.round_corner = 6;
    fancy.round_corner_ex = 10;
    fancy.hilited_candidate_shadow_color = 0x4000_0000;
    fancy.candidate_back_color = 0x20ff_0000;
    fancy.candidate_border_color = 0xffd0_b0b0u32 as i32;
    fancy.prevpage_color = -1;
    fancy.nextpage_color = -1;
    run("vertical with shadows and borders", fancy, keys, pause);
    yardstick(pause);
}
