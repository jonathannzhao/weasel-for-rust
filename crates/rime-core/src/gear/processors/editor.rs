// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Port of gear/editor.{h,cc}: express_editor, which commits as soon as a candidate is chosen, and
//! fluid_editor, which goes on composing sentences.
use super::keymap::{Action, Actions, Fallback, Keymap};
use super::{delete_character, pop_character};
use crate::candidate::Candidate;
use crate::engine::*;
use crate::key::*;
use std::rc::Rc;

/// What to do with characters that nobody else wanted.
#[derive(Clone, Copy, PartialEq)]
enum CharHandler {
    DirectCommit,
    AddToInput,
}
struct Editor {
    keymap: Keymap<Editor>,
    char_handler: Option<CharHandler>,
}

const ACTIONS: &Actions<Editor> = &[
    ("confirm", |_, e| confirm(e)),
    ("toggle_selection", |_, e| toggle_selection(e)),
    ("commit_comment", |_, e| commit_comment(e)),
    ("commit_raw_input", |_, e| commit_raw_input(e)),
    ("commit_script_text", |_, e| commit_script_text(e)),
    ("commit_composition", |_, e| commit_composition(e)),
    ("revert", |_, e| revert_last_edit(e)),
    ("back", |_, e| back_to_previous_input(e)),
    ("back_syllable", |_, e| back_to_previous_syllable(e)),
    ("delete_candidate", |_, e| delete_candidate(e)),
    ("delete", |_, e| delete_char(e)),
    ("cancel", |_, e| cancel_composition(e)),
];

pub fn create(t: &Ticket, is_express: bool) -> Rc<dyn Processor> {
    t.engine.set_option("_auto_commit", is_express);
    let defaults: &[(u32, u32, Action<Editor>)] = &[
        (XK_space, 0, |_, e| confirm(e)),
        (XK_BackSpace, CONTROL, |_, e| back_to_previous_syllable(e)),
        (XK_Return, CONTROL | SHIFT, |_, e| commit_comment(e)),
        (XK_Delete, 0, |_, e| delete_char(e)),
        (XK_Delete, CONTROL, |_, e| delete_candidate(e)),
        (XK_Escape, 0, |_, e| cancel_composition(e)),
    ];
    let own: &[(u32, u32, Action<Editor>)] = if is_express {
        &[
            (XK_BackSpace, 0, |_, e| revert_last_edit(e)),
            (XK_Return, 0, |_, e| commit_raw_input(e)),
            (XK_Return, CONTROL, |_, e| commit_script_text(e)),
        ]
    } else {
        &[
            (XK_BackSpace, 0, |_, e| back_to_previous_input(e)),
            (XK_Return, 0, |_, e| commit_composition(e)),
            (XK_Return, CONTROL, |_, e| commit_raw_input(e)),
            (XK_Return, SHIFT, |_, e| commit_script_text(e)),
        ]
    };
    let mut keymap = Keymap::new(&[defaults, own].concat());
    let config = &t.schema.config;
    keymap.load(t, config, "editor", ACTIONS);
    let mut char_handler = Some(if is_express { CharHandler::DirectCommit } else { CharHandler::AddToInput });
    match config.get_str("editor/char_handler") {
        None => {}
        Some("direct_commit") => char_handler = Some(CharHandler::DirectCommit),
        Some("add_to_input") => char_handler = Some(CharHandler::AddToInput),
        Some("noop") => char_handler = None,
        Some(other) => t.engine.env.log(&format!("invalid char_handler: {other}")),
    }
    Rc::new(Editor { keymap, char_handler })
}

impl Processor for Editor {
    fn process_key_event(&self, engine: &Engine, key: &KeyEvent) -> ProcessResult {
        if key.release() {
            return ProcessResult::Rejected;
        }
        if engine.is_composing() {
            let result = self.keymap.process(self, engine, key, Fallback::All);
            if result != ProcessResult::Noop {
                return result;
            }
        }
        let character = u8::try_from(key.keycode).ok().filter(|b| (0x21..0x7f).contains(b));
        let Some(c) = character.filter(|_| key.modifier & (CONTROL | ALT | SUPER) == 0) else {
            return ProcessResult::Noop;
        };
        match self.char_handler {
            Some(CharHandler::DirectCommit) => {
                engine.commit();
                ProcessResult::Rejected
            }
            Some(CharHandler::AddToInput) => {
                engine.push_input_char(c as char);
                engine.begin_editing();
                ProcessResult::Accepted
            }
            None => ProcessResult::Noop,
        }
    }
}

fn confirm(engine: &Engine) -> bool {
    let _ = engine.confirm_current_selection() || engine.commit();
    true
}
fn toggle_selection(engine: &Engine) -> bool {
    let _ = engine.reopen_previous_segment() || engine.confirm_current_selection();
    true
}
fn commit_comment(engine: &Engine) -> bool {
    if let Some(comment) = engine.selected_candidate().map(|c| c.comment()).filter(|c| !c.is_empty()) {
        engine.emit(&comment);
        engine.clear();
    }
    true
}
fn commit_script_text(engine: &Engine) -> bool {
    engine.emit(&engine.script_text());
    engine.clear();
    true
}
fn commit_raw_input(engine: &Engine) -> bool {
    engine.clear_non_confirmed_composition();
    engine.commit();
    true
}
fn commit_composition(engine: &Engine) -> bool {
    if !engine.confirm_current_selection() || !engine.has_menu() {
        engine.commit();
    }
    true
}
/// Undoes the last selection or deletes the last character, whichever came last.
fn revert_last_edit(engine: &Engine) -> bool {
    let _ = engine.reopen_previous_selection() || (pop_character(engine) && engine.reopen_previous_segment());
    true
}
fn back_to_previous_input(engine: &Engine) -> bool {
    let _ = engine.reopen_previous_segment() || engine.reopen_previous_selection() || pop_character(engine);
    true
}
fn pop_input_by_syllable(engine: &Engine) -> bool {
    let caret = engine.caret_pos();
    if caret == 0 {
        return false;
    }
    let Some(phrase) = engine.selected_candidate().map(|c| Candidate::genuine(&c)) else { return false };
    if phrase.as_phrase().is_none() {
        return false;
    }
    let stop = phrase.spans().previous_stop(caret);
    stop != caret && {
        super::pop_bytes(engine, caret - stop);
        true
    }
}
fn back_to_previous_syllable(engine: &Engine) -> bool {
    let _ = engine.reopen_previous_selection()
        || ((pop_input_by_syllable(engine) || pop_character(engine)) && engine.reopen_previous_segment());
    true
}
fn delete_candidate(engine: &Engine) -> bool {
    engine.delete_current_selection();
    true
}
fn delete_char(engine: &Engine) -> bool {
    delete_character(engine);
    true
}
fn cancel_composition(engine: &Engine) -> bool {
    if !engine.clear_previous_segment() {
        engine.clear();
    }
    true
}
