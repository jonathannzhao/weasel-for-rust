// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Port of gear/navigator.{h,cc}: moving the caret by characters and syllables.
use super::ByteSet;
use super::keymap::{Actions, Fallback, Keymap};
use crate::candidate::{Candidate, Spans};
use crate::composition::Status;
use crate::engine::*;
use crate::key::*;
use crate::sym;
use std::cell::RefCell;
use std::rc::Rc;

struct Navigator {
    horizontal: Keymap<Navigator>,
    vertical: Keymap<Navigator>,
    delimiters: ByteSet,
    /// `syllable_jump_position: before_delimiter`; the default is after it.
    stop_before_delimiter: bool,
    /// The input that the syllables below belong to.
    input: RefCell<String>,
    spans: RefCell<Spans>,
}

const ACTIONS: &Actions<Navigator> = &[
    ("rewind", |n, e| n.by_span(e, Direction::Left)),
    ("forward", |n, e| n.by_span(e, Direction::Right)),
    ("left_by_char", |n, e| n.go(e, |n, e| n.move_left(e) || n.go_to_end(e))),
    ("right_by_char", |n, e| n.go(e, |n, e| n.move_right(e) || n.go_home(e))),
    ("left_by_syllable", |n, e| n.go(e, |n, e| n.jump_left(e, confirmed_position(e), true))),
    ("right_by_syllable", |n, e| n.go(e, |n, e| n.jump_right(e, confirmed_position(e), true))),
    ("left_by_char_no_loop", |n, e| n.go(e, Navigator::move_left)),
    ("right_by_char_no_loop", |n, e| n.go(e, Navigator::move_right)),
    ("left_by_syllable_no_loop", |n, e| n.go(e, |n, e| n.jump_left(e, confirmed_position(e), false))),
    ("right_by_syllable_no_loop", |n, e| n.go(e, |n, e| n.jump_right(e, 0, false))),
    ("home", |n, e| n.go(e, Navigator::go_home)),
    ("end", |n, e| n.go(e, Navigator::go_to_end)),
];

enum Direction {
    Left,
    Right,
}

pub fn create(t: &Ticket) -> Rc<dyn Processor> {
    let config = &t.schema.config;
    // (back, forth) are the arrow keys along the text, (keypad back, keypad forth) their twins
    let keys = |back, forth, keypad_back, keypad_forth| {
        let action = |i: usize| ACTIONS[i].1;
        Keymap::new(&[
            (back, 0, action(0)),
            (back, CONTROL, action(4)),
            (keypad_back, 0, action(2)),
            (forth, 0, action(1)),
            (forth, CONTROL, action(5)),
            (keypad_forth, 0, action(3)),
            (XK_Home, 0, action(10)),
            (XK_KP_Home, 0, action(10)),
            (XK_End, 0, action(11)),
            (XK_KP_End, 0, action(11)),
        ])
    };
    let mut horizontal = keys(XK_Left, XK_Right, XK_KP_Left, XK_KP_Right);
    let mut vertical = keys(XK_Up, XK_Down, XK_KP_Up, XK_KP_Down);
    horizontal.load(t, config, "navigator", ACTIONS);
    vertical.load(t, config, "navigator/vertical", ACTIONS);
    let n = Rc::new(Navigator {
        horizontal,
        vertical,
        delimiters: ByteSet::of(config.get_str("speller/delimiter").unwrap_or("")),
        stop_before_delimiter: config.get_str("navigator/syllable_jump_position") == Some("before_delimiter"),
        input: Default::default(),
        spans: Default::default(),
    });
    let listener: Rc<dyn Listener> = n.clone();
    t.engine.subscribe(EventKind::Select, Rc::downgrade(&listener));
    n
}

impl Listener for Navigator {
    fn on_event(&self, _: &Engine, _: Event) {
        self.spans.borrow_mut().clear();
    }
}
impl Processor for Navigator {
    fn process_key_event(&self, engine: &Engine, key: &KeyEvent) -> ProcessResult {
        if key.release() || !engine.is_composing() {
            return ProcessResult::Noop;
        }
        let keymap = if engine.get_option(sym!("_vertical")) { &self.vertical } else { &self.horizontal };
        keymap.process(self, engine, key, Fallback::All)
    }
}

fn confirmed_position(engine: &Engine) -> usize {
    engine.composition.borrow().confirmed_position()
}

