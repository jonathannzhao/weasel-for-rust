// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The rounded rectangle all highlights are made of, described without any graphics API.
//!
//! The original does not use circular arcs: each corner is one Bézier curve whose control
//! points sit at 0.382 of the radius, which gives a slightly squarer, softer corner.

use crate::geom::Rect;
use crate::layout::RoundInfo;

pub const CONTROL: f32 = 0.382;

/// The radius that is really used: never more than half of either side.
pub fn clamp_radius(rc: Rect, radius: f32) -> f32 {
    radius.min(rc.width() as f32 / 2.0).min(rc.height() as f32 / 2.0)
}

/// Distance of the curve from the top edge at distance `u` from the left edge, for a unit
/// radius: the curve runs from (1, 0) to (0, 1).
fn curve(u: f32) -> f32 {
    // x(t) falls from 1 to 0, so bisection is safe and precise enough.
    let (mut lo, mut hi) = (0.0f32, 1.0f32);
    for _ in 0..24 {
        let t = (lo + hi) / 2.0;
        let s = 1.0 - t;
        if s * s * s + 3.0 * CONTROL * s * s * t > u { lo = t } else { hi = t }
    }
    let t = (lo + hi) / 2.0;
    let s = 1.0 - t;
    3.0 * CONTROL * s * t * t + t * t * t
}

/// Does the rectangle with all corners rounded contain the point? The original asks Direct2D with a tolerance of one
/// pixel, which means: a point that misses it by less counts as inside.
pub fn contains(rc: Rect, radius: f32, x: f32, y: f32) -> bool {
    const TOLERANCE: f32 = 1.0;
    let (l, t) = (rc.left as f32, rc.top as f32);
    let (r, b) = (rc.right as f32, rc.bottom as f32);
    // how far inside of the nearer sides
    let (u, v) = ((x - l).min(r - x), (y - t).min(b - y));
    if u.min(v) <= -TOLERANCE {
        return false;
    }
    let radius = clamp_radius(rc, radius);
    radius <= 0.0
        || u >= radius
        || v >= radius
        || v >= curve(u / radius) * radius
        || Lines::new(radius).distance(u, v) < TOLERANCE
}

/// The curve of the corner at the origin as short straight lines.
struct Lines([(f32, f32); Lines::PARTS + 1]);
impl Lines {
    const PARTS: usize = 24;
    fn new(radius: f32) -> Lines {
        Lines(std::array::from_fn(|k| {
            let t = k as f32 / Self::PARTS as f32;
            let s = 1.0 - t;
            let x = s * s * s + 3.0 * CONTROL * s * s * t;
            let y = 3.0 * CONTROL * s * t * t + t * t * t;
            (x * radius, y * radius)
        }))
    }
    fn distance(&self, x: f32, y: f32) -> f32 {
        let mut least = f32::MAX;
        for p in self.0.windows(2) {
            let ((ax, ay), (bx, by)) = (p[0], p[1]);
            let (dx, dy) = (bx - ax, by - ay);
            let t = ((x - ax) * dx + (y - ay) * dy) / (dx * dx + dy * dy).max(1e-12);
            let t = t.clamp(0.0, 1.0);
            let (ex, ey) = (ax + t * dx - x, ay + t * dy - y);
            least = least.min(ex * ex + ey * ey);
        }
        least.sqrt()
    }
}

/// How much of each pixel of a `size` x `size` corner block lies outside of the outline.
/// Row by row, the corner at the origin.
pub fn corner_deficit(radius: f32, size: usize) -> Vec<f32> {
    const SUB: usize = 16;
    let mut out = vec![0.0f32; size * size];
    if radius <= 0.0 {
        return out;
    }
    for (row, line) in out.chunks_mut(size).enumerate() {
        for s in 0..SUB {
            let v = (row as f32 + (s as f32 + 0.5) / SUB as f32) / radius;
            if v >= 1.0 {
                break;
            }
            // The outline is symmetric about the diagonal.
            let edge = curve(v) * radius;
            for (col, px) in line.iter_mut().enumerate() {
                let covered = (edge - col as f32).clamp(0.0, 1.0);
                if covered <= 0.0 {
                    break;
                }
                *px += covered / SUB as f32;
            }
        }
    }
    out
}

