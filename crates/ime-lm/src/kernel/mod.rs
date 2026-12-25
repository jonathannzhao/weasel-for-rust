// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The arithmetic of the model. Three implementations: AVX-VNNI, AVX2, and plain Rust for everything else. Products of
//! int8 matrices are the same to the last bit in all of them.
//!
//! Matrices are stored in panels of 16 outputs, in the order in which the inner loops read them:
//! f32: for each input, its weight for the 16 outputs;
//! int8: for each group of 4 inputs, 4 weights for each of the 16 outputs (what `vpdpbusd` wants).

mod plain;
#[cfg(target_arch = "x86_64")]
mod sse;
#[cfg(target_arch = "x86_64")]
mod x86;

use std::hint::black_box;
use std::ops::Range;

use crate::file::{Builder, Container, Kind, Section};
use crate::pool::Split;

/// Outputs in one panel.
pub(crate) const PANEL: usize = 16;
/// Panels that are best multiplied by the same thread.
pub(crate) const TOGETHER: usize = 6;
/// Positions of the context in one block of keys.
pub(crate) const BLOCK: usize = 8;

/// Which instructions to use.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Isa {
    Plain,
    /// SSSE3 + SSE4.1 (Windows 7 / pre-Haswell CPUs, and Windows 7 RTM without OS AVX).
    Sse41,
    /// AVX2 and FMA.
    Avx2,
    /// AVX2 + FMA + 256-bit EVEX AVX-512 VNNI (Intel 10th/11th gen, AMD Ryzen 7000 Zen 4).
    Avx512Vnni,
    /// AVX2 + FMA + VEX AVX-VNNI (Intel 12th+ gen, AMD Ryzen 9000 Zen 5).
    AvxVnni,
}

impl Isa {
    /// The best that this processor has.
    pub fn detect() -> Isa {
        [Isa::AvxVnni, Isa::Avx512Vnni, Isa::Avx2, Isa::Sse41]
            .into_iter()
            .find(|isa| isa.available())
            .unwrap_or(Isa::Plain)
    }

    /// The best one, or the one that the environment variable WLM_ISA asks for (plain, sse41, avx2,
    /// avx512vnni or avxvnni), to measure on one processor how fast another one will be.
    pub(crate) fn wanted() -> Isa {
        let asked = match std::env::var("WLM_ISA").as_deref() {
            Ok("plain") => Isa::Plain,
            Ok("sse41") => Isa::Sse41,
            Ok("avx2") => Isa::Avx2,
            Ok("avx512vnni") => Isa::Avx512Vnni,
            Ok("avxvnni") => Isa::AvxVnni,
            _ => return Isa::detect(),
        };
        if asked.available() { asked } else { Isa::detect() }
    }

    pub fn available(self) -> bool {
        #[cfg(target_arch = "x86_64")]
        let sse41 = is_x86_feature_detected!("ssse3") && is_x86_feature_detected!("sse4.1");
        #[cfg(target_arch = "x86_64")]
        let avx2 = is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma");
        #[cfg(target_arch = "x86_64")]
        let avx512vnni = avx2
            && is_x86_feature_detected!("avx512f")
            && is_x86_feature_detected!("avx512vl")
            && is_x86_feature_detected!("avx512vnni");
        #[cfg(target_arch = "x86_64")]
        let vnni = avx2 && is_x86_feature_detected!("avxvnni");
        #[cfg(not(target_arch = "x86_64"))]
        let (sse41, avx2, avx512vnni, vnni) = (false, false, false, false);
        match self {
            Isa::Plain => true,
            Isa::Sse41 => sse41,
            Isa::Avx2 => avx2,
            Isa::Avx512Vnni => avx512vnni,
            Isa::AvxVnni => vnni,
        }
    }
}

/// Calls the implementation for `$isa`.
macro_rules! dispatch {
    ($isa:expr, $function:ident ( $($argument:expr),* )) => {
        match $isa {
            // An `Isa` other than `Plain` is only ever used after `Isa::available` has agreed.
            #[cfg(target_arch = "x86_64")]
            Isa::Avx2 | Isa::Avx512Vnni | Isa::AvxVnni => unsafe { x86::$function($($argument),*) },
            #[cfg(target_arch = "x86_64")]
            Isa::Sse41 => unsafe { sse::$function($($argument),*) },
            _ => plain::$function($($argument),*),
        }
    };
}

