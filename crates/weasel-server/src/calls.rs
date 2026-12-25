// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! What other programs of ours can ask besides typing, in one way for everything: `Request::Call` with a word and what belongs
//! to it, tabs in between; the answer is lines of the same kind. A program that wants something new needs a new word, not a new
//! kind of message.
//!
//! | asked | answered |
//! |---|---|
//! | `look` | reads weasel.yaml again; the next key of every program shows the new look |
//! | `stats` | `keys`, `microseconds` (all keys together), `chosen`, `lifted` (see `Tally`), `network` (1 if there is one), `today` and `all` (characters typed), `week` (the last seven days, today last) |
//! | `think` text letters | for each word that would come first with or without the network: text, score, score without it |
//! | `menu` | shows the menu beside the mouse; with x and y, there |
use crate::answer::utf16;
use crate::server::{MenuState, Server};
use rime_core::env::Env;
use rime_core::key::KeyEvent;
use rime_core::session::{MenuView, Session};
use rime_core::sym;
use std::fmt::Write;
use std::rc::Rc;
use std::time::Instant;
use weasel_ipc::Response;
use weasel_ipc::types::{CandidateInfo, Text};

/// Beside a word that is first only because the network has read what stands before it.
const LIFTED: &str = "✦";
/// So many words of each kind are told by `think`.
const TOLD: usize = 6;
/// Letters that `think` takes; more would keep the user waiting.
const LETTERS: usize = 40;
const SCRIPTS: [&str; 4] = ["zh_hans", "zh_hant", "zh_hant_hk", "zh_hant_tw"];

/// Marks the first word if the network has brought it there.
pub fn mark_lifted(info: &mut CandidateInfo, menu: Option<&MenuView>, env: &Rc<Env>) {
    let Some(first) = menu.filter(|m| m.page_no == 0).and_then(|m| m.candidates.first()) else { return };
    let free = info.comments.first().is_some_and(|c| c.is_empty());
    if free && env.choosers().iter().any(|c| c.borrow().is_lifted(&first.text())) {
        info.comments[0] = Text::new(utf16(LIFTED));
    }
}

impl Server {
    /// Counts a key and the time it takes.
    pub(crate) fn timed(&mut self, key: impl FnOnce(&mut Server) -> Response) -> Response {
        let began = Instant::now();
        let answer = key(self);
        if answer.result != 0 {
            self.keys = (self.keys.0 + 1, self.keys.1 + began.elapsed().as_micros() as u64);
        }
        answer
    }
    pub(crate) fn call(&mut self, id: u32, text: &str) -> Option<String> {
        let mut words = text.split('\t');
        match (words.next()?, words.next(), words.next()) {
            ("look", None, None) => {
                self.reload_look();
                Some(String::new())
            }
            ("stats", None, None) => {
                let choosers = self.env().map(|e| e.choosers()).unwrap_or_default();
                let tally = choosers.first().map(|c| c.borrow().tally).unwrap_or_default();
                let network = !choosers.is_empty() as u8;
                let today = crate::days::today();
                let week: Vec<String> = (0..7).rev().map(|back| self.days.on(today - back).to_string()).collect();
                Some(format!(
                    "keys\t{}\nmicroseconds\t{}\nchosen\t{}\nlifted\t{}\nnetwork\t{network}\ntoday\t{}\nall\t{}\nweek\t{}\n",
                    self.keys.0,
                    self.keys.1,
                    tally.chosen,
                    tally.lifted,
                    self.days.on(today),
                    self.days.all(),
                    week.join(" ")
                ))
            }
            ("think", Some(before), Some(letters)) => self.think(before, letters),
            ("menu", None, None) => {
                let mut p = Default::default();
                let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut p) };
                self.ask_for_menu(id, (p.x, p.y));
                Some(String::new())
            }
            ("menu", Some(x), Some(y)) => {
                self.ask_for_menu(id, (x.parse().ok()?, y.parse().ok()?));
                Some(String::new())
            }
            _ => None,
        }
    }
    pub(crate) fn ask_for_menu(&mut self, id: u32, at: (i32, i32)) {
        let mut state = MenuState { at, ..Default::default() };
        if let Some(e) = self.engine_of(id) {
            state.ascii_mode = e.get_option(sym!("ascii_mode"));
            state.full_shape = e.get_option(sym!("full_shape"));
            state.traditional = SCRIPTS[1..].iter().any(|s| e.get_option(rime_core::sym::Sym::new(s)));
        }
        self.show_menu(state);
    }
    /// Simplified or traditional characters, in the way of the schema that is in use.
    pub fn set_script(&mut self, traditional: bool) {
        let wanted = SCRIPTS[traditional as usize];
        for s in SCRIPTS {
            self.set_option(0, s, s == wanted);
        }
    }
    /// Types the letters after that text, in a session of its own that learns nothing.
    fn think(&mut self, before: &str, letters: &str) -> Option<String> {
        if letters.len() > LETTERS || !letters.bytes().all(|b| b.is_ascii_lowercase()) {
            return None;
        }
        let env = self.env()?.clone();
        let session = Session::new(&env, Rc::new(|_, _| {}));
        session.active().set_option("private_mode", true);
        let chooser = env.choosers().first()?.clone();
        session.set_text_before(Some(before));
        while session.prepare() {}
        let began = Instant::now();
        for (i, b) in letters.bytes().enumerate() {
            if i + 1 == letters.len() {
                chooser.borrow_mut().reasons = Some(Vec::new());
            }
            session.process_key(KeyEvent::new(b as u32, 0));
            let _ = session.context();
        }
        let took = began.elapsed().as_micros();
        let list = chooser.borrow_mut().reasons.take().unwrap_or_default();
        session.clear_composition();
        let mut plain: Vec<usize> = (0..list.len()).collect();
        plain.sort_by(|&a, &b| list[b].plain.total_cmp(&list[a].plain));
        let mut out = format!("microseconds\t{took}\n");
        for i in (0..list.len()).filter(|i| *i < TOLD || plain[..TOLD.min(plain.len())].contains(i)) {
            let _ = writeln!(out, "{}\t{:.3}\t{:.3}", list[i].text, list[i].score, list[i].plain);
        }
        Some(out)
    }
}
