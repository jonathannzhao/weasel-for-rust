// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Port of streaming_chord_processor.{h,cc}: chords without waiting for all keys to be released. Letters
//! go into the input at once; the time between keys tells where one chord ends and the next begins.
use crate::candidate::Str;
use crate::composition::Segment;
use crate::engine::*;
use crate::gear::commons::strings;
use crate::key::*;
use crate::sym;
use rime_dict::algebra::Projection;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

#[derive(Clone, Copy)]
struct ChordKey {
    keycode: u32,
    /// What it means in a chord.
    code: char,
    time: Instant,
}

struct StreamingChord {
    key_map: BTreeMap<u32, char>,
    /// Keys like space or semicolon, which mean themselves when pressed alone.
    dual_role_keys: BTreeSet<u32>,
    initials: String,
    finals: String,
    /// A longer pause while typing ends a chord.
    chord_timeout_ms: i64,
    /// Keys that go down within this time belong together.
    chord_duration_ms: i64,
    delimiter: String,
    canonicalizer: Option<Projection>,
    /// Endings of a chord that stand for a key; longer ones first.
    action_suffixes: Vec<(String, KeyEvent)>,

    last_key: Cell<Option<ChordKey>>,
    /// A key with two roles that is down and may still be either.
    pending_key: Cell<Option<ChordKey>>,
    pressed_keys: RefCell<BTreeSet<u32>>,
    chord_start: Cell<usize>,
    is_chord_open: Cell<bool>,
    is_replaying: Cell<bool>,
}

pub fn create(t: &Ticket) -> Rc<dyn Processor> {
    let c = &t.schema.config;
    let text = |key: &str, default: &str| c.get_string(&format!("streaming_chord/{key}")).unwrap_or(default.into());
    let number = |key: &str, default: i32| c.get_int(&format!("streaming_chord/{key}")).unwrap_or(default) as i64;
    let delimiter = c.get_string("streaming_chord/delimiter").unwrap_or_else(|| {
        // the first visible one of the speller, usually '
        let speller = c.get_str("speller/delimiter").unwrap_or("");
        speller.chars().find(|d| *d != ' ').map(String::from).unwrap_or_default()
    });
    let mut key_map = BTreeMap::new();
    for (key, code) in &c.get_map("streaming_chord/key_map").unwrap_or_default() {
        let keycode = KeyEvent::parse(key).map_or(0, |k| k.keycode);
        if let Some(code) = code.as_str().and_then(|s| s.chars().next())
            && keycode != 0
        {
            key_map.insert(keycode, code);
        }
    }
    let is_symbol = |k: &u32| u8::try_from(*k).is_ok_and(|b| (0x20..0x7f).contains(&b) && !b.is_ascii_alphabetic());
    let dual_role_keys = match c.get_list("streaming_chord/dual_role_keys") {
        Some(list) => strings(Some(list)).iter().filter_map(|k| KeyEvent::parse(k)).map(|k| k.keycode).collect(),
        None => key_map.keys().copied().filter(is_symbol).collect(),
    };
    let canonicalizer = c.get_list("streaming_chord/canonicalize").and_then(|rules| {
        Projection::load(strings(Some(rules)).iter().map(String::as_str)).map_err(|e| t.engine.env.log(&e)).ok()
    });
    let mut action_suffixes: Vec<(String, KeyEvent)> = c
        .get_map("streaming_chord/actions")
        .unwrap_or_default()
        .into_iter()
        .filter(|(suffix, _)| !suffix.is_empty())
        .filter_map(|(suffix, key)| Some((suffix, KeyEvent::parse(key.as_str()?)?)))
        .collect();
    action_suffixes.sort_by_key(|a| std::cmp::Reverse(a.0.len()));

    // tells the front end to send key releases
    t.engine.set_option("_chord_typing", true);
    Rc::new(StreamingChord {
        key_map,
        dual_role_keys,
        initials: text("initial_keys", "SCZHLFGDBKTP"),
        finals: text("final_keys", "IUVANREO"),
        chord_timeout_ms: number("chord_timeout_ms", 120),
        chord_duration_ms: number("chord_duration_ms", 60),
        delimiter,
        canonicalizer,
        action_suffixes,
        last_key: Cell::new(None),
        pending_key: Cell::new(None),
        pressed_keys: Default::default(),
        chord_start: Cell::new(0),
        is_chord_open: Cell::new(false),
        is_replaying: Cell::new(false),
    })
}

