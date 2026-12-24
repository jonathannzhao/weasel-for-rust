// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: BSD-3-Clause
//! Port of gear/ascii_composer.{h,cc}: switching to and from Latin input, for good or just for the
//! text being composed.
use super::keymap::{Fallback, Keymap};
use crate::engine::*;
use crate::key::*;
use crate::sym;
use rime_config::Config;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// What happens to the composition when the mode is switched.
#[derive(Clone, Copy, PartialEq)]
enum SwitchStyle {
    Inline,
    CommitText,
    CommitCode,
    Clear,
    Set,
    Unset,
}
const STYLES: &[(&str, SwitchStyle)] = &[
    ("inline_ascii", SwitchStyle::Inline),
    ("commit_text", SwitchStyle::CommitText),
    ("commit_code", SwitchStyle::CommitCode),
    ("clear", SwitchStyle::Clear),
    ("set_ascii_mode", SwitchStyle::Set),
    ("unset_ascii_mode", SwitchStyle::Unset),
];

#[derive(Clone, Copy, PartialEq)]
enum Modifier {
    Shift,
    Control,
    Alt,
    Super,
}
impl Modifier {
    #[inline]
    fn of(keycode: u32) -> Option<Modifier> {
        match keycode {
            XK_Shift_L | XK_Shift_R => Some(Modifier::Shift),
            XK_Control_L | XK_Control_R => Some(Modifier::Control),
            XK_Alt_L | XK_Alt_R => Some(Modifier::Alt),
            XK_Super_L | XK_Super_R => Some(Modifier::Super),
            _ => None,
        }
    }
}

struct AsciiComposer {
    /// `switch_key`
    bindings: Vec<(u32, SwitchStyle)>,
    caps_lock_switch_style: Option<SwitchStyle>,
    good_old_caps_lock: bool,
    inline_uppercase: bool,
    inline_keypad: bool,
    keymap: Keymap<AsciiComposer>,
    toggle_with_caps: Cell<bool>,
    /// A modifier key that is down with nothing typed since, and until when letting it go counts as a tap.
    pressed: Cell<Option<(Modifier, Instant)>>,
    /// The keys as they were typed, whatever became of them.
    raw_keys: RefCell<String>,
    /// Input and raw keys before switching to Latin inline, to be restored if nothing is changed.
    cached_input: RefCell<String>,
    cached_raw_keys: RefCell<String>,
    /// In Latin mode only until the current composition ends.
    is_inline_ascii: Cell<bool>,
}

/// False when there is nothing like `ascii_composer/switch_key`.
fn load_bindings(t: &Ticket, config: &Config, bindings: &mut Vec<(u32, SwitchStyle)>) -> bool {
    let Some(map) = config.get_map("ascii_composer/switch_key") else { return false };
    for (key, value) in &map {
        let Some(&(_, style)) = value.as_str().and_then(|v| STYLES.iter().find(|s| s.0 == v)) else { continue };
        match KeyEvent::parse(key).filter(|k| k.modifier == 0) {
            Some(k) => {
                bindings.retain(|b| b.0 != k.keycode);
                bindings.push((k.keycode, style));
            }
            None => t.engine.env.log(&format!("invalid ascii mode switch key: {key}")),
        }
    }
    true
}

pub fn create(t: &Ticket) -> Rc<dyn Processor> {
    let config = &t.schema.config;
    let default = t.engine.env.schema(".default");
    let preset = &default.config;
    let flag = |key: &str| {
        let key = format!("ascii_composer/{key}");
        config.get_bool(&key).or_else(|| preset.get_bool(&key)).unwrap_or(false)
    };
    let mut bindings = Vec::new();
    if !load_bindings(t, config, &mut bindings) && !load_bindings(t, preset, &mut bindings) {
        t.engine.env.log("Missing ascii bindings.");
    }
    let caps_lock = bindings.iter().find(|b| b.0 == XK_Caps_Lock).map(|b| match b.1 {
        // can't do that with a key that has a state of its own
        SwitchStyle::Inline | SwitchStyle::Set | SwitchStyle::Unset => SwitchStyle::Clear,
        style => style,
    });
    let mut keymap = Keymap::new(&[]);
    if let Some(c) = [config, preset].into_iter().find(|c| c.get_map("ascii_composer/bindings").is_some()) {
        keymap.load(
            t,
            c,
            "ascii_composer",
            &[
                ("commit_raw_input", |s: &AsciiComposer, e| s.commit_raw_input(e, "")),
                ("commit_raw_input_with_space", |s: &AsciiComposer, e| s.commit_raw_input(e, " ")),
            ],
        );
    }
    let c = Rc::new(AsciiComposer {
        bindings,
        caps_lock_switch_style: caps_lock,
        good_old_caps_lock: flag("good_old_caps_lock"),
        inline_uppercase: flag("inline_uppercase"),
        inline_keypad: flag("inline_keypad"),
        keymap,
        toggle_with_caps: Cell::new(false),
        pressed: Cell::new(None),
        raw_keys: Default::default(),
        cached_input: Default::default(),
        cached_raw_keys: Default::default(),
        is_inline_ascii: Cell::new(false),
    });
    let listener: Rc<dyn Listener> = c.clone();
    t.engine.subscribe(EventKind::Update, Rc::downgrade(&listener));
    t.engine.subscribe(EventKind::Commit, Rc::downgrade(&listener));
    c
}