/// The three sections that make up a matrix.
#[derive(Clone, Copy)]
pub(crate) struct MatKind {
    pub data: Kind,
    pub scale: Kind,
    pub sum: Kind,
}
pub(crate) const QKV: MatKind = MatKind { data: Kind::Qkv, scale: Kind::QkvScale, sum: Kind::QkvSum };
pub(crate) const PROJECTION: MatKind =
    MatKind { data: Kind::Projection, scale: Kind::ProjectionScale, sum: Kind::ProjectionSum };
pub(crate) const GATE_UP: MatKind = MatKind { data: Kind::GateUp, scale: Kind::GateUpScale, sum: Kind::GateUpSum };
pub(crate) const DOWN: MatKind = MatKind { data: Kind::Down, scale: Kind::DownScale, sum: Kind::DownSum };
pub(crate) const HEAD: MatKind = MatKind { data: Kind::Head, scale: Kind::HeadScale, sum: Kind::HeadSum };

pub(crate) enum Weights {
    F32(Section<f32>),
    /// weight = scale of the output * integer. `sum` is the sum of the integers of each output, to take the zero
    /// point of the inputs off.
    I8 {
        data: Section<i8>,
        scale: Section<f32>,
        sum: Section<i32>,
    },
}

pub(crate) struct Matrix {
    pub outputs: usize,
    pub inputs: usize,
    pub weights: Weights,
}

impl Matrix {
    pub fn load(f: &Container, k: MatKind, layer: usize, outputs: usize, inputs: usize, int8: bool) -> Result<Matrix, String> {
        // The kernels rely on it.
        if !outputs.is_multiple_of(PANEL) || !inputs.is_multiple_of(32) {
            return Err(format!("{:?}: {outputs} x {inputs} cannot be packed", k.data));
        }
        let size = outputs * inputs;
        let weights = if int8 {
            Weights::I8 {
                data: f.section(k.data, layer, size)?,
                scale: f.section(k.scale, layer, outputs)?,
                sum: f.section(k.sum, layer, outputs)?,
            }
        } else {
            Weights::F32(f.section(k.data, layer, size)?)
        };
        Ok(Matrix { outputs, inputs, weights })
    }

    pub fn panels(&self) -> usize {
        self.outputs / PANEL
    }

    /// Reads a little of every page.
    pub fn touch(&self) {
        const PAGE: usize = 4096;
        match &self.weights {
            Weights::F32(w) => w.iter().step_by(PAGE / 4).for_each(|w| _ = black_box(*w)),
            Weights::I8 { data, .. } => data.iter().step_by(PAGE).for_each(|w| _ = black_box(*w)),
        }
    }
}

/// The inputs of a product, one row per hypothesis, in the form that the matrix wants.
#[derive(Default)]
pub(crate) struct Input {
    pub rows: usize,
    pub width: usize,
    /// Only filled for f32 matrices.
    pub float: Vec<f32>,
    /// Only filled for int8 matrices: value = scale of the row * (integer - zero point of the row).
    pub int: Vec<u8>,
    pub scale: Vec<f32>,
    pub zero: Vec<i32>,
    /// The weights have not been used for a while and are probably no longer in the caches.
    pub cold: bool,
}

impl Input {
    /// Begins `rows` inputs for `matrix`; the returned value takes them row by row, from any thread.
    pub fn fill(&mut self, matrix: &Matrix, rows: usize) -> Filling {
        (self.rows, self.width) = (rows, matrix.inputs);
        let size = rows * self.width;
        let float = matches!(matrix.weights, Weights::F32(_));
        if float && self.float.len() < size {
            self.float.resize(size, 0.0);
        }
        if !float && self.int.len() < size {
            self.int.resize(size, 0);
        }
        self.scale.resize(rows, 0.0);
        self.zero.resize(rows, 0);
        Filling {
            width: self.width,
            float: float.then(|| Split::new(&mut self.float)),
            int: Split::new(&mut self.int),
            scale: Split::new(&mut self.scale),
            zero: Split::new(&mut self.zero),
        }
    }
}

pub(crate) struct Filling {
    width: usize,
    float: Option<Split<f32>>,
    int: Split<u8>,
    scale: Split<f32>,
    zero: Split<i32>,
}

impl Filling {
    /// # Safety
    /// The `Input` must not have been used since `fill`, and every row belongs to one thread.
    pub unsafe fn row(&self, isa: Isa, r: usize, x: &[f32]) {
        if let Some(float) = &self.float {
            return unsafe { float.row(r, self.width) }.copy_from_slice(x);
        }
        let (q, scale, zero) = unsafe { (self.int.row(r, self.width), self.scale.row(r, 1), self.zero.row(r, 1)) };
        assert!(x.len() == q.len());
        (scale[0], zero[0]) = dispatch!(isa, quantize(x, q));
    }
}

