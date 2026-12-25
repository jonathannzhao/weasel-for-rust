// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Shapes, icons and text in memory. All sizes are in units of 1/96 inch; edges of boxes are moved to whole pixels, so that
//! they are sharp at every scale.
use super::icons::Icon;
use super::path;
use crate::glyphs::{Ink, Patch, Rasterizer};
use crate::offscreen::Picture;
use crate::raster::{over, scale};
use crate::text::create_factory;
use std::collections::HashMap;
use std::rc::Rc;
use weasel_ipc::types::AntiAliasMode;
use windows::Win32::Graphics::DirectWrite::*;
use windows::core::{HSTRING, Interface};

/// 0xAARRGGBB, not premultiplied.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Color(pub u32);
impl Color {
    pub const NONE: Color = Color(0);
    pub const fn rgb(c: u32) -> Color {
        Color(0xff00_0000 | c)
    }
    /// With this part of its opacity.
    pub fn fade(self, a: f32) -> Color {
        let alpha = ((self.0 >> 24) as f32 * a.clamp(0.0, 1.0) + 0.5) as u32;
        Color(self.0 & 0x00ff_ffff | alpha << 24)
    }
    /// On the way to another one.
    pub fn mix(self, to: Color, t: f32) -> Color {
        let t = t.clamp(0.0, 1.0);
        let part = |shift: u32| {
            let (a, b) = ((self.0 >> shift & 0xff) as f32, (to.0 >> shift & 0xff) as f32);
            ((a + (b - a) * t + 0.5) as u32) << shift
        };
        Color(part(24) | part(16) | part(8) | part(0))
    }
    fn premultiplied(self) -> u32 {
        scale(self.0 | 0xff00_0000, self.0 >> 24)
    }
    /// As the text engine wants it: blue first.
    fn swapped(self) -> i32 {
        (self.0 & 0xff00_ff00 | self.0 >> 16 & 0xff | (self.0 & 0xff) << 16) as i32
    }
    /// How bright it looks, 0 to 1.
    pub fn light(self) -> f32 {
        let part = |shift: u32| (self.0 >> shift & 0xff) as f32 / 255.0;
        0.299 * part(16) + 0.587 * part(8) + 0.114 * part(0)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Area {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}
impl Area {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Area {
        Area { x, y, w, h }
    }
    pub fn has(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
    pub fn grown(&self, by: f32) -> Area {
        Area::new(self.x - by, self.y - by, self.w + 2.0 * by, self.h + 2.0 * by)
    }
    pub fn moved(&self, dx: f32, dy: f32) -> Area {
        Area::new(self.x + dx, self.y + dy, self.w, self.h)
    }
    pub fn center(&self) -> (f32, f32) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }
    /// The `i`th of `n` equal parts side by side, with gaps between them.
    pub fn column(&self, i: usize, n: usize, gap: f32) -> Area {
        let w = (self.w - gap * (n - 1) as f32) / n as f32;
        Area::new(self.x + i as f32 * (w + gap), self.y, w, self.h)
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Fill {
    Solid(Color),
    /// From the top to the bottom.
    Down(Color, Color),
    /// From the top left corner to the bottom right one.
    Slant(Color, Color),
}
impl From<Color> for Fill {
    fn from(c: Color) -> Fill {
        Fill::Solid(c)
    }
}

/// Size and weight of letters.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Type {
    pub size: f32,
    pub bold: bool,
}
impl Type {
    pub const fn new(size: f32) -> Type {
        Type { size, bold: false }
    }
    pub const fn bold(size: f32) -> Type {
        Type { size, bold: true }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

/// A line of text that has been laid out, in pixels.
pub struct Label {
    pub width: i32,
    pub height: i32,
    ink: Option<Ink>,
}

struct Mask {
    size: usize,
    cover: Vec<u8>,
}

/// More of them than are ever on one page.
const MAX_LABELS: usize = 1024;

/// What is worth keeping between two pictures.
pub struct Tools {
    factory: Option<IDWriteFactory2>,
    rasterizer: Option<Rasterizer>,
    formats: HashMap<(u32, bool, String), Option<IDWriteTextFormat>>,
    labels: HashMap<(String, u32, bool, String), Rc<Label>>,
    icons: HashMap<(Icon, u32, u32), Rc<Mask>>,
    /// Which characters are preferred where several countries write the same one in another way.
    locale: &'static str,
}
impl Tools {
    pub fn new(locale: &'static str) -> Tools {
        let factory = create_factory().ok();
        Tools {
            rasterizer: factory.as_ref().and_then(|f| Rasterizer::new(f).ok()),
            factory,
            formats: HashMap::new(),
            labels: HashMap::new(),
            icons: HashMap::new(),
            locale,
        }
    }
    /// `size` in pixels. An empty name means the font of the system.
    fn format(&mut self, size: u32, bold: bool, family: &str) -> Option<IDWriteTextFormat> {
        let key = (size, bold, family.to_string());
        if let Some(f) = self.formats.get(&key) {
            return f.clone();
        }
        let name = HSTRING::from(if family.is_empty() { "Segoe UI" } else { family });
        let weight = if bold { DWRITE_FONT_WEIGHT_SEMI_BOLD } else { DWRITE_FONT_WEIGHT_NORMAL };
        let format = self.factory.as_ref().and_then(|f| unsafe {
            let size = size as f32 / 16.0;
            let f = f.CreateTextFormat(&name, None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, &HSTRING::from(self.locale)).ok()?;
            f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP).ok()?;
            Some(f)
        });
        self.formats.insert(key, format.clone());
        format
    }
    /// `size` in pixels.
    pub fn label(&mut self, text: &str, size: f32, bold: bool, family: &str) -> Rc<Label> {
        let size = (size * 16.0).round() as u32;
        let key = (text.to_string(), size, bold, family.to_string());
        if let Some(l) = self.labels.get(&key) {
            return l.clone();
        }
        if self.labels.len() >= MAX_LABELS {
            self.labels.clear();
        }
        let label = Rc::new(self.make(text, size, bold, family).unwrap_or_else(|| {
            // without DirectWrite there are boxes of plausible size
            let halves: usize = text.chars().map(|c| if (c as u32) < 0x2e80 { 1 } else { 2 }).sum();
            Label { width: (halves as f32 * size as f32 / 32.0) as i32, height: (size as f32 / 12.0) as i32, ink: None }
        }));
        self.labels.insert(key, label.clone());
        label
    }
    fn make(&mut self, text: &str, size: u32, bold: bool, family: &str) -> Option<Label> {
        let format = self.format(size, bold, family)?;
        let wide: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            let layout = self.factory.as_ref()?.CreateTextLayout(&wide, &format, 16_000.0, 1000.0).ok()?;
            let mut m = DWRITE_TEXT_METRICS::default();
            layout.GetMetrics(&mut m).ok()?;
            let ink = self.rasterizer.as_ref()?.rasterize(&layout, (0.0, 0.0), AntiAliasMode::Default);
            let _ = layout.cast::<windows::core::IUnknown>();
            Some(Label { width: m.widthIncludingTrailingWhitespace.ceil() as i32, height: m.height.ceil() as i32, ink })
        }
    }
    /// The fonts of the system that have Chinese characters, by the name that the user knows and the one that every
    /// program understands.
    pub fn chinese_fonts(&self) -> Vec<(String, String)> {
        let mut out = Vec::new();
        let Some(factory) = &self.factory else { return out };
        unsafe {
            let mut all = None;
            if factory.GetSystemFontCollection(&mut all, false).is_err() {
                return out;
            }
            let Some(all) = all else { return out };
            for i in 0..all.GetFontFamilyCount() {
                let one = || -> windows::core::Result<Option<(String, String)>> {
                    let family = all.GetFontFamily(i)?;
                    let font = family.GetFirstMatchingFont(DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL)?;
                    // a simplified character, a common one, and a full stop: icons and old Japanese fonts do not have all of them
                    for c in ['\u{4eec}', '\u{7684}', '\u{3002}'] {
                        if !font.HasCharacter(c as u32)?.as_bool() {
                            return Ok(None);
                        }
                    }
                    let names = family.GetFamilyNames()?;
                    let name = |locale: &str| -> windows::core::Result<Option<String>> {
                        let (mut at, mut exists) = (0u32, windows::core::BOOL(0));
                        names.FindLocaleName(&HSTRING::from(locale), &mut at, &mut exists)?;
                        if !exists.as_bool() {
                            return Ok(None);
                        }
                        let mut text = vec![0u16; names.GetStringLength(at)? as usize + 1];
                        names.GetString(at, &mut text)?;
                        text.pop();
                        Ok(Some(String::from_utf16_lossy(&text)))
                    };
                    let latin = name("en-us")?;
                    let own = name(self.locale)?.or(name("zh-cn")?).or(name("zh-tw")?).or(latin.clone());
                    Ok(own.map(|o| (o.clone(), latin.unwrap_or(o))))
                };
                out.extend(one().ok().flatten());
            }
        }
        out
    }
    fn icon(&mut self, icon: Icon, size: f32, width: f32) -> Rc<Mask> {
        let key = (icon, (size * 4.0).round() as u32, (width * 16.0).round() as u32);
        if let Some(m) = self.icons.get(&key) {
            return m.clone();
        }
        let pixels = size.round().max(1.0) as usize;
        let mask = Rc::new(Mask { size: pixels, cover: path::draw(&path::flatten(icon.path()), 24.0, pixels, width) });
        self.icons.insert(key, mask.clone());
        mask
    }
}

/// Draws one picture.
pub struct Painter<'a> {
    pub data: &'a mut [u32],
    pub stride: usize,
    /// In pixels.
    pub size: (i32, i32),
    /// Pixels for a unit.
    pub scale: f32,
    pub tools: &'a mut Tools,
    /// Everything is drawn with this opacity.
    pub opacity: f32,
    clip: [i32; 4],
}

/// Distance from the edge of a box with round corners, negative inside. The box is given by its center and half its size.
#[inline(always)]
fn away(px: f32, py: f32, half: (f32, f32), r: f32) -> f32 {
    let (qx, qy) = (px.abs() - half.0 + r, py.abs() - half.1 + r);
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r
}
/// The integral of a bell curve, near enough for a shadow.
fn falloff(d: f32, sigma: f32) -> f32 {
    let t = (0.5 - d / (sigma * 4.4)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

impl<'a> Painter<'a> {
    pub fn new(data: &'a mut [u32], stride: usize, size: (i32, i32), scale: f32, tools: &'a mut Tools) -> Painter<'a> {
        Painter { data, stride, size, scale, tools, opacity: 1.0, clip: [0, 0, size.0, size.1] }
    }
    /// Nothing is drawn outside of this from now on. Returns what `set_clip` takes to undo that.
    pub fn clip(&mut self, a: Area) -> [i32; 4] {
        let old = self.clip;
        let [x0, y0, x1, y1] = self.pixels(a);
        self.clip = [x0.max(old[0]), y0.max(old[1]), x1.min(old[2]), y1.min(old[3])];
        old
    }
    pub fn set_clip(&mut self, clip: [i32; 4]) {
        self.clip = clip;
    }
    /// The pixels of an area, and a few around it.
    pub fn around(&self, a: Area) -> [i32; 4] {
        let [x0, y0, x1, y1] = self.pixels(a);
        [x0 - 2, y0 - 2, x1 + 2, y1 + 2]
    }
    /// Nothing outside of these pixels is ever drawn on this picture.
    pub fn only(&mut self, p: [i32; 4]) {
        self.clip = [p[0].max(0), p[1].max(0), p[2].min(self.size.0), p[3].min(self.size.1)];
    }
    fn pixels(&self, a: Area) -> [i32; 4] {
        let p = |v: f32| (v * self.scale).round() as i32;
        [p(a.x), p(a.y), p(a.x + a.w), p(a.y + a.h)]
    }
    fn row(&mut self, y: i32, x0: i32, x1: i32) -> (i32, &mut [u32]) {
        let (x0, x1) = (x0.max(self.clip[0]).max(0), x1.min(self.clip[2]).min(self.size.0));
        if y < self.clip[1].max(0) || y >= self.clip[3].min(self.size.1) || x0 >= x1 {
            return (0, &mut []);
        }
        let at = y as usize * self.stride;
        (x0, self.data.get_mut(at + x0 as usize..at + x1 as usize).unwrap_or_default())
    }

    /// Fills everything whose distance from the edge says so. `reach`: so far outside of the box something may be drawn.
    /// `hidden`: pixels that something opaque will cover afterwards anyway.
    fn shape(&mut self, b: [f32; 4], radius: f32, reach: f32, fill: Fill, hidden: [i32; 4], cover: impl Fn(f32) -> f32) {
        let half = ((b[2] - b[0]) / 2.0, (b[3] - b[1]) / 2.0);
        if half.0 <= 0.0 || half.1 <= 0.0 {
            return;
        }
        let r = radius.min(half.0).min(half.1).max(0.0);
        let (cx, cy) = ((b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0);
        let (from, to) = ((b[1] - reach).floor() as i32, (b[3] + reach).ceil() as i32);
        let (left, right) = ((b[0] - reach).floor() as i32, (b[2] + reach).ceil() as i32);
        // between these columns only the distance from above and below counts
        let deep = r.max(reach) + 1.0;
        let (inner0, inner1) = ((b[0] + deep).ceil() as i32, (b[2] - deep).floor() as i32);
        if to <= self.clip[1] || from >= self.clip[3] || right <= self.clip[0] || left >= self.clip[2] {
            return;
        }
        let opacity = self.opacity;
        let solid = |c: Color| c.fade(opacity).premultiplied();
        // a slanted one has as many colors as there are steps along the slant, not as there are dots
        const STEPS: usize = 1024;
        let slant: Vec<u32> = match fill {
            Fill::Slant(a, b) => (0..=STEPS).map(|i| solid(a.mix(b, i as f32 / STEPS as f32))).collect(),
            _ => Vec::new(),
        };
        let step = STEPS as f32 / (4.0 * half.0);
        for y in from.max(self.clip[1])..to.min(self.clip[3]) {
            let py = y as f32 + 0.5 - cy;
            let down = (py / (2.0 * half.1) + 0.5).clamp(0.0, 1.0);
            let whole = match fill {
                Fill::Solid(c) => Some(solid(c)),
                Fill::Down(a, b) => Some(solid(a.mix(b, down))),
                Fill::Slant(..) => None,
            };
            let color = |x: i32| {
                whole.unwrap_or_else(|| {
                    let at = (x as f32 + 0.5 - b[0]) * step + down * (STEPS / 2) as f32;
                    slant.get(at.max(0.0) as usize).or(slant.last()).copied().unwrap_or(0)
                })
            };
            let dots = |me: &mut Self, x0: i32, x1: i32| {
                let (x0, row) = me.row(y, x0, x1);
                for (x, p) in (x0..).zip(row) {
                    let c = (cover(away(x as f32 + 0.5 - cx, py, half, r)) * 255.0 + 0.5) as u32;
                    if c != 0 {
                        *p = over(*p, scale(color(x), c.min(255)));
                    }
                }
            };
            if inner0 >= inner1 {
                dots(self, left, right);
                continue;
            }
            dots(self, left, inner0);
            dots(self, inner1, right);
            let c = (cover(py.abs() - half.1) * 255.0 + 0.5) as u32;
            if c == 0 {
                continue;
            }
            let (left, right) = if (hidden[1]..hidden[3]).contains(&y) { (hidden[0].clamp(inner0, inner1), hidden[2].clamp(inner0, inner1)) } else { (inner1, inner1) };
            for (from, to) in [(inner0, left), (right, inner1)] {
                let (x0, row) = self.row(y, from, to);
                match whole {
                    Some(w) => {
                        let w = scale(w, c.min(255));
                        if w >> 24 == 255 { row.fill(w) } else { row.iter_mut().for_each(|p| *p = over(*p, w)) }
                    }
                    None if c >= 255 && slant[0] >> 24 == 255 && slant[STEPS] >> 24 == 255 => (x0..).zip(row).for_each(|(x, p)| *p = color(x)),
                    None => (x0..).zip(row).for_each(|(x, p)| *p = over(*p, scale(color(x), c.min(255)))),
                }
            }
        }
    }
    fn edges(&self, a: Area) -> [f32; 4] {
        self.pixels(a).map(|v| v as f32)
    }
    pub fn fill(&mut self, a: Area, radius: f32, fill: impl Into<Fill>) {
        self.shape(self.edges(a), radius * self.scale, 1.0, fill.into(), [0; 4], |d| (0.5 - d).clamp(0.0, 1.0));
    }
    /// A line of this width along the inside of the edge.
    pub fn stroke(&mut self, a: Area, radius: f32, width: f32, color: Color) {
        let w = (width * self.scale).max(1.0);
        self.shape(self.edges(a), radius * self.scale, 1.0, color.into(), [0; 4], |d| (w / 2.0 + 0.5 - (d + w / 2.0).abs()).clamp(0.0, 1.0));
    }
    /// A soft shadow of a box that lies `down` higher than what is below it. The box itself, which is not transparent, has to be
    /// drawn next: what it hides is left out.
    pub fn shadow(&mut self, a: Area, radius: f32, blur: f32, down: f32, color: Color) {
        let sigma = (blur * self.scale / 2.0).max(0.5);
        let hidden = if self.opacity < 1.0 { [0; 4] } else { self.pixels(a.grown(-radius * 0.3 - 1.0)) };
        self.shape(self.edges(a.moved(0.0, down)), radius * self.scale, sigma * 2.2, color.into(), hidden, |d| falloff(d, sigma));
    }
    /// Not moved to whole pixels, so that it can move smoothly.
    pub fn circle(&mut self, x: f32, y: f32, r: f32, fill: impl Into<Fill>) {
        let s = self.scale;
        self.shape([(x - r) * s, (y - r) * s, (x + r) * s, (y + r) * s], r * s, 1.0, fill.into(), [0; 4], |d| (0.5 - d).clamp(0.0, 1.0));
    }
    /// A part of a ring, as wide as `width`: `from` and `part` in turns, beginning at the top.
    pub fn ring(&mut self, x: f32, y: f32, r: f32, width: f32, from: f32, part: f32, color: Color) {
        let n = (part.abs() * 64.0).ceil() as usize;
        let at = |i: usize| {
            let t = (from + part * i as f32 / n.max(1) as f32) * std::f32::consts::TAU;
            (x + r * t.sin(), y - r * t.cos())
        };
        let points: Vec<(f32, f32)> = (0..=n).map(at).collect();
        if n > 0 {
            self.lines(&points, width, color);
        }
    }
    /// Lines from point to point with round ends. Where they overlap they are not darker.
    pub fn lines(&mut self, points: &[(f32, f32)], width: f32, color: Color) {
        let s = self.scale;
        let w = width * s;
        let far = w / 2.0 + 1.0;
        let c = color.fade(self.opacity).premultiplied();
        if let [a, b] = points {
            return self.line((a.0 * s, a.1 * s), (b.0 * s, b.1 * s), w, c);
        }
        let limits = points.iter().fold([f32::MAX, f32::MAX, f32::MIN, f32::MIN], |l, p| {
            [l[0].min(p.0 * s), l[1].min(p.1 * s), l[2].max(p.0 * s), l[3].max(p.1 * s)]
        });
        for y in ((limits[1] - far).floor() as i32).max(self.clip[1])..((limits[3] + far).ceil() as i32).min(self.clip[3]) {
            let py = y as f32 + 0.5;
            // the columns that some line comes near to in this row
            let (mut x0, mut x1) = (f32::MAX, f32::MIN);
            let near: Vec<[f32; 4]> = points
                .windows(2)
                .map(|p| [p[0].0 * s, p[0].1 * s, p[1].0 * s, p[1].1 * s])
                .filter(|l| py >= l[1].min(l[3]) - far && py <= l[1].max(l[3]) + far)
                .collect();
            for l in &near {
                let (dx, dy) = (l[2] - l[0], l[3] - l[1]);
                let (mut from, mut to) = (l[0].min(l[2]), l[0].max(l[2]));
                if dy.abs() > 1e-3 {
                    let at = |y: f32| l[0] + dx * ((y - l[1]) / dy).clamp(0.0, 1.0);
                    let (a, b) = (at(py - far), at(py + far));
                    (from, to) = (a.min(b), a.max(b));
                }
                (x0, x1) = (x0.min(from - far), x1.max(to + far));
            }
            if near.is_empty() {
                continue;
            }
            let (x0, row) = self.row(y, x0.floor() as i32, x1.ceil() as i32);
            for (x, p) in (x0..).zip(row) {
                let px = x as f32 + 0.5;
                let d = near.iter().map(|l| {
                    let (dx, dy) = (l[2] - l[0], l[3] - l[1]);
                    let long = dx * dx + dy * dy;
                    let t = if long > 0.0 { (((px - l[0]) * dx + (py - l[1]) * dy) / long).clamp(0.0, 1.0) } else { 0.0 };
                    (px - l[0] - t * dx).hypot(py - l[1] - t * dy)
                });
                let cover = (w / 2.0 + 0.5 - d.fold(f32::MAX, f32::min)).clamp(0.0, 1.0);
                if cover > 0.0 {
                    *p = over(*p, scale(c, (cover * 255.0 + 0.5) as u32));
                }
            }
        }
    }
    /// The same for a single line, of which pictures have hundreds.
    fn line(&mut self, a: (f32, f32), b: (f32, f32), w: f32, c: u32) {
        let far = w / 2.0 + 1.0;
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let long = dx.hypot(dy).max(1e-3);
        let (ux, uy) = (dx / long, dy / long);
        // so wide is it in each row
        let half = if uy.abs() > 1e-3 { far / uy.abs() } else { f32::MAX };
        for y in ((a.1.min(b.1) - far).floor() as i32).max(self.clip[1])..((a.1.max(b.1) + far).ceil() as i32).min(self.clip[3]) {
            let py = y as f32 + 0.5 - a.1;
            let middle = if uy.abs() > 1e-3 { a.0 + py * ux / uy } else { a.0 };
            let (x0, x1) = ((middle - half).max(a.0.min(b.0) - far), (middle + half).min(a.0.max(b.0) + far));
            let (x0, row) = self.row(y, x0.floor() as i32, x1.ceil() as i32);
            for (x, p) in (x0..).zip(row) {
                let px = x as f32 + 0.5 - a.0;
                let along = px * ux + py * uy;
                let aside = (px * uy - py * ux).abs();
                let d = if along < 0.0 { along.hypot(aside) } else if along > long { (along - long).hypot(aside) } else { aside };
                let cover = (w / 2.0 + 0.5 - d).clamp(0.0, 1.0);
                if cover > 0.0 {
                    *p = over(*p, scale(c, (cover * 255.0 + 0.5) as u32));
                }
            }
        }
    }
    /// An icon with its center there.
    pub fn icon(&mut self, icon: Icon, x: f32, y: f32, size: f32, color: Color) {
        // lines get a little thinner than they were drawn, and not thinner than a pixel
        let width = (1.75 * size / 24.0 * self.scale).max(1.1);
        let mask = self.tools.icon(icon, size * self.scale, width);
        let n = mask.size as i32;
        let (left, top) = ((x * self.scale - n as f32 / 2.0).round() as i32, (y * self.scale - n as f32 / 2.0).round() as i32);
        let c = color.fade(self.opacity).premultiplied();
        for (y, line) in (top..).zip(mask.cover.chunks_exact(mask.size)) {
            let (x0, row) = self.row(y, left, left + n);
            let skip = (x0 - left).max(0) as usize;
            for (p, &a) in row.iter_mut().zip(line.get(skip..).unwrap_or_default()) {
                if a != 0 {
                    *p = over(*p, scale(c, a.into()));
                }
            }
        }
    }

    /// Width of a text.
    pub fn width(&mut self, text: &str, t: Type) -> f32 {
        self.tools.label(text, t.size * self.scale, t.bold, "").width as f32 / self.scale
    }
    /// One line of text in a box, in the middle of its height. What does not fit ends with an ellipsis. Returns its width.
    pub fn text(&mut self, a: Area, text: &str, t: Type, align: Align, color: Color) -> f32 {
        self.text_with(a, text, t, align, color, "")
    }
    /// The same with a certain font.
    pub fn text_with(&mut self, a: Area, text: &str, t: Type, align: Align, color: Color, family: &str) -> f32 {
        let room = (a.w * self.scale).ceil() as i32;
        let size = t.size * self.scale;
        let mut label = self.tools.label(text, size, t.bold, family);
        if label.width > room && room > 0 {
            let all: Vec<char> = text.chars().collect();
            let fits = |n: usize| all[..n].iter().chain(&['…']).collect::<String>();
            let n = (0..all.len()).collect::<Vec<_>>().partition_point(|&n| self.tools.label(&fits(n), size, t.bold, family).width <= room);
            label = self.tools.label(&fits(n.saturating_sub(1)), size, t.bold, family);
        }
        let [x0, y0, x1, y1] = self.pixels(a);
        let x = match align {
            Align::Left => x0,
            Align::Center => x0 + (x1 - x0 - label.width) / 2,
            Align::Right => x1 - label.width,
        };
        self.ink(x, y0 + (y1 - y0 - label.height) / 2, &label, color);
        label.width as f32 / self.scale
    }
    fn ink(&mut self, x: i32, y: i32, label: &Label, color: Color) {
        let color = color.fade(self.opacity);
        if color.0 >> 24 == 0 || y > self.clip[3] || y + 2 * label.height < self.clip[1] || x > self.clip[2] || x + label.width + label.height < self.clip[0] {
            return;
        }
        let c = color.premultiplied();
        match &label.ink {
            Some(Ink::Gray(patches)) => {
                let lut = self.tools.rasterizer.as_mut().map_or([0; 256], |r| r.gray_table(color.swapped()));
                patches.iter().for_each(|p| self.patch(x, y, p, c, &lut));
            }
            Some(Ink::Subpixel(patches)) => {
                let luts = self.tools.rasterizer.as_mut().map_or([[0; 256]; 3], |r| r.subpixel_tables(color.swapped()));
                patches.iter().for_each(|p| self.patch_rgb(x, y, p, color, &luts));
            }
            Some(Ink::Aliased(patches)) => {
                let lut = std::array::from_fn(|i| if i == 0 { 0 } else { 255 });
                patches.iter().for_each(|p| self.patch(x, y, p, c, &lut));
            }
            _ => {}
        }
    }
    fn patch(&mut self, x: i32, y: i32, patch: &Patch, color: u32, lut: &[u8; 256]) {
        let left = x + patch.left;
        for (y, line) in (y + patch.top..).zip(patch.alpha.chunks_exact(patch.width.max(1) as usize)) {
            let (x0, row) = self.row(y, left, left + patch.width);
            for (p, &a) in row.iter_mut().zip(line.get((x0 - left).max(0) as usize..).unwrap_or_default()) {
                if a != 0 {
                    *p = over(*p, scale(color, lut[a as usize].into()));
                }
            }
        }
    }
    fn patch_rgb(&mut self, x: i32, y: i32, patch: &Patch, color: Color, luts: &[[u8; 256]; 3]) {
        let left = x + patch.left;
        let (alpha, rgb) = (color.0 >> 24, [color.0 >> 16 & 0xff, color.0 >> 8 & 0xff, color.0 & 0xff]);
        for (y, line) in (y + patch.top..).zip(patch.alpha.chunks_exact(patch.width.max(1) as usize * 3)) {
            let (x0, row) = self.row(y, left, left + patch.width);
            for (p, a) in row.iter_mut().zip(line.chunks_exact(3).skip((x0 - left).max(0) as usize)) {
                if a == [0, 0, 0] {
                    continue;
                }
                let (mut out, mut sum) = (0, 0);
                for i in 0..3 {
                    let shift = 16 - 8 * i as u32;
                    let cover = u32::from(luts[i][a[i] as usize]) * alpha / 255;
                    out |= (rgb[i] * cover + (*p >> shift & 0xff) * (255 - cover) + 127) / 255 << shift;
                    sum += cover;
                }
                let cover = sum / 3;
                *p = out | (255 * cover + (*p >> 24) * (255 - cover) + 127) / 255 << 24;
            }
        }
    }
    /// A finished picture with its top left corner there.
    pub fn picture(&mut self, x: f32, y: f32, picture: &Picture) {
        let (left, top) = ((x * self.scale).round() as i32, (y * self.scale).round() as i32);
        let opacity = (self.opacity * 255.0 + 0.5) as u32;
        for (y, line) in (top..).zip(picture.pixels.chunks_exact(picture.width.max(1))) {
            let (x0, row) = self.row(y, left, left + picture.width as i32);
            for (p, &c) in row.iter_mut().zip(line.get((x0 - left).max(0) as usize..).unwrap_or_default()) {
                *p = over(*p, if opacity == 255 { c } else { scale(c, opacity) });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn canvas(paint: impl FnOnce(&mut Painter)) -> Vec<u32> {
        let mut tools = Tools { factory: None, rasterizer: None, formats: HashMap::new(), labels: HashMap::new(), icons: HashMap::new(), locale: "zh-cn" };
        let mut data = vec![0xffff_ffff; 40 * 30];
        paint(&mut Painter::new(&mut data, 40, (40, 30), 1.0, &mut tools));
        data
    }
    #[test]
    fn colors() {
        let c = Color::rgb(0x102030);
        assert_eq!((c.fade(0.5).0, c.mix(Color::rgb(0x304050), 0.5).0), (0x8010_2030, 0xff20_3040));
        assert_eq!(c.swapped() as u32, 0xff30_2010);
    }
    #[test]
    fn boxes_are_filled_and_nothing_else() {
        let d = canvas(|p| p.fill(Area::new(5.0, 5.0, 20.0, 10.0), 0.0, Color::rgb(0)));
        assert_eq!(d.iter().filter(|c| **c == 0xff00_0000).count(), 200);
        assert_eq!(d.iter().filter(|c| **c == 0xffff_ffff).count(), 1000);
        // round corners are symmetrical
        let d = canvas(|p| p.fill(Area::new(5.0, 5.0, 20.0, 12.0), 6.0, Color::rgb(0)));
        for y in 0..12 {
            for x in 0..20 {
                assert_eq!(d[(5 + y) * 40 + 5 + x], d[(16 - y) * 40 + 24 - x], "{x} {y}");
            }
        }
        assert_ne!(d[5 * 40 + 5], 0xff00_0000);
    }
    #[test]
    fn outside_of_the_picture_and_the_clip_nothing_happens() {
        let all = Area::new(-50.0, -50.0, 200.0, 200.0);
        canvas(|p| {
            p.fill(all, 20.0, Fill::Slant(Color::rgb(1), Color::rgb(2)));
            p.shadow(all, 3.0, 9.0, 2.0, Color(0x5000_0000));
            p.lines(&[(-30.0, 5.0), (90.0, 80.0), (3.0, -20.0)], 3.0, Color::rgb(0));
            p.icon(Icon::Brain, 0.0, 0.0, 30.0, Color::rgb(0));
            p.ring(39.0, 29.0, 9.0, 2.0, 0.2, 0.9, Color::rgb(0));
        });
        let d = canvas(|p| {
            let old = p.clip(Area::new(10.0, 10.0, 5.0, 5.0));
            p.fill(all, 0.0, Color::rgb(0));
            p.set_clip(old);
        });
        assert_eq!(d.iter().filter(|c| **c != 0xffff_ffff).count(), 25);
    }
}
