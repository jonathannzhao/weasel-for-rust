// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Port of gear/selector.{h,cc}: moving through the candidate list and choosing by number.
use super::keymap::{Action, Actions, Fallback, Keymap};
use crate::composition::Segment;
use crate::engine::*;
use crate::key::*;
use crate::sym;
use std::rc::Rc;

/// The key maps are numbered by the way candidates are shown.
const VERTICAL: usize = 1;
const LINEAR: usize = 2;

struct Selector {
    keymaps: [Keymap<Selector>; 4],
}

const ACTIONS: &Actions<Selector> = &[
    ("previous_candidate", |_, e| previous_candidate(e)),
    ("next_candidate", |_, e| next_candidate(e)),
    ("previous_page", |_, e| previous_page(e)),
    ("next_page", |_, e| next_page(e)),
    ("home", |_, e| home(e)),
    ("end", |_, e| end(e)),
];

pub fn create(t: &Ticket) -> Rc<dyn Processor> {
    const PREVIOUS: Action<Selector> = ACTIONS[0].1;
    const NEXT: Action<Selector> = ACTIONS[1].1;
    const PREVIOUS_PAGE: Action<Selector> = ACTIONS[2].1;
    const NEXT_PAGE: Action<Selector> = ACTIONS[3].1;
    // the same in all layouts
    const COMMON: &[(u32, u32, Action<Selector>)] = &[
        (XK_Page_Up, 0, PREVIOUS_PAGE),
        (XK_KP_Page_Up, 0, PREVIOUS_PAGE),
        (XK_Page_Down, 0, NEXT_PAGE),
        (XK_KP_Page_Down, 0, NEXT_PAGE),
        (XK_Home, 0, ACTIONS[4].1),
        (XK_KP_Home, 0, ACTIONS[4].1),
        (XK_End, 0, ACTIONS[5].1),
        (XK_KP_End, 0, ACTIONS[5].1),
    ];
    let layout = |arrows: &[(u32, Action<Selector>)]| {
        let mut keys = COMMON.to_vec();
        for &(arrow, action) in arrows {
            // XK_KP_Left ... XK_KP_Down are in the same order as XK_Left ... XK_Down
            keys.extend([(arrow, 0, action), (arrow - XK_Left + XK_KP_Left, 0, action)]);
        }
        Keymap::new(&keys)
    };
    let mut keymaps = [
        layout(&[(XK_Up, PREVIOUS), (XK_Down, NEXT)]),
        layout(&[(XK_Right, PREVIOUS), (XK_Left, NEXT)]),
        layout(&[(XK_Left, PREVIOUS), (XK_Right, NEXT), (XK_Up, PREVIOUS_PAGE), (XK_Down, NEXT_PAGE)]),
        layout(&[(XK_Up, PREVIOUS), (XK_Down, NEXT), (XK_Right, PREVIOUS_PAGE), (XK_Left, NEXT_PAGE)]),
    ];
    let sections = ["selector", "selector/vertical", "selector/linear", "selector/vertical/linear"];
    for (keymap, section) in keymaps.iter_mut().zip(sections) {
        keymap.load(t, &t.schema.config, section, ACTIONS);
    }
    Rc::new(Selector { keymaps })
}

fn is_linear_layout(engine: &Engine) -> bool {
    // `_horizontal` is the old name of {_linear: true, _vertical: false}
    engine.get_option(sym!("_linear")) || engine.get_option(sym!("_horizontal"))
}

impl Processor for Selector {
    fn process_key_event(&self, engine: &Engine, key: &KeyEvent) -> ProcessResult {
        if key.modifier & (RELEASE | ALT | SUPER) != 0 {
            return ProcessResult::Noop;
        }
        if engine.composition.borrow().last().is_none_or(|s| s.menu.is_none() || s.has_tag(sym!("raw"))) {
            return ProcessResult::Noop;
        }
        let vertical = if engine.get_option(sym!("_vertical")) { VERTICAL } else { 0 };
        let linear = if is_linear_layout(engine) { LINEAR } else { 0 };
        let result = self.keymaps[vertical | linear].process(self, engine, key, Fallback::None);
        if result != ProcessResult::Noop {
            return result;
        }
        let ch = key.keycode;
        let schema = engine.schema();
        let index = if !schema.select_keys.is_empty() && !key.ctrl() && (0x20..0x7f).contains(&ch) {
            schema.select_keys.bytes().position(|b| b as u32 == ch)
        } else {
            match ch {
                XK_0..=XK_9 => Some((ch - XK_0 + 9) as usize % 10),
                XK_KP_0..=XK_KP_9 => Some((ch - XK_KP_0 + 9) as usize % 10),
                _ => None,
            }
        };
        let Some(index) = index else { return ProcessResult::Noop };
        let selected = engine.composition.borrow().last().map_or(0, |s| s.selected_index);
        if index < schema.page_size {
            engine.select(selected / schema.page_size * schema.page_size + index);
        }
        ProcessResult::Accepted
    }
}

fn last_segment(engine: &Engine) -> Option<Segment> {
    engine.composition.borrow().last().cloned()
}
/// Highlights a candidate and remembers that the user has been looking around.
fn go_to(engine: &Engine, index: usize) -> bool {
    engine.highlight(index);
    if let Some(s) = engine.composition.borrow_mut().last_mut() {
        s.tags.insert(sym!("paging"));
    }
    true
}
fn previous_page(engine: &Engine) -> bool {
    let Some(segment) = last_segment(engine) else { return false };
    go_to(engine, segment.selected_index.saturating_sub(engine.schema().page_size))
}
fn next_page(engine: &Engine) -> bool {
    let Some(segment) = last_segment(engine) else { return false };
    let Some(menu) = segment.menu else { return false };
    let schema = engine.schema();
    let index = segment.selected_index + schema.page_size;
    let page_start = index / schema.page_size * schema.page_size;
    let count = menu.prepare(page_start + schema.page_size);
    if count > page_start {
        return go_to(engine, index.min(count - 1));
    }
    if schema.page_down_cycle {
        return go_to(engine, 0);
    }
    true // nothing to do, but the application should not see the key either
}
/// With candidates in a row, the arrow keys move the caret unless it is at the end.
fn is_for_navigator(engine: &Engine) -> bool {
    engine.caret_pos() < engine.input_len() && is_linear_layout(engine)
}
fn previous_candidate(engine: &Engine) -> bool {
    if is_for_navigator(engine) {
        return false;
    }
    match last_segment(engine).map(|s| s.selected_index) {
        None => false,
        // with a linear layout, fall back to the navigator
        Some(0) => !is_linear_layout(engine),
        Some(i) => go_to(engine, i - 1),
    }
}
fn next_candidate(engine: &Engine) -> bool {
    if is_for_navigator(engine) {
        return false;
    }
    let Some(segment) = last_segment(engine) else { return false };
    let Some(menu) = segment.menu else { return false };
    let index = segment.selected_index + 1;
    menu.prepare(index + 1) <= index || go_to(engine, index)
}
fn home(engine: &Engine) -> bool {
    let moved = last_segment(engine).is_some_and(|s| s.selected_index > 0);
    if moved {
        engine.highlight(0);
    }
    moved // otherwise the key is for the navigator
}
fn end(engine: &Engine) -> bool {
    // this is cool
    engine.caret_pos() >= engine.input_len() && home(engine)
}