/// Output rows of a product that several threads fill, each its own panels.
#[derive(Clone, Copy)]
pub(crate) struct Output<'a> {
    ptr: *mut f32,
    len: usize,
    /// Where each row begins.
    starts: &'a [usize],
}
unsafe impl Send for Output<'_> {}
unsafe impl Sync for Output<'_> {}

impl<'a> Output<'a> {
    pub fn new(y: &'a mut [f32], starts: &'a [usize]) -> Output<'a> {
        Output { ptr: y.as_mut_ptr(), len: y.len(), starts }
    }

    /// The 16 outputs of one panel in one row.
    ///
    /// # Safety
    /// No two threads may ask for the same panel, and rows must not overlap.
    #[inline]
    pub unsafe fn panel(&self, row: usize, panel: usize) -> *mut f32 {
        let at = self.starts[row] + panel * PANEL;
        assert!(at + PANEL <= self.len);
        unsafe { self.ptr.add(at) }
    }
}

/// y[row][output] = sum of matrix[output][i] * x[row][i], for the outputs of `panels`.
pub(crate) fn multiply(isa: Isa, m: &Matrix, x: &Input, panels: Range<usize>, y: Output) {
    assert!(panels.end <= m.panels() && x.width == m.inputs && y.starts.len() >= x.rows);
    let given = if matches!(m.weights, Weights::I8 { .. }) { x.int.len() } else { x.float.len() };
    assert!(given >= x.rows * x.width);
    match isa {
        #[cfg(target_arch = "x86_64")]
        Isa::AvxVnni => unsafe { x86::multiply(m, x, panels, y, x86::Int8Path::AvxVnni, x.cold) },
        #[cfg(target_arch = "x86_64")]
        Isa::Avx512Vnni => unsafe { x86::multiply(m, x, panels, y, x86::Int8Path::Avx512Vnni, x.cold) },
        #[cfg(target_arch = "x86_64")]
        Isa::Avx2 => unsafe { x86::multiply(m, x, panels, y, x86::Int8Path::Avx2, x.cold) },
        #[cfg(target_arch = "x86_64")]
        Isa::Sse41 => unsafe { sse::multiply(m, x, panels, y, x.cold) },
        _ => plain::multiply(m, x, panels, y),
    }
}

/// Inputs of one row that are multiplied on their own, without rounding: position and value.
pub(crate) type Apart = Vec<(u32, f32)>;

/// For an int8 matrix: takes the few inputs out of `x` that are much larger than the others and would make the grid
/// coarse for all of them.
pub(crate) fn take_apart(isa: Isa, m: &Matrix, x: &mut [f32], apart: &mut Apart) {
    const MOST: usize = 8;
    apart.clear();
    if matches!(m.weights, Weights::F32(_)) {
        return;
    }
    dispatch!(isa, largest(x, apart));
    if apart.len() > MOST {
        apart.select_nth_unstable_by(MOST, |a, b| b.1.abs().total_cmp(&a.1.abs()));
        apart.truncate(MOST);
    }
    for &(i, _) in apart.iter() {
        x[i as usize] = 0.0;
    }
}

/// Adds their part of the product to a row of outputs.
pub(crate) fn add_apart(isa: Isa, m: &Matrix, apart: &Apart, y: &mut [f32]) {
    if let (Weights::I8 { data, scale, .. }, false) = (&m.weights, apart.is_empty()) {
        assert!(y.len() == m.outputs && apart.iter().all(|a| (a.0 as usize) < m.inputs));
        dispatch!(isa, add_apart(data, scale, m.inputs, apart, y))
    }
}

/// Root mean square normalisation with a learned gain.
pub(crate) fn rms_norm(isa: Isa, x: &[f32], gain: &[f32], eps: f32, out: &mut [f32]) {
    dispatch!(isa, rms_norm(x, gain, eps, out))
}

/// out = silu(gate) * up, where `x` is the gate followed by up.
pub(crate) fn gated_silu(isa: Isa, x: &[f32], out: &mut [f32]) {
    dispatch!(isa, gated_silu(x, out))
}

/// Turns logits into natural log-probabilities.
pub(crate) fn log_softmax(isa: Isa, x: &mut [f32]) {
    dispatch!(isa, log_softmax(x))
}

/// What one head of one hypothesis can look at.
pub(crate) struct View<'a> {
    pub query: &'a [f32],
    /// Keys of the context in blocks of 8 positions: [block][dimension][position in the block].
    pub keys: &'a [f32],
    /// Values of the context: [position][dimension].
    pub values: &'a [f32],
    /// Number of context positions that are visible.
    pub context: usize,
}

