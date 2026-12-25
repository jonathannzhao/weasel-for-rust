// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! AVX2 with FMA, and AVX-VNNI for the int8 products. The meaning of each instruction was taken from the Intel
//! Intrinsics Guide (data of 2024-07-12):
//!
//! * `vpdpbusd` adds four products of an unsigned and a signed byte to a 32-bit sum. The products are kept in full and
//!   the plain form (without the final "s") does not saturate.
//! * `vpmaddubsw` adds two such products and SATURATES the sum to 16 bits: 255 * 127 * 2 does not fit. So the inputs
//!   are made signed first and the sign is moved to the weight: |x| <= 128 and |w| <= 127 give at most 32512.
//!
//! The largest 32-bit sum is 960 * 255 * 127, far from overflow.

use std::arch::asm;
use std::arch::x86_64::*;
use std::ops::Range;

use super::{Apart, BLOCK, Input, Matrix, Output, PANEL, TOGETHER, View, Weights};

/// The four bytes at `x` + 4 * `g`, eight times. The compiler would load them once for all panels and then run out of
/// registers for the sums; as an instruction that it does not look into, the load is repeated, which costs nothing.
#[target_feature(enable = "avx2")]
#[inline]
unsafe fn broadcast(x: *const u8, g: usize) -> __m256i {
    let out;
    unsafe {
        asm!("vpbroadcastd {out}, dword ptr [{x} + 4*{g}]", out = out(ymm_reg) out, x = in(reg) x, g = in(reg) g,
            options(nostack, preserves_flags, readonly));
    }
    out
}

/// The product of `ROWS` input rows with `PANELS` panels; all sums stay in registers.
macro_rules! int8_kernel {
    ($name:ident, $features:literal, $input:ident, $dot:ident) => {
        /// # Safety
        /// `w` has `PANELS` panels of `groups` * 64 bytes, `x` has `ROWS` rows of `width` = 4 * `groups` bytes.
        /// If `AHEAD`, the weights at the distance `ahead` are fetched into the second cache meanwhile.
        #[target_feature(enable = $features)]
        #[inline]
        unsafe fn $name<const ROWS: usize, const PANELS: usize, const AHEAD: bool>(
            w: *const i8,
            groups: usize,
            x: *const u8,
            ahead: usize,
        ) -> [[[__m256i; 2]; PANELS]; ROWS] {
            unsafe {
                let mut sums = [[[_mm256_setzero_si256(); 2]; PANELS]; ROWS];
                let (size, width) = (groups * 64, groups * 4);
                for g in 0..groups {
                    // A single row needs one register for its bytes, however many panels there are.
                    let only = if ROWS == 1 { $input(broadcast(x, g)) } else { _mm256_setzero_si256() };
                    for p in 0..PANELS {
                        let w = w.add(p * size + g * 64);
                        if AHEAD {
                            _mm_prefetch::<_MM_HINT_T1>(w.wrapping_add(ahead));
                        }
                        let low = _mm256_load_si256(w.cast());
                        let high = _mm256_load_si256(w.add(32).cast());
                        for (r, sums) in sums.iter_mut().enumerate() {
                            let four = if ROWS == 1 { only } else { $input(broadcast(x.add(r * width), g)) };
                            sums[p][0] = $dot(sums[p][0], four, low);
                            sums[p][1] = $dot(sums[p][1], four, high);
                        }
                    }
                }
                sums
            }
        }
    };
}

#[target_feature(enable = "avx2")]
#[inline]
fn as_is(x: __m256i) -> __m256i {
    x
}

#[target_feature(enable = "avx2,avxvnni")]
#[inline]
fn dot_vnni(sum: __m256i, x: __m256i, w: __m256i) -> __m256i {
    _mm256_dpbusd_avx_epi32(sum, x, w)
}

