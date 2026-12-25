// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Draws the window into a plain array of pixels.
//!
//! The original paints with Direct2D on a software D3D11 device. For a window this small the
//! work of that machinery (command lists, worker threads, presenting) outweighs the drawing
//! by far. Rectangles with round corners, soft shadows and glyph masks are simple enough to
//! be blended directly; the result is the same up to rounding, see tests/against_cpp.rs.

use crate::geom::{Rect, Size};
use crate::glyphs::{Ink, Patch};
use crate::icon::{self, StatusIcon};
use crate::layout::{Font, RoundInfo, is_transparent};
use crate::outline;
use crate::paint::Canvas;
use crate::shadow;
use crate::text::TextEngine;
use std::rc::Rc;
use weasel_ipc::types::{UIStyle, WString};

/// Shadows kept at most, and masks for corners.
const MAX_CACHED: usize = 24;

/// All four channels times `a` / 255, rounded.
#[inline(always)]
pub(crate) fn scale(c: u32, a: u32) -> u32 {
    let rb = (c & 0x00ff_00ff) * a + 0x0080_0080;
    let rb = (rb + (rb >> 8 & 0x00ff_00ff)) >> 8 & 0x00ff_00ff;
    let ag = (c >> 8 & 0x00ff_00ff) * a + 0x0080_0080;
    let ag = (ag + (ag >> 8 & 0x00ff_00ff)) & 0xff00_ff00;
    rb | ag
}

/// Puts a premultiplied colour over another one.
#[inline(always)]
pub(crate) fn over(dst: u32, src: u32) -> u32 {
    src.wrapping_add(scale(dst, 255 - (src >> 24)))
}

/// 0xAABBGGRR as in the style to premultiplied 0xAARRGGBB.
fn premultiplied(color: i32) -> u32 {
    let c = color as u32;
    let swapped = c & 0xff00 | (c & 0xff) << 16 | c >> 16 & 0xff;
    scale(swapped | 0xff00_0000, c >> 24)
}

/// Blends one colour over the columns `x0..x1` of a row, as far as they exist.
#[inline]
fn run(row: &mut [u32], x0: i32, x1: i32, color: u32) {
    let (x0, x1) = (x0.max(0) as usize, (x1.max(0) as usize).min(row.len()));
    let Some(row) = row.get_mut(x0..x1) else { return };
    match color >> 24 {
        255 => row.fill(color),
        0 => {}
        _ => row.iter_mut().for_each(|p| *p = over(*p, color)),
    }
}

#[inline(always)]
fn dot(row: &mut [u32], x: i32, color: u32, coverage: u8) {
    // A negative column becomes a huge one, which does not exist either.
    if coverage != 0
        && let Some(p) = row.get_mut(x as usize)
    {
        *p = over(*p, scale(color, coverage.into()));
    }
}

/// Pixels are premultiplied 0xAARRGGBB, top row first.
pub struct Pixels<'a> {
    pub data: &'a mut [u32],
    pub stride: usize,
    pub width: i32,
    pub height: i32,
}

impl Pixels<'_> {
    /// The part of row `y` between `x0` and `x1`, as far as it exists.
    #[inline]
    fn part(&mut self, y: i32, x0: i32, x1: i32) -> &mut [u32] {
        let (x0, x1) = (x0.max(0), x1.min(self.width));
        if y < 0 || y >= self.height || x0 >= x1 {
            return &mut [];
        }
        let at = y as usize * self.stride;
        self.data.get_mut(at + x0 as usize..at + x1 as usize).unwrap_or_default()
    }

    #[inline]
    fn row(&mut self, y: i32) -> &mut [u32] {
        self.part(y, 0, i32::MAX)
    }

    /// The rows of `rc` that exist.
    fn rows(&self, rc: Rect) -> std::ops::Range<i32> {
        rc.top.max(0)..rc.bottom.min(self.height)
    }

    /// Makes everything outside of `rc` transparent.
    fn clear_around(&mut self, rc: Rect) {
        for y in 0..self.height {
            if y < rc.top || y >= rc.bottom {
                self.row(y).fill(0);
            } else {
                self.part(y, 0, rc.left).fill(0);
                self.part(y, rc.right, i32::MAX).fill(0);
            }
        }
    }
}

