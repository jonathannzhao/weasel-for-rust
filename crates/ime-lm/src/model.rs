// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! The network: a decoder with RMSNorm before each part, SwiGLU, learned positions and one matrix for the token
//! embedding and the output layer. Its shape comes from the file.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::file::{Builder, Container, Kind, Section};
use crate::kernel::{self, Apart, BLOCK, Input, Isa, Matrix, Output, PANEL, View};
use crate::pool::{Awake, Split, Workers};
use crate::tokenizer::{self, Piece, Tokenizer};

/// The shape of the network.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Config {
    pub vocab: usize,
    /// The largest number of tokens that can be read.
    pub positions: usize,
    pub width: usize,
    pub heads: usize,
    pub layers: usize,
    pub feed_forward: usize,
    /// Whether the matrices are int8; otherwise f32.
    pub int8: bool,
    pub eps: f32,
    /// The token in front of every text.
    pub bos: u32,
}

struct Layer {
    attention_norm: Section<f32>,
    qkv: Matrix,
    projection: Matrix,
    ffn_norm: Section<f32>,
    gate_up: Matrix,
    down: Matrix,
}

/// Weights and tokenizer. Read-only: one file mapping for all sessions and threads.
pub struct Model {
    pub(crate) config: Config,
    pub(crate) isa: Isa,
    tokenizer: Tokenizer,
    position: Section<f32>,
    layers: Vec<Layer>,
    final_norm: Section<f32>,
    head: Matrix,
    /// Numbers and a scale for each token; None if the output layer holds the f32 numbers.
    embedding: Option<(Section<i16>, Section<f32>)>,
}

impl Model {
    /// Maps the file that `tools/lm-convert` writes, and checks it.
    pub fn open(path: &Path) -> Result<Model, String> {
        let file = Container::open(path)?;
        let c = file.section::<u32>(Kind::Config, 0, 9)?;
        let config = Config {
            vocab: c[0] as usize,
            positions: c[1] as usize,
            width: c[2] as usize,
            heads: c[3] as usize,
            layers: c[4] as usize,
            feed_forward: c[5] as usize,
            int8: c[6] != 0,
            eps: f32::from_bits(c[7]),
            bos: c[8],
        };
        let Config { vocab, positions, width, heads, layers, feed_forward, int8, .. } = config;
        let sizes = [vocab, positions, width, heads, layers, feed_forward];
        if sizes.iter().any(|&s| s == 0 || s > 1 << 20) || width % heads != 0 {
            return Err("a network of an unknown shape".into());
        }
        // What the kernels are written for.
        let odd = width % 32 != 0 || width / heads != 64 || feed_forward % 32 != 0 || positions % BLOCK != 0;
        if config.bos as usize >= vocab || odd {
            return Err("a network of an unknown shape".into());
        }
        let tokenizer = Tokenizer::load(&file, vocab)?;
        let layer = |l| -> Result<Layer, String> {
            Ok(Layer {
                attention_norm: file.section(Kind::AttentionNorm, l, width)?,
                qkv: Matrix::load(&file, kernel::QKV, l, 3 * width, width, int8)?,
                projection: Matrix::load(&file, kernel::PROJECTION, l, width, width, int8)?,
                ffn_norm: file.section(Kind::FfnNorm, l, width)?,
                gate_up: Matrix::load(&file, kernel::GATE_UP, l, 2 * feed_forward, width, int8)?,
                down: Matrix::load(&file, kernel::DOWN, l, width, feed_forward, int8)?,
            })
        };
        Ok(Model {
            config,
            isa: Isa::wanted(),
            tokenizer,
            position: file.section(Kind::Position, 0, positions * width)?,
            layers: (0..layers).map(layer).collect::<Result<_, _>>()?,
            final_norm: file.section(Kind::FinalNorm, 0, width)?,
            head: Matrix::load(&file, kernel::HEAD, 0, vocab, width, int8)?,
            embedding: match int8 {
                true => Some((file.section(Kind::Embedding, 0, vocab * width)?, file.section(Kind::EmbeddingScale, 0, vocab)?)),
                false => None,
            },
        })
    }

    pub fn tokenizer(&self) -> &Tokenizer {
        &self.tokenizer
    }