impl Listener for AsciiComposer {
    fn on_event(&self, engine: &Engine, event: Event) {
        match event {
            Event::Update if self.is_inline_ascii.get() && !engine.is_composing() => {
                // temporary Latin input ends with the composition
                self.is_inline_ascii.set(false);
                self.forget_cached();
                engine.set_option("ascii_mode", false);
            }
            Event::Commit => {
                self.raw_keys.borrow_mut().clear();
                self.forget_cached();
            }
            _ => {}
        }
    }
}

fn keypad_character(keycode: u32) -> Option<char> {
    match keycode {
        XK_KP_0..=XK_KP_9 => char::from_digit(keycode - XK_KP_0, 10),
        XK_KP_Decimal => Some('.'),
        _ => None,
    }
}

impl Processor for AsciiComposer {
    fn process_key_event(&self, engine: &Engine, key: &KeyEvent) -> ProcessResult {
        use ProcessResult::*;
        let ch = key.keycode;
        let modifier = Modifier::of(ch);
        if key.release() {
            if modifier.is_some()
                && let Some((pressed, expires)) = self.pressed.take()
                && modifier == Some(pressed)
                && Instant::now() < expires
            {
                self.toggle_with_key(engine, ch);
            }
            return Noop;
        }
        if (key.modifier & (SHIFT | CONTROL | ALT | SUPER)).count_ones() > 1 {
            self.pressed.set(None);
            return Noop;
        }
        if let Some(style) = self.caps_lock_switch_style {
            let result = self.process_caps_lock(engine, key, style);
            if result != Noop {
                return result;
            }
        }
        if ch == XK_Eisu_toggle {
            self.pressed.set(None);
            self.toggle_with_key(engine, ch);
            return Accepted;
        }
        if let Some(m) = modifier {
            if self.pressed.get().is_none() {
                self.pressed.set(Some((m, Instant::now() + Duration::from_millis(500))));
            }
            return Noop;
        }
        // with any other key, a modifier that is down is not being tapped
        self.pressed.set(None);

        let result = self.keymap.process(self, engine, key, Fallback::None);
        if result != Noop {
            return result;
        }
        if key.modifier & (CONTROL | ALT | SUPER) != 0 {
            return Noop;
        }

        let ascii_mode = engine.get_option(sym!("ascii_mode"));
        let composing = engine.is_composing();
        if self.inline_keypad
            && composing
            && let Some(c) = keypad_character(ch)
        {
            if ascii_mode {
                self.raw_keys.borrow_mut().push(c);
                engine.push_input_char(c);
            } else {
                self.enter_inline_ascii_with(engine, c);
            }
            return Accepted;
        }
        if ascii_mode && composing && key.modifier == 0 {
            let end = match ch {
                XK_space => Some(" "),
                XK_Return | XK_KP_Enter => Some(""),
                _ => None,
            };
            if let Some(end) = end {
                let text = format!("{}{end}", &*engine.input());
                self.commit_and_reset(engine, &text);
                return Accepted;
            }
        }
        let letters_only = {
            // keys that went to the document on their own, such as a space, are history
            let mut raw_keys = self.raw_keys.borrow_mut();
            if !composing && raw_keys.bytes().next_back().is_some_and(|b| !b.is_ascii_alphabetic()) {
                raw_keys.clear();
                self.forget_cached();
            }
            raw_keys.bytes().next().is_none_or(|b| b.is_ascii_alphabetic())
        };
        let character = u8::try_from(ch).ok().filter(|b| (b' '..=b'~').contains(b));
        if self.inline_uppercase
            && !ascii_mode
            && letters_only
            && let Some(c) = character.filter(u8::is_ascii_uppercase)
        {
            self.enter_inline_ascii_with(engine, c as char);
            return Accepted;
        }
        if ascii_mode && !composing {
            return Rejected; // straight to the application
        }
        if let Some(c) = character {
            self.raw_keys.borrow_mut().push(c as char);
            if ascii_mode {
                engine.push_input_char(c as char);
                return Accepted;
            }
            return Noop;
        }
        match ch {
            XK_BackSpace => {
                self.raw_keys.borrow_mut().pop();
                self.forget_cached();
            }
            XK_Escape => {
                self.raw_keys.borrow_mut().clear();
                self.forget_cached();
            }
            _ => {}
        }
        Noop
    }
}

