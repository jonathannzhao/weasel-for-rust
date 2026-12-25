// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! What controls are made of. A page is a function that draws itself anew for every picture and asks on the way whether the
//! mouse is on what it has just drawn. There are no objects for buttons, so nothing can disagree with what is on the screen.
use super::paint::{Align, Area, Color, Painter, Type};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::collections::HashMap;

/// A number for a control: its name, and which one of several.
pub const fn id(name: &str, i: usize) -> u64 {
    let b = name.as_bytes();
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    let mut k = 0;
    while k < b.len() {
        h = (h ^ b[k] as u64).wrapping_mul(0x100_0000_01b3);
        k += 1;
    }
    (h ^ i as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Next,
    Previous,
    Press,
    Escape,
    Left,
    Right,
    Up,
    Down,
}

/// What has happened since the last picture. Places are in units of 1/96 inch.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Input {
    pub x: f32,
    pub y: f32,
    /// The mouse is in the window.
    pub inside: bool,
    /// The left button.
    pub down: bool,
    pub pressed: bool,
    pub released: bool,
    /// Notches, down is positive.
    pub wheel: f32,
    pub keys: Vec<Key>,
}

/// What lasts from one picture to the next.
#[derive(Default)]
pub struct Memory {
    values: HashMap<u64, f32>,
    /// The control on which the button went down.
    held: u64,
    focus: u64,
    /// The focus came from the keyboard, so it has to be seen.
    by_key: bool,
    /// Controls of the last picture in their order, and where they were.
    pub controls: Vec<(u64, Area)>,
    /// Places of the last picture that explain themselves.
    hints: Vec<Area>,
    /// The explanation that the mouse is on, and since when.
    hint: (u64, f64),
    /// Since when none has been on show.
    quiet: f64,
    /// The explanation on show.
    pub told: Option<String>,
}
impl Memory {
    /// What the mouse is on there. As long as that is the same, a movement of the mouse changes nothing.
    pub fn spot(&self, x: f32, y: f32) -> (Option<usize>, Option<usize>) {
        (self.controls.iter().rposition(|c| c.1.has(x, y)), self.hints.iter().rposition(|h| h.has(x, y)))
    }
    /// Puts something where it is going to be, without a movement.
    pub fn put(&mut self, id: u64, value: f32) {
        self.values.insert(id, value);
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub dark: bool,
    pub back: Color,
    pub side: Color,
    pub card: Color,
    pub line: Color,
    pub text: Color,
    pub dim: Color,
    pub faint: Color,
    pub accent: Color,
    pub on_accent: Color,
    /// The accent, hardly to be seen: behind what is chosen.
    pub soft: Color,
    pub good: Color,
    pub bad: Color,
    /// The two colors that stand for the neural network everywhere.
    pub mind: (Color, Color),
}
impl Theme {
    pub const LIGHT: Theme = Theme {
        dark: false,
        back: Color::rgb(0xf5f6f9),
        side: Color::rgb(0xeceef3),
        card: Color::rgb(0xffffff),
        line: Color::rgb(0xe1e4ea),
        text: Color::rgb(0x1c1f26),
        dim: Color::rgb(0x656b78),
        faint: Color::rgb(0xa7adb9),
        accent: Color::rgb(0x2f6bed),
        on_accent: Color::rgb(0xffffff),
        soft: Color::rgb(0xe8effd),
        good: Color::rgb(0x18a058),
        bad: Color::rgb(0xd6453d),
        mind: (Color::rgb(0x6a5cf0), Color::rgb(0x12b5b0)),
    };
    pub const DARK: Theme = Theme {
        dark: true,
        back: Color::rgb(0x17191e),
        side: Color::rgb(0x111317),
        card: Color::rgb(0x21242b),
        line: Color::rgb(0x31353e),
        text: Color::rgb(0xeceef2),
        dim: Color::rgb(0x9aa1af),
        faint: Color::rgb(0x626977),
        accent: Color::rgb(0x5b8cff),
        on_accent: Color::rgb(0xffffff),
        soft: Color::rgb(0x263250),
        good: Color::rgb(0x3ecb7f),
        bad: Color::rgb(0xff7a70),
        mind: (Color::rgb(0x8f83ff), Color::rgb(0x2fd6cf)),
    };
}

/// What somebody does with a control.
#[derive(Clone, Copy, Debug)]
pub struct Touch {
    pub over: bool,
    pub held: bool,
    pub clicked: bool,
    /// How far the mouse has come on it, or left it, 0 to 1: for a color that changes smoothly.
    pub warm: f32,
}

pub struct Ui<'a> {
    pub p: Painter<'a>,
    pub input: &'a Input,
    pub memory: &'a mut Memory,
    pub theme: Theme,
    /// Seconds since the last picture, and since the window was opened.
    pub dt: f32,
    pub now: f64,
    /// Something is moving, so another picture is needed at once.
    pub again: bool,
    /// Seconds until the next picture is wanted when nothing else happens. Whoever moves slowly need not keep the computer busy.
    pub soon: f32,
    /// The mouse is on something that can be clicked.
    pub hand: bool,
    /// Something lies above what is drawn now, so the mouse does not mean it.
    pub deaf: bool,
    /// Characters that the user has to read on this picture.
    pub said: usize,
    /// What moves from now on is in this part of the window, so that only that has to be drawn again: see `part`.
    pub within: Option<Area>,
    /// The same as `again` and `soon` for the part `moved`.
    pub again_part: bool,
    pub soon_part: f32,
    pub moved: Option<Area>,
    /// The explanation of what the mouse is on.
    pub tip: Option<(Area, String)>,
}
/// How long the mouse has to rest on something until it is explained, and the time in which the next one comes at once.
const REST: f64 = 0.4;
const STILL_READING: f64 = 0.6;