/// 256-bit EVEX `vpdpbusd` for Intel 10th/11th gen and AMD Zen 4 (which have AVX-512 VNNI + VL
/// without VEX AVX-VNNI). Uses 256-bit YMM registers so clocks stay at full AVX2 frequency.
#[target_feature(enable = "avx2,fma,avx512f,avx512vl,avx512vnni")]
#[inline]
fn dot_avx512vnni(sum: __m256i, x: __m256i, w: __m256i) -> __m256i {
    _mm256_dpbusd_epi32(sum, x, w)
}

/// Unsigned bytes to signed ones: x - 128.
#[target_feature(enable = "avx2")]
#[inline]
fn make_signed(x: __m256i) -> __m256i {
    _mm256_xor_si256(x, _mm256_set1_epi8(-128))
}

#[target_feature(enable = "avx2")]
#[inline]
fn dot_avx2(sum: __m256i, x: __m256i, w: __m256i) -> __m256i {
    let pairs = _mm256_maddubs_epi16(_mm256_abs_epi8(x), _mm256_sign_epi8(w, x));
    _mm256_add_epi32(sum, _mm256_madd_epi16(pairs, _mm256_set1_epi16(1)))
}

int8_kernel!(sums_vnni, "avx2,fma,avxvnni", as_is, dot_vnni);
int8_kernel!(sums_avx512vnni, "avx2,fma,avx512f,avx512vl,avx512vnni", as_is, dot_avx512vnni);
int8_kernel!(sums_avx2, "avx2,fma", make_signed, dot_avx2);

/// The f32 counterpart: weights of the 16 outputs for one input after the other.
#[target_feature(enable = "avx2,fma")]
#[inline]
unsafe fn sums_f32<const ROWS: usize>(w: *const f32, inputs: usize, x: *const f32) -> [[__m256; 2]; ROWS] {
    unsafe {
        let mut sums = [[_mm256_setzero_ps(); 2]; ROWS];
        for i in 0..inputs {
            let low = _mm256_load_ps(w.add(i * PANEL));
            let high = _mm256_load_ps(w.add(i * PANEL + 8));
            for (r, sum) in sums.iter_mut().enumerate() {
                let x = _mm256_broadcast_ss(&*x.add(r * inputs + i));
                sum[0] = _mm256_fmadd_ps(x, low, sum[0]);
                sum[1] = _mm256_fmadd_ps(x, high, sum[1]);
            }
        }
        sums
    }
}

/// Which outputs and rows one call of a kernel computes.
struct Tile<'a> {
    m: &'a Matrix,
    x: &'a Input,
    y: Output<'a>,
    panel: usize,
    row: usize,
    ahead: usize,
}

macro_rules! int8_tile {
    ($name:ident, $inner:ident, $features:literal, $sums:ident, $bias:literal) => {
        #[target_feature(enable = $features)]
        unsafe fn $name<const ROWS: usize, const PANELS: usize>(t: &Tile) {
            unsafe {
                match t.ahead {
                    0 => $inner::<ROWS, PANELS, false>(t),
                    _ => $inner::<ROWS, PANELS, true>(t),
                }
            }
        }

        #[target_feature(enable = $features)]
        #[inline]
        unsafe fn $inner<const ROWS: usize, const PANELS: usize, const AHEAD: bool>(t: &Tile) {
            unsafe {
                let Weights::I8 { data, scale, sum } = &t.m.weights else { return };
                let width = t.m.inputs;
                let w = data.as_ptr().add(t.panel * PANEL * width);
                let x = t.x.int.as_ptr().add(t.row * width);
                let sums = $sums::<ROWS, PANELS, AHEAD>(w, width / 4, x, t.ahead);
                for (r, sums) in sums.iter().enumerate() {
                    let row_scale = _mm256_set1_ps(t.x.scale[t.row + r]);
                    let zero = _mm256_set1_epi32(t.x.zero[t.row + r] - $bias);
                    for (p, sums) in sums.iter().enumerate() {
                        let y = t.y.panel(t.row + r, t.panel + p);
                        for (half, &total) in sums.iter().enumerate() {
                            let o = (t.panel + p) * PANEL + half * 8;
                            let offset = _mm256_mullo_epi32(zero, _mm256_load_si256(sum.as_ptr().add(o).cast()));
                            let exact = _mm256_cvtepi32_ps(_mm256_sub_epi32(total, offset));
                            let scale = _mm256_mul_ps(row_scale, _mm256_load_ps(scale.as_ptr().add(o)));
                            _mm256_storeu_ps(y.add(half * 8), _mm256_mul_ps(exact, scale));
                        }
                    }
                }
            }
        }
    };
}