    pub fn config(&self) -> Config {
        self.config
    }

    /// Touches every page of the weights. After a long pause the system may have taken them from the process, and
    /// getting back 5000 pages one by one is slower than the arithmetic. For a moment when nobody waits: when the
    /// input method is switched on or a window gets the focus.
    pub fn warm_up(&self) {
        self.head.touch();
        for l in &self.layers {
            [&l.qkv, &l.projection, &l.gate_up, &l.down].into_iter().for_each(Matrix::touch);
        }
    }

    /// Keeps the weights in memory even if nobody types for hours: to read them from the disk again would take much
    /// longer than anybody waits for a letter. False if the system does not allow it.
    pub fn stay_in_memory(&self) -> bool {
        self.position.lock_file()
    }

    /// The instructions in use.
    pub fn isa(&self) -> Isa {
        self.isa
    }

    /// Uses other instructions than the best ones, for tests. False if this processor does not have them.
    #[doc(hidden)]
    pub fn set_isa(&mut self, isa: Isa) -> bool {
        if isa.available() {
            self.isa = isa;
        }
        self.isa == isa
    }

    /// Sum of the embeddings of a token and a position.
    fn embed(&self, row: &Row, x: &mut [f32]) {
        let (width, token) = (self.config.width, row.token as usize);
        let position = &self.position[row.position * width..][..width];
        match (&self.embedding, &self.head.weights) {
            (Some((numbers, scale)), _) => {
                let scale = scale[token];
                for ((x, n), p) in x.iter_mut().zip(&numbers[token * width..][..width]).zip(position) {
                    *x = *n as f32 * scale + p;
                }
            }
            (None, kernel::Weights::F32(w)) => {
                let panel = &w[token / PANEL * PANEL * width..][..PANEL * width];
                for ((x, w), p) in x.iter_mut().zip(panel.chunks_exact(PANEL)).zip(position) {
                    *x = w[token % PANEL] + p;
                }
            }
            // `open` reads the embedding of every int8 file.
            (None, kernel::Weights::I8 { .. }) => x.copy_from_slice(position),
        }
    }
}

/// Where the keys and values of a token go.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Place {
    /// The token is part of the context, at its position.
    Context,
    /// The token is a hypothesis with this slot in the pool.
    Pool(usize),
}

/// One token to run.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Row {
    pub token: u32,
    pub position: usize,
    /// Positions of the context that it sees (for a token of the context: those before it).
    pub context: usize,
    pub place: Place,
    /// For a hypothesis: which of `paths` are the slots of its tokens from the context on, itself included.
    pub path: (u32, u32),
}

/// Keys and values of the context and of the pool.
pub(crate) struct Memory {
    /// [layer][head][block of 8 positions][dimension][position in the block]
    context_keys: Vec<f32>,
    /// [layer][head][position][dimension]
    context_values: Vec<f32>,
    /// [slot][layer][keys of all heads, values of all heads]
    pool: Vec<f32>,
    config: Config,
}

impl Memory {
    pub fn new(config: Config, slots: usize) -> Memory {
        let context = config.layers * config.positions * config.width;
        Memory {
            context_keys: vec![0.0; context],
            context_values: vec![0.0; context],
            pool: vec![0.0; slots * config.layers * 2 * config.width],
            config,
        }
    }

    /// Exchanges the keys and values of the contexts; the pools stay.
    pub fn swap_context(&mut self, other: &mut Memory) {
        std::mem::swap(&mut self.context_keys, &mut other.context_keys);
        std::mem::swap(&mut self.context_values, &mut other.context_values);
    }

    fn store(&mut self, layer: usize, row: &Row, keys: &[f32], values: &[f32]) {
        let Config { width, heads, positions, layers, .. } = self.config;
        let dims = width / heads;
        match row.place {
            Place::Pool(slot) => {
                let at = (slot * layers + layer) * 2 * width;
                self.pool[at..at + width].copy_from_slice(keys);
                self.pool[at + width..at + 2 * width].copy_from_slice(values);
            }
            Place::Context => {
                for head in 0..heads {
                    let start = (layer * heads + head) * positions * dims;
                    let block = start + row.position / BLOCK * BLOCK * dims + row.position % BLOCK;
                    for (d, k) in keys[head * dims..(head + 1) * dims].iter().enumerate() {
                        self.context_keys[block + d * BLOCK] = *k;
                    }
                    let to = start + row.position * dims;
                    self.context_values[to..to + dims].copy_from_slice(&values[head * dims..(head + 1) * dims]);
                }
            }
        }
    }