impl Ui<'_> {
    /// Goes from where it was to `target`, fast at first. The first time it is there at once. `pace`: per second.
    pub fn ease(&mut self, id: u64, target: f32, pace: f32) -> f32 {
        let v = self.memory.values.entry(id).or_insert(target);
        *v += (target - *v) * (1.0 - (-pace * self.dt).exp());
        let there = (*v - target).abs() < 0.002 * target.abs().max(1.0);
        if there {
            *v = target;
        }
        let v = *v;
        if !there {
            self.more();
        }
        v
    }
    /// Another picture is wanted as soon as possible.
    pub fn more(&mut self) {
        match self.within {
            Some(a) => {
                self.again_part = true;
                self.join(a);
            }
            None => self.again = true,
        }
    }
    /// Another picture is wanted after so many seconds at the latest.
    pub fn after(&mut self, seconds: f32) {
        match self.within {
            Some(a) => {
                self.soon_part = self.soon_part.min(seconds.max(0.0));
                self.join(a);
            }
            None => self.soon = self.soon.min(seconds.max(0.0)),
        }
    }
    fn join(&mut self, a: Area) {
        self.moved = Some(self.moved.map_or(a, |b| {
            let (x, y) = (a.x.min(b.x), a.y.min(b.y));
            Area::new(x, y, (a.x + a.w).max(b.x + b.w) - x, (a.y + a.h).max(b.y + b.h) - y)
        }));
    }
    /// Draws something that moves only inside of this area. What is outside must not depend on the time.
    pub fn part<R>(&mut self, a: Area, draw: impl FnOnce(&mut Self) -> R) -> R {
        let old = self.within.replace(a);
        let done = draw(self);
        self.within = old;
        done
    }
    /// Explains what is there when the mouse rests on it. The first line is the name.
    pub fn hint(&mut self, a: Area, text: &str) {
        if self.deaf {
            return;
        }
        self.memory.hints.push(a);
        if self.input.inside && a.has(self.input.x, self.input.y) {
            self.tip = Some((a, text.to_string()));
        }
    }
    /// Shows the explanation, if it is time for that. The last thing that a scene draws.
    pub fn show_hint(&mut self) {
        self.memory.told = None;
        let Some((a, text)) = self.tip.take() else {
            if self.memory.hint.0 != 0 {
                (self.memory.hint, self.memory.quiet) = ((0, 0.0), self.now);
            }
            return;
        };
        let mut h = DefaultHasher::new();
        (text.as_str(), a.x.to_bits(), a.y.to_bits()).hash(&mut h);
        let key = h.finish() | 1;
        if self.memory.hint.0 != key {
            let reading = self.memory.hint.0 != 0 && self.now - self.memory.hint.1 > REST || self.now - self.memory.quiet < STILL_READING && self.memory.quiet > 0.0;
            self.memory.hint = (key, if reading { self.now - REST } else { self.now });
        }
        // whoever clicks knows already
        if self.input.down || self.input.pressed {
            self.memory.hint.1 = f64::INFINITY;
        }
        let since = self.now - self.memory.hint.1;
        if since < REST {
            if since.is_finite() {
                self.after((REST - since) as f32 + 0.005);
            }
            return;
        }
        let come = ((since - REST) / 0.12).clamp(0.0, 1.0) as f32;
        if come < 1.0 {
            self.more();
        }
        const SIZE: f32 = 12.5;
        const LINE: f32 = 19.0;
        const WIDE: f32 = 250.0;
        let mut lines: Vec<(String, Type)> = Vec::new();
        for (i, paragraph) in text.lines().enumerate() {
            let t = Type { size: SIZE, bold: i == 0 && text.contains('\n') };
            let mut line = String::new();
            for c in paragraph.chars() {
                line.push(c);
                if self.p.width(&line, t) > WIDE {
                    // Latin words stay whole; a line does not begin with a comma
                    let at = line.rfind(' ').filter(|_| c.is_ascii()).map_or_else(|| line.len() - c.len_utf8(), |i| i + 1);
                    let at = if "，。、；：？！）".contains(c) { line[..at].char_indices().next_back().map_or(at, |l| l.0) } else { at };
                    let rest = line.split_off(at.max(1).min(line.len()));
                    lines.push((std::mem::replace(&mut line, rest), t));
                }
            }
            lines.push((line, t));
        }
        let w = lines.iter().map(|l| self.p.width(&l.0, l.1)).fold(0.0, f32::max) + 24.0;
        let h = lines.len() as f32 * LINE + 14.0;
        let (room_w, room_h) = (self.p.size.0 as f32 / self.p.scale, self.p.size.1 as f32 / self.p.scale);
        let below = a.y + a.h + 8.0;
        let y = if below + h < room_h - 4.0 { below } else { (a.y - h - 8.0).max(4.0) };
        let b = Area::new((a.x + a.w / 2.0 - w / 2.0).min(room_w - w - 8.0).max(8.0), y + 4.0 * (1.0 - come), w, h);
        let old = std::mem::replace(&mut self.p.opacity, come);
        self.memory.told = Some(text);
        let back = if self.theme.dark { 0x3a_404c } else { 0x24_2833 };
        self.p.shadow(b, 9.0, 14.0, 4.0, Color(0x5010_1420));
        self.p.fill(b, 9.0, Color::rgb(back));
        for (i, (line, t)) in lines.iter().enumerate() {
            let color = Color::rgb(if t.bold || lines.len() == 1 { 0xffffff } else { 0xc9ced9 });
            self.p.text(Area::new(b.x + 12.0, b.y + 7.0 + i as f32 * LINE, w, LINE), line, *t, Align::Left, color);
        }
        self.p.opacity = old;
    }
    /// A control at this place.
    pub fn touch(&mut self, id: u64, a: Area) -> Touch {
        let i = self.input;
        let over = i.inside && !self.deaf && a.has(i.x, i.y);
        if !self.deaf {
            self.memory.controls.push((id, a));
        }
        if over && i.pressed {
            self.memory.held = id;
            (self.memory.focus, self.memory.by_key) = (id, false);
        }
        let mine = self.memory.held == id;
        let focus = self.memory.focus == id && !self.deaf;
        let clicked = (mine && i.released && over) || (focus && i.keys.contains(&Key::Press));
        self.hand |= over;
        if focus && self.memory.by_key {
            let c = self.theme.accent;
            self.p.stroke(a.grown(3.0), 12.0, 2.0, c.fade(0.6));
        }
        // only the control itself changes, and the shadow around it
        let warm = self.part(a.grown(24.0), |ui| ui.ease(id ^ 0x5555, over as u8 as f32, 18.0));
        Touch { over, held: mine && i.down, clicked, warm }
    }
    /// Is this what the keyboard is about now?
    pub fn has_focus(&self, id: u64) -> bool {
        self.memory.focus == id && !self.deaf
    }
    /// To be called before a picture is drawn: the keyboard moves the focus among the controls of the last one.
    pub fn begin(&mut self) {
        for k in &self.input.keys {
            let step = match k {
                Key::Next => 1,
                Key::Previous => -1,
                _ => continue,
            };
            let all = &self.memory.controls;
            if all.is_empty() {
                continue;
            }
            let at = all.iter().position(|c| c.0 == self.memory.focus).map_or(if step > 0 { -1 } else { 0 }, |i| i as i32);
            self.memory.focus = all[(at + step).rem_euclid(all.len() as i32) as usize].0;
            self.memory.by_key = true;
        }
        self.memory.controls.clear();
        self.memory.hints.clear();
    }
    /// To be called after that.
    pub fn end(&mut self) {
        if self.input.released || !self.input.down {
            self.memory.held = 0;
        }
    }
    /// Text for the user to read.
    pub fn say(&mut self, a: Area, text: &str, t: Type, align: Align, color: Color) -> f32 {
        self.said += text.chars().filter(|c| c.is_alphanumeric()).count();
        self.p.text(a, text, t, align, color)
    }
}
