// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Outlines of icons: SVG paths, drawn as lines of some width with round ends.
use std::f32::consts::PI;

type Point = (f32, f32);

/// The lines that a path consists of; curves become short straight ones.
pub fn flatten(d: &str) -> Vec<Vec<Point>> {
    let b = d.as_bytes();
    let mut at = 0;
    let mut out: Vec<Vec<Point>> = Vec::new();
    let mut line: Vec<Point> = Vec::new();
    let (mut now, mut begin, mut handle) = ((0.0f32, 0.0f32), (0.0f32, 0.0f32), (0.0f32, 0.0f32));
    let mut order = b' ';
    // a number; the flags of an arc may stand without a space between them
    let number = |at: &mut usize, flag: bool| -> Option<f32> {
        while matches!(b.get(*at), Some(b' ' | b',' | b'\n')) {
            *at += 1;
        }
        let from = *at;
        if flag {
            *at += 1;
            return b.get(from).map(|c| (*c == b'1') as u8 as f32);
        }
        let mut dot = false;
        while let Some(&c) = b.get(*at) {
            match c {
                b'-' | b'+' if *at == from => {}
                b'0'..=b'9' => {}
                b'.' if !dot => dot = true,
                _ => break,
            }
            *at += 1;
        }
        d.get(from..*at)?.parse().ok()
    };
    loop {
        while matches!(b.get(at), Some(b' ' | b',' | b'\n')) {
            at += 1;
        }
        let Some(&c) = b.get(at) else { break };
        if c.is_ascii_alphabetic() {
            order = c;
            at += 1;
        }
        let relative = order.is_ascii_lowercase();
        let from = if relative { now } else { (0.0, 0.0) };
        macro_rules! n {
            () => {
                match number(&mut at, false) {
                    Some(v) => v,
                    None => return out,
                }
            };
        }
        let last = handle;
        match order.to_ascii_uppercase() {
            b'Z' => {
                line.push(begin);
                now = begin;
                out.push(std::mem::take(&mut line));
                line.push(now);
                handle = now;
                continue;
            }
            b'M' => {
                if line.len() > 1 {
                    out.push(std::mem::take(&mut line));
                }
                line.clear();
                now = (from.0 + n!(), from.1 + n!());
                begin = now;
                line.push(now);
                order = if relative { b'l' } else { b'L' };
            }
            b'L' => {
                now = (from.0 + n!(), from.1 + n!());
                line.push(now);
            }
            b'H' => {
                now.0 = from.0 + n!();
                line.push(now);
            }
            b'V' => {
                now.1 = from.1 + n!();
                line.push(now);
            }
            kind @ (b'C' | b'S' | b'Q') => {
                let a = now;
                let mut p = || Some((from.0 + number(&mut at, false)?, from.1 + number(&mut at, false)?));
                let (first, second) = match kind {
                    b'C' => (p(), p()),
                    b'S' => (Some((2.0 * a.0 - last.0, 2.0 * a.1 - last.1)), p()),
                    _ => {
                        let q = p();
                        (q, q)
                    }
                };
                let (Some(q), Some(r), Some(end)) = (first, second, p()) else { return out };
                // a quadratic curve as a cubic one
                let third = |x: Point, q: Point| (x.0 + (q.0 - x.0) * 2.0 / 3.0, x.1 + (q.1 - x.1) * 2.0 / 3.0);
                let (q, r) = if kind == b'Q' { (third(a, q), third(end, q)) } else { (q, r) };
                for i in 1..=12 {
                    let t = i as f32 / 12.0;
                    let u = 1.0 - t;
                    let of = |a: f32, q: f32, r: f32, e: f32| u * u * u * a + 3.0 * u * u * t * q + 3.0 * u * t * t * r + t * t * t * e;
                    line.push((of(a.0, q.0, r.0, end.0), of(a.1, q.1, r.1, end.1)));
                }
                now = end;
                handle = r;
                continue;
            }
            b'A' => {
                let (rx, ry, _turn) = (n!(), n!(), n!());
                let (Some(large), Some(sweep)) = (number(&mut at, true), number(&mut at, true)) else { return out };
                let end = (from.0 + n!(), from.1 + n!());
                arc(now, end, rx, ry, large > 0.0, sweep > 0.0, &mut line);
                now = end;
            }
            _ => return out,
        }
        handle = now;
    }
    if line.len() > 1 {
        out.push(line);
    }
    out
}

