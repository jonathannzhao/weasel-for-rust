// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Port of gear/shape: full-width forms of ASCII characters.
use crate::engine::*;
use crate::key::KeyEvent;
use crate::sym;
use std::rc::Rc;

fn full_width(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            ' ' => '\u{3000}',
            '!'..='~' => char::from_u32(c as u32 + 0xfee0).unwrap_or(c),
            _ => c,
        })
        .collect()
}

struct ShapeFormatter;
impl Formatter for ShapeFormatter {
    fn format(&self, engine: &Engine, text: &mut String) {
        if engine.get_option(sym!("full_shape")) && text.bytes().any(|b| (0x20..=0x7e).contains(&b)) {
            *text = full_width(text);
        }
    }
}

struct ShapeProcessor;
impl Processor for ShapeProcessor {
    fn process_key_event(&self, engine: &Engine, key: &KeyEvent) -> ProcessResult {
        if !engine.get_option(sym!("full_shape")) || key.ctrl() || key.alt() || key.super_key() || key.release() {
            return ProcessResult::Noop;
        }
        let Some(c) = char::from_u32(key.keycode).filter(|c| (' '..='~').contains(c)) else {
            return ProcessResult::Noop;
        };
        engine.emit(&full_width(&c.to_string()));
        ProcessResult::Accepted
    }
}

pub fn new_formatter(_: &Ticket) -> Rc<dyn Formatter> {
    Rc::new(ShapeFormatter)
}
pub fn new_processor(_: &Ticket) -> Rc<dyn Processor> {
    Rc::new(ShapeProcessor)
}
