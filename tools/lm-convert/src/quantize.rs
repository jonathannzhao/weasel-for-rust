// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! Better int8 weights at no cost for the reader of the file.
//!
//! 1. Equal inputs. A few input channels of some matrices are ten times as large as the others and would force a
//!    coarse grid on all of them. Channel i is divided by a factor that the matrix takes back. The division is hidden in
//!    whatever produces the input: the gain of the normalisation, or the scale of the matrix before.
//! 2. Rounding that knows the inputs (GPTQ, Frantar et al., arXiv 2210.17323): weights are rounded one after the
//!    other, and the weights that come later take up the error, as far as their inputs go together with those of the
//!    rounded one.
//!
//! What the inputs look like is measured on texts that the model itself makes up, so nothing but the published files
//! is needed.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use ime_lm::convert::{Part, Rounded, Weights, inputs};
use ime_lm::{Model, Scorer, State};

/// What is known about the inputs of one matrix.
pub struct Seen {
    width: usize,
    /// Sum of x_i * x_j over all tokens.
    products: Vec<f64>,
    /// Largest |x_i|.
    top: Vec<f32>,
    count: usize,
}

impl Seen {
    fn new(width: usize) -> Seen {
        Seen { width, products: vec![0.0; width * width], top: vec![0.0; width], count: 0 }
    }

    fn add(&mut self, rows: &[f32]) {
        for x in rows.chunks_exact(self.width) {
            self.count += 1;
            for (i, &v) in x.iter().enumerate() {
                self.top[i] = self.top[i].max(v.abs());
                for (p, &u) in self.products[i * self.width..][..=i].iter_mut().zip(x) {
                    *p += v as f64 * u as f64;
                }
            }
        }
    }
}

/// Lets the model write `count` texts, each until it ends or is as long as the model can read.
fn write_texts(model: &Arc<Model>, count: usize) -> Vec<Vec<u32>> {
    const END: u32 = 3;
    // xorshift; any numbers will do as long as they are the same every time.
    let mut random = 0x2545_F491_4F6C_DD1Du64;
    let mut next = || {
        random ^= random << 13;
        random ^= random >> 7;
        random ^= random << 17;
        (random >> 40) as f32 / (1u64 << 24) as f32
    };
    let mut done = Vec::new();
    while done.len() < count {
        let mut scorer = Scorer::with_capacity(model.clone(), 1, 32 * 128);
        let start = scorer.context_state();
        let mut open: Vec<(Vec<u32>, State)> = vec![(vec![model.config().bos], start); 32];
        while !open.is_empty() {
            let mut items = Vec::new();
            let mut going = Vec::new();
            for (mut text, state) in open {
                let (mut left, mut token) = (next(), END);
                for (t, p) in scorer.log_probs(state).iter().enumerate() {
                    left -= p.exp();
                    if left < 0.0 {
                        token = t as u32;
                        break;
                    }
                }
                text.push(token);
                if token == END || text.len() == model.config().positions {
                    done.push(text);
                } else {
                    items.push((state, token));
                    going.push(text);
                }
            }
            let mut states = Vec::new();
            if !items.is_empty() && !scorer.extend(&items, &mut states) {
                break;
            }
            open = going.into_iter().zip(states).collect();
        }
    }
    done.truncate(count);
    done
}

/// The lower triangle L with L * L' = a (both [row][column], only lower triangles are used and written).
fn cholesky(a: &mut [f64], n: usize) -> Result<(), String> {
    for i in 0..n {
        let (above, rest) = a.split_at_mut(i * n);
        let row = &mut rest[..n];
        for j in 0..=i {
            let other = if j < i { &above[j * n..(j + 1) * n] } else { &[][..] };
            if j < i {
                let sum: f64 = row[..j].iter().zip(&other[..j]).map(|(x, y)| x * y).sum();
                row[j] = (row[j] - sum) / other[j];
            } else {
                let sum: f64 = row[..j].iter().map(|x| x * x).sum();
                let square = row[j] - sum;
                if square <= 0.0 {
                    return Err("inputs of a matrix that cannot be factored".into());
                }
                row[j] = square.sqrt();
            }
        }
        row[i + 1..].fill(0.0);
    }
    Ok(())
}

/// The upper triangle U with U' * U = inverse of `h` (symmetric, positive), as GPTQ wants it.
fn inverse_factor(mut h: Vec<f64>, n: usize) -> Result<Vec<f64>, String> {
    // With the order of rows and columns turned round, h = L L' becomes h = R' R for an upper... L' again. So:
    // factor the reversed matrix, invert the triangle, and turn it back: that is the wanted factor.
    h.reverse();
    cholesky(&mut h, n)?;
    // Inverse of the lower triangle, column by column of the identity.
    let mut inverse = vec![0.0; n * n];
    for i in 0..n {
        let (done, rest) = inverse.split_at_mut(i * n);
        let row = &mut rest[..n];
        for (k, factor) in h[i * n..i * n + i].iter().enumerate() {
            for (r, d) in row[..=k].iter_mut().zip(&done[k * n..]) {
                *r -= factor * d;
            }
        }
        let pivot = h[i * n + i];
        row[..i].iter_mut().for_each(|r| *r /= pivot);
        row[i] = 1.0 / pivot;
    }
    // inverse' * inverse = inverse of the reversed matrix; reversing gives U' U with U upper.
    inverse.reverse();
    Ok(inverse)
}

