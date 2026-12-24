// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Port of gear/speller.{h,cc}: adds letters to the input, and selects automatically where a schema
//! asks for it.
use super::{ByteSet, Spelling};
use crate::candidate::*;
use crate::composition::Segment;
use crate::engine::*;
use crate::key::*;
use crate::sym;
use rime_dict::regex::Regex;
use std::rc::Rc;

/// When to clear input that has no candidates.
#[derive(Clone, Copy, PartialEq)]
enum AutoClear {
    /// As soon as that is the case.
    Auto,
    /// With the next key.
    Manual,
    /// With the next key when the input has the maximum length.
    MaxLength,
}

struct Speller {
    spelling: Spelling,
    delimiters: ByteSet,
    max_code_length: i32,
    auto_select: bool,
    use_space: bool,
    auto_select_pattern: Option<Regex>,
    auto_clear: Option<AutoClear>,
}

pub fn create(t: &Ticket) -> Rc<dyn Processor> {
    let config = &t.schema.config;
    let auto_select_pattern = config.get_str("speller/auto_select_pattern").and_then(|p| {
        // the C++ dies of an invalid pattern
        Regex::new_full(p).map_err(|e| t.engine.env.log(&format!("invalid auto_select_pattern /{p}/: {e}"))).ok()
    });
    Rc::new(Speller {
        spelling: Spelling::load(config),
        delimiters: ByteSet::of(config.get_str("speller/delimiter").unwrap_or("")),
        max_code_length: config.get_int("speller/max_code_length").unwrap_or(0),
        auto_select: config.get_bool("speller/auto_select").unwrap_or(false),
        use_space: config.get_bool("speller/use_space").unwrap_or(false),
        auto_select_pattern,
        auto_clear: match config.get_str("speller/auto_clear") {
            Some("auto") => Some(AutoClear::Auto),
            Some("manual") => Some(AutoClear::Manual),
            Some("max_length") => Some(AutoClear::MaxLength),
            _ => None,
        },
    })
}

impl Processor for Speller {
    fn process_key_event(&self, engine: &Engine, key: &KeyEvent) -> ProcessResult {
        let Ok(ch @ 0x20..0x7f) = u8::try_from(key.keycode) else { return ProcessResult::Noop };
        let class = self.spelling.of(ch);
        if class & (Spelling::LETTER | Spelling::DELIMITER) == 0
            || key.modifier & (RELEASE | CONTROL | ALT | SUPER) != 0
            || ch == b' ' && (!self.use_space || key.shift())
        {
            return ProcessResult::Noop;
        }
        let is_initial = class & Spelling::INITIAL != 0;
        if !is_initial && self.is_expecting_an_initial(engine) {
            return ProcessResult::Noop;
        }
        // input beyond the maximum length selects even without auto_select
        let selected = is_initial && self.auto_select_at_max_code_length(engine);
        if !selected && matches!(self.auto_clear, Some(AutoClear::MaxLength | AutoClear::Manual)) {
            self.auto_clear(engine);
        }
        // the conversion so far, in case it has to be restored
        let previous = (self.auto_select && engine.has_menu())
            .then(|| engine.composition.borrow().last().cloned())
            .flatten()
            .unwrap_or_default();
        engine.push_input_char(ch as char);
        engine.begin_editing();
        if self.auto_select_previous_match(engine, previous)
            && !is_initial
            && engine.composition.borrow().current_segment_length() == 1
        {
            // only this key is left, and nothing begins with it: let others have it
            engine.pop_input(1);
            return ProcessResult::Noop;
        }
        if !self.auto_select_unique_candidate(engine) && self.auto_clear == Some(AutoClear::Auto) {
            self.auto_clear(engine);
        }
        ProcessResult::Accepted
    }
}