impl AsciiComposer {
    fn forget_cached(&self) {
        self.cached_input.borrow_mut().clear();
        self.cached_raw_keys.borrow_mut().clear();
    }
    fn raw_keys_or_input(&self, engine: &Engine) -> String {
        let raw_keys = self.raw_keys.borrow();
        if raw_keys.is_empty() { engine.input().to_string() } else { raw_keys.clone() }
    }
    fn commit_and_reset(&self, engine: &Engine, text: &str) {
        self.is_inline_ascii.set(false);
        engine.commit_raw(text);
        engine.clear();
        self.raw_keys.borrow_mut().clear();
        self.forget_cached();
        self.pressed.set(None);
        if engine.get_option(sym!("ascii_mode")) {
            engine.set_option("ascii_mode", false);
        }
    }
    /// Drops the candidates and shows what was really typed, as Latin text.
    fn show_raw_keys(&self, engine: &Engine, incoming: Option<char>) {
        *self.cached_input.borrow_mut() = engine.input().to_string();
        *self.cached_raw_keys.borrow_mut() = self.raw_keys.borrow().clone();
        self.raw_keys.borrow_mut().extend(incoming);
        engine.clear_non_confirmed_composition();
        let raw_keys = self.raw_keys.borrow().clone();
        engine.set_input(&raw_keys);
    }
    fn enter_inline_ascii_with(&self, engine: &Engine, c: char) {
        self.show_raw_keys(engine, Some(c));
        engine.set_option("ascii_mode", true);
        self.is_inline_ascii.set(true);
    }
    fn process_caps_lock(&self, engine: &Engine, key: &KeyEvent, style: SwitchStyle) -> ProcessResult {
        if key.keycode == XK_Caps_Lock {
            self.pressed.set(None);
            // Caps Lock keeps its usual meaning after switching to Latin with another key, eg. with Shift
            if self.good_old_caps_lock && !self.toggle_with_caps.get() && engine.get_option(sym!("ascii_mode")) {
                return ProcessResult::Rejected;
            }
            self.toggle_with_caps.set(!key.caps());
            // Assumes the behaviour of IBus: the modifier is still off when the key turns it on.
            // On Windows it is the opposite; front ends there invert the bit.
            self.switch_ascii_mode(engine, !key.caps(), style);
            return if self.good_old_caps_lock { ProcessResult::Rejected } else { ProcessResult::Accepted };
        }
        if !key.caps() {
            return ProcessResult::Noop;
        }
        let letter = u8::try_from(key.keycode).ok().filter(u8::is_ascii_alphabetic);
        if let Some(c) = letter.filter(|_| !self.good_old_caps_lock && key.modifier & (CONTROL | ALT | SUPER) == 0) {
            // Latin letters as if there was no Caps Lock
            engine.commit_raw(&((c ^ 0x20) as char).to_string());
            return ProcessResult::Accepted;
        }
        ProcessResult::Rejected
    }
    fn commit_raw_input(&self, engine: &Engine, end: &str) -> bool {
        if self.raw_keys.borrow().is_empty() && !engine.is_composing() {
            return false;
        }
        let text = self.raw_keys_or_input(engine) + end;
        self.commit_and_reset(engine, &text);
        true
    }
    fn toggle_with_key(&self, engine: &Engine, keycode: u32) {
        let Some(&(_, style)) = self.bindings.iter().find(|b| b.0 == keycode) else { return };
        let old_mode = engine.get_option(sym!("ascii_mode"));
        let new_mode = match style {
            SwitchStyle::Set => true,
            SwitchStyle::Unset => false,
            _ => !old_mode,
        };
        if old_mode != new_mode {
            self.switch_ascii_mode(engine, new_mode, style);
            self.toggle_with_caps.set(keycode == XK_Caps_Lock);
        }
    }
    fn switch_ascii_mode(&self, engine: &Engine, ascii_mode: bool, style: SwitchStyle) {
        if engine.is_composing() {
            self.is_inline_ascii.set(false);
            match style {
                SwitchStyle::Inline if ascii_mode => {
                    self.show_raw_keys(engine, None);
                    self.is_inline_ascii.set(true);
                }
                SwitchStyle::Inline => self.leave_inline_ascii(engine),
                SwitchStyle::CommitText => {
                    engine.confirm_current_selection();
                    self.raw_keys.borrow_mut().clear();
                }
                SwitchStyle::CommitCode => {
                    engine.clear_non_confirmed_composition();
                    let text = self.raw_keys_or_input(engine);
                    engine.commit_raw(&text);
                    engine.clear();
                    self.raw_keys.borrow_mut().clear();
                }
                SwitchStyle::Clear | SwitchStyle::Set | SwitchStyle::Unset => {
                    engine.clear();
                    self.raw_keys.borrow_mut().clear();
                }
            }
        }
        engine.set_option("ascii_mode", ascii_mode);
    }
    fn leave_inline_ascii(&self, engine: &Engine) {
        let restored = {
            let input = self.cached_input.borrow();
            (!input.is_empty() && *self.raw_keys.borrow() == *self.cached_raw_keys.borrow()).then(|| input.clone())
        };
        match restored {
            // nothing was typed in the meantime: back to the candidates
            Some(input) => engine.set_input(&input),
            None => {
                let text = engine.input().to_string();
                engine.commit_raw(&text);
                engine.clear();
                self.raw_keys.borrow_mut().clear();
            }
        }
        self.forget_cached();
    }
}