    /// Makes the hypothesis in `slot` the token of the context at `position`.
    pub fn adopt(&mut self, slot: usize, position: usize) {
        let width = self.config.width;
        let row = Row { token: 0, position, context: position, place: Place::Context, path: (0, 0) };
        let mut both = vec![0.0; 2 * width];
        for layer in 0..self.config.layers {
            let at = (slot * self.config.layers + layer) * 2 * width;
            both.copy_from_slice(&self.pool[at..at + 2 * width]);
            self.store(layer, &row, &both[..width], &both[width..]);
        }
    }

}

/// Is shown the inputs of the matrices: matrix, layer, rows, width of a row. Only the converter wants to know.
pub type Show<'a> = &'a mut dyn FnMut(Part, usize, &[f32], usize);

/// Buffers that are used again and again.
#[derive(Default)]
pub(crate) struct Scratch {
    x: Vec<f32>,
    normed: Vec<f32>,
    wide: Vec<f32>,
    narrow: Vec<f32>,
    /// One for each thread that computes attention.
    weights: Vec<Mutex<Vec<f32>>>,
    input: Input,
    /// Of the last matrix of each layer: what is left out of `input`.
    apart: Vec<Apart>,
    starts: Vec<usize>,
    /// When the weights were used last.
    used: Option<Instant>,
}

/// How long the weights stay in the third cache, roughly.
const WARM: Duration = Duration::from_millis(5);

/// Makes room for `n` values; what is in them does not matter.
fn room(v: &mut Vec<f32>, n: usize) -> &mut [f32] {
    if v.len() < n {
        v.resize(n, 0.0);
    }
    &mut v[..n]
}

/// y = m * x for all rows, each row of `y` at its place.
fn product(isa: Isa, m: &Matrix, x: &Input, y: &mut [f32], starts: &[usize], crew: &Awake) {
    let y = Output::new(y, starts);
    // Several parts for each thread, because the threads may not be equally fast.
    let size = match crew.count() {
        1 => m.panels(),
        threads => (m.panels() / (threads * 4)).next_multiple_of(kernel::TOGETHER).max(kernel::TOGETHER),
    };
    crew.run(m.panels().div_ceil(size), |i| {
        kernel::multiply(isa, m, x, i * size..((i + 1) * size).min(m.panels()), y);
    });
}