/// Coverage of a square block of pixels at a corner, for the corner at the top left.
struct Mask {
    radius: f32,
    /// Width of the line in pixels, 0 for a filled shape.
    line: i32,
    size: i32,
    data: Vec<u8>,
    /// Coverage across a straight side of the line, from the outside in.
    side: Vec<u8>,
}

fn to_bytes(coverage: &[f32]) -> Vec<u8> {
    coverage.iter().map(|c| (c * 255.0 + 0.5) as u8).collect()
}

impl Mask {
    fn fill(radius: f32) -> Mask {
        let size = radius.ceil() as usize;
        let mut kept = outline::corner_deficit(radius, size);
        kept.iter_mut().for_each(|d| *d = 1.0 - *d);
        Mask { radius, line: 0, size: size as i32, data: to_bytes(&kept), side: Vec::new() }
    }

    /// A radius of 0 gives a square corner.
    fn stroke(radius: f32, line: i32) -> Mask {
        let half = line as f32 / 2.0;
        // Pixels of the block that lie outside of the rectangle.
        let pad = (line + 1) / 2;
        let size = pad + (radius + half).ceil() as i32;
        let side: Vec<f32> = (0..2 * pad).map(|k| outline::across(half, pad, k)).collect();
        Mask {
            radius,
            line,
            size,
            data: to_bytes(&outline::corner_stroke(radius, half, pad, size)),
            side: to_bytes(&side),
        }
    }

    #[inline(always)]
    fn at(&self, i: i32, j: i32) -> u8 {
        self.data.get((j * self.size + i) as usize).copied().unwrap_or(0)
    }
}

/// A shadow at the smallest size that shows all of it; the middle row and column repeat.
struct Shadow {
    color: i32,
    radius: f32,
    round: RoundInfo,
    sigma: f32,
    width: i32,
    height: i32,
    /// From the edge of the picture to where it no longer changes.
    edge: i32,
    margin: i32,
    data: Vec<u32>,
}

struct IconPicture {
    icon: StatusIcon,
    file: WString,
    size: i32,
    picture: icon::Image,
}

/// Shapes worth keeping between frames.
#[derive(Default)]
pub struct Shapes {
    masks: Vec<Rc<Mask>>,
    shadows: Vec<Shadow>,
    icon: Option<IconPicture>,
}

impl Shapes {
    fn mask(&mut self, radius: f32, line: i32) -> Rc<Mask> {
        if let Some(m) = self.masks.iter().find(|m| m.radius == radius && m.line == line) {
            return m.clone();
        }
        if self.masks.len() >= MAX_CACHED {
            self.masks.remove(0);
        }
        let mask = if line == 0 { Mask::fill(radius) } else { Mask::stroke(radius, line) };
        let mask = Rc::new(mask);
        self.masks.push(mask.clone());
        mask
    }

    fn shadow(
        &mut self,
        rc: Rect,
        radius: f32,
        color: i32,
        round: RoundInfo,
        sigma: f32,
    ) -> Option<&Shadow> {
        let margin = shadow::reach(sigma) as i32;
        let edge = margin + radius.ceil() as i32 + margin;
        let fit = |extent: i32| extent.min(2 * (edge - margin) + 1);
        let (width, height) = (fit(rc.width()), fit(rc.height()));
        if !(Size { cx: width + 2 * margin, cy: height + 2 * margin }).is_sane() {
            return None;
        }
        let hit = self.shadows.iter().position(|s| {
            s.color == color
                && s.radius == radius
                && s.round == round
                && s.sigma == sigma
                && s.width == width
                && s.height == height
        });
        let index = hit.unwrap_or_else(|| {
            if self.shadows.len() >= MAX_CACHED {
                self.shadows.remove(0);
            }
            let c = color as u32;
            let opacity = |shift: u32| (c >> shift & 0xff) as f32;
            let (r, g, b, a) = (opacity(0), opacity(8), opacity(16), opacity(24) / 255.0);
            let data = shadow::opacity(width as usize, height as usize, radius, &round, sigma)
                .iter()
                .map(|v| {
                    let a = v * a;
                    let ch = |c: f32| (c * a + 0.5) as u32;
                    ch(255.0) << 24 | ch(r) << 16 | ch(g) << 8 | ch(b)
                })
                .collect();
            self.shadows.push(Shadow {
                color,
                radius,
                round,
                sigma,
                width,
                height,
                edge,
                margin,
                data,
            });
            self.shadows.len() - 1
        });
        self.shadows.get(index)
    }

