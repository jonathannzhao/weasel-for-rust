// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! A scene without a window: pictures for tests, and for whoever wants to see a change without clicking through everything.
use super::paint::{Area, Painter, Tools};
use super::ui::{Input, Memory, Ui};
use super::window::{Command, Scene};

pub struct Still {
    tools: Tools,
    pub memory: Memory,
    /// Seconds since the scene has begun.
    pub now: f64,
    /// Characters that the user had to read in the last picture. What he has made himself does not count, nor do examples.
    /// Explanations do not, either: they are there only for somebody who asks.
    pub said: usize,
    pub commands: Vec<Command>,
    pub pixels: Vec<u32>,
    pub size: (i32, i32),
    /// Draws only what moves, when nothing has happened, as a window does.
    pub thrifty: bool,
    /// How many pictures were drawn that way.
    pub parts: usize,
    last: (Input, Option<Area>),
}
impl Still {
    pub fn new(locale: &'static str) -> Still {
        Still { tools: Tools::new(locale), memory: Memory::default(), now: 0.0, said: 0, commands: Vec::new(), pixels: Vec::new(), size: (0, 0), thrifty: false, parts: 0, last: Default::default() }
    }
    /// The next picture, so many seconds later.
    pub fn draw(&mut self, scene: &mut dyn Scene, input: &Input, scale: f32, seconds: f32) {
        self.now += seconds as f64;
        let (w, h) = scene.size();
        self.size = ((w * scale).round() as i32, (h * scale).round() as i32);
        let quiet = *input == self.last.0 && !(input.pressed || input.released) && input.keys.is_empty() && input.wheel == 0.0;
        let only = self.last.1.take().filter(|_| self.thrifty && quiet);
        if only.is_none() {
            self.pixels.clear();
        }
        self.pixels.resize((self.size.0 * self.size.1) as usize, 0);
        let theme = scene.theme();
        let mut ui = Ui {
            p: Painter::new(&mut self.pixels, self.size.0 as usize, self.size, scale, &mut self.tools),
            input,
            memory: &mut self.memory,
            theme,
            dt: seconds.min(0.05),
            now: self.now,
            again: false,
            soon: f32::INFINITY,
            hand: false,
            deaf: false,
            said: 0,
            within: None,
            again_part: false,
            soon_part: f32::INFINITY,
            moved: None,
            tip: None,
        };
        if let Some(a) = only {
            ui.p.only(ui.p.around(a));
            self.parts += 1;
        }
        ui.begin();
        scene.draw(&mut ui, &mut self.commands);
        ui.end();
        self.said = ui.said;
        self.last = (input.clone(), ui.moved.filter(|_| !ui.again && (ui.soon == f32::INFINITY || ui.again_part || ui.soon_part < ui.soon)));
    }
    /// Lets so much time go by, as a window would.
    pub fn wait(&mut self, scene: &mut dyn Scene, input: &Input, scale: f32, seconds: f32) {
        for _ in 0..(seconds / 0.04).ceil() as usize {
            self.draw(scene, input, scale, 0.04);
        }
    }
    /// A click with the mouse.
    pub fn click(&mut self, scene: &mut dyn Scene, x: f32, y: f32, scale: f32) {
        let at = Input { x, y, inside: true, ..Default::default() };
        self.draw(scene, &at, scale, 0.02);
        self.draw(scene, &Input { down: true, pressed: true, ..at.clone() }, scale, 0.02);
        self.draw(scene, &Input { released: true, ..at }, scale, 0.02);
    }
    /// What is explained to somebody whose mouse rests there.
    pub fn hint(&mut self, scene: &mut dyn Scene, x: f32, y: f32, scale: f32) -> Option<String> {
        self.wait(scene, &Input { x, y, inside: true, ..Default::default() }, scale, 0.8);
        self.memory.told.clone()
    }
    /// As a PNG file.
    pub fn png(&self) -> Vec<u8> {
        let crc = |bytes: &[u8]| {
            !bytes.iter().fold(!0u32, |c, b| (0..8).fold(c ^ *b as u32, |c, _| if c & 1 != 0 { c >> 1 ^ 0xedb8_8320 } else { c >> 1 }))
        };
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut chunk = |name: &[u8], data: &[u8]| {
            out.extend((data.len() as u32).to_be_bytes());
            let whole = [name, data].concat();
            out.extend(&whole);
            out.extend(crc(&whole).to_be_bytes());
        };
        let (w, h) = self.size;
        chunk(b"IHDR", &[&(w as u32).to_be_bytes()[..], &(h as u32).to_be_bytes(), &[8, 2, 0, 0, 0]].concat());
        let mut raw = Vec::with_capacity((h * (w * 3 + 1)) as usize);
        for row in self.pixels.chunks(w.max(1) as usize) {
            raw.push(0);
            row.iter().for_each(|p| raw.extend([(p >> 16) as u8, (p >> 8) as u8, *p as u8]));
        }
        // not compressed: these are thrown away again
        let mut z = vec![0x78, 1];
        let n = raw.len().div_ceil(65535);
        for (i, part) in raw.chunks(65535).enumerate() {
            z.push((i + 1 == n) as u8);
            z.extend((part.len() as u16).to_le_bytes());
            z.extend((!(part.len() as u16)).to_le_bytes());
            z.extend(part);
        }
        let (a, b) = raw.iter().fold((1u32, 0u32), |(a, b), c| ((a + *c as u32) % 65521, (b + (a + *c as u32) % 65521) % 65521));
        z.extend((b << 16 | a).to_be_bytes());
        chunk(b"IDAT", &z);
        chunk(b"IEND", &[]);
        out
    }
}
