// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! SSSE3 + SSE4.1 kernels for older x86-64 CPUs (Core 2 Penryn, Nehalem, Sandy Bridge, Ivy Bridge,
//! Pentium/Celeron/Atom without AVX2, AMD Bulldozer/Jaguar, and Windows 7 RTM without OS AVX).
//! Produces bit-for-bit identical int8 matrix products to `plain` and `x86` (AVX2/VNNI).

use std::arch::x86_64::*;
use std::ops::Range;

use super::{Apart, BLOCK, Input, Matrix, Output, PANEL, TOGETHER, View, Weights};

#[target_feature(enable = "ssse3,sse4.1")]
#[inline]
unsafe fn broadcast(x: *const u8, g: usize) -> __m128i {
    let v = unsafe { std::ptr::read_unaligned(x.add(4 * g).cast::<i32>()) };
    _mm_set1_epi32(v)
}

/// Product of `ROWS` input rows with `PANELS` panels (16 outputs = 4 `__m128i` quarters per panel).
#[target_feature(enable = "ssse3,sse4.1")]
#[inline]
unsafe fn sums_sse<const ROWS: usize, const PANELS: usize, const AHEAD: bool>(
    w: *const i8,
    groups: usize,
    x: *const u8,
    ahead: usize,
) -> [[[__m128i; 4]; PANELS]; ROWS] {
    unsafe {
        let mut sums = [[[_mm_setzero_si128(); 4]; PANELS]; ROWS];
        let sign_mask = _mm_set1_epi8(-128);
        let ones = _mm_set1_epi16(1);
        let (size, width) = (groups * 64, groups * 4);
        for g in 0..groups {
            // Compute signed_x and abs_x once per row and reuse across all 4 quarters and panels.
            let mut sx = [_mm_setzero_si128(); ROWS];
            let mut ax = [_mm_setzero_si128(); ROWS];
            for r in 0..ROWS {
                let s = _mm_xor_si128(broadcast(x.add(r * width), g), sign_mask);
                sx[r] = s;
                ax[r] = _mm_abs_epi8(s);
            }
            for p in 0..PANELS {
                let wp = w.add(p * size + g * 64);
                if AHEAD {
                    _mm_prefetch::<_MM_HINT_T1>(wp.wrapping_add(ahead));
                }
                let w0 = _mm_load_si128(wp.cast());
                let w1 = _mm_load_si128(wp.add(16).cast());
                let w2 = _mm_load_si128(wp.add(32).cast());
                let w3 = _mm_load_si128(wp.add(48).cast());
                for r in 0..ROWS {
                    let s = sx[r];
                    let a = ax[r];
                    let p0 = _mm_maddubs_epi16(a, _mm_sign_epi8(w0, s));
                    let p1 = _mm_maddubs_epi16(a, _mm_sign_epi8(w1, s));
                    let p2 = _mm_maddubs_epi16(a, _mm_sign_epi8(w2, s));
                    let p3 = _mm_maddubs_epi16(a, _mm_sign_epi8(w3, s));
                    sums[r][p][0] = _mm_add_epi32(sums[r][p][0], _mm_madd_epi16(p0, ones));
                    sums[r][p][1] = _mm_add_epi32(sums[r][p][1], _mm_madd_epi16(p1, ones));
                    sums[r][p][2] = _mm_add_epi32(sums[r][p][2], _mm_madd_epi16(p2, ones));
                    sums[r][p][3] = _mm_add_epi32(sums[r][p][3], _mm_madd_epi16(p3, ones));
                }
            }
        }
        sums
    }
}

#[target_feature(enable = "ssse3,sse4.1")]
#[inline]
unsafe fn sums_f32<const ROWS: usize>(w: *const f32, inputs: usize, x: *const f32) -> [[__m128; 4]; ROWS] {
    unsafe {
        let mut sums = [[_mm_setzero_ps(); 4]; ROWS];
        for i in 0..inputs {
            let w0 = _mm_load_ps(w.add(i * PANEL));
            let w1 = _mm_load_ps(w.add(i * PANEL + 4));
            let w2 = _mm_load_ps(w.add(i * PANEL + 8));
            let w3 = _mm_load_ps(w.add(i * PANEL + 12));
            for (r, sum) in sums.iter_mut().enumerate() {
                let xv = _mm_set1_ps(*x.add(r * inputs + i));
                sum[0] = _mm_add_ps(sum[0], _mm_mul_ps(xv, w0));
                sum[1] = _mm_add_ps(sum[1], _mm_mul_ps(xv, w1));
                sum[2] = _mm_add_ps(sum[2], _mm_mul_ps(xv, w2));
                sum[3] = _mm_add_ps(sum[3], _mm_mul_ps(xv, w3));
            }
        }
        sums
    }
}

