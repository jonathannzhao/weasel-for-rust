// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Port of gear/memory: learning from what is committed.
use crate::candidate::*;
use crate::composition::*;
use crate::engine::*;
use crate::env;
use crate::key;
use crate::sym;
use crate::sym::Sym;
use rime_dict::dictionary::Dictionary;
use rime_dict::user::UserDictionary;
use rime_dict::{Code, DictEntry};
use std::rc::{Rc, Weak};

pub struct Memory {
    pub dict: Option<Rc<Dictionary>>,
    pub user_dict: Option<UserDictionary>,
    /// Name of the user dictionary: phrases carry it, so that each dictionary learns its own.
    pub language: Option<Sym>,
}
impl Memory {
    pub fn new(t: &Ticket) -> Memory {
        let dict = t.engine.env.dictionary(t);
        let user_dict = t.engine.env.user_dictionary(t, dict.as_ref());
        let name = match (&user_dict, &dict) {
            (Some(u), _) => Some(u.name()),
            (None, Some(d)) => Some(env::language_component(&d.name)),
            _ => None,
        };
        Memory { language: name.map(env::language), dict, user_dict }
    }
    pub fn start_session(&self) -> bool {
        self.user_dict.as_ref().is_some_and(|u| u.new_transaction())
    }
    pub fn finish_session(&self) -> bool {
        self.user_dict.as_ref().is_some_and(|u| u.commit_pending_transaction())
    }
    pub fn discard_session(&self) -> bool {
        self.user_dict.as_ref().is_some_and(|u| u.revert_recent_transaction())
    }
    /// Language::intelligible: did this phrase come from our dictionary?
    pub fn recognizes(&self, c: &Candidate) -> bool {
        c.as_phrase().is_some_and(|p| p.language.is_some() && p.language == self.language)
    }
}

/// Words selected one after another that become one new word.
#[derive(Default, Clone)]
pub struct CommitEntry {
    pub text: String,
    pub code: Code,
    pub elements: Vec<DictEntry>,
}
impl CommitEntry {
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }
    pub fn clear(&mut self) {
        *self = Default::default();
    }
    pub fn append_phrase(&mut self, p: &Phrase) {
        self.text.push_str(&p.entry.text);
        self.code.extend(p.entry.code.iter().copied());
        match &p.sentence {
            Some(s) => self.elements.extend(s.components.iter().cloned()),
            None => self.elements.push(p.entry.clone()),
        }
    }
    /// Number of syllables.
    pub fn length(&self) -> usize {
        self.elements.iter().map(|e| e.code.len()).sum()
    }
    /// The whole as one word.
    pub fn to_entry(&self) -> DictEntry {
        DictEntry { text: self.text.as_str().into(), code: self.code.clone(), ..Default::default() }
    }
}

pub trait Memorize: 'static {
    fn memory(&self) -> &Memory;
    /// Something is about to be committed.
    fn begin(&self) {}
    /// All segments have been processed.
    fn end(&self, _engine: &Engine) {}
    /// The last commit has been taken back.
    fn forget(&self) {}
    /// The user does not want to see this candidate again.
    fn reject(&self, _candidate: &Candidate) {}
    /// Updates the user dictionary.
    fn memorize(&self, engine: &Engine, entry: &CommitEntry) -> bool;
    /// CommitEntry::Save
    fn save(&self, engine: &Engine, entry: &CommitEntry) -> bool {
        !entry.is_empty() && self.memorize(engine, entry)
    }
    fn process_segment_on_commit(&self, engine: &Engine, entry: &mut CommitEntry, seg: &Segment) {
        let phrase = seg.selected_candidate().map(|c| Candidate::genuine(&c));
        let recognized = phrase.as_ref().filter(|p| self.memory().recognizes(p)).and_then(|p| p.as_phrase());
        if let Some(p) = recognized {
            entry.append_phrase(p);
        }
        if recognized.is_none() || seg.status >= Status::Confirmed {
            self.save(engine, entry);
            entry.clear();
        }
    }
}

struct Learner<T: Memorize>(Weak<T>);
impl<T: Memorize> Listener for Learner<T> {
    fn on_event(&self, engine: &Engine, event: Event) {
        let Some(t) = self.0.upgrade() else { return };
        let Some(user_dict) = t.memory().user_dict.as_ref().filter(|u| !u.readonly()) else { return };
        match event {
            // `private_mode` is set for password fields, private browser windows and the like
            Event::Commit if !engine.get_option(sym!("private_mode")) => {
                t.memory().start_session();
                t.begin();
                let mut entry = CommitEntry::default();
                let segments = engine.composition.borrow().segments.clone();
                for seg in &segments {
                    t.process_segment_on_commit(engine, &mut entry, seg);
                }
                t.end(engine);
            }
            Event::Delete if engine.has_menu() => {
                let Some(c) = engine.selected_candidate().map(|c| Candidate::genuine(&c)) else { return };
                if t.memory().recognizes(&c)
                    && let Some(p) = c.as_phrase()
                {
                    user_dict.update_entry(&p.entry, -1);
                    t.reject(&c);
                    engine.refresh_non_confirmed_composition();
                }
            }
            Event::UnhandledKey(k) if k.modifier & !key::SHIFT == 0 => {
                // BackSpace right after a commit: forget about it
                if k.keycode == key::XK_BackSpace && t.memory().discard_session() {
                    t.forget();
                } else {
                    t.memory().finish_session();
                }
            }
            _ => {}
        }
    }
}

/// Lets a translator learn; keep the result as long as it lives.
#[must_use]
pub fn connect<T: Memorize>(engine: &Engine, t: &Rc<T>) -> Rc<dyn Listener> {
    let l: Rc<dyn Listener> = Rc::new(Learner(Rc::downgrade(t)));
    for k in [EventKind::Commit, EventKind::Delete, EventKind::UnhandledKey] {
        engine.subscribe(k, Rc::downgrade(&l));
    }
    l
}
