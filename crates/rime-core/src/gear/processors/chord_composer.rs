// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Port of gear/chord_composer.{h,cc}: several keys pressed together spell one syllable.
use super::keymap::{Fallback, Keymap};
use crate::composition::Segment;
use crate::engine::*;
use crate::gear::commons::strings;
use crate::key::*;
use crate::sym;
use rime_dict::algebra::Projection;
use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::rc::Rc;

type Chord = BTreeSet<u32>;

struct ChordComposer {
    /// `alphabet`, in the order in which a chord is spelled.
    chording_keys: Vec<KeyEvent>,
    algebra: Projection,
    output_format: Projection,
    prompt_format: Projection,
    /// Modifiers that do not go with chords.
    unused_modifiers: u32,
    finish_on_first_key_release: bool,
    keymap: Keymap<ChordComposer>,
    pressed_keys: RefCell<Chord>,
    recognized_chord: RefCell<Chord>,
    editing_chord: Cell<bool>,
    sending_chord: Cell<bool>,
    composing: Cell<bool>,
    /// The keys as they were typed, to be committed on request.
    raw_sequence: RefCell<String>,
}

pub fn create(t: &Ticket) -> Rc<dyn Processor> {
    let c = &t.schema.config;
    let projection = |key: &str| {
        Projection::load(strings(c.get_list(key)).iter().map(String::as_str)).unwrap_or_else(|e| {
            t.engine.env.log(&e);
            Projection::default()
        })
    };
    let flag = |key: &str| c.get_bool(&format!("chord_composer/{key}")).unwrap_or(false);
    let alphabet = c.get_str("chord_composer/alphabet").unwrap_or("");
    let chording_keys = parse_sequence(alphabet).unwrap_or_else(|| {
        t.engine.env.log(&format!("parse error: unrecognized key sequence '{alphabet}'"));
        Vec::new()
    });
    let modifiers =
        [("use_control", CONTROL), ("use_alt", ALT), ("use_shift", SHIFT), ("use_super", SUPER), ("use_caps", LOCK)];
    let mut keymap = Keymap::new(&[]);
    keymap.load(t, c, "chord_composer", &[("commit_raw_input", ChordComposer::commit_raw_input)]);
    let composer = Rc::new(ChordComposer {
        chording_keys,
        algebra: projection("chord_composer/algebra"),
        output_format: projection("chord_composer/output_format"),
        prompt_format: projection("chord_composer/prompt_format"),
        unused_modifiers: modifiers.iter().filter(|m| !flag(m.0)).fold(0, |all, m| all | m.1),
        finish_on_first_key_release: flag("finish_chord_on_first_key_release"),
        keymap,
        pressed_keys: Default::default(),
        recognized_chord: Default::default(),
        editing_chord: Default::default(),
        sending_chord: Default::default(),
        composing: Default::default(),
        raw_sequence: Default::default(),
    });
    // tells the front end to send key releases
    t.engine.set_option("_chord_typing", true);
    let listener: Rc<dyn Listener> = composer.clone();
    t.engine.subscribe(EventKind::Update, Rc::downgrade(&listener));
    t.engine.subscribe(EventKind::UnhandledKey, Rc::downgrade(&listener));
    composer
}

/// What the keys of a QWERTY keyboard give without Shift, from ' ' on.
const BASE_LAYER: &[u8; 95] = b" 1'3457'908=,-./0123456789;;,=./2abcdefghijklmnopqrstuvwxyz[\\]6-`abcdefghijklmnopqrstuvwxyz[\\]`";

fn base_layer_key_code(key: &KeyEvent) -> u32 {
    let shifted = key.shift().then(|| key.keycode.checked_sub(0x20)).flatten();
    shifted.and_then(|i| BASE_LAYER.get(i as usize)).map_or(key.keycode, |b| *b as u32)
}

impl Listener for ChordComposer {
    fn on_event(&self, engine: &Engine, event: Event) {
        match event {
            Event::Update => {
                if engine.is_composing() {
                    self.composing.set(true);
                } else if self.composing.replace(false) && (!self.editing_chord.get() || self.sending_chord.get()) {
                    self.raw_sequence.borrow_mut().clear();
                }
            }
            // Text that goes to the document directly is not part of the sequence: 3.14{Return} must not
            // commit another '14'.
            Event::UnhandledKey(key) if key.modifier & !SHIFT == 0 && (0x20..0x7f).contains(&key.keycode) => {
                self.raw_sequence.borrow_mut().clear();
            }
            _ => {}
        }
    }
}

