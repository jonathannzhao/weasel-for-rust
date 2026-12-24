// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Programs that draw the candidates themselves, like full-screen games and some terminals.
//! They get the list through the framework's UI element interfaces.
mod host;
use host::engine::candidate;
use host::store::{OneThread, checked, report};
use host::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::Ordering::Relaxed;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::TextServices::*;
use windows::core::*;

/// What the game sees and draws.
#[derive(Default)]
struct Screen {
    events: RefCell<Vec<&'static str>>,
    list: RefCell<Vec<String>>,
    selected: Cell<u32>,
    abort_at_next_update: Cell<bool>,
    finalize_at_next_update: Cell<bool>,
    /// The framework's number for the sink.
    cookie: Cell<u32>,
    /// A check of the sink that has failed.
    failed: Cell<Option<Box<dyn std::any::Any + Send>>>,
}

#[implement(ITfUIElementSink, Agile = false)]
struct Game(OneThread<(ITfUIElementMgr, Rc<Screen>)>);
impl ITfUIElementSink_Impl for Game_Impl {
    fn BeginUIElement(&self, _: u32, show: *mut BOOL) -> Result<()> {
        self.0.0.1.events.borrow_mut().push("begin");
        unsafe { *show = false.into() }; // "I draw this myself"
        Ok(())
    }
    fn UpdateUIElement(&self, id: u32) -> Result<()> {
        let (manager, screen) = &self.0.0;
        screen.events.borrow_mut().push("update");
        checked(&screen.failed, || self.look(manager, screen, id).unwrap());
        Ok(())
    }
    fn EndUIElement(&self, _: u32) -> Result<()> {
        self.0.0.1.events.borrow_mut().push("end");
        Ok(())
    }
}
impl Game_Impl {
    /// What the game does when it is told that the list has changed.
    fn look(&self, manager: &ITfUIElementMgr, screen: &Screen, id: u32) -> Result<()> {
        unsafe {
            let element = manager.GetUIElement(id)?;
            assert_eq!(element.GetDescription()?, "Candidate List");
            let list: ITfCandidateListUIElement = element.cast()?;
            assert_ne!(list.GetUpdatedFlags()? & TF_CLUIE_STRING, 0);
            assert!(list.GetDocumentMgr().is_ok());
            let n = list.GetCount()?;
            *screen.list.borrow_mut() = (0..n).map(|i| String::from_utf16_lossy(&list.GetString(i).unwrap())).collect();
            assert!(list.GetString(n).is_err());
            screen.selected.set(list.GetSelection()?);
            let (mut page, mut pages) = ([9u32], 0);
            list.GetPageIndex(&mut page, &mut pages)?;
            assert_eq!((page[0], pages, list.GetCurrentPage()?), (0, 1, 0));
            assert!(!list.IsShown()?.as_bool());
            let act: ITfCandidateListUIElementBehavior = element.cast()?;
            if screen.abort_at_next_update.take() {
                act.Abort()?;
            }
            if screen.finalize_at_next_update.take() {
                act.SetSelection(2)?;
                assert_eq!(list.GetSelection()?, 2);
                act.Finalize()?;
            }
        }
        Ok(())
    }
}

fn game(h: &Host) -> Rc<Screen> {
    let screen = Rc::new(Screen::default());
    let sink: IUnknown = Game(OneThread((h.tm.cast().unwrap(), screen.clone()))).into();
    let cookie = unsafe { h.tm.cast::<ITfSource>().unwrap().AdviseSink(&ITfUIElementSink::IID, &sink).unwrap() };
    screen.cookie.set(cookie);
    screen
}