int8_tile!(tile_vnni, inner_vnni, "avx2,fma,avxvnni", sums_vnni, 0);
int8_tile!(tile_avx512vnni, inner_avx512vnni, "avx2,fma,avx512f,avx512vl,avx512vnni", sums_avx512vnni, 0);
// The inputs are 128 smaller there, and so is the zero point.
int8_tile!(tile_avx2, inner_avx2, "avx2,fma", sums_avx2, 128);

#[target_feature(enable = "avx2,fma")]
unsafe fn tile_f32<const ROWS: usize, const PANELS: usize>(t: &Tile) {
    unsafe {
        let Weights::F32(data) = &t.m.weights else { return };
        let width = t.m.inputs;
        let x = t.x.float.as_ptr().add(t.row * width);
        for (r, sums) in sums_f32::<ROWS>(data.as_ptr().add(t.panel * PANEL * width), width, x).iter().enumerate() {
            let y = t.y.panel(t.row + r, t.panel);
            _mm256_storeu_ps(y, sums[0]);
            _mm256_storeu_ps(y.add(8), sums[1]);
        }
    }
}

/// `ROWS` rows for all panels up to `end`: `PANELS` at a time as long as there are so many, then one by one.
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

/// Which int8 instruction variant to run inside `multiply`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Int8Path {
    Avx2,
    AvxVnni,
    Avx512Vnni,
}