impl Model {
    /// Runs all rows together, so that the weights are read once. A row may see earlier rows of the same batch.
    /// Afterwards `hidden` holds the input of the output layer, one row each. False if the deadline came first.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn run(
        &self,
        rows: &[Row],
        paths: &[u32],
        memory: &mut Memory,
        s: &mut Scratch,
        hidden: &mut Vec<f32>,
        deadline: Option<Instant>,
        crew: &Awake,
        mut show: Option<Show>,
    ) -> bool {
        let Config { width, heads, positions, layers, feed_forward, eps, .. } = self.config;
        let (isa, dims, n) = (self.isa, width / heads, rows.len());
        let Scratch { x, normed, wide, narrow, weights, input, apart, starts, used } = s;
        apart.resize_with(n.max(apart.len()), Default::default);
        let (x, normed) = (room(x, n * width), room(normed, n * width));
        let (wide, narrow) = (room(wide, n * (2 * feed_forward).max(3 * width)), room(narrow, n * feed_forward.max(width)));
        weights.resize_with(crew.count().max(weights.len()), Default::default);
        // Between two keys other programs run; between two calls for the same key nothing does.
        input.cold = used.is_none_or(|t| t.elapsed() > WARM);
        starts.clear();
        for step in [width, 3 * width, 2 * feed_forward] {
            starts.extend((0..n).map(|r| r * step));
        }
        let (by_width, rest) = starts.split_at(n);
        let (by_qkv, by_gate_up) = rest.split_at(n);
        for (row, x) in rows.iter().zip(x.chunks_exact_mut(width)) {
            self.embed(row, x);
        }
        // Steps that go row by row: how many rows a thread takes at a time.
        let few = if crew.count() == 1 { n } else { (n / (crew.count() * 2)).max(1) };
        let by_rows = |task: &(dyn Fn(usize) + Sync)| {
            crew.run(n.div_ceil(few), |i| (i * few..((i + 1) * few).min(n)).for_each(task));
        };
        for (l, layer) in self.layers.iter().enumerate() {
            if deadline.is_some_and(|d| Instant::now() >= d) {
                return false;
            }
            // Attention.
            {
                let (x, normed, filling) = (&*x, Split::new(normed), input.fill(&layer.qkv, n));
                by_rows(&|r| {
                    let y = unsafe { normed.row(r, width) };
                    kernel::rms_norm(isa, &x[r * width..][..width], &layer.attention_norm, eps, y);
                    unsafe { filling.row(isa, r, y) };
                });
            }
            if let Some(show) = &mut show {
                show(Part::Qkv, l, normed, width);
            }
            product(isa, &layer.qkv, input, wide, by_qkv, crew);
            // Keys and values of all rows first: rows look at each other.
            for (row, qkv) in rows.iter().zip(wide.chunks_exact(3 * width)) {
                memory.store(l, row, &qkv[width..2 * width], &qkv[2 * width..]);
            }
            {
                let (wide, narrow, memory) = (&*wide, Split::new(narrow), &*memory);
                let filling = input.fill(&layer.projection, n);
                crew.run(n.div_ceil(few), |i| {
                    // One of them is always free: there are as many as threads.
                    let Some(mut weights) = weights.iter().find_map(|w| w.try_lock().ok()) else { return };
                    let mine = i * few..((i + 1) * few).min(n);
                    // The rows look at the same keys and values, those of one head fit into the first cache.
                    for head in 0..heads {
                        let at = (l * heads + head) * positions * dims;
                        let part = head * dims..(head + 1) * dims;
                        for r in mine.clone() {
                            let row = &rows[r];
                            let view = View {
                                query: &wide[r * 3 * width..][part.clone()],
                                keys: &memory.context_keys[at..at + positions * dims],
                                values: &memory.context_values[at..at + positions * dims],
                                context: if row.place == Place::Context { row.position + 1 } else { row.context },
                            };
                            let path = &paths[row.path.0 as usize..row.path.1 as usize];
                            let own = path.iter().map(|&slot| {
                                let kv = &memory.pool[(slot as usize * layers + l) * 2 * width..][..2 * width];
                                (&kv[part.clone()], &kv[width..][part.clone()])
                            });
                            let out = unsafe { &mut narrow.row(r, width)[part.clone()] };
                            kernel::attend(isa, &view, own, &mut weights, out);
                        }
                    }
                    for r in mine {
                        unsafe { filling.row(isa, r, narrow.row(r, width)) };
                    }
                });
            }
            if let Some(show) = &mut show {
                show(Part::Projection, l, &narrow[..n * width], width);
            }
            product(isa, &layer.projection, input, normed, by_width, crew);
            // Feed-forward.
            {
                let (x, normed, filling) = (Split::new(x), Split::new(normed), input.fill(&layer.gate_up, n));
                by_rows(&|r| {
                    let (x, y) = unsafe { (x.row(r, width), normed.row(r, width)) };
                    add(x, y);
                    kernel::rms_norm(isa, x, &layer.ffn_norm, eps, y);
                    unsafe { filling.row(isa, r, y) };
                });
            }
            if let Some(show) = &mut show {
                show(Part::GateUp, l, normed, width);
            }
            product(isa, &layer.gate_up, input, wide, by_gate_up, crew);
            {
                let (wide, narrow, filling) = (&*wide, Split::new(narrow), input.fill(&layer.down, n));
                let apart = Split::new(apart);
                by_rows(&|r| {
                    let (y, apart) = unsafe { (narrow.row(r, feed_forward), &mut apart.row(r, 1)[0]) };
                    kernel::gated_silu(isa, &wide[r * 2 * feed_forward..][..2 * feed_forward], y);
                    // Of the 960 products only a few are large, and not always the same ones.
                    kernel::take_apart(isa, &layer.down, y, apart);
                    unsafe { filling.row(isa, r, y) };
                });
            }
            if let Some(show) = &mut show {
                show(Part::Down, l, &narrow[..n * feed_forward], feed_forward);
            }
            product(isa, &layer.down, input, normed, by_width, crew);
            {
                let (x, normed, apart) = (Split::new(x), Split::new(normed), &*apart);
                by_rows(&|r| {
                    let (x, y) = unsafe { (x.row(r, width), normed.row(r, width)) };
                    kernel::add_apart(isa, &layer.down, &apart[r], y);
                    add(x, y);
                });
            }
        }
        *used = Some(Instant::now());
        hidden.resize(n * width, 0.0);
        for (x, y) in x.chunks_exact(width).zip(hidden.chunks_exact_mut(width)) {
            kernel::rms_norm(isa, x, &self.final_norm, eps, y);
        }
        if let Some(show) = &mut show {
            show(Part::Head, 0, hidden, width);
        }
        true
    }

    /// The output layer: natural log-probabilities of all tokens after each row of `hidden`; the row goes to its
    /// place in `starts`.
    pub(crate) fn log_probs(&self, hidden: &[f32], starts: &[usize], s: &mut Scratch, out: &mut [f32], crew: &Awake) {
        self.output_layer(hidden, starts, s, out, crew);
        let vocab = self.config.vocab;
        assert!(starts.iter().all(|s| s % vocab == 0));
        let out = Split::new(out);
        // The places are different from each other.
        crew.run(starts.len(), |i| kernel::log_softmax(self.isa, unsafe { out.row(starts[i] / vocab, vocab) }));
    }

    fn output_layer(&self, hidden: &[f32], starts: &[usize], s: &mut Scratch, out: &mut [f32], crew: &Awake) {
        let (width, n) = (self.config.width, starts.len());
        let filling = s.input.fill(&self.head, n);
        for (r, x) in hidden.chunks_exact(width).take(n).enumerate() {
            unsafe { filling.row(self.isa, r, x) };
        }
        product(self.isa, &self.head, &s.input, out, starts, crew);
    }

    /// The output layer without normalisation, to compare with the original.
    #[doc(hidden)]
    pub fn logits(&self, tokens: &[u32]) -> Vec<f32> {
        self.whole(tokens, None)
    }

    fn whole(&self, tokens: &[u32], show: Option<Show>) -> Vec<f32> {
        let (config, mut s, mut hidden) = (self.config, Scratch::default(), Vec::new());
        let (workers, mut memory) = (Workers::new(1), Memory::new(config, 0));
        let crew = workers.wake();
        let row = |(position, &token)| Row { token, position, context: position, place: Place::Context, path: (0, 0) };
        let rows: Vec<Row> = tokens.iter().take(config.positions).enumerate().map(row).collect();
        self.run(&rows, &[], &mut memory, &mut s, &mut hidden, None, &crew, show);
        let starts: Vec<usize> = (0..rows.len()).map(|r| r * config.vocab).collect();
        let mut out = vec![0.0; rows.len() * config.vocab];
        self.output_layer(&hidden, &starts, &mut s, &mut out, &crew);
        out
    }
}