/// Attention of one head. `own` gives key and value of the hypothesis' own tokens; `weights` is scratch space.
pub(crate) fn attend<'a>(
    isa: Isa,
    v: &View,
    own: impl Iterator<Item = (&'a [f32], &'a [f32])> + Clone,
    weights: &mut Vec<f32>,
    out: &mut [f32],
) {
    dispatch!(isa, attend(v, own, weights, out))
}

/// The numbers of a matrix given as [output][input], in the order of the panels.
fn packed<T: Copy>(w: &[T], inputs: usize, group: usize) -> Vec<T> {
    let mut out = Vec::with_capacity(w.len());
    for panel in w.chunks_exact(PANEL * inputs) {
        for g in (0..inputs).step_by(group) {
            for row in panel.chunks_exact(inputs) {
                out.extend_from_slice(&row[g..g + group]);
            }
        }
    }
    out
}

/// Writes an f32 matrix given as [output][input].
pub(crate) fn pack_f32(file: &mut Builder, k: MatKind, layer: usize, w: &[f32], inputs: usize) {
    file.add(k.data, layer, &packed(w, inputs, 1));
}

/// Writes an int8 matrix given as [output][input] with a scale for each output.
pub(crate) fn pack_int8(file: &mut Builder, k: MatKind, layer: usize, w: &[i8], scale: &[f32]) {
    let inputs = w.len() / scale.len();
    file.add(k.data, layer, &packed(w, inputs, 4));
    file.add(k.scale, layer, scale);
    file.add(k.sum, layer, &w.chunks_exact(inputs).map(|row| row.iter().map(|&w| w as i32).sum()).collect::<Vec<i32>>());
}