/// `cold`: the weights probably have to come from the memory.
///
/// # Safety
/// The processor must have AVX2 and FMA, and the requested VNNI extension.
pub unsafe fn multiply(m: &Matrix, x: &Input, panels: Range<usize>, y: Output, path: Int8Path, cold: bool) {
    // Measured: from 4 rows on it never harms. With fewer the processor finds the way through the third cache by
    // itself, and through the memory only for one row.
    let fetch = x.rows > 3 || cold && x.rows > 1;
    let int8 = matches!(m.weights, Weights::I8 { .. });
    let mut first = panels.start;
    while first < panels.end {
        let end = (first + TOGETHER).min(panels.end);
        // These panels are finished for all rows before the next ones are touched: from the second time on they come
        // from the first or second cache. Meanwhile the next ones are fetched: all matrices together are larger than the second cache, and waiting
        // for them takes as long as the arithmetic of several rows. Behind the last panel comes the next matrix;
        // elsewhere another thread goes on.
        let more = fetch && (end < panels.end || end == m.panels());
        let ahead = if more { TOGETHER * PANEL * m.inputs } else { 0 };
        let mut row = 0;
        while row < x.rows {
            let left = x.rows - row;
            // Once, with the last rows.
            let mut t = Tile { m, x, y, panel: first, row, ahead: if left <= 6 { ahead } else { 0 } };
            // `vpdpbusd` takes 5 cycles and two start in each: it takes 10 sums, better 12, to keep the processor
            // busy, and there are 16 registers. So a few rows are done for several panels at a time.
            row += unsafe {
                match (int8, path, left) {
                    (true, Int8Path::AvxVnni, 1) => sweep!(tile_vnni, t, end, 1 x 6),
                    (true, Int8Path::AvxVnni, 2) => sweep!(tile_vnni, t, end, 2 x 3),
                    (true, Int8Path::AvxVnni, 3 | 8 | 9) => sweep!(tile_vnni, t, end, 3 x 2),
                    (true, Int8Path::AvxVnni, 4) => sweep!(tile_vnni, t, end, 4 x 1),
                    (true, Int8Path::AvxVnni, 5 | 7 | 10) => sweep!(tile_vnni, t, end, 5 x 1),
                    (true, Int8Path::AvxVnni, _) => sweep!(tile_vnni, t, end, 6 x 1),
                    (true, Int8Path::Avx512Vnni, 1) => sweep!(tile_avx512vnni, t, end, 1 x 6),
                    (true, Int8Path::Avx512Vnni, 2) => sweep!(tile_avx512vnni, t, end, 2 x 3),
                    (true, Int8Path::Avx512Vnni, 3 | 8 | 9) => sweep!(tile_avx512vnni, t, end, 3 x 2),
                    (true, Int8Path::Avx512Vnni, 4) => sweep!(tile_avx512vnni, t, end, 4 x 1),
                    (true, Int8Path::Avx512Vnni, 5 | 7 | 10) => sweep!(tile_avx512vnni, t, end, 5 x 1),
                    (true, Int8Path::Avx512Vnni, _) => sweep!(tile_avx512vnni, t, end, 6 x 1),
                    (true, Int8Path::Avx2, 1) => sweep!(tile_avx2, t, end, 1 x 3),
                    (true, Int8Path::Avx2, 2 | 5) => sweep!(tile_avx2, t, end, 2 x 2),
                    (true, Int8Path::Avx2, 3 | 6) => sweep!(tile_avx2, t, end, 3 x 1),
                    (true, Int8Path::Avx2, _) => sweep!(tile_avx2, t, end, 4 x 1),
                    (false, _, 1) => sweep!(tile_f32, t, end, 1 x 1),
                    (false, _, 2) => sweep!(tile_f32, t, end, 2 x 1),
                    (false, _, 3) => sweep!(tile_f32, t, end, 3 x 1),
                    (false, _, 4 | 7 | 8) => sweep!(tile_f32, t, end, 4 x 1),
                    (false, _, 5) => sweep!(tile_f32, t, end, 5 x 1),
                    (false, _, _) => sweep!(tile_f32, t, end, 6 x 1),
                }
            };
        }
        first = end;
    }
}

/// Largest and smallest value, 0 included.
#[target_feature(enable = "avx2")]
fn range(x: &[f32]) -> (f32, f32) {
    let (mut low, mut high) = (_mm256_setzero_ps(), _mm256_setzero_ps());
    for v in x.as_chunks::<8>().0 {
        let v = load(v);
        low = _mm256_min_ps(low, v);
        high = _mm256_max_ps(high, v);
    }
    (-highest(_mm256_sub_ps(_mm256_setzero_ps(), low)), highest(high))
}

#[target_feature(enable = "avx2")]
#[inline]
fn load(v: &[f32; 8]) -> __m256 {
    unsafe { _mm256_loadu_ps(v.as_ptr()) }
}

#[target_feature(enable = "avx2")]
#[inline]
fn store(to: &mut [f32; 8], v: __m256) {
    unsafe { _mm256_storeu_ps(to.as_mut_ptr(), v) }
}

#[target_feature(enable = "avx2")]
#[inline]
fn add_up(v: __m256) -> f32 {
    let four = _mm_add_ps(_mm256_castps256_ps128(v), _mm256_extractf128_ps::<1>(v));
    let two = _mm_add_ps(four, _mm_movehl_ps(four, four));
    _mm_cvtss_f32(_mm_add_ss(two, _mm_shuffle_ps::<1>(two, two)))
}

#[target_feature(enable = "avx2")]
#[inline]
fn highest(v: __m256) -> f32 {
    let four = _mm_max_ps(_mm256_castps256_ps128(v), _mm256_extractf128_ps::<1>(v));
    let two = _mm_max_ps(four, _mm_movehl_ps(four, four));
    _mm_cvtss_f32(_mm_max_ss(two, _mm_shuffle_ps::<1>(two, two)))
}

