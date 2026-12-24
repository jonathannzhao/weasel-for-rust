// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Port of gear/key_binder.{h,cc}: keys that stand for other keys or change options, depending on what
//! is going on.
use super::keymap::KeyMap;
use crate::engine::*;
use crate::gear::switches::{self, SwitchOption, SwitchType};
use crate::key::*;
use crate::sym;
use crate::sym::Sym;
use rime_config::Item;
use std::cell::Cell;
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Condition {
    /// Showing prediction candidates.
    Predicting,
    /// The user has changed the page.
    Paging,
    /// There is at least one candidate.
    HasMenu,
    Composing,
    Always,
}
impl Condition {
    fn parse(name: &str) -> Option<Condition> {
        Some(match name {
            "predicting" => Condition::Predicting,
            "paging" => Condition::Paging,
            "has_menu" => Condition::HasMenu,
            "composing" => Condition::Composing,
            "always" => Condition::Always,
            _ => return None,
        })
    }
    fn is_met(self, engine: &Engine) -> bool {
        let last_has = |tag| engine.composition.borrow().last().is_some_and(|s| s.has_tag(tag));
        match self {
            Condition::Predicting => last_has(sym!("prediction")),
            Condition::Paging => last_has(sym!("paging")),
            Condition::HasMenu => engine.has_menu() && !engine.get_option(sym!("ascii_mode")),
            Condition::Composing => engine.is_composing(),
            Condition::Always => true,
        }
    }
}

enum Action {
    Send(Vec<KeyEvent>),
    Toggle(String),
    SetOption(String),
    UnsetOption(String),
    Select(String),
}
struct Binding {
    whence: Condition,
    action: Action,
}

struct KeyBinder {
    /// The bindings of a key in the order of their conditions.
    bindings: KeyMap<Vec<Binding>>,
    /// Set while the keys of a binding are sent, which come through here again.
    redirecting: Cell<bool>,
    /// The last key that turned a page, 0 if any other key followed.
    last_paging_key: Cell<u32>,
    paging_keystroke_count: Cell<u32>,
}

/// `Ok(None)` for entries that are passed over without a word.
fn parse(entry: &Item, index: usize) -> Result<Option<(KeyEvent, Binding)>, String> {
    let (when, accept) = (entry.get("when"), entry.get("accept"));
    let (Some(when), Some(accept)) = (when.as_str(), accept.as_str()) else { return Ok(None) };
    let Some(whence) = Condition::parse(when) else { return Ok(None) };
    let Some(key) = KeyEvent::parse(accept) else {
        return Err(format!("invalid key binding #{index}, with invalid accept pattern: {accept}."));
    };
    let value = |name: &str| entry.get(name).as_str().map(str::to_string);
    let action = if let Some(target) = value("send") {
        let Some(key) = KeyEvent::parse(&target) else {
            return Err(format!("invalid key binding #{index}, with invalid send pattern: {target}."));
        };
        Action::Send(vec![key])
    } else if let Some(target) = value("send_sequence") {
        let Some(keys) = parse_sequence(&target) else {
            return Err(format!("invalid key sequence #{index}, with invalid send_sequence pattern: {target}."));
        };
        Action::Send(keys)
    } else if let Some(option) = value("toggle") {
        Action::Toggle(option)
    } else if let Some(option) = value("set_option") {
        Action::SetOption(option)
    } else if let Some(option) = value("unset_option") {
        Action::UnsetOption(option)
    } else if let Some(schema) = value("select") {
        Action::Select(schema)
    } else {
        return Err(format!("invalid key binding #{index}, accept: {accept}, when: {when}."));
    };
    Ok(Some((key, Binding { whence, action })))
}

pub fn create(t: &Ticket) -> Rc<dyn Processor> {
    let mut bindings: KeyMap<Vec<Binding>> = KeyMap::default();
    for (i, entry) in t.schema.config.get_list("key_binder/bindings").unwrap_or_default().iter().enumerate() {
        match parse(entry, i) {
            Ok(Some((key, binding))) => {
                match bindings.get_mut(&key) {
                    Some(list) => {
                        // a later binding goes before earlier ones of the same condition
                        let at = list.partition_point(|b| b.whence < binding.whence);
                        list.insert(at, binding);
                    }
                    None => bindings.insert(key, vec![binding]),
                }
            }
            Ok(None) => {}
            Err(e) => t.engine.env.log(&e),
        }
    }
    Rc::new(KeyBinder {
        bindings,
        redirecting: Cell::new(false),
        last_paging_key: Cell::new(0),
        paging_keystroke_count: Cell::new(0),
    })
}