/// Factors for the input channels: large inputs with small weights are divided, small ones with large weights
/// multiplied. 0.5 and 0.6 gave the smallest errors of 0, 0.3, 0.5, 0.6, 0.7 and 1 (1 = all inputs equally large).
fn factors(w: &[f32], seen: &Seen) -> Vec<f32> {
    const SHARE: f32 = 0.5;
    let mut column = vec![1e-6f32; seen.width];
    for row in w.chunks_exact(seen.width) {
        column.iter_mut().zip(row).for_each(|(c, w)| *c = c.max(w.abs()));
    }
    let mut out: Vec<f32> =
        seen.top.iter().zip(column).map(|(x, w)| x.max(1e-6).powf(SHARE) / w.powf(1.0 - SHARE)).collect();
    let mean = (out.iter().map(|f| f.ln()).sum::<f32>() / out.len() as f32).exp();
    out.iter_mut().for_each(|f| *f /= mean);
    out
}

/// GPTQ with one scale for each output.
fn round(w: &[f32], seen: &Seen) -> Result<Rounded, String> {
    /// Part of the mean square of all inputs that is added to each, against accidents of the measurement.
    const DAMP: f64 = 0.01;
    let n = seen.width;
    let factor = factors(w, seen);
    let square = |i: usize, j: usize| {
        let (i, j) = (i.max(j), i.min(j));
        seen.products[i * n + j] / seen.count as f64 / (factor[i] as f64 * factor[j] as f64)
    };
    // The largest inputs first: their errors have the most weights left to take them up.
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&a, &b| square(b, b).total_cmp(&square(a, a)));
    let damp = DAMP * (0..n).map(|i| square(i, i)).sum::<f64>() / n as f64;
    let mut h = Vec::with_capacity(n * n);
    for &i in &order {
        h.extend(order.iter().map(|&j| square(i, j) + if i == j { damp } else { 0.0 }));
    }
    let u = inverse_factor(h, n)?;
    let outputs = w.len() / n;
    let (mut ints, mut scale) = (vec![0i8; w.len()], vec![0f32; outputs]);
    let one = |w: &[f32], ints: &mut [i8], scale: &mut f32| {
        let mut left: Vec<f64> = order.iter().map(|&i| w[i] as f64 * factor[i] as f64).collect();
        let step = left.iter().fold(0f64, |m, v| m.max(v.abs())) / 127.0;
        *scale = step as f32;
        if step == 0.0 {
            return;
        }
        for i in 0..n {
            let q = (left[i] / step).round_ties_even().clamp(-127.0, 127.0);
            ints[order[i]] = q as i8;
            let row = &u[i * n..(i + 1) * n];
            let error = (left[i] - q * step) / row[i];
            left[i..].iter_mut().zip(&row[i..]).for_each(|(l, u)| *l -= error * u);
        }
    };
    let threads = std::thread::available_parallelism().map_or(1, |t| t.get()).min(outputs);
    let rows = outputs.div_ceil(threads);
    std::thread::scope(|s| {
        let parts = w.chunks(rows * n).zip(ints.chunks_mut(rows * n)).zip(scale.chunks_mut(rows));
        for ((w, ints), scale) in parts {
            let one = &one;
            s.spawn(move || {
                let each = w.chunks_exact(n).zip(ints.chunks_exact_mut(n)).zip(scale);
                each.for_each(|((w, ints), scale)| one(w, ints, scale));
            });
        }
    });
    Ok(Rounded { factor, ints, scale })
}

/// Measures the inputs with the f32 model in `file` and rounds all matrices.
pub fn quantize(weights: &Weights, file: &Path) -> Result<HashMap<(Part, usize), Rounded>, String> {
    const TEXTS: usize = 1536;
    let model = Arc::new(Model::open(file)?);
    let threads = std::thread::available_parallelism().map_or(1, |t| t.get()).clamp(1, 8);
    let texts = write_texts(&model, TEXTS);
    println!("{} texts with {} tokens to measure the inputs", texts.len(), texts.iter().map(Vec::len).sum::<usize>());
    // Each thread its own sums; which text goes to which thread does not depend on their number being the same, but
    // the order of the additions does, so it is fixed: always 8 parts.
    let part = |i: usize| {
        let mut seen: HashMap<(Part, usize), Seen> = HashMap::new();
        for text in texts.iter().skip(i).step_by(8) {
            inputs(&model, text, &mut |part, layer, rows, width| {
                seen.entry((part, layer)).or_insert_with(|| Seen::new(width)).add(rows);
            });
        }
        seen
    };
    let mut all: Vec<HashMap<(Part, usize), Seen>> = Vec::new();
    for from in (0..8).step_by(threads) {
        std::thread::scope(|s| {
            let running: Vec<_> = (from..(from + threads).min(8)).map(|i| s.spawn(move || part(i))).collect();
            all.extend(running.into_iter().filter_map(|r| r.join().ok()));
        });
    }
    if all.len() != 8 {
        return Err("measuring the inputs failed".into());
    }
    let mut seen = all.remove(0);
    for other in all {
        for (key, o) in other {
            let Some(s) = seen.get_mut(&key) else { continue };
            s.count += o.count;
            s.products.iter_mut().zip(o.products).for_each(|(a, b)| *a += b);
            s.top.iter_mut().zip(o.top).for_each(|(a, b)| *a = a.max(b));
        }
    }
    let matrix = |part: Part, layer: usize| -> Vec<f32> {
        let Some(l) = weights.layers.get(layer) else { return Vec::new() };
        match part {
            Part::Qkv => l.qkv.clone(),
            Part::Projection => l.projection.clone(),
            Part::GateUp => [&l.gate[..], &l.up].concat(),
            Part::Down => l.down.clone(),
            Part::Head => weights.embedding.clone(),
        }
    };
    seen.iter().map(|(&(part, layer), s)| Ok(((part, layer), round(&matrix(part, layer), s)?))).collect()
}