struct Tile<'a> {
    m: &'a Matrix,
    x: &'a Input,
    y: Output<'a>,
    panel: usize,
    row: usize,
    ahead: usize,
}

#[target_feature(enable = "ssse3,sse4.1")]
unsafe fn tile_i8<const ROWS: usize, const PANELS: usize>(t: &Tile) {
    unsafe {
        match t.ahead {
            0 => inner_i8::<ROWS, PANELS, false>(t),
            _ => inner_i8::<ROWS, PANELS, true>(t),
        }
    }
}

#[target_feature(enable = "ssse3,sse4.1")]
#[inline]
unsafe fn inner_i8<const ROWS: usize, const PANELS: usize, const AHEAD: bool>(t: &Tile) {
    unsafe {
        let Weights::I8 { data, scale, sum } = &t.m.weights else { return };
        let width = t.m.inputs;
        let w = data.as_ptr().add(t.panel * PANEL * width);
        let x = t.x.int.as_ptr().add(t.row * width);
        let sums = sums_sse::<ROWS, PANELS, AHEAD>(w, width / 4, x, t.ahead);
        for (r, sums) in sums.iter().enumerate() {
            let row_scale = _mm_set1_ps(t.x.scale[t.row + r]);
            let zero = _mm_set1_epi32(t.x.zero[t.row + r] - 128);
            for (p, sums) in sums.iter().enumerate() {
                let y = t.y.panel(t.row + r, t.panel + p);
                for (q, &total) in sums.iter().enumerate() {
                    let o = (t.panel + p) * PANEL + q * 4;
                    let offset = _mm_mullo_epi32(zero, _mm_load_si128(sum.as_ptr().add(o).cast()));
                    let exact = _mm_cvtepi32_ps(_mm_sub_epi32(total, offset));
                    let sc = _mm_mul_ps(row_scale, _mm_load_ps(scale.as_ptr().add(o)));
                    _mm_storeu_ps(y.add(q * 4), _mm_mul_ps(exact, sc));
                }
            }
        }
    }
}

#[target_feature(enable = "ssse3,sse4.1")]
unsafe fn tile_f32<const ROWS: usize, const PANELS: usize>(t: &Tile) {
    unsafe {
        let Weights::F32(data) = &t.m.weights else { return };
        let width = t.m.inputs;
        let x = t.x.float.as_ptr().add(t.row * width);
        for (r, sums) in sums_f32::<ROWS>(data.as_ptr().add(t.panel * PANEL * width), width, x).iter().enumerate() {
            let y = t.y.panel(t.row + r, t.panel);
            _mm_storeu_ps(y, sums[0]);
            _mm_storeu_ps(y.add(4), sums[1]);
            _mm_storeu_ps(y.add(8), sums[2]);
            _mm_storeu_ps(y.add(12), sums[3]);
        }
    }
}

macro_rules! sweep {
    ($tile:ident, $t:ident, $end:ident, $rows:literal x $panels:literal) => {{
        while $t.panel < $end {
            if $end - $t.panel >= $panels {
                $tile::<$rows, $panels>(&$t);
                $t.panel += $panels;
            } else {
                $tile::<$rows, 1>(&$t);
                $t.panel += 1;
            }
        }
        $rows
    }};
}

/// # Safety
/// The processor must support SSSE3 and SSE4.1.
pub unsafe fn multiply(m: &Matrix, x: &Input, panels: Range<usize>, y: Output, cold: bool) {
    let fetch = x.rows > 3 || cold && x.rows > 1;
    let int8 = matches!(m.weights, Weights::I8 { .. });
    let mut first = panels.start;
    while first < panels.end {
        let end = (first + TOGETHER).min(panels.end);
        let more = fetch && (end < panels.end || end == m.panels());
        let ahead = if more { TOGETHER * PANEL * m.inputs } else { 0 };
        let mut row = 0;
        while row < x.rows {
            let left = x.rows - row;
            let mut t = Tile { m, x, y, panel: first, row, ahead: if left <= 3 { ahead } else { 0 } };
            row += unsafe {
                match (int8, left) {
                    // 2*4 = 8 accumulators for 1 row x 2 panels; 2*4 = 8 for 2x1; 3*4 = 12 for 3x1.
                    (true, 1) => sweep!(tile_i8, t, end, 1 x 2),
                    (true, 2) => sweep!(tile_i8, t, end, 2 x 1),
                    (true, _) => sweep!(tile_i8, t, end, 3 x 1),
                    (false, 1) => sweep!(tile_f32, t, end, 1 x 1),
                    (false, 2) => sweep!(tile_f32, t, end, 2 x 1),
                    (false, _) => sweep!(tile_f32, t, end, 3 x 1),
                }
            };
        }
        first = end;
    }
}