impl Navigator {
    /// Moving always counts as handled, even if there is nowhere to go.
    fn go(&self, engine: &Engine, movement: impl FnOnce(&Navigator, &Engine) -> bool) -> bool {
        self.begin_move(engine);
        movement(self, engine);
        true
    }
    fn begin_move(&self, engine: &Engine) {
        engine.begin_editing();
        if *self.input.borrow() == *engine.input() && engine.caret_pos() <= self.spans.borrow().end() {
            return;
        }
        *self.input.borrow_mut() = engine.input().to_string();
        let segments = engine.composition.borrow().segments.clone();
        let mut spans = Spans::default();
        for seg in &segments {
            if let Some(c) = seg.selected_candidate().map(|c| Candidate::genuine(&c)) {
                spans.add_spans(&c.spans());
            }
            spans.add_span(seg.start, seg.end);
        }
        *self.spans.borrow_mut() = spans;
    }
    /// Jumps when there are several syllables ahead of the confirmed text, but not from within one.
    fn by_span(&self, engine: &Engine, direction: Direction) -> bool {
        self.begin_move(engine);
        let confirmed = confirmed_position(engine);
        let jump = {
            let spans = self.spans.borrow();
            spans.count_between(confirmed, spans.end()) > 1 && spans.has_vertex(engine.caret_pos())
        };
        match (direction, jump) {
            (Direction::Left, true) => self.jump_left(engine, confirmed, true),
            (Direction::Left, false) => self.move_left(engine),
            (Direction::Right, true) => self.jump_right(engine, confirmed, true),
            (Direction::Right, false) => self.move_right(engine),
        };
        true
    }
    fn jump_left(&self, engine: &Engine, start: usize, to_end: bool) -> bool {
        let caret = engine.caret_pos();
        let end_of_input = engine.input_len();
        let from = self.skip_delimiters_backward(caret);
        let mut to = {
            let spans = self.spans.borrow();
            let end_of_translation = spans.end();
            if from > end_of_translation {
                end_of_translation // skip input that was not translated
            } else if to_end && from <= start {
                if end_of_input > end_of_translation {
                    end_of_input // not yet translated to the end: go there to have it translated
                } else {
                    start.max(spans.previous_stop(end_of_input))
                }
            } else {
                start.max(spans.previous_stop(from))
            }
        };
        if self.stop_before_delimiter {
            to = self.skip_delimiters_backward(to);
        }
        move_to(engine, caret, to)
    }
    fn jump_right(&self, engine: &Engine, start: usize, to_start: bool) -> bool {
        let caret = engine.caret_pos();
        let end_of_input = engine.input_len();
        let from = self.skip_delimiters_forward(caret);
        let mut to = {
            let spans = self.spans.borrow();
            if to_start && from == end_of_input {
                spans.next_stop(start)
            } else if from >= spans.end() {
                end_of_input // skip input that was not translated
            } else {
                spans.next_stop(from)
            }
        };
        if self.stop_before_delimiter {
            to = self.skip_delimiters_backward(to);
        }
        move_to(engine, caret, to)
    }
    fn move_left(&self, engine: &Engine) -> bool {
        let caret = engine.caret_pos();
        // one character: more than one byte only if input is not ASCII
        let step = engine.input().get(..caret).and_then(|s| s.chars().next_back()).map(char::len_utf8);
        if let Some(n) = step {
            engine.set_caret_pos(caret - n);
        }
        step.is_some()
    }
    fn move_right(&self, engine: &Engine) -> bool {
        let caret = engine.caret_pos();
        let step = engine.input().get(caret..).and_then(|s| s.chars().next()).map(char::len_utf8);
        if let Some(n) = step {
            engine.set_caret_pos(caret + n);
        }
        step.is_some()
    }
    /// To the beginning of what is not confirmed, or of everything.
    fn go_home(&self, engine: &Engine) -> bool {
        let caret = engine.caret_pos();
        let start = {
            let comp = engine.composition.borrow();
            comp.iter().rev().take_while(|s| s.status < Status::Selected).last().map(|s| s.start)
        };
        move_to(engine, caret, start.filter(|s| *s < caret).unwrap_or(0))
    }
    fn go_to_end(&self, engine: &Engine) -> bool {
        move_to(engine, engine.caret_pos(), engine.input_len())
    }
    fn skip_delimiters_backward(&self, pos: usize) -> usize {
        let input = self.input.borrow();
        let before = input.as_bytes().get(..pos).unwrap_or(&[]);
        pos - before.iter().rev().take_while(|b| self.delimiters.contains(**b)).count()
    }
    /// Never past the last character.
    fn skip_delimiters_forward(&self, pos: usize) -> usize {
        let input = self.input.borrow();
        let after = input.as_bytes().get(pos..input.len().saturating_sub(1)).unwrap_or(&[]);
        pos + after.iter().take_while(|b| self.delimiters.contains(**b)).count()
    }
}
fn move_to(engine: &Engine, from: usize, to: usize) -> bool {
    if to != from {
        engine.set_caret_pos(to);
    }
    to != from
}
