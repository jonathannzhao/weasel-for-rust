// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! The processors by their names in schema files, and what they have in common.
#![allow(non_upper_case_globals)] // X11 key names in patterns
use crate::engine::*;
use crate::gear::{punct, shape};
use rime_config::Config;
use std::rc::Rc;

mod ascii_composer;
mod chord_composer;
mod editor;
mod key_binder;
mod keymap;
mod navigator;
mod pattern_filter;
pub(super) mod recognizer;
mod selector;
mod speller;
mod streaming_chord;
#[cfg(test)]
pub(super) mod tests;

pub fn create(t: &Ticket) -> Option<Rc<dyn Processor>> {
    match t.klass.as_str() {
        "ascii_composer" => Some(ascii_composer::create(t)),
        // a schema that has settings for the new kind of chords gets that one under the old name too
        "chord_composer" if t.schema.config.find("streaming_chord").is_some_and(|i| !i.is_null()) => {
            Some(streaming_chord::create(t))
        }
        "chord_composer" => Some(chord_composer::create(t)),
        "express_editor" => Some(editor::create(t, true)),
        "fluid_editor" | "fluency_editor" => Some(editor::create(t, false)),
        "key_binder" => Some(key_binder::create(t)),
        "navigator" => Some(navigator::create(t)),
        "punctuator" => punct::create_processor(t),
        "recognizer" => Some(recognizer::create(t)),
        "selector" => Some(selector::create(t)),
        "speller" => Some(speller::create(t)),
        "shape_processor" => Some(shape::new_processor(t)),
        "streaming_chord_processor" => Some(streaming_chord::create(t)),
        _ => None,
    }
}

/// A set of bytes, made from the characters that a setting lists.
#[derive(Clone, Copy, Default)]
pub(super) struct ByteSet([u64; 4]);
impl ByteSet {
    pub fn of(chars: &str) -> ByteSet {
        Self::of_bytes(chars.bytes())
    }
    pub fn of_bytes(bytes: impl IntoIterator<Item = u8>) -> ByteSet {
        let mut s = ByteSet::default();
        for b in bytes {
            s.insert(b);
        }
        s
    }
    pub fn insert(&mut self, b: u8) {
        self.0[b as usize >> 6] |= 1 << (b & 63);
    }
    #[inline]
    pub fn contains(&self, b: u8) -> bool {
        self.0[b as usize >> 6] >> (b & 63) & 1 != 0
    }
    pub fn is_empty(&self) -> bool {
        self.0 == [0; 4]
    }
}

/// What `speller/alphabet`, `delimiter`, `initials` and `finals` say about each byte.
pub(super) struct Spelling([u8; 256]);
impl Spelling {
    pub const LETTER: u8 = 1;
    pub const DELIMITER: u8 = 2;
    pub const INITIAL: u8 = 4;
    pub const FINAL: u8 = 8;

    pub fn load(config: &Config) -> Spelling {
        let get = |key| config.get_str(key).unwrap_or("");
        let alphabet = config.get_str("speller/alphabet").unwrap_or("zyxwvutsrqponmlkjihgfedcba");
        let initials = Some(get("speller/initials")).filter(|i| !i.is_empty()).unwrap_or(alphabet);
        let mut table = [0; 256];
        for (chars, flag) in [
            (alphabet, Self::LETTER),
            (get("speller/delimiter"), Self::DELIMITER),
            (initials, Self::INITIAL),
            (get("speller/finals"), Self::FINAL),
        ] {
            for b in chars.bytes() {
                table[b as usize] |= flag;
            }
        }
        Spelling(table)
    }
    #[inline]
    pub fn of(&self, b: u8) -> u8 {
        self.0[b as usize]
    }
}

/// Context::PopInput() for one character. Input is UTF-8 here, so a character goes as a whole.
fn pop_character(engine: &Engine) -> bool {
    let len = {
        let input = engine.input();
        let before = input.get(..engine.caret_pos()).unwrap_or("");
        before.chars().next_back().map_or(1, char::len_utf8)
    };
    engine.pop_input(len)
}
/// Context::DeleteInput() for one character.
fn delete_character(engine: &Engine) -> bool {
    let len = {
        let input = engine.input();
        let after = input.get(engine.caret_pos()..).unwrap_or("");
        after.chars().next().map_or(1, char::len_utf8)
    };
    engine.delete_input(len)
}
/// Context::PopInput(len) that never cuts a character in two.
fn pop_bytes(engine: &Engine, len: usize) -> bool {
    let at = engine.caret_pos();
    let whole = {
        let input = engine.input();
        at.checked_sub(len).is_some_and(|start| input.is_char_boundary(start) && input.is_char_boundary(at))
    };
    whole && engine.pop_input(len)
}