fn milliseconds(d: Duration) -> i64 {
    d.as_millis() as i64
}

impl Processor for StreamingChord {
    fn process_key_event(&self, engine: &Engine, key: &KeyEvent) -> ProcessResult {
        use ProcessResult::*;
        if self.is_replaying.get() {
            return Noop;
        }
        let keycode = key.keycode;
        if key.release() {
            // a key with two roles was pressed alone
            if self.pending_key.get().is_some_and(|p| p.keycode == keycode) {
                self.replay_pending_key(engine);
                self.reset_tracking(engine);
                return Accepted;
            }
            if !self.pressed_keys.borrow_mut().remove(&keycode) {
                return Noop;
            }
            if self.pressed_keys.borrow().is_empty() {
                if engine.is_composing() {
                    self.canonicalize_chord(engine);
                }
                self.is_chord_open.set(false);
                self.chord_start.set(0);
            }
            return Accepted;
        }
        if key.modifier & (CONTROL | ALT | SUPER) != 0 {
            return Noop;
        }
        if matches!(keycode, XK_BackSpace | XK_Return | XK_Escape) {
            // BackSpace takes back the pending key and nothing else
            let taken_back = keycode == XK_BackSpace && self.pending_key.get().is_some();
            self.reset_tracking(engine);
            return if taken_back { Accepted } else { Noop };
        }

        // sic: other keys stand for the character of the same number, so that XK_Left could be a "final"
        let own_code = char::from_u32(keycode).unwrap_or('\0');
        let mapped = self.key_map.get(&keycode).copied();
        let current = ChordKey { keycode, code: mapped.unwrap_or(own_code), time: Instant::now() };
        let since = |k: &ChordKey| milliseconds(current.time.duration_since(k.time));

        if mapped.is_some() && self.dual_role_keys.contains(&keycode) {
            if let Some(pending) = self.pending_key.get() {
                if pending.keycode == keycode {
                    // the same key twice: the first was meant alone, the second has done its work
                    self.replay_pending_key(engine);
                    self.reset_tracking(engine);
                    return Accepted;
                }
                if since(&pending) <= self.chord_duration_ms {
                    self.pending_key.set(None);
                    self.clear_pending_prompt(engine);
                    self.handle_chord_key(engine, pending);
                    return self.handle_chord_key(engine, current);
                }
                self.replay_pending_key(engine);
                self.reset_tracking(engine);
            } else if self.last_key.get().is_some_and(|last| since(&last) <= self.chord_duration_ms) {
                return self.handle_chord_key(engine, current);
            }
            self.pending_key.set(Some(current));
            self.display_pending_prompt(engine, keycode);
            return Accepted;
        }

        if let Some(pending) = self.pending_key.get() {
            let is_chord_key = self.initials.contains(current.code) || self.finals.contains(current.code);
            if is_chord_key && since(&pending) <= self.chord_duration_ms {
                self.pending_key.set(None);
                self.clear_pending_prompt(engine);
                self.handle_chord_key(engine, pending);
            } else {
                self.replay_pending_key(engine);
            }
        }
        if engine.input_len() == 0 {
            self.reset_tracking(engine);
        }
        self.handle_chord_key(engine, current)
    }
}