/// An arc of an ellipse whose axes are not turned: none of the icons has another one.
fn arc(a: Point, b: Point, rx: f32, ry: f32, large: bool, sweep: bool, line: &mut Vec<Point>) {
    let (mut rx, mut ry) = (rx.abs().max(1e-4), ry.abs().max(1e-4));
    let (dx, dy) = ((a.0 - b.0) / 2.0, (a.1 - b.1) / 2.0);
    let too_far = (dx / rx).powi(2) + (dy / ry).powi(2);
    if too_far > 1.0 {
        rx *= too_far.sqrt();
        ry *= too_far.sqrt();
    }
    let below = (rx * dy).powi(2) + (ry * dx).powi(2);
    if below <= 0.0 {
        return;
    }
    let k = (((rx * ry).powi(2) - below) / below).max(0.0).sqrt() * if large == sweep { -1.0 } else { 1.0 };
    let (cx, cy) = (k * rx * dy / ry, -k * ry * dx / rx);
    let begin = ((dy - cy) / ry).atan2((dx - cx) / rx);
    let end = ((-dy - cy) / ry).atan2((-dx - cx) / rx);
    let mut turn = end - begin;
    if sweep && turn < 0.0 {
        turn += 2.0 * PI;
    } else if !sweep && turn > 0.0 {
        turn -= 2.0 * PI;
    }
    let (mx, my) = ((a.0 + b.0) / 2.0 + cx, (a.1 + b.1) / 2.0 + cy);
    let steps = (turn.abs() / (PI / 12.0)).ceil().max(1.0) as usize;
    for i in 1..=steps {
        let t = begin + turn * i as f32 / steps as f32;
        line.push((mx + rx * t.cos(), my + ry * t.sin()));
    }
}

/// How much of each pixel the lines cover, `size` pixels in a square, with `width` pixels for the lines. The path is `units` wide.
pub fn draw(lines: &[Vec<Point>], units: f32, size: usize, width: f32) -> Vec<u8> {
    let k = size as f32 / units;
    let mut out = vec![0u8; size * size];
    for pair in lines.iter().flat_map(|l| l.windows(2)) {
        let (a, b) = ((pair[0].0 * k, pair[0].1 * k), (pair[1].0 * k, pair[1].1 * k));
        let far = width / 2.0 + 1.0;
        let range = |a: f32, b: f32| ((a.min(b) - far).floor().max(0.0) as usize, ((a.max(b) + far).ceil().max(0.0) as usize).min(size));
        let ((x0, x1), (y0, y1)) = (range(a.0, b.0), range(a.1, b.1));
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let length = dx * dx + dy * dy;
        for y in y0..y1 {
            for x in x0..x1 {
                let (px, py) = (x as f32 + 0.5 - a.0, y as f32 + 0.5 - a.1);
                let t = if length > 0.0 { ((px * dx + py * dy) / length).clamp(0.0, 1.0) } else { 0.0 };
                let away = (px - t * dx).hypot(py - t * dy);
                let cover = (width / 2.0 + 0.5 - away).clamp(0.0, 1.0);
                let p = &mut out[y * size + x];
                *p = (*p).max((cover * 255.0 + 0.5) as u8);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::icons::ALL;
    use super::*;

    #[test]
    fn every_icon_fits_its_square() {
        for i in ALL {
            let lines = flatten(i.path());
            assert!(!lines.is_empty(), "{i:?}");
            for p in lines.iter().flatten() {
                assert!((0.5..=23.5).contains(&p.0) && (0.5..=23.5).contains(&p.1), "{i:?} {p:?}");
            }
            assert!(draw(&lines, 24.0, 20, 1.6).iter().any(|&c| c > 200), "{i:?}");
        }
    }
    #[test]
    fn paths() {
        assert_eq!(flatten("M1 2h3v-1z"), [vec![(1.0, 2.0), (4.0, 2.0), (4.0, 1.0), (1.0, 2.0)]]);
        // a circle made of two arcs comes back to where it began, and every point has the same distance
        let c = flatten("M2 12a10 10 0 1 0 20 0a10 10 0 1 0 -20 0");
        assert!(c[0].iter().all(|p| ((p.0 - 12.0).hypot(p.1 - 12.0) - 10.0).abs() < 0.01));
        // flags without spaces, numbers that begin with a dot
        let end = flatten("M0 0a1 1 0 01.5.5")[0].last().copied().unwrap_or_default();
        assert!((end.0 - 0.5).abs() < 1e-5 && (end.1 - 0.5).abs() < 1e-5);
        assert!(flatten("M1").is_empty() && flatten("M1 1 X").is_empty());
    }
}