#[target_feature(enable = "ssse3,sse4.1")]
#[inline]
fn load(v: &[f32; 4]) -> __m128 {
    unsafe { _mm_loadu_ps(v.as_ptr()) }
}

#[target_feature(enable = "ssse3,sse4.1")]
#[inline]
fn store(to: &mut [f32; 4], v: __m128) {
    unsafe { _mm_storeu_ps(to.as_mut_ptr(), v) }
}

#[target_feature(enable = "ssse3,sse4.1")]
#[inline]
fn add_up(v: __m128) -> f32 {
    let two = _mm_add_ps(v, _mm_movehl_ps(v, v));
    _mm_cvtss_f32(_mm_add_ss(two, _mm_shuffle_ps::<1>(two, two)))
}

#[target_feature(enable = "ssse3,sse4.1")]
#[inline]
fn highest(v: __m128) -> f32 {
    let two = _mm_max_ps(v, _mm_movehl_ps(v, v));
    _mm_cvtss_f32(_mm_max_ss(two, _mm_shuffle_ps::<1>(two, two)))
}

#[target_feature(enable = "ssse3,sse4.1")]
fn range(x: &[f32]) -> (f32, f32) {
    let (mut low, mut high) = (_mm_setzero_ps(), _mm_setzero_ps());
    for v in x.as_chunks::<4>().0 {
        let v = load(v);
        low = _mm_min_ps(low, v);
        high = _mm_max_ps(high, v);
    }
    (-highest(_mm_sub_ps(_mm_setzero_ps(), low)), highest(high))
}

/// Bit-for-bit identical to `plain::quantize`. Length is a multiple of 32.
#[target_feature(enable = "ssse3,sse4.1")]
pub fn quantize(x: &[f32], out: &mut [u8]) -> (f32, i32) {
    let (low, high) = range(x);
    let Some((scale, inverse, zero)) = super::plain::grid(low, high) else {
        out.fill(0);
        return (0.0, 0);
    };
    let (inverse, offset) = (_mm_set1_ps(inverse), _mm_set1_epi32(zero));
    for (x, out) in x.chunks_exact(16).zip(out.chunks_exact_mut(16)) {
        let x = x.as_chunks::<4>().0;
        let int = |i: usize| _mm_add_epi32(_mm_cvtps_epi32(_mm_mul_ps(load(&x[i]), inverse)), offset);
        let words = (_mm_packs_epi32(int(0), int(1)), _mm_packs_epi32(int(2), int(3)));
        let bytes = _mm_packus_epi16(words.0, words.1);
        unsafe { _mm_storeu_si128(out.as_mut_ptr().cast(), bytes) };
    }
    (scale, zero)
}

#[target_feature(enable = "ssse3,sse4.1")]
pub fn largest(x: &[f32], out: &mut Apart) {
    let (low, high) = range(x);
    let limit = _mm_set1_ps(high.max(-low) * 0.4);
    let sign = _mm_set1_ps(-0.0);
    for (block, v) in x.as_chunks::<4>().0.iter().enumerate() {
        let above = _mm_cmpgt_ps(_mm_andnot_ps(sign, load(v)), limit);
        let mut which = _mm_movemask_ps(above);
        while which != 0 {
            let i = which.trailing_zeros();
            out.push((block as u32 * 4 + i, v[i as usize]));
            which &= which - 1;
        }
    }
}

/// # Safety
/// Same invariants as `x86::add_apart`.
#[target_feature(enable = "ssse3,sse4.1")]
pub unsafe fn add_apart(data: &[i8], scale: &[f32], inputs: usize, apart: &Apart, y: &mut [f32]) {
    for (panel, (y, scale)) in y.as_chunks_mut::<4>().0.chunks_exact_mut(4).zip(scale.chunks_exact(PANEL)).enumerate() {
        let mut sums = [_mm_setzero_ps(); 4];
        for &(i, value) in apart {
            let group = unsafe { data.as_ptr().add(panel * PANEL * inputs + i as usize / 4 * 4 * PANEL) };
            let up = _mm_cvtsi32_si128(24 - 8 * (i as i32 % 4));
            let val = _mm_set1_ps(value);
            for (q, sum) in sums.iter_mut().enumerate() {
                let four = unsafe { _mm_load_si128(group.add(q * 16).cast()) };
                let weight = _mm_srai_epi32::<24>(_mm_sll_epi32(four, up));
                *sum = _mm_add_ps(*sum, _mm_mul_ps(val, _mm_cvtepi32_ps(weight)));
            }
        }
        for ((y, sum), scale) in y.iter_mut().zip(sums).zip(scale.as_chunks::<4>().0) {
            store(y, _mm_add_ps(_mm_mul_ps(sum, load(scale)), load(y)));
        }
    }
}