/// The nearest integers, with the largest weight of each output at 127. (-128 never occurs: the AVX2 kernel negates
/// weights.)
pub(crate) fn nearest(w: &[f32], inputs: usize) -> (Vec<i8>, Vec<f32>) {
    let scale: Vec<f32> =
        w.chunks_exact(inputs).map(|row| row.iter().fold(0f32, |m, v| m.max(v.abs())) / 127.0).collect();
    let int = |(i, w): (usize, &f32)| match scale[i / inputs] {
        0.0 => 0,
        s => (w / s).round_ties_even().clamp(-127.0, 127.0) as i8,
    };
    (w.iter().enumerate().map(int).collect(), scale)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Numbers without a pattern (xorshift).
    struct Random(u64);
    impl Random {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn float(&mut self) -> f32 {
            (self.next() % 20001) as f32 / 10000.0 - 1.0
        }
        fn floats(&mut self, n: usize) -> Vec<f32> {
            (0..n).map(|_| self.float()).collect()
        }
    }

    fn matrix(w: &[f32], outputs: usize, inputs: usize, int8: bool, name: &str) -> Matrix {
        let mut b = Builder::default();
        if int8 {
            let (ints, scale) = nearest(w, inputs);
            pack_int8(&mut b, QKV, 0, &ints, &scale);
        } else {
            pack_f32(&mut b, QKV, 0, w, inputs);
        }
        let path = std::env::temp_dir().join(format!("ime-lm-{}-{name}-{int8}", std::process::id()));
        std::fs::write(&path, b.finish()).unwrap();
        let m = Matrix::load(&Container::open(&path).unwrap(), QKV, 0, outputs, inputs, int8).unwrap();
        // Fails on Windows while the file is mapped; it is in the folder for temporary files.
        let _ = std::fs::remove_file(&path);
        m
    }

    fn fill(isa: Isa, m: &Matrix, x: &[f32], input: &mut Input) {
        let filling = input.fill(m, x.len() / m.inputs);
        x.chunks_exact(m.inputs).enumerate().for_each(|(r, x)| unsafe { filling.row(isa, r, x) });
    }

    fn all_isas() -> impl Iterator<Item = Isa> {
        [Isa::Plain, Isa::Sse41, Isa::Avx2, Isa::Avx512Vnni, Isa::AvxVnni]
            .into_iter()
            .filter(|i| i.available())
    }

    /// Every number of rows and every split into panels gives the same bits in all implementations, also for the
    /// largest numbers there are, where 16-bit sums would overflow.
    #[test]
    fn int8_products_are_the_same_everywhere() {
        let mut random = Random(1);
        for (outputs, inputs, extreme) in [(112, 384, false), (16, 960, false), (80, 384, true)] {
            let w: Vec<f32> = match extreme {
                false => random.floats(outputs * inputs),
                true => (0..outputs * inputs).map(|i| if i / inputs % 2 == 0 { -1.0 } else { 1.0 }).collect(),
            };
            let m = matrix(&w, outputs, inputs, true, &format!("{outputs}-{inputs}"));
            for rows in 1..=17 {
                let x: Vec<f32> = match extreme {
                    false => random.floats(rows * inputs),
                    true => (0..rows * inputs).map(|i| [1.0, -1.0, 1.0][i / inputs % 3]).collect(),
                };
                let starts: Vec<usize> = (0..rows).map(|r| r * outputs).collect();
                let mut results = Vec::new();
                for isa in all_isas() {
                    let mut input = Input::default();
                    fill(isa, &m, &x, &mut input);
                    let mut y = vec![0.0; rows * outputs];
                    // As two threads would.
                    let cut = rows % (m.panels() + 1);
                    multiply(isa, &m, &input, cut..m.panels(), Output::new(&mut y, &starts));
                    multiply(isa, &m, &input, 0..cut, Output::new(&mut y, &starts));
                    results.push((input.int, input.zero, input.scale, y));
                }
                assert!(results.windows(2).all(|r| r[0] == r[1]), "{outputs} x {inputs}, {rows} rows");
                // Half a step of the inputs and of the weights each, at most.
                let bound = inputs as f32 * (1.0 / 255.0 + 0.5 / 127.0) * 1.1;
                for (r, y) in results[0].3.chunks_exact(outputs).enumerate() {
                    for (o, y) in y.iter().enumerate() {
                        let (w, x) = (&w[o * inputs..][..inputs], &x[r * inputs..][..inputs]);
                        let exact: f32 = w.iter().zip(x).map(|(w, x)| w * x).sum();
                        assert!((exact - y).abs() < bound, "{exact} {y}");
                    }
                }
            }
        }
    }

    fn close(a: &[f32], b: &[f32], relative: f32) {
        let top = a.iter().fold(1e-6f32, |m, v| m.max(v.abs()));
        for (a, b) in a.iter().zip(b) {
            assert!((a - b).abs() <= top * relative, "{a} {b} of {top}");
        }
    }

    #[test]
    fn float_functions_agree() {
        let mut random = Random(2);
        let (outputs, inputs) = (64, 96);
        let w = random.floats(outputs * inputs);
        let m = matrix(&w, outputs, inputs, false, "f");
        for rows in 1..=9 {
            let x = random.floats(rows * inputs);
            let starts: Vec<usize> = (0..rows).map(|r| r * outputs).collect();
            let run = |isa| {
                let (mut input, mut y) = (Input::default(), vec![0.0; rows * outputs]);
                fill(isa, &m, &x, &mut input);
                multiply(isa, &m, &input, 0..m.panels(), Output::new(&mut y, &starts));
                y
            };
            let expected = run(Isa::Plain);
            all_isas().for_each(|isa| close(&expected, &run(isa), 1e-5));
        }
        let x: Vec<f32> = random.floats(1920).iter().map(|v| v * 100.0).collect();
        let gain = random.floats(384);
        let query = random.floats(64);
        let (keys, values) = (random.floats(128 * 64), random.floats(128 * 64));
        let ints = matrix(&random.floats(48 * 1920), 48, 1920, true, "apart");
        let run = |isa| {
            let mut rest: Vec<f32> = x.iter().map(|v| v.powi(5)).collect();
            let (mut apart, mut added) = (Apart::new(), vec![1.0; 48]);
            take_apart(isa, &ints, &mut rest, &mut apart);
            assert!(apart.len() == 8 && apart.iter().all(|a| rest[a.0 as usize] == 0.0 && a.1 != 0.0));
            add_apart(isa, &ints, &apart, &mut added);
            let (mut a, mut b, mut c) = (vec![0.0; 384], vec![0.0; 960], x.clone());
            rms_norm(isa, &x[..384], &gain, 1e-5, &mut a);
            gated_silu(isa, &x, &mut b);
            log_softmax(isa, &mut c);
            let mut out = vec![0.0; 64];
            let mut attended = Vec::new();
            for context in [1, 7, 8, 9, 31, 32, 33, 57, 96] {
                for own in [0, 1, 5, 9] {
                    let view = View { query: &query, keys: &keys, values: &values, context };
                    let own = (0..own).map(|i| (&keys[i * 100..i * 100 + 64], &values[i * 100..i * 100 + 64]));
                    attend(isa, &view, own, &mut Vec::new(), &mut out);
                    attended.extend_from_slice(&out);
                }
            }
            [a, b, c, attended, rest, added]
        };
        let expected = run(Isa::Plain);
        for isa in all_isas() {
            expected.iter().zip(&run(isa)).for_each(|(a, b)| close(a, b, 3e-6));
        }
    }
}