/// As `plain::quantize`, with the same result to the last bit. The length is a multiple of 32.
#[target_feature(enable = "avx2,fma")]
pub fn quantize(x: &[f32], out: &mut [u8]) -> (f32, i32) {
    let (low, high) = range(x);
    let Some((scale, inverse, zero)) = super::plain::grid(low, high) else {
        out.fill(0);
        return (0.0, 0);
    };
    let (inverse, offset) = (_mm256_set1_ps(inverse), _mm256_set1_epi32(zero));
    for (x, out) in x.chunks_exact(32).zip(out.chunks_exact_mut(32)) {
        let x = x.as_chunks::<8>().0;
        let int = |i: usize| _mm256_add_epi32(_mm256_cvtps_epi32(_mm256_mul_ps(load(&x[i]), inverse)), offset);
        // Both packings work within the halves of the registers: put the eight groups of four back in order.
        let words = (_mm256_packs_epi32(int(0), int(1)), _mm256_packs_epi32(int(2), int(3)));
        let bytes = _mm256_packus_epi16(words.0, words.1);
        let ordered = _mm256_permutevar8x32_epi32(bytes, _mm256_setr_epi32(0, 4, 1, 5, 2, 6, 3, 7));
        unsafe { _mm256_storeu_si256(out.as_mut_ptr().cast(), ordered) };
    }
    (scale, zero)
}

/// Inputs above four tenths of the largest one.
#[target_feature(enable = "avx2")]
pub fn largest(x: &[f32], out: &mut Apart) {
    let (low, high) = range(x);
    let limit = _mm256_set1_ps(high.max(-low) * 0.4);
    let sign = _mm256_set1_ps(-0.0);
    for (block, v) in x.as_chunks::<8>().0.iter().enumerate() {
        let above = _mm256_cmp_ps::<_CMP_GT_OQ>(_mm256_andnot_ps(sign, load(v)), limit);
        let mut which = _mm256_movemask_ps(above);
        while which != 0 {
            let i = which.trailing_zeros();
            out.push((block as u32 * 8 + i, v[i as usize]));
            which &= which - 1;
        }
    }
}

/// # Safety
/// `data` holds the panels for all outputs in `y`, `scale` a number for each, and the positions are below `inputs`.
#[target_feature(enable = "avx2,fma")]
pub unsafe fn add_apart(data: &[i8], scale: &[f32], inputs: usize, apart: &Apart, y: &mut [f32]) {
    for (panel, (y, scale)) in y.as_chunks_mut::<8>().0.chunks_exact_mut(2).zip(scale.chunks_exact(PANEL)).enumerate() {
        let mut sums = [_mm256_setzero_ps(); 2];
        for &(i, value) in apart {
            let group = unsafe { data.as_ptr().add(panel * PANEL * inputs + i as usize / 4 * 4 * PANEL) };
            // One byte of each group of four, as a 32-bit integer.
            let up = _mm_cvtsi32_si128(24 - 8 * (i as i32 % 4));
            for (half, sum) in sums.iter_mut().enumerate() {
                let four = unsafe { _mm256_load_si256(group.add(half * 32).cast()) };
                let weight = _mm256_srai_epi32::<24>(_mm256_sll_epi32(four, up));
                *sum = _mm256_fmadd_ps(_mm256_set1_ps(value), _mm256_cvtepi32_ps(weight), *sum);
            }
        }
        for ((y, sum), scale) in y.iter_mut().zip(sums).zip(scale.as_chunks::<8>().0) {
            let sum = _mm256_fmadd_ps(sum, load(scale), load(y));
            store(y, sum);
        }
    }
}