impl Processor for ChordComposer {
    fn process_key_event(&self, engine: &Engine, key: &KeyEvent) -> ProcessResult {
        if engine.get_option(sym!("ascii_mode")) {
            return ProcessResult::Noop;
        }
        if self.sending_chord.get() {
            return self.process_function_key(engine, key);
        }
        if let Some(c @ b' '..=b'~') = u8::try_from(key.keycode).ok().filter(|_| !key.release()) {
            let mut raw = self.raw_sequence.borrow_mut();
            if key.modifier & (CONTROL | ALT | SUPER | LOCK) != 0 {
                raw.clear(); // a key combination may break the sequence
            } else if !raw.is_empty() || !engine.is_composing() {
                raw.push(c as char);
            }
        }
        match self.process_chording_key(engine, key) {
            ProcessResult::Noop => self.process_function_key(engine, key),
            result => result,
        }
    }
}

impl ChordComposer {
    fn commit_raw_input(&self, engine: &Engine) -> bool {
        let raw = std::mem::take(&mut *self.raw_sequence.borrow_mut());
        if raw.is_empty() {
            return false;
        }
        engine.set_input(&raw);
        // the update may have recorded something; the sequence must not be used again
        self.raw_sequence.borrow_mut().clear();
        engine.clear_non_confirmed_composition();
        engine.commit();
        true
    }
    fn process_function_key(&self, engine: &Engine, key: &KeyEvent) -> ProcessResult {
        let result = self.keymap.process(self, engine, key, Fallback::None);
        if result == ProcessResult::Noop && !key.release() && matches!(key.keycode, XK_BackSpace | XK_Escape) {
            self.raw_sequence.borrow_mut().clear();
        }
        result
    }
    fn process_chording_key(&self, engine: &Engine, key: &KeyEvent) -> ProcessResult {
        let ch = base_layer_key_code(key);
        if key.modifier & self.unused_modifiers != 0 || !self.chording_keys.contains(&KeyEvent::new(ch, 0)) {
            self.clear_chord(engine);
            self.pressed_keys.borrow_mut().clear();
            self.recognized_chord.borrow_mut().clear();
            return ProcessResult::Noop;
        }
        let mut result = ProcessResult::Accepted;
        self.editing_chord.set(true);
        if key.release() {
            let was_pressed = self.pressed_keys.borrow_mut().remove(&ch);
            if was_pressed && (self.finish_on_first_key_release || self.pressed_keys.borrow().is_empty()) {
                let chord = self.recognized_chord.borrow().clone();
                if !chord.is_empty() {
                    self.finish_chord(engine, &chord);
                    self.recognized_chord.borrow_mut().clear();
                }
            }
            if !was_pressed {
                result = ProcessResult::Rejected;
            }
        } else if self.pressed_keys.borrow_mut().insert(ch) && self.recognized_chord.borrow_mut().insert(ch) {
            let chord = self.recognized_chord.borrow().clone();
            self.update_chord(engine, &chord);
        }
        self.editing_chord.set(false);
        result
    }
    fn serialize(&self, chord: &Chord) -> String {
        let keys: Vec<KeyEvent> = self.chording_keys.iter().filter(|k| chord.contains(&k.keycode)).copied().collect();
        let mut code = sequence_repr(&keys);
        self.algebra.apply_in_place(&mut code);
        code
    }
    fn update_chord(&self, engine: &Engine, chord: &Chord) {
        // no prompt for a space alone
        if chord.iter().all(|k| *k == XK_space) {
            self.clear_chord(engine);
            return;
        }
        let mut code = self.serialize(chord);
        self.prompt_format.apply_in_place(&mut code);
        let input_len = engine.input_len();
        let mut comp = engine.composition.borrow_mut();
        if comp.is_empty() {
            // makes the engine count as composing, and carries the prompt
            let mut placeholder = Segment::new(0, input_len);
            placeholder.tags.insert(sym!("phony"));
            comp.add_segment(placeholder);
        }
        if let Some(last) = comp.last_mut() {
            last.tags.insert(sym!("chord_prompt"));
            last.prompt = code.into();
        }
    }
    fn finish_chord(&self, engine: &Engine, chord: &Chord) {
        let mut code = self.serialize(chord);
        self.output_format.apply_in_place(&mut code);
        self.clear_chord(engine);
        let Some(keys) = parse_sequence(&code) else {
            engine.env.log(&format!("parse error: unrecognized key sequence '{code}'"));
            return;
        };
        if keys.is_empty() {
            return;
        }
        self.sending_chord.set(true);
        for key in &keys {
            if !engine.process_synthetic_key(key) {
                // sic: named keys are cut down to their low byte
                engine.commit_raw(&String::from_utf8_lossy(&[key.keycode as u8]));
                // characters like a space are not part of the sequence
                self.raw_sequence.borrow_mut().clear();
            }
        }
        self.sending_chord.set(false);
    }
    fn clear_chord(&self, engine: &Engine) {
        {
            let mut comp = engine.composition.borrow_mut();
            let is_only_one = comp.len() == 1;
            let Some(last) = comp.last_mut() else { return };
            if !(is_only_one && last.has_tag(sym!("phony"))) {
                if last.has_tag(sym!("chord_prompt")) {
                    last.prompt.clear();
                    last.tags.remove(sym!("chord_prompt"));
                }
                return;
            }
        }
        engine.clear();
    }
}