    fn icon(&mut self, icon: StatusIcon, file: &[u16], size: i32) -> Option<&icon::Image> {
        let hit = self
            .icon
            .as_ref()
            .is_some_and(|i| i.icon == icon && i.file == file && i.size == size);
        if !hit {
            let picture = icon::load(icon, file, size)?;
            self.icon = Some(IconPicture { icon, file: file.to_vec(), size, picture });
        }
        self.icon.as_ref().map(|i| &i.picture)
    }
}

/// One frame in the making.
pub struct Frame<'a> {
    px: Pixels<'a>,
    shapes: &'a mut Shapes,
    text: Option<&'a mut TextEngine>,
    style: &'a UIStyle,
    scale: f32,
    /// The memory still holds the picture before.
    old: bool,
}

/// Replaces the picture by what `paint` draws. What it leaves out becomes transparent.
/// Without a text engine only the shapes are drawn.
pub fn draw<'a>(
    px: Pixels<'a>,
    shapes: &'a mut Shapes,
    mut text: Option<&'a mut TextEngine>,
    style: &'a UIStyle,
    scale: f32,
    paint: impl FnOnce(&mut Frame<'a>),
) {
    if let Some(text) = &mut text {
        text.next_frame();
    }
    let mut frame = Frame { px, shapes, text, style, scale, old: true };
    paint(&mut frame);
    frame.begin();
}

impl Frame<'_> {
    /// Clears the old picture before the first shape is drawn.
    fn begin(&mut self) {
        self.begin_around(Rect::default());
    }

    /// The same if the first shape is going to replace everything inside of `rc` anyway,
    /// which saves writing most of the window twice.
    fn begin_around(&mut self, rc: Rect) {
        if std::mem::take(&mut self.old) {
            self.px.clear_around(rc);
        }
    }

    /// Makes fully transparent pixels all but transparent, so that the mouse notices them.
    pub fn make_solid(&mut self, rc: Rect) {
        self.begin();
        for y in self.px.rows(rc) {
            for p in self.px.part(y, rc.left, rc.right) {
                if *p == 0 {
                    *p = 0x0100_0000;
                }
            }
        }
    }

    fn patch(&mut self, x: i32, y: i32, patch: &Patch, color: u32, lut: &[u8; 256]) {
        let (left, top) = (x + patch.left, y + patch.top);
        let skip = (-left).clamp(0, patch.width) as usize;
        for (y, line) in (top..).zip(patch.alpha.chunks_exact(patch.width.max(1) as usize)) {
            let row = self.px.part(y, left, left + patch.width);
            for (p, &a) in row.iter_mut().zip(&line[skip..]) {
                if a != 0 {
                    *p = over(*p, scale(color, lut[a as usize].into()));
                }
            }
        }
    }

    /// Red, green and blue have a coverage of their own (ClearType).
    fn patch_rgb(&mut self, x: i32, y: i32, patch: &Patch, color: i32, luts: &[[u8; 256]; 3]) {
        let c = color as u32;
        let alpha = c >> 24;
        // Straight colour, red first.
        let rgb = [c & 0xff, c >> 8 & 0xff, c >> 16 & 0xff];
        let (left, top) = (x + patch.left, y + patch.top);
        let skip = (-left).clamp(0, patch.width) as usize;
        for (y, line) in (top..).zip(patch.alpha.chunks_exact(patch.width.max(1) as usize * 3)) {
            let row = self.px.part(y, left, left + patch.width);
            for (p, a) in row.iter_mut().zip(line.chunks_exact(3).skip(skip)) {
                if a == [0, 0, 0] {
                    continue;
                }
                let mut out = 0;
                let mut sum = 0;
                for i in 0..3 {
                    let shift = 16 - 8 * i as u32;
                    let cover = u32::from(luts[i][a[i] as usize]) * alpha / 255;
                    let old = *p >> shift & 0xff;
                    let new = (rgb[i] * cover + old * (255 - cover) + 127) / 255;
                    out |= new << shift;
                    sum += cover;
                }
                let cover = sum / 3;
                let old = *p >> 24;
                let new = (255 * cover + old * (255 - cover) + 127) / 255;
                *p = out | new << 24;
            }
        }
    }

    /// A finished picture at a place of the window.
    fn picture(&mut self, x: i32, y: i32, width: i32, data: &[u32]) {
        let skip = (-x).clamp(0, width) as usize;
        for (y, line) in (y..).zip(data.chunks_exact(width.max(1) as usize)) {
            let row = self.px.part(y, x, x + width);
            row.iter_mut().zip(&line[skip..]).for_each(|(p, &c)| *p = over(*p, c));
        }
    }
}