fn add(x: &mut [f32], y: &[f32]) {
    for (x, y) in x.iter_mut().zip(y) {
        *x += y;
    }
}

/// The parameters of the network as published, for the converter. Matrices are [output][input].
pub struct Weights {
    pub config: Config,
    pub embedding: Vec<f32>,
    pub position: Vec<f32>,
    pub final_norm: Vec<f32>,
    pub layers: Vec<LayerWeights>,
}

pub struct LayerWeights {
    pub attention_norm: Vec<f32>,
    pub qkv: Vec<f32>,
    pub projection: Vec<f32>,
    pub ffn_norm: Vec<f32>,
    pub gate: Vec<f32>,
    pub up: Vec<f32>,
    pub down: Vec<f32>,
}

/// The matrices of the network; `GateUp` is the gate followed by up.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Part {
    Qkv,
    Projection,
    GateUp,
    Down,
    /// Has layer 0.
    Head,
}

/// An int8 matrix: weight[o][i] = scale[o] * ints[o][i] / factor[i].
pub struct Rounded {
    pub factor: Vec<f32>,
    pub ints: Vec<i8>,
    pub scale: Vec<f32>,
}

/// Runs the network on `tokens` and shows the inputs of all matrices: matrix, layer, rows, width of a row.
pub fn inputs(model: &Model, tokens: &[u32], show: Show) {
    model.whole(tokens, Some(show));
}

