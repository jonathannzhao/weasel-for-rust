// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Thousands of windows on several threads: nothing may be left behind.

#[path = "../examples/support/mod.rs"]
mod support;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::time::Instant;
use support::*;
use weasel_ipc::types::*;
use weasel_ui::Ui;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::Threading::{
    GR_GDIOBJECTS, GR_USEROBJECTS, GetCurrentProcess, GetGuiResources, GetProcessHandleCount,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MSG, PM_REMOVE, PeekMessageW,
};

const THREADS: usize = 4;

/// Counts the memory of our own code, apart from what Windows takes for its windows.
struct Counting;
static LIVE: AtomicIsize = AtomicIsize::new(0);
// SAFETY: passes everything on to the allocator of the system.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        LIVE.fetch_add(layout.size() as isize, Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size() as isize, Ordering::Relaxed);
        unsafe { System.dealloc(p, layout) }
    }
}
#[global_allocator]
static HEAP: Counting = Counting;

fn pump() {
    let mut msg = MSG::default();
    unsafe {
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            DispatchMessageW(&msg);
        }
    }
}

#[derive(Debug)]
struct Usage {
    gdi: u32,
    user: u32,
    handles: u32,
    private_kb: usize,
    /// Bytes in use by this crate and the test.
    own: isize,
}

fn usage() -> Usage {
    unsafe {
        let process = GetCurrentProcess();
        let mut handles = 0;
        let _ = GetProcessHandleCount(process, &mut handles);
        let mut m = PROCESS_MEMORY_COUNTERS::default();
        let size = size_of_val(&m) as u32;
        let _ = K32GetProcessMemoryInfo(process, &mut m, size);
        Usage {
            gdi: GetGuiResources(process, GR_GDIOBJECTS),
            user: GetGuiResources(process, GR_USEROBJECTS),
            handles,
            private_kb: m.PagefileUsage / 1024,
            own: LIVE.load(Ordering::Relaxed),
        }
    }
}

fn one_window(round: usize, styles: &[UIStyle]) {
    let mut ui = Ui::new(round.is_multiple_of(5));
    *ui.style_mut() = styles[round % styles.len()].clone();
    ui.set_callback(Some(Box::new(|_| {})));
    for life in 0..2 {
        assert!(ui.create(HWND::default(), false), "round {round}: no window");
        ui.set_test_shift(30_000, 0);
        // Emoji bring in Direct3D, which takes longer than everything else together.
        let words = if round.is_multiple_of(25) { &MIXED } else { &PLAIN };
        for i in 0..3 {
            let caret = RECT { left: 100 + 9 * i, top: 200, right: 101 + 9 * i, bottom: 220 };
            ui.update_input_position(caret);
            ui.update(&page(&words[..5 - i as usize], i as usize), &composing());
            ui.show();
        }
        assert!(ui.is_shown(), "round {round}: not shown");
        assert!(ui.test_facts().0 >= 3, "round {round}: not drawn");
        pump();
        if life == 0 {
            ui.destroy(false);
        }
    }
    // One half ends properly, the other half is simply dropped.
    if round.is_multiple_of(2) {
        ui.destroy(true);
    }
    pump();
}

fn run(windows: usize, styles: &[UIStyle]) {
    std::thread::scope(|scope| {
        for thread in 0..THREADS {
            scope.spawn(move || {
                for round in 0..windows / THREADS {
                    one_window(round * THREADS + thread, styles);
                }
            });
        }
    });
}

#[test]
fn two_thousand_windows_leave_nothing_behind() {
    let yaml = Yaml::load(&project_file("testdata/shared19/weasel.yaml"));
    let schemes = yaml.schemes();
    let styles: Vec<UIStyle> = (0..12)
        .map(|i| {
            let scheme = &schemes[i % schemes.len()];
            let mut s = with_layout(style(&yaml, scheme), LayoutType::from(i as i32 % 6));
            if i % 2 == 1 {
                s.shadow_radius = 6;
                s.shadow_color = 0x8000_0000u32 as i32;
            }
            s
        })
        .collect();
    warm_up();
    // The first windows load libraries and fill caches that are meant to stay.
    run(200, &styles);
    let first = usage();
    println!("after 200 windows to warm up: {first:?}");
    let start = Instant::now();
    let (mut settled, mut last) = (None, None);
    for part in 1..=5 {
        run(400, &styles);
        let now = usage();
        println!("after {} more: {now:?}", part * 400);
        settled.get_or_insert(now.private_kb);
        last = Some(now);
    }
    let (settled, last) = (settled.expect("usage"), last.expect("usage"));
    let per_window = start.elapsed() / 2000;
    println!("{per_window:?} per window on {THREADS} threads");
    assert!(last.gdi <= first.gdi + 2, "GDI objects");
    assert!(last.user <= first.user + 2, "windows and other user objects");
    // Direct3D, which the emoji bring in, keeps some threads for a while.
    assert!(last.handles <= first.handles + 100, "handles");
    assert!(last.own <= first.own + 10_000, "our own memory");
    // One small picture lost per window would be 300 MB. Windows may keep a little: under Wine
    // an empty window that has been shown costs 4.5 KB for good, ours or anybody else's. A real Windows fills caches of
    // its own during the first few hundred windows, to about 70 MB, and leaves it at that.
    assert!(last.private_kb <= settled + 16 * 1024, "memory");
}