impl Canvas for Frame<'_> {
    fn shadow(&mut self, rc: Rect, radius: u32, color: i32, round: &RoundInfo) {
        let sigma = (self.scale * self.style.shadow_radius as f32).min(250.0);
        if sigma <= 0.0 || rc.width() <= 0 || rc.height() <= 0 {
            return;
        }
        let radius = outline::clamp_radius(rc, radius as f32);
        // "hemispherical" only influences the radius, which is settled by now.
        let round = RoundInfo { hemispherical: false, ..*round };
        let margin = shadow::reach(sigma) as i32;
        let all = rc.inflated(margin, margin);
        let Some(s) = self.shapes.shadow(rc, radius, color, round, sigma) else { return };
        let first = std::mem::take(&mut self.old);
        if first {
            self.px.clear_around(all);
        }
        let (tw, th) = (s.width + 2 * s.margin, s.height + 2 * s.margin);
        let blend = |row: &mut [u32], src: &[u32]| {
            if first {
                row.copy_from_slice(src);
            } else {
                row.iter_mut().zip(src).for_each(|(p, &c)| *p = over(*p, c));
            }
        };
        // Position in the tile for a position in the shadow.
        let from = |i: i32, extent: i32, tile: i32| {
            if extent == tile || i < s.edge {
                i
            } else if i >= extent - s.edge {
                tile - (extent - i)
            } else {
                s.edge
            }
        };
        for y in self.px.rows(all) {
            let line = (from(y - all.top, all.height(), th) * tw) as usize;
            let Some(line) = s.data.get(line..line + tw as usize) else { continue };
            // Copies tile columns starting at `src` to screen columns x0..x1.
            let mut part = |x0: i32, x1: i32, src: i32| {
                let skip = (-x0).max(0);
                let row = self.px.part(y, x0, x1);
                let src = (src + skip) as usize;
                if let Some(src) = line.get(src..src + row.len()) {
                    blend(row, src);
                }
            };
            if all.width() == tw {
                part(all.left, all.right, 0);
                continue;
            }
            part(all.left, all.left + s.edge, 0);
            part(all.right - s.edge, all.right, tw - s.edge);
            let middle = line[s.edge as usize];
            let row = self.px.part(y, all.left + s.edge, all.right - s.edge);
            if first {
                row.fill(middle);
            } else {
                run(row, 0, i32::MAX, middle);
            }
        }
    }

    fn fill(&mut self, rc: Rect, radius: u32, color: i32, round: &RoundInfo) {
        if rc.width() <= 0 || rc.height() <= 0 {
            return;
        }
        let color = premultiplied(color);
        let radius = outline::clamp_radius(rc, radius as f32);
        let corners = outline::corners(round);
        let mask = (radius > 0.0 && corners != [false; 4]).then(|| self.shapes.mask(radius, 0));
        let n = mask.as_ref().map_or(0, |m| m.size);
        if color >> 24 == 255 {
            // Everything but the rows with the corners is covered for good.
            self.begin_around(Rect::new(rc.left, rc.top + n, rc.right, rc.bottom - n));
        } else {
            self.begin();
        }
        let w = rc.width();
        // Two columns are dealt with at a time, one from either side.
        let inner = n.min(w / 2);
        for y in self.px.rows(rc) {
            let (above, below) = (y - rc.top, rc.bottom - 1 - y);
            let row = self.px.row(y);
            let mask = match &mask {
                Some(mask) if above < n || below < n => mask,
                _ => {
                    run(row, rc.left, rc.right, color);
                    continue;
                }
            };
            // What a corner takes away; both corners of a side can reach into a flat box.
            let missing = |i: i32, right: bool| {
                let [tl, tr, bl, br] = corners;
                let (top, bottom) = if right { (tr, br) } else { (tl, bl) };
                let cut = |on: bool, j: i32| {
                    if on && i < n && j < n { 255 - i32::from(mask.at(i, j)) } else { 0 }
                };
                cut(top, above) + cut(bottom, below)
            };
            let kept = |cut: i32| (255 - cut).clamp(0, 255) as u8;
            for i in 0..inner {
                let left = missing(i, false) + missing(w - 1 - i, true);
                let right = missing(i, true) + missing(w - 1 - i, false);
                dot(row, rc.left + i, color, kept(left));
                dot(row, rc.right - 1 - i, color, kept(right));
            }
            if n > inner {
                // The middle column of a box as narrow as its two corners.
                let middle = missing(inner, false) + missing(inner, true);
                dot(row, rc.left + inner, color, kept(middle));
            } else {
                run(row, rc.left + inner, rc.right - inner, color);
            }
        }
    }

    fn stroke(&mut self, rc: Rect, radius: f32, line: i32, color: i32, round: &RoundInfo) {
        if rc.width() <= 0 || rc.height() <= 0 || line <= 0 {
            return;
        }
        self.begin();
        let color = premultiplied(color);
        let radius = outline::clamp_radius(rc, radius).max(0.0);
        let [tl, tr, bl, br] = outline::corners(round)
            .map(|on| self.shapes.mask(if on { radius } else { 0.0 }, line));
        let pad = (line + 1) / 2;
        let all = rc.inflated(pad, pad);
        let w = all.width();
        for y in self.px.rows(all) {
            // Each corner is responsible for a quarter of the frame.
            let (above, below) = (y - all.top, all.bottom - 1 - y);
            let (j, left, right) =
                if above <= below { (above, &tl, &tr) } else { (below, &bl, &br) };
            let row = self.px.row(y);
            for (mask, mirrored, half) in [(left, false, (w + 1) / 2), (right, true, w / 2)] {
                let at = |i: i32| if mirrored { all.right - 1 - i } else { all.left + i };
                if j >= mask.size {
                    for (i, &cover) in (0..half).zip(&mask.side) {
                        dot(row, at(i), color, cover);
                    }
                    continue;
                }
                for i in 0..mask.size.min(half) {
                    dot(row, at(i), color, mask.at(i, j));
                }
                let straight = scale(color, mask.side.get(j as usize).map_or(0, |&c| c.into()));
                if mirrored {
                    run(row, all.right - half, all.right - mask.size, straight);
                } else {
                    run(row, all.left + mask.size, all.left + half, straight);
                }
            }
        }
    }

    fn text(&mut self, rc: Rect, text: &[u16], font: Font, color: i32) {
        // Invisible text costs as much as visible text.
        if is_transparent(color) {
            return;
        }
        self.begin();
        let Some(engine) = &mut self.text else { return };
        let Some(ink) = engine.ink(rc, text, font, self.style.antialias_mode, color) else {
            return;
        };
        match &*ink {
            Ink::Gray(patches) => {
                let lut = engine.gray_table(color);
                let color = premultiplied(color);
                for p in patches {
                    self.patch(rc.left, rc.top, p, color, &lut);
                }
            }
            Ink::Subpixel(patches) => {
                let luts = engine.subpixel_tables(color);
                for p in patches {
                    self.patch_rgb(rc.left, rc.top, p, color, &luts);
                }
            }
            Ink::Aliased(patches) => {
                let color = premultiplied(color);
                let lut = std::array::from_fn(|i| if i == 0 { 0 } else { 255 });
                for p in patches {
                    self.patch(rc.left, rc.top, p, color, &lut);
                }
            }
            Ink::Picture { left, top, width, data, .. } => {
                self.picture(rc.left + left, rc.top + top, *width, data);
            }
        }
    }

    fn icon(&mut self, rc: Rect, icon: StatusIcon, size: i32) {
        self.begin();
        let file = icon.custom_file(self.style);
        // The rectangles of the layout are up to a pixel larger than the icon; stretching it
        // by that would only make it blurred.
        if self.shapes.icon(icon, file, size).is_some()
            && let Some(i) = self.shapes.icon.take()
        {
            self.picture(rc.left, rc.top, i.picture.width as i32, &i.picture.pixels);
            self.shapes.icon = Some(i);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROUND: RoundInfo = RoundInfo {
        top_left: true,
        bottom_left: true,
        top_right: true,
        bottom_right: true,
        hemispherical: false,
    };

    /// A picture that held other things before.
    fn canvas(width: i32, height: i32) -> Vec<u32> {
        vec![0xdead_beef; (width * height) as usize]
    }

    #[test]
    fn blending() {
        assert_eq!(premultiplied(0xff11_2233u32 as i32), 0xff33_2211);
        assert_eq!(premultiplied(0x8000_00ffu32 as i32), 0x8080_0000);
        assert_eq!(over(0xff00_0000, 0), 0xff00_0000);
        assert_eq!(over(0x1234_5678, 0xffab_cdef), 0xffab_cdef);
        // No channel ever exceeds the alpha of a premultiplied pixel.
        for a in (0..=255).step_by(5) {
            for d in (0..=255u32).step_by(5) {
                let src = scale(0xffff_ffff, a);
                let out = over(scale(0xffff_ffff, d), src);
                let ch = out.to_le_bytes();
                assert!(ch.iter().all(|&c| c == ch[3]), "{a} {d} {out:08x}");
            }
        }
    }

    #[test]
    fn parts_outside_do_not_exist() {
        let mut data = canvas(4, 3);
        let mut px = Pixels { data: &mut data, stride: 4, width: 4, height: 3 };
        assert_eq!(px.part(-1, 0, 4).len(), 0);
        assert_eq!(px.part(3, 0, 4).len(), 0);
        assert_eq!(px.part(1, -5, 2).len(), 2);
        assert_eq!(px.part(1, 3, 9).len(), 1);
        assert_eq!(px.part(1, 3, 1).len(), 0);
        px.clear_around(Rect::new(1, 1, 3, 2));
        assert_eq!(data, [0, 0, 0, 0, 0, 0xdead_beef, 0xdead_beef, 0, 0, 0, 0, 0]);
        let mut row = [0u32; 3];
        run(&mut row, -2, 1, 0xff00_0001);
        run(&mut row, 2, 9, 0xff00_0002);
        run(&mut row, 5, 9, 0xff00_0003);
        dot(&mut row, -1, 0xff00_0004, 255);
        dot(&mut row, 1, 0xff00_0005, 255);
        assert_eq!(row, [0xff00_0001, 0xff00_0005, 0xff00_0002]);
    }

    #[test]
    fn corners_of_a_mask() {
        let fill = Mask::fill(6.0);
        assert_eq!((fill.size, fill.at(0, 0), fill.at(5, 5)), (6, 0, 255));
        // A line of three pixels around a square corner: half, full, full, half.
        let square = Mask::stroke(0.0, 3);
        assert_eq!(square.side, [128, 255, 255, 128]);
        assert_eq!((square.size, square.at(1, 1), square.at(0, 1)), (4, 255, 128));
        assert_eq!(square.at(0, 0), 64);
        // The inner half pixel is missing a quarter where both sides meet.
        assert_eq!(square.at(3, 3), 191);
        let round = Mask::stroke(8.0, 2);
        assert_eq!(round.at(0, 0), 0);
        for k in 0..round.size {
            assert_eq!(round.at(k, round.size - 1), round.at(round.size - 1, k));
        }
        // Far from the curve the corner is the straight side.
        let last = round.size - 1;
        assert_eq!((round.at(0, last), round.at(1, last)), (round.side[0], round.side[1]));
    }

    fn frame(data: &mut [u32], width: i32, paint: impl FnOnce(&mut Frame)) {
        let height = data.len() as i32 / width;
        let px = Pixels { data, stride: width as usize, width, height };
        let style = UIStyle { shadow_radius: 3, ..UIStyle::default() };
        draw(px, &mut Shapes::default(), None, &style, 1.0, paint);
    }

    #[test]
    fn nothing_of_the_old_picture_survives() {
        let (white, red) = (0xffff_ffffu32 as i32, 0x4000_00ffu32 as i32);
        let area = Rect::new(5, 4, 30, 20);
        type Paint = fn(&mut Frame, Rect, i32, i32);
        let paints: [Paint; 6] = [
            |_, _, _, _| {},
            |f, rc, white, _| f.fill(rc, 6, white, &ROUND),
            |f, rc, _, red| f.fill(rc, 6, red, &ROUND),
            |f, rc, white, _| f.fill(rc, 0, white, &ROUND),
            |f, rc, white, _| f.stroke(rc, 4.0, 3, white, &ROUND),
            |f, rc, white, _| f.shadow(rc, 4, white, &ROUND),
        ];
        for (i, paint) in paints.into_iter().enumerate() {
            let mut data = canvas(60, 40);
            let mut same = vec![0; data.len()];
            frame(&mut data, 60, |f| paint(f, area, white, red));
            frame(&mut same, 60, |f| paint(f, area, white, red));
            assert_eq!(data, same, "shape {i}");
            assert_eq!(data[60 * 39 + 59], 0, "shape {i}");
            let any = data.iter().any(|&p| p != 0);
            assert_eq!(any, i != 0, "shape {i}");
        }
    }

    #[test]
    fn boxes_are_symmetric() {
        // Sizes around the point where the corners meet, odd and even.
        for (w, h) in [(9, 9), (10, 9), (9, 10), (12, 12), (13, 12), (30, 8), (8, 31)] {
            let mut data = canvas(40, 40);
            let rc = Rect::new(3, 3, 3 + w, 3 + h);
            frame(&mut data, 40, |f| {
                f.fill(rc, u32::MAX, 0xff00_ff00u32 as i32, &ROUND);
                f.stroke(rc, 4.0, 1, 0x8000_0000u32 as i32, &ROUND);
            });
            let at = |x: i32, y: i32| data[(y * 40 + x) as usize];
            for y in 0..h {
                for x in 0..w {
                    let here = at(3 + x, 3 + y);
                    assert_eq!(here, at(3 + w - 1 - x, 3 + y), "{w}x{h} at {x},{y}");
                    assert_eq!(here, at(3 + x, 3 + h - 1 - y), "{w}x{h} at {x},{y}");
                }
            }
            assert_eq!(at(3 + w / 2, 3 + h / 2) >> 24, 255);
        }
    }
}
