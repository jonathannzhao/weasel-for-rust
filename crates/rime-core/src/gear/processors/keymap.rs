// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Port of gear/key_binding_processor{,_impl}.h: keys bound to the named actions of a component.
use crate::engine::*;
use crate::key::*;

/// A small map from keys that recognizes most of the keys it does not have by a single bit.
pub struct KeyMap<V> {
    seen: [u64; 4],
    entries: Vec<(KeyEvent, V)>,
}
impl<V> Default for KeyMap<V> {
    fn default() -> Self {
        KeyMap { seen: [0; 4], entries: Vec::new() }
    }
}
impl<V> KeyMap<V> {
    #[inline]
    fn slot(key: &KeyEvent) -> (usize, u64) {
        // without modifiers this is the low byte of the key code: letters never collide with each other
        let h = (key.keycode ^ key.modifier.wrapping_mul(0x9e37_79b1) >> 24) as u8;
        (h as usize >> 6, 1 << (h & 63))
    }
    #[inline]
    pub fn get(&self, key: &KeyEvent) -> Option<&V> {
        let (word, bit) = Self::slot(key);
        if self.seen[word] & bit == 0 {
            return None;
        }
        self.entries.iter().find(|e| e.0 == *key).map(|e| &e.1)
    }
    pub fn get_mut(&mut self, key: &KeyEvent) -> Option<&mut V> {
        self.entries.iter_mut().find(|e| e.0 == *key).map(|e| &mut e.1)
    }
    /// Adds a key or replaces its value.
    pub fn insert(&mut self, key: KeyEvent, value: V) {
        match self.get_mut(&key) {
            Some(v) => *v = value,
            None => {
                let (word, bit) = Self::slot(&key);
                self.seen[word] |= bit;
                self.entries.push((key, value));
            }
        }
    }
    pub fn remove(&mut self, key: &KeyEvent) {
        self.entries.retain(|e| e.0 != *key);
    }
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Returns false to let the key go on.
pub type Action<T> = fn(&T, &Engine) -> bool;
/// The actions a schema can name, besides "noop".
pub type Actions<T> = [(&'static str, Action<T>)];

/// Other bindings to try when a key with Shift has none.
#[derive(Clone, Copy, PartialEq)]
pub enum Fallback {
    None,
    /// First as if it was Control, then without Shift.
    All,
}

pub struct Keymap<T: 'static>(KeyMap<Action<T>>);
impl<T> Keymap<T> {
    pub fn new(defaults: &[(u32, u32, Action<T>)]) -> Keymap<T> {
        let mut m = KeyMap::default();
        for (keycode, modifier, action) in defaults {
            m.insert(KeyEvent::new(*keycode, *modifier), *action);
        }
        Keymap(m)
    }
    /// Adds what is in `<section>/bindings`.
    pub fn load(&mut self, t: &Ticket, config: &rime_config::Config, section: &str, actions: &Actions<T>) {
        let bindings = config.get_map(&format!("{section}/bindings")).unwrap_or_default();
        for (key, value) in &bindings {
            let Some(name) = value.as_str() else { continue };
            let action = actions.iter().find(|a| a.0 == name).map(|a| a.1);
            if action.is_none() && name != "noop" {
                t.engine.env.log(&format!("[{section}] invalid action: {name}"));
                continue;
            }
            let Some(key) = KeyEvent::parse(key) else {
                t.engine.env.log(&format!("[{section}] invalid key: {key}"));
                continue;
            };
            match action {
                Some(a) => self.0.insert(key, a),
                None => self.0.remove(&key),
            }
        }
    }
    #[inline]
    fn accept(&self, owner: &T, engine: &Engine, key: &KeyEvent) -> bool {
        self.0.get(key).is_some_and(|action| action(owner, engine))
    }
    #[inline]
    pub fn process(&self, owner: &T, engine: &Engine, key: &KeyEvent, fallback: Fallback) -> ProcessResult {
        if self.accept(owner, engine, key) {
            return ProcessResult::Accepted;
        }
        if fallback == Fallback::None || key.modifier & (SHIFT | CONTROL | ALT) != SHIFT {
            return ProcessResult::Noop;
        }
        let plain = KeyEvent::new(key.keycode, key.modifier & !SHIFT);
        let control = KeyEvent::new(key.keycode, plain.modifier | CONTROL);
        if self.accept(owner, engine, &control) || self.accept(owner, engine, &plain) {
            return ProcessResult::Accepted;
        }
        ProcessResult::Noop
    }
}
