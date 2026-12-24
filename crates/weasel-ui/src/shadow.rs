// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Soft shadows computed on the processor.
//!
//! The original runs Direct2D's Gaussian blur over a copy of the whole window for each shadow
//! of each frame. A blurred rectangle is the product of two one-dimensional profiles, and
//! rounded corners only subtract a small blurred bit near each corner, so the exact result can
//! be written down directly, once, for a small tile whose middle is stretched when drawing.

use crate::layout::RoundInfo;
use crate::outline;

/// How far the blur reaches: Direct2D's kernel ends at three standard deviations, too.
pub fn reach(sigma: f32) -> usize {
    (sigma * 3.0).ceil() as usize
}

fn kernel(sigma: f32) -> Vec<f32> {
    let r = reach(sigma) as i32;
    let mut k: Vec<f32> =
        (-r..=r).map(|i| (-(i * i) as f32 / (2.0 * sigma * sigma)).exp()).collect();
    let sum: f32 = k.iter().sum();
    k.iter_mut().for_each(|v| *v /= sum);
    k
}

/// Opacity (0 to 1) of the shadow of a `w` x `h` outline, `reach` pixels wider on all sides.
pub fn opacity(w: usize, h: usize, radius: f32, round: &RoundInfo, sigma: f32) -> Vec<f32> {
    let r = reach(sigma);
    let g = kernel(sigma);
    // profile[i] is the weight of the kernel centred on pixel i - r that falls on 0..n.
    let profile = |n: usize| -> Vec<f32> {
        let mut sums = Vec::with_capacity(g.len() + 1);
        sums.push(0.0f32);
        for v in &g {
            sums.push(sums[sums.len() - 1] + v);
        }
        (0..n + 2 * r)
            .map(|i| {
                // Covered pixels j satisfy 0 <= j < n; kernel index is j - (i - r) + r.
                let from = (2 * r).saturating_sub(i);
                let to = (n + 2 * r).saturating_sub(i).min(2 * r + 1);
                if to > from { sums[to] - sums[from] } else { 0.0 }
            })
            .collect()
    };
    let (px, py) = (profile(w), profile(h));
    let (tw, th) = (w + 2 * r, h + 2 * r);
    let mut out = Vec::with_capacity(tw * th);
    for y in &py {
        out.extend(px.iter().map(|x| x * y));
    }

    let n = radius.ceil().max(0.0) as usize;
    let [tl, tr, bl, br] = outline::corners(round);
    if n == 0 || !(tl || tr || bl || br) {
        return out;
    }
    let cut = outline::corner_deficit(radius, n);
    // Blur of the cut corner, on the n + 2r square around it.
    let m = n + 2 * r;
    let mut rows = vec![0.0f32; n * m];
    for y in 0..n {
        for x in 0..n {
            let v = cut[y * n + x];
            if v > 0.0 {
                for (d, k) in rows[y * m + x..][..g.len()].iter_mut().zip(&g) {
                    *d += v * k;
                }
            }
        }
    }
    let mut blurred = vec![0.0f32; m * m];
    for y in 0..n {
        for (i, k) in g.iter().enumerate() {
            let (dst, src) = (&mut blurred[(y + i) * m..][..m], &rows[y * m..][..m]);
            for (d, s) in dst.iter_mut().zip(src) {
                *d += s * k;
            }
        }
    }
    for (on, right, bottom) in
        [(tl, false, false), (tr, true, false), (bl, false, true), (br, true, true)]
    {
        if !on {
            continue;
        }
        for y in 0..m.min(th) {
            let ty = if bottom { th - 1 - y } else { y };
            for x in 0..m.min(tw) {
                let tx = if right { tw - 1 - x } else { x };
                let p = &mut out[ty * tw + tx];
                *p = (*p - blurred[y * m + x]).max(0.0);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The definition: rasterise, then convolve in both directions.
    fn slow(w: usize, h: usize, radius: f32, round: &RoundInfo, sigma: f32) -> Vec<f32> {
        let r = reach(sigma);
        let (tw, th) = (w + 2 * r, h + 2 * r);
        let mut img = vec![0.0f32; tw * th];
        for y in 0..h {
            for x in 0..w {
                img[(y + r) * tw + x + r] = 1.0;
            }
        }
        let n = radius.ceil() as usize;
        let cut = outline::corner_deficit(radius, n);
        for (i, on) in outline::corners(round).into_iter().enumerate() {
            for y in 0..n {
                for x in 0..n {
                    let xx = if i & 1 == 1 { w - 1 - x } else { x };
                    let yy = if i & 2 == 2 { h - 1 - y } else { y };
                    if on {
                        img[(yy + r) * tw + xx + r] -= cut[y * n + x];
                    }
                }
            }
        }
        let g = kernel(sigma);
        let blur = |src: &[f32], stride: usize, len: usize, lines: usize, step: usize| {
            let mut dst = vec![0.0f32; src.len()];
            for line in 0..lines {
                for i in 0..len {
                    let mut sum = 0.0;
                    for (k, v) in g.iter().enumerate() {
                        let j = i as i64 + k as i64 - r as i64;
                        if j >= 0 && (j as usize) < len {
                            sum += v * src[line * step + j as usize * stride];
                        }
                    }
                    dst[line * step + i * stride] = sum;
                }
            }
            dst
        };
        let img = blur(&img, 1, tw, th, tw);
        blur(&img, tw, th, tw, 1)
    }

    #[test]
    fn matches_the_definition() {
        let mixed = RoundInfo { top_right: false, ..RoundInfo::default() };
        for (w, h, radius, round, sigma) in [
            (40, 30, 0.0, RoundInfo::default(), 4.0),
            (40, 30, 9.5, RoundInfo::default(), 4.0),
            (31, 17, 8.0, mixed, 6.25),
            (12, 50, 6.0, RoundInfo::default(), 10.0),
        ] {
            let fast = opacity(w, h, radius, &round, sigma);
            let slow = slow(w, h, radius, &round, sigma);
            assert_eq!(fast.len(), slow.len());
            let worst = fast.iter().zip(&slow).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
            assert!(worst < 1e-4, "{w}x{h} radius {radius} sigma {sigma}: off by {worst}");
        }
    }
}
