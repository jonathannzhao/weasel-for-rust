// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! lm-convert <folder with weights.pt and tokenizer.model> <new file> [--f32 | --simple]
//!
//! Reads the published model (a PyTorch archive with f32 tensors and a SentencePiece model) and writes the single file
//! that `ime-lm` maps: int8 weights, or f32 with --f32 for comparisons. --simple rounds every weight to the nearest
//! integer instead of measuring what the model does with them (see quantize.rs). No Python, no PyTorch.

mod archive;
mod quantize;
mod sentencepiece;
mod sha256;

use std::collections::HashMap;
use std::path::Path;
use std::process::ExitCode;

use ime_lm::convert::{LayerWeights, Weights, build};
use ime_lm::{Config, Model};

/// The files of revision 4786b99ab42d2dfdc61d124927107e41c06f3cc0 of Voltline/vimeml-tiny-zh-v1.
const WEIGHTS: &str = "863631c77cb4a2421a79689988cfe490ecc5475678a92c943976820d46a3792a";
const TOKENIZER: &str = "68bd37c45bcb018b32b2eef5b241561ab5b6dc1b77c1c3aadcc1b41c4bf47e5a";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (options, files): (Vec<&String>, Vec<&String>) = args.iter().partition(|a| a.starts_with("--"));
    let way = match options[..] {
        [] => Some(Way::Measured),
        [o] if o == "--simple" => Some(Way::Simple),
        [o] if o == "--f32" => Some(Way::F32),
        _ => None,
    };
    let ([from, to], Some(way)) = (&files[..], way) else {
        eprintln!("usage: lm-convert <folder with weights.pt and tokenizer.model> <new file> [--f32 | --simple]");
        return ExitCode::from(2);
    };
    match convert(Path::new(from), Path::new(to), way) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

#[derive(PartialEq)]
enum Way {
    F32,
    Simple,
    Measured,
}

fn read(path: &Path, expected: &str) -> Result<Vec<u8>, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let found = sha256::hex(&bytes);
    if found != expected {
        return Err(format!("{}: SHA-256 {found}, but the published file has {expected}", path.display()));
    }
    Ok(bytes)
}

fn convert(from: &Path, to: &Path, way: Way) -> Result<(), String> {
    let weights = read(&from.join("weights.pt"), WEIGHTS)?;
    let pieces = sentencepiece::read(&read(&from.join("tokenizer.model"), TOKENIZER)?)?;
    let mut tensors = archive::tensors(&weights)?;
    // The shape as in config.json; the sizes of the tensors are checked against it.
    let config = Config {
        vocab: 12288,
        positions: 128,
        width: 384,
        heads: 6,
        layers: 9,
        feed_forward: 960,
        int8: way != Way::F32,
        eps: 1e-5,
        bos: 2,
    };
    let (width, wide) = (config.width, config.feed_forward);
    let mut take = |name: &str, shape: &[usize]| -> Result<Vec<f32>, String> {
        let t = tensors.remove(name).ok_or_else(|| format!("no tensor {name}"))?;
        if t.shape != shape || t.values.iter().any(|v| !v.is_finite()) {
            return Err(format!("{name}: shape {:?} instead of {shape:?}, or not finite", t.shape));
        }
        Ok(t.values)
    };
    let mut layers = Vec::new();
    for l in 0..config.layers {
        let mut take = |name: &str, shape: &[usize]| take(&format!("blocks.{l}.{name}.weight"), shape);
        layers.push(LayerWeights {
            attention_norm: take("attention_norm", &[width])?,
            qkv: take("attention.qkv", &[3 * width, width])?,
            projection: take("attention.projection", &[width, width])?,
            ffn_norm: take("ffn_norm", &[width])?,
            gate: take("ffn.gate", &[wide, width])?,
            up: take("ffn.up", &[wide, width])?,
            down: take("ffn.down", &[width, wide])?,
        });
    }
    let mut weights = Weights {
        config,
        embedding: take("token_embedding.weight", &[config.vocab, width])?,
        position: take("position_embedding.weight", &[config.positions, width])?,
        final_norm: take("final_norm.weight", &[width])?,
        layers,
    };
    if let Some(name) = tensors.keys().next() {
        return Err(format!("unexpected tensor {name}"));
    }
    // Never leave half a file under the final name.
    let part = to.with_extension("part");
    let write = |bytes: &[u8]| std::fs::write(&part, bytes).map_err(|e| format!("{}: {e}", part.display()));
    let mut rounded = HashMap::new();
    if way == Way::Measured {
        let exact = Weights { config: Config { int8: false, ..config }, ..weights };
        write(&build(&exact, &pieces, &rounded)?)?;
        rounded = quantize::quantize(&exact, &part)?;
        weights = Weights { config, ..exact };
    }
    let bytes = build(&weights, &pieces, &rounded)?;
    write(&bytes)?;
    Model::open(&part)?;
    std::fs::rename(&part, to).map_err(|e| format!("{}: {e}", to.display()))?;
    println!("{}: {} bytes, SHA-256 {}", to.display(), bytes.len(), sha256::hex(&bytes));
    Ok(())
}