impl Processor for KeyBinder {
    fn process_key_event(&self, engine: &Engine, key: &KeyEvent) -> ProcessResult {
        if self.redirecting.get() || self.bindings.is_empty() {
            return ProcessResult::Noop;
        }
        if self.paging_keystroke_count.get() == 1 && self.reinterpret_paging_key(engine, key) {
            return ProcessResult::Noop;
        }
        let found = self.bindings.get(key).and_then(|b| b.iter().find(|b| b.whence.is_met(engine)));
        let Some(binding) = found else {
            if !key.release() {
                self.set_paging_key(0, 0);
            }
            return ProcessResult::Noop;
        };
        let turns_page = match &binding.action {
            Action::Send(keys) => keys
                .iter()
                .any(|k| matches!(k.keycode, XK_Page_Down | XK_KP_Page_Down | XK_Page_Up | XK_KP_Page_Up)),
            _ => false,
        };
        if turns_page {
            self.set_paging_key(key.keycode, self.paging_keystroke_count.get() + 1);
        } else {
            self.set_paging_key(0, 0);
        }
        self.perform(engine, &binding.action);
        ProcessResult::Accepted
    }
}

impl KeyBinder {
    fn set_paging_key(&self, keycode: u32, count: u32) {
        self.last_paging_key.set(keycode);
        self.paging_keystroke_count.set(count);
    }
    /// A period that turned a page once, followed by a letter, was the dot in a web address.
    fn reinterpret_paging_key(&self, engine: &Engine, key: &KeyEvent) -> bool {
        let is_letter = u8::try_from(key.keycode).is_ok_and(|b| b.is_ascii_alphabetic());
        if key.modifier != 0 || !is_letter || self.last_paging_key.get() != '.' as u32 {
            return false;
        }
        if engine.input().bytes().next_back().is_none_or(|b| b == b'.') {
            return false;
        }
        engine.push_input_char('.');
        self.set_paging_key(0, 0);
        true
    }
    fn perform(&self, engine: &Engine, action: &Action) {
        match action {
            Action::Send(keys) => {
                self.redirecting.set(true);
                for key in keys {
                    engine.process_synthetic_key(key);
                }
                self.redirecting.set(false);
            }
            Action::Toggle(option) => toggle_option(engine, option),
            Action::SetOption(option) => match radio_option(engine, option) {
                Some(o) => radio_select_option(engine, &o),
                None => engine.set_option(option, true),
            },
            Action::UnsetOption(option) => match radio_option(engine, option) {
                Some(o) => {
                    if get_option(engine, option)
                        && let Some(default) = switches::reset(&o)
                    {
                        radio_select_option(engine, &default);
                    }
                }
                None => engine.set_option(option, false),
            },
            Action::Select(schema) if schema == ".next" => {
                // the schema menu's own key binder has no menu to step through
                if let Some(s) = engine.switcher() {
                    s.select_next_schema();
                }
            }
            Action::Select(schema) => engine.apply_schema(engine.env.schema(schema)),
        }
    }
}

fn get_option(engine: &Engine, name: &str) -> bool {
    engine.get_option(Sym::new(name))
}
/// The option, if it is one of several of which exactly one is on.
fn radio_option(engine: &Engine, name: &str) -> Option<SwitchOption> {
    switches::option_by_name(&engine.schema().config, name).filter(|o| o.ty == SwitchType::Radio)
}
fn radio_select_option(engine: &Engine, selected: &SwitchOption) {
    switches::find_radio_group_option(&selected.the_switch, |o| {
        let value = o.option_index == selected.option_index;
        if get_option(engine, &o.option_name) != value {
            engine.set_option(&o.option_name, value);
        }
        false
    });
}
/// std::stoul: digits, whatever follows them.
fn leading_number(s: &str) -> Option<usize> {
    let s = s.trim_start();
    let s = s.strip_prefix('+').unwrap_or(s);
    let digits = s.bytes().take_while(u8::is_ascii_digit).count();
    s[..digits].parse().ok()
}
fn toggle_option(engine: &Engine, option: &str) {
    let schema = engine.schema();
    let found = match option.strip_prefix('@') {
        Some(index) => match leading_number(index) {
            Some(i) => switches::by_index(&schema.config, i),
            None => {
                engine.env.log(&format!("non-numeric switch index: {option}"));
                None
            }
        },
        None => switches::option_by_name(&schema.config, option),
    };
    match found {
        Some(o) if o.ty == SwitchType::Radio => {
            let selected = switches::find_radio_group_option(&o.the_switch, |o| get_option(engine, &o.option_name));
            match selected {
                // none is selected: select the given option
                None => radio_select_option(engine, &o),
                Some(selected) => {
                    if let Some(next) = switches::cycle(&selected) {
                        radio_select_option(engine, &next);
                    }
                }
            }
        }
        // any other name is an option as well
        found => {
            let name = found.map_or_else(|| option.to_string(), |o| o.option_name);
            engine.set_option(&name, !get_option(engine, &name));
        }
    }
}