#[target_feature(enable = "avx2,fma")]
pub fn rms_norm(x: &[f32], gain: &[f32], eps: f32, out: &mut [f32]) {
    let mut sums = [_mm256_setzero_ps(); 4];
    for x in x.chunks_exact(32) {
        for (sum, v) in sums.iter_mut().zip(x.as_chunks::<8>().0) {
            let v = load(v);
            *sum = _mm256_fmadd_ps(v, v, *sum);
        }
    }
    let sum = _mm256_add_ps(_mm256_add_ps(sums[0], sums[1]), _mm256_add_ps(sums[2], sums[3]));
    let scale = _mm256_set1_ps(1.0 / (add_up(sum) / x.len() as f32 + eps).sqrt());
    let (x, gain, out) = (x.as_chunks::<8>().0, gain.as_chunks::<8>().0, out.as_chunks_mut::<8>().0);
    for ((x, gain), out) in x.iter().zip(gain).zip(out) {
        store(out, _mm256_mul_ps(_mm256_mul_ps(load(x), scale), load(gain)));
    }
}

/// e^x with a relative error below 2e-7, for x <= 88; anything below -87.3 counts as -87.3.
#[target_feature(enable = "avx2,fma")]
#[inline]
fn exp(x: __m256) -> __m256 {
    let set = |v| _mm256_set1_ps(v);
    let x = _mm256_max_ps(x, set(-87.3));
    // x = n ln 2 + r. ln 2 in two parts, the first with few digits, so that n times it is exact.
    let n = _mm256_round_ps::<{ _MM_FROUND_TO_NEAREST_INT | _MM_FROUND_NO_EXC }>(_mm256_mul_ps(x, set(std::f32::consts::LOG2_E)));
    let r = _mm256_fnmadd_ps(n, set(-2.121_944_4e-4), _mm256_fnmadd_ps(n, set(0.693_359_4), x));
    // Polynomial of the Cephes library for |r| <= ln 2 / 2.
    let mut p = set(1.987_569_1e-4);
    for c in [1.398_199_9e-3, 8.333_452e-3, 4.166_579_6e-2, 1.666_666_5e-1, 0.5, 1.0, 1.0] {
        p = _mm256_fmadd_ps(p, r, set(c));
    }
    let power = _mm256_slli_epi32::<23>(_mm256_cvtps_epi32(n));
    _mm256_castsi256_ps(_mm256_add_epi32(_mm256_castps_si256(p), power))
}

#[target_feature(enable = "avx2,fma")]
pub fn gated_silu(x: &[f32], out: &mut [f32]) {
    let one = _mm256_set1_ps(1.0);
    let (gate, up) = x.split_at(out.len());
    let (gate, up, out) = (gate.as_chunks::<8>().0, up.as_chunks::<8>().0, out.as_chunks_mut::<8>().0);
    for ((gate, up), out) in gate.iter().zip(up).zip(out) {
        // e^-g overflows for g < -88, where the result is 0 anyway.
        let g = _mm256_max_ps(load(gate), _mm256_set1_ps(-87.0));
        let e = exp(_mm256_sub_ps(_mm256_setzero_ps(), g));
        store(out, _mm256_mul_ps(_mm256_div_ps(g, _mm256_add_ps(one, e)), load(up)));
    }
}

#[target_feature(enable = "avx2,fma")]
pub fn log_softmax(x: &mut [f32]) {
    let x = x.as_chunks_mut::<8>().0;
    let mut top = _mm256_set1_ps(f32::NEG_INFINITY);
    for v in x.iter() {
        top = _mm256_max_ps(top, load(v));
    }
    let top = highest(top);
    let mut sums = [_mm256_setzero_ps(); 2];
    for pair in x.chunks_exact(2) {
        for (sum, v) in sums.iter_mut().zip(pair) {
            *sum = _mm256_add_ps(*sum, exp(_mm256_sub_ps(load(v), _mm256_set1_ps(top))));
        }
    }
    let all = _mm256_set1_ps(top + add_up(_mm256_add_ps(sums[0], sums[1])).ln());
    for v in x {
        let shifted = _mm256_sub_ps(load(v), all);
        store(v, shifted);
    }
}