impl Speller {
    fn is_expecting_an_initial(&self, engine: &Engine) -> bool {
        let caret = engine.caret_pos();
        if caret == 0 || caret == engine.composition.borrow().current_start() {
            return true;
        }
        let previous = engine.input().as_bytes().get(caret - 1).map_or(0, |b| self.spelling.of(*b));
        previous & Spelling::FINAL != 0 || previous & Spelling::LETTER == 0
    }
    fn has_reached_max_code_length(&self, cand: &Candidate) -> bool {
        (cand.end.get() as i64 - cand.start.get() as i64) >= self.max_code_length as i64
    }
    /// A word of a table, not a sentence or a prediction, that stands for the input to its end.
    fn is_auto_selectable(&self, cand: &CandRef, input: &str) -> bool {
        if cand.end.get() != input.len() {
            return false;
        }
        let genuine = Candidate::genuine(cand);
        let ty = genuine.ty.get();
        (ty == sym!("table") || ty == sym!("user_table") || matches!(genuine.body, Body::Simple { .. }))
            && !input.as_bytes().iter().skip(cand.start.get()).any(|b| self.delimiters.contains(*b))
    }
    fn auto_select_at_max_code_length(&self, engine: &Engine) -> bool {
        if self.max_code_length <= 0 || !engine.has_menu() {
            return false;
        }
        let selectable = engine
            .selected_candidate()
            .is_some_and(|c| self.has_reached_max_code_length(&c) && self.is_auto_selectable(&c, &engine.input()));
        if selectable {
            engine.confirm_current_selection();
        }
        selectable
    }
    fn auto_select_unique_candidate(&self, engine: &Engine) -> bool {
        if !self.auto_select {
            return false;
        }
        let Some(menu) = engine.menu() else { return false };
        if menu.prepare(2) != 1 {
            return false;
        }
        let Some(cand) = engine.selected_candidate() else { return false };
        let selectable = {
            let input = engine.input();
            let (start, end) = (cand.start.get(), cand.end.get());
            let matches_pattern = match &self.auto_select_pattern {
                // any length will do if none is set
                None => self.max_code_length == 0 || self.has_reached_max_code_length(&cand),
                // sic: the end is used as a length
                Some(p) => input.get(start..(start + end).min(input.len())).is_some_and(|code| p.is_match(code)),
            };
            matches_pattern && self.is_auto_selectable(&cand, &input)
        };
        if selectable {
            engine.confirm_current_selection();
        }
        selectable
    }
    /// When a key leaves no candidates, the ones before it are selected and the key begins a new word.
    fn auto_select_previous_match(&self, engine: &Engine, previous: Segment) -> bool {
        if !self.auto_select || self.max_code_length > 0 || self.auto_select_pattern.is_some() {
            return false;
        }
        if engine.has_menu() || previous.menu.is_none() {
            return false;
        }
        let (start, end) = (previous.start, previous.end);
        let input = engine.input().to_string();
        let converted = input.get(..end).unwrap_or(&input);
        if !previous.selected_candidate().is_some_and(|c| self.is_auto_selectable(&c, converted)) {
            return self.find_earlier_match(engine, start, end);
        }
        {
            let mut comp = engine.composition.borrow_mut();
            comp.pop();
            comp.push(previous);
        }
        engine.confirm_current_selection();
        if engine.get_option(sym!("_auto_commit")) {
            engine.set_input(converted);
            engine.commit();
            engine.set_input(input.get(end..).unwrap_or(""));
        }
        true
    }
    fn find_earlier_match(&self, engine: &Engine, start: usize, end: usize) -> bool {
        if end <= start + 1 {
            return false;
        }
        let input = engine.input().to_string();
        for end in (start + 1..end).rev() {
            let Some(converted) = input.get(..end) else { continue };
            engine.set_input(converted);
            if !engine.has_menu() {
                break;
            }
            if !engine.selected_candidate().is_some_and(|c| self.is_auto_selectable(&c, converted)) {
                continue;
            }
            let mut rest_starts_at = end;
            if engine.get_option(sym!("_auto_commit")) {
                engine.commit();
                engine.set_input(&input[end..]);
                rest_starts_at = 0;
            } else {
                engine.confirm_current_selection();
                engine.set_input(&input);
            }
            if !engine.has_menu() {
                let (start, end) = {
                    let comp = engine.composition.borrow();
                    (comp.current_start(), comp.current_end())
                };
                if start == rest_starts_at {
                    self.find_earlier_match(engine, start, end); // continue splitting
                }
            }
            return true;
        }
        engine.set_input(&input);
        false
    }
    fn auto_clear(&self, engine: &Engine) -> bool {
        let Some(method) = self.auto_clear.filter(|_| !engine.has_menu()) else { return false };
        if method == AutoClear::MaxLength
            && self.max_code_length != 0
            && (engine.input_len() as u64) < self.max_code_length as i64 as u64
        {
            return false;
        }
        engine.clear();
        true
    }
}