/// The bytes of a model file. For int8, `rounded` has the matrices; what is missing there is rounded to the nearest
/// integers.
pub fn build(w: &Weights, pieces: &[Piece], rounded: &HashMap<(Part, usize), Rounded>) -> Result<Vec<u8>, String> {
    let c = &w.config;
    let mut file = Builder::default();
    let config = [
        c.vocab as u32,
        c.positions as u32,
        c.width as u32,
        c.heads as u32,
        c.layers as u32,
        c.feed_forward as u32,
        c.int8 as u32,
        c.eps.to_bits(),
        c.bos,
    ];
    file.add(Kind::Config, 0, &config);
    if pieces.len() != c.vocab || w.layers.len() != c.layers {
        return Err("tokenizer and network do not fit together".into());
    }
    tokenizer::build(pieces, &mut file)?;
    file.add(Kind::Position, 0, &w.position);
    // Writes a matrix, of which the outputs from `from` on are divided by `by`: those are the inputs of a later matrix,
    // which has the factors in its weights.
    let write = |file: &mut Builder, part, kind, layer, weights: &[f32], inputs: usize, from: usize, by: &[f32]| {
        if !c.int8 {
            return kernel::pack_f32(file, kind, layer, weights, inputs);
        }
        let (ints, mut scale) = match rounded.get(&(part, layer)) {
            Some(r) => (r.ints.clone(), r.scale.clone()),
            None => kernel::nearest(weights, inputs),
        };
        scale[from..].iter_mut().zip(by).for_each(|(s, f)| *s /= f);
        kernel::pack_int8(file, kind, layer, &ints, &scale);
    };
    let factor = |part, layer, inputs: usize| match rounded.get(&(part, layer)) {
        Some(r) if c.int8 => r.factor.clone(),
        _ => vec![1.0; inputs],
    };
    let divided = |gain: &[f32], by: Vec<f32>| gain.iter().zip(by).map(|(g, f)| g / f).collect::<Vec<f32>>();
    for (l, layer) in w.layers.iter().enumerate() {
        file.add(Kind::AttentionNorm, l, &divided(&layer.attention_norm, factor(Part::Qkv, l, c.width)));
        let values = factor(Part::Projection, l, c.width);
        write(&mut file, Part::Qkv, kernel::QKV, l, &layer.qkv, c.width, 2 * c.width, &values);
        write(&mut file, Part::Projection, kernel::PROJECTION, l, &layer.projection, c.width, 0, &[]);
        file.add(Kind::FfnNorm, l, &divided(&layer.ffn_norm, factor(Part::GateUp, l, c.width)));
        let gate_up = [&layer.gate[..], &layer.up].concat();
        let up = factor(Part::Down, l, c.feed_forward);
        write(&mut file, Part::GateUp, kernel::GATE_UP, l, &gate_up, c.width, c.feed_forward, &up);
        write(&mut file, Part::Down, kernel::DOWN, l, &layer.down, c.feed_forward, 0, &[]);
    }
    file.add(Kind::FinalNorm, 0, &divided(&w.final_norm, factor(Part::Head, 0, c.width)));
    write(&mut file, Part::Head, kernel::HEAD, 0, &w.embedding, c.width, 0, &[]);
    if c.int8 {
        let rows = w.embedding.chunks_exact(c.width);
        let scale: Vec<f32> = rows.map(|r| r.iter().fold(0f32, |m, v| m.max(v.abs())) / 32767.0).collect();
        let number = |(i, v): (usize, &f32)| (v / scale[i / c.width].max(f32::MIN_POSITIVE)).round_ties_even() as i16;
        file.add(Kind::Embedding, 0, &w.embedding.iter().enumerate().map(number).collect::<Vec<i16>>());
        file.add(Kind::EmbeddingScale, 0, &scale);
    }
    Ok(file.finish())
}