/// Products of the query with the keys of `N` blocks that follow each other.
#[target_feature(enable = "avx2,fma")]
#[inline]
unsafe fn look<const N: usize>(query: &[f32], keys: *const f32, out: &mut [[f32; 8]]) {
    unsafe {
        let size = query.len() * BLOCK;
        let mut sums = [[_mm256_setzero_ps(); 2]; N];
        // Two sums for each block: one would wait for its own last addition.
        for d in (0..query.len()).step_by(2) {
            let q = [_mm256_broadcast_ss(&query[d]), _mm256_broadcast_ss(&query[d + 1])];
            for (n, sums) in sums.iter_mut().enumerate() {
                for (i, sum) in sums.iter_mut().enumerate() {
                    *sum = _mm256_fmadd_ps(q[i], _mm256_loadu_ps(keys.add(n * size + (d + i) * BLOCK)), *sum);
                }
            }
        }
        for (out, sums) in out.iter_mut().zip(sums) {
            store(out, _mm256_add_ps(sums[0], sums[1]));
        }
    }
}

/// sums + w * value. Eight sums, one for each register of `value`: as many as two multipliers with a latency of 4 need.
#[target_feature(enable = "avx2,fma")]
#[inline]
fn mix(mut sums: [__m256; 8], w: &f32, value: &[f32; 64]) -> [__m256; 8] {
    let w = _mm256_broadcast_ss(w);
    for (sum, v) in sums.iter_mut().zip(value.as_chunks::<8>().0) {
        *sum = _mm256_fmadd_ps(w, load(v), *sum);
    }
    sums
}

/// # Safety
/// `keys` and `values` hold as many positions as `context` says, and the width is 64.
#[target_feature(enable = "avx2,fma")]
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
    let lanes = weights.as_chunks_mut::<8>().0;
    let mut b = 0;
    while b < blocks {
        let (keys, out) = (unsafe { v.keys.as_ptr().add(b * BLOCK * DIMS) }, &mut lanes[b..]);
        b += unsafe {
            match blocks - b {
                1 => (look::<1>(v.query, keys, out), 1).1,
                2 => (look::<2>(v.query, keys, out), 2).1,
                3 => (look::<3>(v.query, keys, out), 3).1,
                _ => (look::<4>(v.query, keys, out), 4).1,
            }
        };
    }
    // Places in the last block that hold no token yet.
    weights[v.context..blocks * 8].fill(f32::NEG_INFINITY);
    for (w, (key, _)) in weights[blocks * 8..].iter_mut().zip(own.clone()) {
        let mut sum = _mm256_setzero_ps();
        for (q, k) in v.query.as_chunks::<8>().0.iter().zip(key.as_chunks::<8>().0) {
            sum = _mm256_fmadd_ps(load(q), load(k), sum);
        }
        *w = add_up(sum);
    }
    let lanes = weights.as_chunks_mut::<8>().0;
    let mut top = _mm256_set1_ps(f32::NEG_INFINITY);
    for w in lanes.iter() {
        top = _mm256_max_ps(top, load(w));
    }
    let top = _mm256_set1_ps(highest(top));
    let scale = _mm256_set1_ps(1.0 / (DIMS as f32).sqrt());
    let mut sum = _mm256_setzero_ps();
    for w in lanes.iter_mut() {
        let e = exp(_mm256_mul_ps(_mm256_sub_ps(load(w), top), scale));
        sum = _mm256_add_ps(sum, e);
        store(w, e);
    }
    let mut mixed = [_mm256_setzero_ps(); DIMS / 8];
    for (w, value) in weights[..v.context].iter().zip(v.values.as_chunks::<DIMS>().0) {
        mixed = mix(mixed, w, value);
    }
    for (w, (_, value)) in weights[blocks * 8..].iter().zip(own) {
        if let ([value], _) = value.as_chunks::<DIMS>() {
            mixed = mix(mixed, w, value);
        }
    }
    let share = _mm256_set1_ps(1.0 / add_up(sum));
    for (out, m) in out.as_chunks_mut::<8>().0.iter_mut().zip(mixed) {
        store(out, _mm256_mul_ps(m, share));
    }
}