impl StreamingChord {
    fn reset_tracking(&self, engine: &Engine) {
        self.clear_pending_prompt(engine);
        self.last_key.set(None);
        self.pending_key.set(None);
        self.pressed_keys.borrow_mut().clear();
        self.chord_start.set(0);
        self.is_chord_open.set(false);
    }
    fn handle_chord_key(&self, engine: &Engine, key: ChordKey) -> ProcessResult {
        let is_initial = self.initials.contains(key.code);
        if !is_initial && !self.finals.contains(key.code) && !self.key_map.contains_key(&key.keycode) {
            return ProcessResult::Noop;
        }
        if self.is_chord_open.get()
            && let Some(last) = self.last_key.get()
        {
            let pause = milliseconds(key.time.duration_since(last.time));
            // from the right hand's final back to the left hand's initial
            let is_next_syllable = self.finals.contains(last.code) && is_initial && pause > self.chord_duration_ms;
            if pause > self.chord_timeout_ms || is_next_syllable {
                if !self.delimiter.is_empty() && !engine.input().ends_with(&self.delimiter) {
                    engine.push_input(&self.delimiter);
                }
                self.pressed_keys.borrow_mut().clear();
                self.is_chord_open.set(false);
                self.chord_start.set(0);
            }
        }
        if !self.is_chord_open.get() {
            self.chord_start.set(engine.input_len());
            self.is_chord_open.set(true);
        }
        engine.push_input_char(key.code);
        self.last_key.set(Some(key));
        self.pressed_keys.borrow_mut().insert(key.keycode);
        ProcessResult::Accepted
    }
    /// Sends a key with two roles as itself: it selects a word, commits punctuation...
    fn replay_pending_key(&self, engine: &Engine) {
        let Some(key) = self.pending_key.take() else { return };
        self.clear_pending_prompt(engine);
        self.is_replaying.set(true);
        let has_input = engine.input_len() > 0;
        if !engine.process_synthetic_key(&KeyEvent::new(key.keycode, 0))
            && !has_input
            && let Some(c) = u8::try_from(key.keycode).ok().filter(|b| (0x20..0x7f).contains(b))
        {
            engine.commit_raw(&(c as char).to_string());
        }
        self.is_replaying.set(false);
    }
    fn display_pending_prompt(&self, engine: &Engine, keycode: u32) {
        let prompt: Str = match u8::try_from(keycode) {
            Ok(b' ') => "\u{2423}".into(),
            Ok(c @ 0x21..0x7f) => ['[', c as char, ']'].into_iter().collect(),
            _ => "·".into(),
        };
        let input_len = engine.input_len();
        let mut comp = engine.composition.borrow_mut();
        if comp.is_empty() {
            let mut placeholder = Segment::new(0, input_len);
            placeholder.tags.insert(sym!("phony"));
            comp.add_segment(placeholder);
        }
        if let Some(last) = comp.last_mut() {
            last.tags.insert(sym!("chord_prompt"));
            last.prompt = prompt;
        }
    }
    fn clear_pending_prompt(&self, engine: &Engine) {
        {
            let mut comp = engine.composition.borrow_mut();
            let Some(last) = comp.last_mut() else { return };
            if !last.has_tag(sym!("phony")) {
                if last.has_tag(sym!("chord_prompt")) {
                    last.prompt.clear();
                    last.tags.remove(sym!("chord_prompt"));
                }
                return;
            }
            comp.pop();
        }
        // there may be codes that have not been translated yet
        if engine.input_len() == 0 {
            engine.clear();
        }
    }
    /// Replaces the codes of the chord by their standard spelling when all its keys are up.
    fn canonicalize_chord(&self, engine: &Engine) {
        let Some(canonicalizer) = &self.canonicalizer else { return };
        let mut chord = engine.input().get(self.chord_start.get()..).unwrap_or("").to_string();
        if chord.is_empty() {
            return;
        }
        super::pop_bytes(engine, chord.len());
        canonicalizer.apply_in_place(&mut chord);
        let action = self.action_suffixes.iter().find(|a| chord.ends_with(&a.0));
        if let Some((suffix, _)) = action {
            chord.truncate(chord.len() - suffix.len());
        }
        engine.push_input(&chord);
        if let Some((_, key)) = action.filter(|a| a.1.keycode != 0) {
            self.is_replaying.set(true);
            engine.process_synthetic_key(key);
            self.is_replaying.set(false);
        }
    }
}
