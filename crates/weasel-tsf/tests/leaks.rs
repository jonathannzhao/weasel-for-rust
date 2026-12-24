// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Switching the input method on and off a hundred times leaves nothing behind.
//! Alone in its file, because the counters are per process.
mod host;
use host::*;
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicIsize, Ordering};
use weasel_tsf::sta::objects_alive;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::TextServices::*;
use windows::core::*;

/// Counts what this program, and with it the text service, has allocated right now. The
/// process as a whole also contains the framework's own caches.
struct Counting;
static LIVE: AtomicIsize = AtomicIsize::new(0);
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        LIVE.fetch_add(l.size() as isize, Ordering::Relaxed);
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        LIVE.fetch_sub(l.size() as isize, Ordering::Relaxed);
        unsafe { System.dealloc(p, l) }
    }
}
#[global_allocator]
static COUNTING: Counting = Counting;

#[derive(Debug, Clone, Copy)]
struct Usage {
    our_bytes: isize,
    handles: u32,
    user: u32,
    gdi: u32,
}
fn usage() -> Usage {
    unsafe {
        let me = GetCurrentProcess();
        let mut handles = 0;
        GetProcessHandleCount(me, &mut handles).unwrap();
        Usage {
            our_bytes: LIVE.load(Ordering::Relaxed),
            handles,
            user: GetGuiResources(me, GR_USEROBJECTS),
            gdi: GetGuiResources(me, GR_GDIOBJECTS),
        }
    }
}

/// Uses everything that owns something: window, timer, button, icon, compartments, session.
/// The first icon ever made costs a process four GDI objects for good, whoever makes it;
/// asking for one here puts them into the measurement taken before.
fn work(h: &Host) {
    unsafe {
        if let Ok(m) = h.tm.cast::<ITfLangBarItemMgr>() {
            let button: ITfLangBarItemButton = m.GetItem(&GUID_LBI_INPUTMODE).unwrap().cast().unwrap();
            windows::Win32::UI::WindowsAndMessaging::DestroyIcon(button.GetIcon().unwrap()).unwrap();
        }
    }
    h.keys("nihao ");
    h.doc().quirks.no_layout_ever.set(true);
    h.keys("ni");
    pump_for(35);
    h.doc().quirks.no_layout_ever.set(false);
    h.window.mouse(weasel_tsf::ui::UiEvent { hover: Some(1), ..Default::default() });
    // leave in the middle of a word every time
}

#[test]
fn a_hundred_times_on_and_off() {
    // warm up: the framework and COM keep things for themselves the first few times
    for _ in 0..10 {
        work(&Host::readable());
        pump();
    }
    assert_eq!(objects_alive(), 0, "objects left after warming up");
    let before = usage();
    for _ in 0..100 {
        let h = Host::readable();
        work(&h);
        assert!(objects_alive() > 0);
        let sessions = h.server.shared.clone();
        drop(h);
        pump();
        assert_eq!(objects_alive(), 0, "every COM object must be released");
        assert_eq!(sessions.sessions.load(Ordering::Relaxed), 0, "and the session closed");
    }
    let after = usage();
    println!("framework cycles: before {before:?}\n                   after  {after:?}");
    assert!(after.handles <= before.handles + 5, "{before:?} {after:?}");
    assert!(after.user <= before.user + 2 && after.gdi <= before.gdi + 2, "{before:?} {after:?}");
    assert!(after.our_bytes <= before.our_bytes + 1000, "{before:?} {after:?}");

    // the same object switched on and off, as when the user cycles through input methods
    let h = Host::readable();
    work(&h);
    let tip: ITfTextInputProcessorEx = h.service.cast().unwrap();
    let cycle = || {
        unsafe {
            tip.Deactivate().unwrap();
            assert!(!h.press(VK_SPACE), "switched off: keys pass");
            tip.ActivateEx(&h.tm, h.tid, 0).unwrap();
        }
        h.keys("hao ");
        assert!(h.text().ends_with('好'));
        // what the test itself collects does not count
        h.server.shared.clear();
        h.doc().log.borrow_mut().clear();
    };
    cycle(); // so that both measurements are taken between words
    let before = (usage(), objects_alive());
    for _ in 0..100 {
        cycle();
    }
    let after = (usage(), objects_alive());
    println!("same object: before {before:?}\n             after  {after:?}");
    assert_eq!(before.1, after.1);
    assert!(after.0.handles <= before.0.handles + 5 && after.0.user <= before.0.user + 2);
    // the document grew by two characters per round
    assert!(after.0.our_bytes <= before.0.our_bytes + 1500, "{before:?} {after:?}");
}
