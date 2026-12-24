// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Port of gear/recognizer.{h,cc}: patterns of input that are not spelled in the usual alphabet.
use super::pattern_filter::{FIRST, Filter};
use crate::composition::Composition;
use crate::engine::*;
use crate::key::*;
use crate::sym::Sym;
use rime_config::Item;
use rime_dict::regex::Regex;
use std::cell::RefCell;
use std::rc::{Rc, Weak};

struct Compiled {
    /// In the order of the tags.
    patterns: Vec<(Sym, Regex)>,
    filter: Option<Filter>,
}

/// RecognizerPatterns. Shared by the processor and the segmentor of the same schema.
pub struct Patterns {
    compiled: Rc<Compiled>,
    /// Text that the filter has read, and its states: one per character plus the first. Input grows by one
    /// character per key, so that only that one has to be read.
    progress: RefCell<(Vec<u8>, Vec<u16>)>,
}

pub struct Match {
    pub tag: Sym,
    pub start: usize,
    pub end: usize,
}

impl Patterns {
    pub fn load(t: &Ticket, name_space: &str) -> Patterns {
        thread_local! {
            // every input session creates its own components from the same few schemas
            static KNOWN: RefCell<Vec<(Item, Weak<Compiled>)>> = const { RefCell::new(Vec::new()) };
        }
        let item = t.schema.config.get_item(&format!("{name_space}/patterns"));
        let same = |other: &Item| matches!((&item.0, &other.0), (Some(a), Some(b)) if std::sync::Arc::ptr_eq(a, b));
        let known = KNOWN.with_borrow_mut(|k| {
            k.retain(|x| x.1.strong_count() > 0);
            k.iter().find(|x| same(&x.0)).and_then(|x| x.1.upgrade())
        });
        let compiled = known.unwrap_or_else(|| {
            let c = Rc::new(Self::compile(t, &item));
            KNOWN.with_borrow_mut(|k| k.push((item.clone(), Rc::downgrade(&c))));
            c
        });
        Patterns { compiled, progress: RefCell::new((Vec::new(), vec![FIRST])) }
    }
    fn compile(t: &Ticket, item: &Item) -> Compiled {
        let mut patterns = Vec::new();
        for (tag, pattern) in item.as_map().into_iter().flatten() {
            let Some(pattern) = pattern.as_str() else { continue };
            match Regex::new(pattern) {
                Ok(r) => patterns.push((Sym::new(tag), r)),
                Err(e) => t.engine.env.log(&format!("error parsing pattern /{pattern}/: {e}")),
            }
        }
        Compiled { filter: Filter::new(patterns.iter().map(|p| p.1.source())), patterns }
    }
    pub fn is_empty(&self) -> bool {
        self.compiled.patterns.is_empty()
    }
    /// Which patterns may match at the end of `text` followed by `extra`.
    fn candidates(&self, text: &str, extra: Option<u8>) -> u64 {
        let Some(filter) = &self.compiled.filter else { return u64::MAX };
        let text = text.as_bytes();
        let (read, states) = &mut *self.progress.borrow_mut();
        if !text.starts_with(read) {
            let same = read.iter().zip(text).take_while(|(a, b)| a == b).count();
            read.truncate(same);
            states.truncate(same + 1);
        }
        let mut state = states.last().copied().unwrap_or(FIRST);
        for &b in &text[read.len()..] {
            state = filter.step(state, b);
            read.push(b);
            states.push(state);
        }
        if let Some(b) = extra {
            state = filter.step(state, b);
        }
        filter.accepts(state)
    }
    /// RecognizerPatterns::GetMatch on `input` followed by `extra`.
    pub fn find(&self, input: &str, extra: Option<u8>, segmentation: &Composition) -> Option<Match> {
        let j = segmentation.current_end();
        let k = segmentation.confirmed_position();
        let active = input.get(k..)?;
        let mut candidates = self.candidates(active, extra);
        if candidates == 0 {
            return None;
        }
        let mut text = active.to_string();
        text.extend(extra.map(char::from));
        for (i, (tag, pattern)) in self.compiled.patterns.iter().enumerate() {
            if candidates == 0 {
                break;
            }
            if i < 64 {
                let maybe = candidates & 1 != 0;
                // the last bit stands for all patterns that follow
                candidates = if i < 63 { candidates >> 1 } else { candidates };
                if !maybe {
                    continue;
                }
            }
            // only the leftmost match counts, even if a later one would reach the end
            let Some((start, end)) = pattern.find(&text) else { continue };
            if end != text.len() {
                continue;
            }
            let (start, end) = (k + start, k + end);
            if start == j || segmentation.iter().take_while(|s| start >= s.start).any(|s| start == s.start) {
                // sic: an empty match counts as no match, and ends the search
                return (start < end).then_some(Match { tag: *tag, start, end });
            }
        }
        None
    }
}

struct Recognizer {
    patterns: Patterns,
    use_space: bool,
}

pub fn create(t: &Ticket) -> Rc<dyn Processor> {
    let name_space = if t.name_space == "processor" { "recognizer" } else { &t.name_space };
    Rc::new(Recognizer {
        patterns: Patterns::load(t, name_space),
        use_space: t.schema.config.get_bool(&format!("{name_space}/use_space")).unwrap_or(false),
    })
}

impl Processor for Recognizer {
    fn process_key_event(&self, engine: &Engine, key: &KeyEvent) -> ProcessResult {
        let Ok(ch @ b' '..0x80) = u8::try_from(key.keycode) else { return ProcessResult::Noop };
        if self.patterns.is_empty()
            || key.modifier & (CONTROL | ALT | SUPER | RELEASE) != 0
            || ch == b' ' && !self.use_space
        {
            return ProcessResult::Noop;
        }
        // matches against the input with the incoming character at its end
        if self.patterns.find(&engine.input(), Some(ch), &engine.composition.borrow()).is_none() {
            return ProcessResult::Noop;
        }
        engine.push_input_char(ch as char);
        ProcessResult::Accepted
    }
}