/// Part of pixel `k` of a block starting `pad` pixels outside that lies beyond `edge`.
fn beyond(edge: f32, pad: i32, k: i32) -> f32 {
    ((k - pad + 1) as f32 - edge).clamp(0.0, 1.0)
}

/// Coverage across a straight line of half width `half`: that of pixel `k`, counted from
/// `pad` pixels outside of the rectangle.
pub fn across(half: f32, pad: i32, k: i32) -> f32 {
    beyond(-half, pad, k) - beyond(half, pad, k)
}

/// Coverage of a line of half width `half` along the outline, for the block of `size` x `size`
/// pixels that starts `pad` pixels outside of the corner at the origin. Without a radius the
/// two sides meet in a point.
pub fn corner_stroke(radius: f32, half: f32, pad: i32, size: i32) -> Vec<f32> {
    let lines = Lines::new(radius);
    let mut out = Vec::with_capacity((size * size) as usize);
    for j in 0..size {
        for i in 0..size {
            let (x, y) = ((i - pad) as f32 + 0.5, (j - pad) as f32 + 0.5);
            out.push(if radius <= 0.0 {
                beyond(-half, pad, i) * beyond(-half, pad, j)
                    - beyond(half, pad, i) * beyond(half, pad, j)
            } else if x >= radius {
                across(half, pad, j)
            } else if y >= radius {
                across(half, pad, i)
            } else {
                // The curve stays within 4 % of a circle, so most pixels of a large corner
                // need no closer look.
                let from_centre = (radius - x).hypot(radius - y);
                if from_centre < radius - half - 1.0 || from_centre > radius * 1.04 + half + 1.0 {
                    0.0
                } else {
                    (half + 0.5 - lines.distance(x, y)).clamp(0.0, 1.0)
                }
            });
        }
    }
    out
}

/// Which corners are round, in the order top-left, top-right, bottom-left, bottom-right.
pub fn corners(round: &RoundInfo) -> [bool; 4] {
    [round.top_left, round.top_right, round.bottom_left, round.bottom_right]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corner_is_cut_and_middle_is_not() {
        let rc = Rect::new(0, 0, 100, 50);
        assert!(!contains(rc, 20.0, 0.5, 0.5));
        assert!(contains(rc, 20.0, 50.0, 0.5));
        assert!(contains(rc, 20.0, 10.0, 10.0));
        assert!(contains(rc, 0.0, 0.0, 0.0));
        // almost inside is enough
        assert!(contains(rc, 0.0, 100.5, 0.0) && !contains(rc, 0.0, 101.0, 0.0));
        assert!(contains(rc, 20.0, 4.8, 4.8) && !contains(rc, 20.0, 4.5, 4.5), "the curve crosses the diagonal at 5.36");
        assert!(contains(rc, 20.0, 25.0, -0.9) && !contains(rc, 20.0, 1.0, -0.9));
        // Both ends of the curve and its symmetric middle.
        assert!((curve(1.0)).abs() < 1e-3 && (curve(0.0) - 1.0).abs() < 1e-3);
        let m = (1.0 + 3.0 * CONTROL) / 8.0;
        assert!((curve(m) - m).abs() < 1e-3);
    }

    #[test]
    fn deficit_is_symmetric() {
        let n = 12;
        let d = corner_deficit(11.5, n);
        for y in 0..n {
            for x in 0..n {
                assert!((d[y * n + x] - d[x * n + y]).abs() < 0.05);
            }
        }
        assert!(d[0] > 0.99 && d[n * n - 1] == 0.0);
    }
}
