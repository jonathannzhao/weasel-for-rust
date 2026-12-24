// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Plain Rust: runs everywhere, and is what the other implementations are compared with.

use std::ops::Range;

use super::{Apart, BLOCK, Input, Matrix, Output, PANEL, View, Weights};

/// Step, its inverse and zero point of the finest grid of 256 values that covers `low..=high` and holds 0 exactly.
pub fn grid(low: f32, high: f32) -> Option<(f32, f32, i32)> {
    let width = high - low;
    if !(width > f32::MIN_POSITIVE && width.is_finite()) {
        return None;
    }
    let inverse = 255.0 / width;
    inverse.is_finite().then(|| (width / 255.0, inverse, (-low * inverse).round_ties_even() as i32))
}

/// Writes the nearest integers and returns step and zero point.
pub fn quantize(x: &[f32], out: &mut [u8]) -> (f32, i32) {
    let (low, high) = x.iter().fold((0f32, 0f32), |(l, h), &v| (l.min(v), h.max(v)));
    let Some((scale, inverse, zero)) = grid(low, high) else {
        out.fill(0);
        return (0.0, 0);
    };
    for (o, v) in out.iter_mut().zip(x) {
        *o = ((v * inverse).round_ties_even() as i32 + zero).clamp(0, 255) as u8;
    }
    (scale, zero)
}

pub fn multiply(m: &Matrix, x: &Input, panels: Range<usize>, y: Output) {
    for panel in panels {
        let first = panel * PANEL;
        let part = panel * PANEL * m.inputs..(panel + 1) * PANEL * m.inputs;
        for row in 0..x.rows {
            // Every panel belongs to one thread.
            let y = unsafe { std::slice::from_raw_parts_mut(y.panel(row, panel), PANEL) };
            match &m.weights {
                Weights::F32(w) => {
                    let mut acc = [0f32; PANEL];
                    let x = &x.float[row * m.inputs..][..m.inputs];
                    for (x, w) in x.iter().zip(w[part.clone()].chunks_exact(PANEL)) {
                        for (a, w) in acc.iter_mut().zip(w) {
                            *a += w * x;
                        }
                    }
                    y.copy_from_slice(&acc);
                }
                Weights::I8 { data, scale, sum } => {
                    let mut acc = [0i32; PANEL];
                    let q = &x.int[row * m.inputs..][..m.inputs];
                    for (q, w) in q.chunks_exact(4).zip(data[part.clone()].chunks_exact(PANEL * 4)) {
                        for (a, w) in acc.iter_mut().zip(w.chunks_exact(4)) {
                            *a += q.iter().zip(w).map(|(&q, &w)| q as i32 * w as i32).sum::<i32>();
                        }
                    }
                    for (((y, a), s), sum) in y.iter_mut().zip(acc).zip(&scale[first..]).zip(&sum[first..]) {
                        *y = (a - x.zero[row] * sum) as f32 * (x.scale[row] * s);
                    }
                }
            }
        }
    }
}

/// Inputs above four tenths of the largest one.
pub fn largest(x: &[f32], out: &mut Apart) {
    let limit = x.iter().fold(0f32, |m, v| m.max(v.abs())) * 0.4;
    out.extend(x.iter().enumerate().filter(|(_, v)| v.abs() > limit).map(|(i, v)| (i as u32, *v)));
}

pub fn add_apart(data: &[i8], scale: &[f32], inputs: usize, apart: &Apart, y: &mut [f32]) {
    for (o, (y, scale)) in y.iter_mut().zip(scale).enumerate() {
        let panel = &data[o / PANEL * PANEL * inputs..];
        let weight = |i: usize| panel[i / 4 * 4 * PANEL + o % PANEL * 4 + i % 4] as f32;
        *y += scale * apart.iter().map(|&(i, v)| v * weight(i as usize)).sum::<f32>();
    }
}

pub fn rms_norm(x: &[f32], gain: &[f32], eps: f32, out: &mut [f32]) {
    let mean = x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32;
    let scale = 1.0 / (mean + eps).sqrt();
    for ((o, v), g) in out.iter_mut().zip(x).zip(gain) {
        *o = v * scale * g;
    }
}

pub fn gated_silu(x: &[f32], out: &mut [f32]) {
    let (gate, up) = x.split_at(out.len());
    for ((o, g), u) in out.iter_mut().zip(gate).zip(up) {
        *o = g / (1.0 + (-g).exp()) * u;
    }
}

pub fn log_softmax(x: &mut [f32]) {
    let top = x.iter().fold(f32::NEG_INFINITY, |m, &v| m.max(v));
    let sum = x.iter().map(|v| (v - top).exp() as f64).sum::<f64>();
    let all = top + sum.ln() as f32;
    for v in x {
        *v -= all;
    }
}

pub fn attend<'a>(
    v: &View,
    own: impl Iterator<Item = (&'a [f32], &'a [f32])> + Clone,
    weights: &mut Vec<f32>,
    out: &mut [f32],
) {
    let width = v.query.len();
    weights.clear();
    for at in 0..v.context {
        let block = &v.keys[at / BLOCK * BLOCK * width..][..BLOCK * width];
        weights.push(v.query.iter().zip(block.chunks_exact(BLOCK)).map(|(q, k)| q * k[at % BLOCK]).sum());
    }
    weights.extend(own.clone().map(|(k, _)| v.query.iter().zip(k).map(|(q, k)| q * k).sum::<f32>()));
    let scale = 1.0 / (width as f32).sqrt();
    let top = weights.iter().fold(f32::NEG_INFINITY, |m, &w| m.max(w));
    let mut sum = 0.0;
    for w in weights.iter_mut() {
        *w = ((*w - top) * scale).exp();
        sum += *w;
    }
    out.fill(0.0);
    let values = v.values.chunks_exact(width).take(v.context).chain(own.map(|(_, value)| value));
    for (w, value) in weights.iter().zip(values) {
        for (o, value) in out.iter_mut().zip(value) {
            *o += w / sum * value;
        }
    }
}