#[test]
#[ignore = "needs UI elements, see on_windows.cmd"]
fn a_game_gets_the_candidates_and_we_show_no_window() {
    for inline in [false, true] {
        let h = Host::with(|s| s.shared.inline_preedit.store(inline, Relaxed));
        let screen = game(&h);
        h.keys("nihao");
        assert_eq!(screen.list.borrow()[0], "你好");
        assert_eq!(screen.list.borrow().len(), 5);
        assert_eq!(h.window.created.get(), 0, "no window of ours over a full-screen game");
        h.press(VK_DOWN);
        assert_eq!(screen.selected.get(), 1);
        h.press(VK_UP);
        h.keys(" ");
        assert_eq!(h.text(), "你好");
        let events = screen.events.take();
        assert_eq!((events.first(), events.last()), (Some(&"begin"), Some(&"end")));
        assert_eq!(events.iter().filter(|e| **e == "begin").count(), 1);
        h.assert_idle();
        assert!(!h.press(VK_SPACE) && !h.press(VK_BACK));
        // the next word opens a new element
        h.keys("ni2");
        assert_eq!(h.text(), format!("你好{}", candidate("ni", 0, 1)));
        assert_eq!(screen.events.borrow().iter().filter(|e| **e == "begin").count(), 1);
        report(&screen.failed);
    }
}

#[test]
#[ignore = "needs UI elements, see on_windows.cmd"]
fn a_game_that_knows_no_positions_still_gets_every_update() {
    let h = Host::new();
    let screen = game(&h);
    h.doc().quirks.no_layout_ever.set(true);
    for (typed, letter) in [("n", b'N'), ("ni", b'I')] {
        // right away, without waiting for a layout that never comes
        h.send(VIRTUAL_KEY(letter as u16), DOWN);
        assert_eq!(screen.list.borrow()[0], candidate(typed, 0, 0));
        h.send(VIRTUAL_KEY(letter as u16), UP);
    }
    report(&screen.failed);
}

#[test]
#[ignore = "needs UI elements, see on_windows.cmd"]
fn calling_back_in_the_middle_of_an_update() {
    let h = Host::new();
    let screen = game(&h);
    h.keys("ni");
    screen.abort_at_next_update.set(true);
    h.keys("h");
    assert!(!screen.abort_at_next_update.get(), "Abort was called, and went through");
    assert_eq!(h.text(), "");
    h.assert_idle();
    assert!(!h.press(VK_BACK), "nothing is composed any more, here or on the server");
    h.keys("nihao ");
    assert_eq!(h.text(), "你好");
    // like the original, Finalize only closes the window; the word goes on
    h.keys("ni");
    screen.finalize_at_next_update.set(true);
    h.keys("hao ");
    assert_eq!(h.text(), "你好你好");
    h.assert_idle();
    report(&screen.failed);
}

#[test]
#[ignore = "needs UI elements, see on_windows.cmd"]
fn the_newer_interface_is_there_as_well() {
    let h = Host::new();
    h.keys("ni");
    unsafe {
        let m: ITfUIElementMgr = h.tm.cast().unwrap();
        let mut one = [None];
        let mut n = 0;
        m.EnumUIElements().unwrap().Next(&mut one, &mut n).unwrap();
        let mine = one[0].take().unwrap();
        let e: ITfIntegratableCandidateListUIElement = mine.cast().unwrap();
        assert_eq!(e.GetSelectionStyle().unwrap(), STYLE_ACTIVE_SELECTION);
        assert!(e.ShowCandidateNumbers().unwrap().as_bool());
        // hiding and showing our window from outside
        assert!(mine.IsShown().unwrap().as_bool());
        mine.Show(false).unwrap();
        assert!(!h.window.shown.get());
        mine.Show(true).unwrap();
        assert!(h.window.shown.get());
        assert!(e.FinalizeExactCompositionString().is_err(), "not implemented, but it ends the composition");
        assert_eq!(h.compositions(), 0);
    }
}

#[test]
#[ignore = "needs UI elements, see on_windows.cmd"]
fn our_window_comes_back_when_the_program_stops_drawing() {
    let h = Host::new();
    let screen = game(&h);
    h.keys("ni ");
    assert_eq!(h.window.created.get(), 0);
    unsafe { h.tm.cast::<ITfSource>().unwrap().UnadviseSink(screen.cookie.get()).unwrap() };
    screen.events.take();
    h.keys("ni");
    assert!(h.window.shown.get(), "the same thread now has an ordinary text field");
    assert_eq!(*screen.events.borrow(), [""; 0]);
    h.keys(" ");
    h.assert_idle();
    report(&screen.failed);
}