#[target_feature(enable = "ssse3,sse4.1")]
pub fn rms_norm(x: &[f32], gain: &[f32], eps: f32, out: &mut [f32]) {
    let mut sums = [_mm_setzero_ps(); 4];
    for x in x.chunks_exact(16) {
        for (sum, v) in sums.iter_mut().zip(x.as_chunks::<4>().0) {
            let v = load(v);
            *sum = _mm_add_ps(*sum, _mm_mul_ps(v, v));
        }
    }
    let sum = _mm_add_ps(_mm_add_ps(sums[0], sums[1]), _mm_add_ps(sums[2], sums[3]));
    let scale = _mm_set1_ps(1.0 / (add_up(sum) / x.len() as f32 + eps).sqrt());
    let (x, gain, out) = (x.as_chunks::<4>().0, gain.as_chunks::<4>().0, out.as_chunks_mut::<4>().0);
    for ((x, gain), out) in x.iter().zip(gain).zip(out) {
        store(out, _mm_mul_ps(_mm_mul_ps(load(x), scale), load(gain)));
    }
}

/// e^x with relative error < 2e-7, matching `x86::exp`.
#[target_feature(enable = "ssse3,sse4.1")]
#[inline]
fn exp(x: __m128) -> __m128 {
    let set = |v| _mm_set1_ps(v);
    let x = _mm_max_ps(x, set(-87.3));
    let n = _mm_round_ps::<{ _MM_FROUND_TO_NEAREST_INT | _MM_FROUND_NO_EXC }>(
        _mm_mul_ps(x, set(std::f32::consts::LOG2_E)),
    );
    let r = _mm_sub_ps(_mm_sub_ps(x, _mm_mul_ps(n, set(0.693_359_4))), _mm_mul_ps(n, set(-2.121_944_4e-4)));
    let mut p = set(1.987_569_1e-4);
    for c in [1.398_199_9e-3, 8.333_452e-3, 4.166_579_6e-2, 1.666_666_5e-1, 0.5, 1.0, 1.0] {
        p = _mm_add_ps(_mm_mul_ps(p, r), set(c));
    }
    let power = _mm_slli_epi32::<23>(_mm_cvtps_epi32(n));
    _mm_castsi128_ps(_mm_add_epi32(_mm_castps_si128(p), power))
}

#[target_feature(enable = "ssse3,sse4.1")]
pub fn gated_silu(x: &[f32], out: &mut [f32]) {
    let one = _mm_set1_ps(1.0);
    let (gate, up) = x.split_at(out.len());
    let (gate, up, out) = (gate.as_chunks::<4>().0, up.as_chunks::<4>().0, out.as_chunks_mut::<4>().0);
    for ((gate, up), out) in gate.iter().zip(up).zip(out) {
        let g = _mm_max_ps(load(gate), _mm_set1_ps(-87.0));
        let e = exp(_mm_sub_ps(_mm_setzero_ps(), g));
        store(out, _mm_mul_ps(_mm_div_ps(g, _mm_add_ps(one, e)), load(up)));
    }
}

#[target_feature(enable = "ssse3,sse4.1")]
pub fn log_softmax(x: &mut [f32]) {
    let x = x.as_chunks_mut::<4>().0;
    let mut top = _mm_set1_ps(f32::NEG_INFINITY);
    for v in x.iter() {
        top = _mm_max_ps(top, load(v));
    }
    let top = highest(top);
    let mut sums = [_mm_setzero_ps(); 2];
    for pair in x.chunks_exact(2) {
        for (sum, v) in sums.iter_mut().zip(pair) {
            *sum = _mm_add_ps(*sum, exp(_mm_sub_ps(load(v), _mm_set1_ps(top))));
        }
    }
    let all = _mm_set1_ps(top + add_up(_mm_add_ps(sums[0], sums[1])).ln());
    for v in x {
        store(v, _mm_sub_ps(load(v), all));
    }
}

#[target_feature(enable = "ssse3,sse4.1")]
#[inline]
unsafe fn look<const N: usize>(query: &[f32], keys: *const f32, out: &mut [[f32; 8]]) {
    unsafe {
        let size = query.len() * BLOCK;
        let mut sums = [[_mm_setzero_ps(); 2]; N];
        for (d, &q) in query.iter().enumerate() {
            let qv = _mm_set1_ps(q);
            for (n, s) in sums.iter_mut().enumerate() {
                let kp = keys.add(n * size + d * BLOCK);
                s[0] = _mm_add_ps(s[0], _mm_mul_ps(qv, _mm_loadu_ps(kp)));
                s[1] = _mm_add_ps(s[1], _mm_mul_ps(qv, _mm_loadu_ps(kp.add(4))));
            }
        }
        for (out, s) in out.iter_mut().zip(sums) {
            _mm_storeu_ps(out.as_mut_ptr(), s[0]);
            _mm_storeu_ps(out.as_mut_ptr().add(4), s[1]);
        }
    }
}

/// # Safety
/// Same invariants as `x86::attend`.
#[target_feature(enable = "ssse3,sse4.1")]
pub unsafe fn attend<'a>(
    v: &View,
    own: impl Iterator<Item = (&'a [f32], &'a [f32])> + Clone,
    weights: &mut Vec<f32>,
    out: &mut [f32],
) {
    const DIMS: usize = 64;
    assert!(v.query.len() == DIMS && out.len() == DIMS);
    let blocks = v.context.div_ceil(BLOCK);
    assert!(v.keys.len() >= blocks * BLOCK * DIMS && v.values.len() >= v.context * DIMS);
    let count = own.clone().count();
    weights.clear();
    weights.resize((blocks + count.div_ceil(8)) * 8, f32::NEG_INFINITY);
    let lanes8 = weights.as_chunks_mut::<8>().0;
    let mut b = 0;
    while b < blocks {
        let (keys, out) = (unsafe { v.keys.as_ptr().add(b * BLOCK * DIMS) }, &mut lanes8[b..]);
        b += unsafe {
            match blocks - b {
                1 => (look::<1>(v.query, keys, out), 1).1,
                _ => (look::<2>(v.query, keys, out), 2).1,
            }
        };
    }
    weights[v.context..blocks * 8].fill(f32::NEG_INFINITY);
    for (w, (key, _)) in weights[blocks * 8..].iter_mut().zip(own.clone()) {
        let mut sum = _mm_setzero_ps();
        for (q, k) in v.query.as_chunks::<4>().0.iter().zip(key.as_chunks::<4>().0) {
            sum = _mm_add_ps(sum, _mm_mul_ps(load(q), load(k)));
        }
        *w = add_up(sum);
    }
    let lanes = weights.as_chunks_mut::<4>().0;
    let mut top = _mm_set1_ps(f32::NEG_INFINITY);
    for w in lanes.iter() {
        top = _mm_max_ps(top, load(w));
    }
    let top = _mm_set1_ps(highest(top));
    let scale = _mm_set1_ps(1.0 / (DIMS as f32).sqrt());
    let mut sum = _mm_setzero_ps();
    for w in lanes.iter_mut() {
        let e = exp(_mm_mul_ps(_mm_sub_ps(load(w), top), scale));
        sum = _mm_add_ps(sum, e);
        store(w, e);
    }
    // Accumulate in two halves of 32 floats (8 xmm regs each) to keep everything in registers.
    let mut low = [_mm_setzero_ps(); 8];
    let mut high = [_mm_setzero_ps(); 8];
    let mix = |low: &mut [__m128; 8], high: &mut [__m128; 8], w: f32, value: &[f32; DIMS]| {
        let wv = _mm_set1_ps(w);
        let chunks = value.as_chunks::<4>().0;
        for (s, v) in low.iter_mut().zip(&chunks[..8]) {
            *s = _mm_add_ps(*s, _mm_mul_ps(wv, load(v)));
        }
        for (s, v) in high.iter_mut().zip(&chunks[8..]) {
            *s = _mm_add_ps(*s, _mm_mul_ps(wv, load(v)));
        }
    };
    for (&w, value) in weights[..v.context].iter().zip(v.values.as_chunks::<DIMS>().0) {
        mix(&mut low, &mut high, w, value);
    }
    for (&w, (_, value)) in weights[blocks * 8..].iter().zip(own) {
        if let ([value], _) = value.as_chunks::<DIMS>() {
            mix(&mut low, &mut high, w, value);
        }
    }
    let share = _mm_set1_ps(1.0 / add_up(sum));
    let out_chunks = out.as_chunks_mut::<4>().0;
    for (o, m) in out_chunks[..8].iter_mut().zip(low) {
        store(o, _mm_mul_ps(m, share));
    }
    for (o, m) in out_chunks[8..].iter_mut().zip(high) {
        store(o, _mm_mul_ps(m, share));
    }
}
